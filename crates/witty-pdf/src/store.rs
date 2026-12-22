// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 WittyWilla and contributors

//! What a PDF reader keeps: a SQLite file in a folder the caller names, with each person's notes (bookmarks, highlights,
//! handwriting), places and reading choices, the dictionary's answers, and which copy of a book each file is. People
//! and books are the caller's own ids, as text.

use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;
use witty_ink::notes::{MOST_NOTES, Note, fresh};
use witty_ink::places::Place;

/// The database's name in its folder.
pub const FILE: &str = "wittypdf.db";

/// How many words of the dictionary are kept.
pub const MAX_CACHED_WORDS: i64 = 2000;

/// The most notes one person may keep in all.
pub const MOST_PER_PERSON: usize = 200_000;

/// What went wrong.
#[derive(Debug)]
pub enum Error {
    /// No such note, or it is somebody else's.
    NotFound,
    /// There are as many notes as may be kept.
    Full,
    /// The database said no.
    Db(rusqlite::Error),
    /// The folder couldn't be made.
    Io(std::io::Error),
    /// There is no folder.
    NoFolder,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotFound => f.write_str("not found"),
            Self::Full => f.write_str("there are as many notes as may be kept"),
            Self::Db(e) => e.fmt(f),
            Self::Io(e) => e.fmt(f),
            Self::NoFolder => f.write_str("no folder to keep the notes in"),
        }
    }
}

impl std::error::Error for Error {}

impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        Self::Db(e)
    }
}

/// The schema, in order; each runs once.
const MIGRATIONS: &[&str] = &[
    "CREATE TABLE annotations (
	   id INTEGER PRIMARY KEY AUTOINCREMENT,
	   user_id TEXT NOT NULL,
	   item_id INTEGER NOT NULL,
	   kind TEXT NOT NULL,
	   chapter INTEGER NOT NULL,
	   pos REAL NOT NULL,
	   quote TEXT NOT NULL,
	   prefix TEXT NOT NULL,
	   suffix TEXT NOT NULL,
	   color TEXT NOT NULL,
	   note TEXT NOT NULL,
	   data TEXT,
	   created INTEGER NOT NULL);
	 CREATE INDEX annotations_book ON annotations(user_id, item_id, pos, id);
	 CREATE TABLE reader_settings (
	   user_id TEXT PRIMARY KEY,
	   json TEXT NOT NULL);
	 CREATE TABLE definitions (
	   word TEXT PRIMARY KEY,
	   json TEXT NOT NULL,
	   at INTEGER NOT NULL);
	 CREATE INDEX definitions_at ON definitions(at);",
    // Ids of books are the host's own text: a number on one, a name on another.
    "CREATE TABLE annotations_text (
	   id INTEGER PRIMARY KEY AUTOINCREMENT,
	   user_id TEXT NOT NULL,
	   item_id TEXT NOT NULL,
	   kind TEXT NOT NULL,
	   chapter INTEGER NOT NULL,
	   pos REAL NOT NULL,
	   quote TEXT NOT NULL,
	   prefix TEXT NOT NULL,
	   suffix TEXT NOT NULL,
	   color TEXT NOT NULL,
	   note TEXT NOT NULL,
	   data TEXT NOT NULL DEFAULT '',
	   created INTEGER NOT NULL);
	 INSERT INTO annotations_text SELECT id, user_id, CAST(item_id AS TEXT), kind, chapter, pos, quote, prefix, suffix,
	   color, note, COALESCE(data, ''), created FROM annotations;
	 DROP TABLE annotations;
	 ALTER TABLE annotations_text RENAME TO annotations;
	 CREATE INDEX annotations_book ON annotations(user_id, item_id, pos, id);
	 CREATE TABLE places (
	   user_id TEXT NOT NULL,
	   item_id TEXT NOT NULL,
	   position REAL NOT NULL DEFAULT 0,
	   total REAL NOT NULL DEFAULT 0,
	   done INTEGER NOT NULL DEFAULT 0,
	   at INTEGER NOT NULL,
	   PRIMARY KEY (user_id, item_id)) WITHOUT ROWID;
	 CREATE TABLE prints (
	   item_id TEXT PRIMARY KEY,
	   size INTEGER NOT NULL,
	   changed TEXT NOT NULL,
	   sha256 TEXT NOT NULL) WITHOUT ROWID;",
    // What moves to another computer goes by an id that isn't this database's own, and by when it last changed (`kept`).
    "ALTER TABLE annotations ADD COLUMN uid TEXT NOT NULL DEFAULT '';
	 ALTER TABLE annotations ADD COLUMN changed INTEGER NOT NULL DEFAULT 0;
	 ALTER TABLE annotations ADD COLUMN more TEXT NOT NULL DEFAULT '';
	 UPDATE annotations SET uid = lower(hex(randomblob(16))), changed = created;
	 CREATE UNIQUE INDEX annotations_uid ON annotations(user_id, item_id, uid);",
];

fn note(r: &rusqlite::Row) -> rusqlite::Result<Note> {
    Ok(Note {
        id: r.get(0)?,
        kind: r.get(1)?,
        chapter: r.get(2)?,
        pos: r.get(3)?,
        quote: r.get(4)?,
        prefix: r.get(5)?,
        suffix: r.get(6)?,
        color: r.get(7)?,
        note: r.get(8)?,
        data: r.get(9)?,
        created: r.get(10)?,
    })
}

const INSERT: &str = "INSERT INTO annotations(user_id, item_id, kind, chapter, pos, quote, prefix, suffix, color, note, data, created,
     changed, uid) VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, lower(hex(randomblob(16))))";

/// The database.
pub struct Db {
    conn: Mutex<Connection>,
    now: Box<dyn Fn() -> i64 + Send + Sync>,
}

fn unix_now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

impl Db {
    /// Opens (and makes, or brings up to date) the database in `dir`.
    pub fn open(dir: &Path) -> Result<Self, Error> {
        Self::open_at(dir, Box::new(unix_now))
    }

    /// [`Db::open`], with a clock of its own.
    pub fn open_at(dir: &Path, now: Box<dyn Fn() -> i64 + Send + Sync>) -> Result<Self, Error> {
        if dir.as_os_str().is_empty() {
            return Err(Error::NoFolder);
        }
        make_folder(dir).map_err(Error::Io)?;
        let conn = Connection::open(dir.join(FILE))?;
        conn.busy_timeout(std::time::Duration::from_millis(5000))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        // With a write-ahead log, NORMAL loses at most the last moments on a power cut, never the file.
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        let db = Self { conn: Mutex::new(conn), now };
        db.migrate()?;
        Ok(db)
    }

    pub(crate) fn c(&self) -> std::sync::MutexGuard<'_, Connection> {
        // A panic while holding it leaves the database itself sound.
        self.conn.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn migrate(&self) -> Result<(), Error> {
        let mut c = self.c();
        c.execute("CREATE TABLE IF NOT EXISTS schema (version INTEGER NOT NULL)", [])?;
        let v: i64 = c.query_row("SELECT COALESCE(MAX(version), 0) FROM schema", [], |r| r.get(0))?;
        for (i, sql) in MIGRATIONS.iter().enumerate().skip(v as usize) {
            let tx = c.transaction()?;
            tx.execute_batch(sql)?;
            tx.execute("DELETE FROM schema", [])?;
            tx.execute("INSERT INTO schema(version) VALUES(?)", [i as i64 + 1])?;
            tx.commit()?;
        }
        Ok(())
    }

    /// Writes what the write-ahead log holds into the file, so a copy of the file is whole.
    pub fn flush(&self) -> Result<(), Error> {
        self.c().query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(())).optional()?;
        Ok(())
    }

    /// The time now, in Unix seconds.
    pub fn now(&self) -> i64 {
        (self.now)()
    }

    /// A person's notes on a book, in its order.
    pub fn notes(&self, user: &str, item: &str) -> Result<Vec<Note>, Error> {
        Ok(self.some_notes(user, item, 0, MOST_NOTES, usize::MAX, true)?.0)
    }

    /// Some of them: from the `from`th on, at most `most`, and about `bytes` of words and strokes. `strokes`: with their data.
    /// The second answer says whether there are more.
    pub fn some_notes(
        &self,
        user: &str,
        item: &str,
        from: usize,
        most: usize,
        bytes: usize,
        strokes: bool,
    ) -> Result<(Vec<Note>, bool), Error> {
        let c = self.c();
        let data = if strokes { "data" } else { "''" };
        let mut q = c.prepare_cached(&format!(
            "SELECT id, kind, chapter, pos, quote, prefix, suffix, color, note, {data}, created FROM annotations
             WHERE user_id = ? AND item_id = ? ORDER BY pos, id LIMIT -1 OFFSET ?"
        ))?;
        let (mut out, mut held) = (vec![], 0);
        for n in q.query_map(params![user, item, from as i64], note)? {
            let n = n?;
            held += n.data.len() + n.quote.len() + n.prefix.len() + n.suffix.len() + n.note.len() + 200;
            if out.len() >= most || (!out.is_empty() && held > bytes) {
                return Ok((out, true));
            }
            out.push(n);
        }
        Ok((out, false))
    }

    /// The books a person has notes on, and how many.
    pub fn noted(&self, user: &str) -> Result<HashMap<String, usize>, Error> {
        let c = self.c();
        let mut q = c.prepare_cached("SELECT item_id, COUNT(*) FROM annotations WHERE user_id = ? GROUP BY item_id")?;
        let rows = q.query_map([user], |r| Ok((r.get(0)?, r.get::<_, i64>(1)? as usize)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Adds a note, which is checked already, and gives it back with its number and time.
    pub fn add(&self, user: &str, item: &str, n: &Note) -> Result<Note, Error> {
        let created = (self.now)();
        let mut c = self.c();
        let tx = c.transaction()?;
        if on_book(&tx, user, item)? >= MOST_NOTES || in_all(&tx, user)? >= MOST_PER_PERSON {
            return Err(Error::Full);
        }
        insert(&tx, user, item, n, created, created)?;
        let id = tx.last_insert_rowid();
        tx.commit()?;
        Ok(Note { id, created, ..n.clone() })
    }

    /// Adds the notes of a file that aren't there yet, all or none, and says how many that were. Those that don't fit any
    /// more are left out.
    pub fn add_new(&self, user: &str, item: &str, notes: Vec<Note>) -> Result<usize, Error> {
        let now = (self.now)();
        let mut c = self.c();
        let tx = c.transaction()?;
        // One note at a time is held, whatever the book has.
        let have = {
            let mut q = tx.prepare(
                "SELECT id, kind, chapter, pos, quote, '', '', '', '', data, created FROM annotations WHERE user_id = ? AND item_id = ?",
            )?;
            q.query_map(params![user, item], |r| Ok(note(r)?.key()))?.collect::<Result<Vec<_>, _>>()?
        };
        let room = MOST_PER_PERSON.saturating_sub(in_all(&tx, user)?);
        let mut added = 0;
        for n in fresh(have, notes).into_iter().take(room) {
            let made = if n.created > 0 { n.created.min(now) } else { now };
            insert(&tx, user, item, &n, made, now)?;
            added += 1;
        }
        tx.commit()?;
        Ok(added)
    }

    /// Changes a note's colour and words, whichever is given: nothing else of a note changes.
    pub fn update(&self, user: &str, item: &str, id: i64, colour: Option<&str>, words: Option<&str>) -> Result<(), Error> {
        let n = self.c().execute(
            "UPDATE annotations SET color = COALESCE(?, color), note = COALESCE(?, note), changed = ? WHERE id = ? AND user_id = ? AND item_id = ?",
            params![colour, words, (self.now)(), id, user, item],
        )?;
        if n == 0 { Err(Error::NotFound) } else { Ok(()) }
    }

    /// Removes a note of the person's.
    pub fn delete(&self, user: &str, item: &str, id: i64) -> Result<(), Error> {
        let n = self.c().execute("DELETE FROM annotations WHERE id = ? AND user_id = ? AND item_id = ?", params![id, user, item])?;
        if n == 0 { Err(Error::NotFound) } else { Ok(()) }
    }

    /// Every place a person has.
    pub fn places(&self, user: &str) -> Result<HashMap<String, Place>, Error> {
        let c = self.c();
        let mut q = c.prepare_cached("SELECT item_id, position, total, done, at FROM places WHERE user_id = ?")?;
        let rows =
            q.query_map([user], |r| Ok((r.get(0)?, Place { position: r.get(1)?, total: r.get(2)?, done: r.get(3)?, at: r.get(4)? })))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The person's place in one book.
    pub fn place(&self, user: &str, item: &str) -> Result<Option<Place>, Error> {
        let c = self.c();
        let one = c
            .query_row("SELECT position, total, done, at FROM places WHERE user_id = ? AND item_id = ?", params![user, item], |r| {
                Ok(Place { position: r.get(0)?, total: r.get(1)?, done: r.get(2)?, at: r.get(3)? })
            })
            .optional()?;
        Ok(one)
    }

    /// Keeps where the person is now, replacing the place before.
    pub fn put_place(&self, user: &str, item: &str, p: &Place) -> Result<(), Error> {
        self.set_place(user, item, p, (self.now)(), false)
    }

    /// Keeps a place out of a file, unless the person has a newer one.
    pub fn bring_place(&self, user: &str, item: &str, p: &Place) -> Result<(), Error> {
        self.set_place(user, item, p, p.at.clamp(0, (self.now)()), true)
    }

    fn set_place(&self, user: &str, item: &str, p: &Place, at: i64, only_newer: bool) -> Result<(), Error> {
        self.c().execute(
            "INSERT INTO places(user_id, item_id, position, total, done, at) VALUES(?, ?, ?, ?, ?, ?)
             ON CONFLICT(user_id, item_id) DO UPDATE SET
               position = excluded.position, total = excluded.total, done = excluded.done, at = excluded.at
             WHERE excluded.at > places.at OR NOT ?",
            params![user, item, p.position, p.total, p.done, at, only_newer],
        )?;
        Ok(())
    }

    /// The SHA-256 kept of a book's file, while the file is as it was: of this size and last changed then.
    pub fn print(&self, item: &str, size: u64, changed: &str) -> Result<Option<String>, Error> {
        let c = self.c();
        let mut q = c.prepare_cached("SELECT sha256 FROM prints WHERE item_id = ? AND size = ? AND changed = ?")?;
        Ok(q.query_row(params![item, size as i64, changed], |r| r.get(0)).optional()?)
    }

    /// Keeps the SHA-256 of a book's file.
    pub fn keep_print(&self, item: &str, size: u64, changed: &str, sha256: &str) -> Result<(), Error> {
        self.c().execute(
            "INSERT OR REPLACE INTO prints(item_id, size, changed, sha256) VALUES(?, ?, ?, ?)",
            params![item, size as i64, changed, sha256],
        )?;
        Ok(())
    }

    /// Forgets which copy a book was: it is gone.
    pub fn forget_print(&self, item: &str) -> Result<(), Error> {
        self.c().execute("DELETE FROM prints WHERE item_id = ?", [item])?;
        Ok(())
    }

    /// What is kept of a person's reading choices.
    pub fn settings(&self, user: &str) -> Result<Map<String, Value>, Error> {
        let json: Option<String> =
            self.c().query_row("SELECT json FROM reader_settings WHERE user_id = ?", [user], |r| r.get(0)).optional()?;
        Ok(json.and_then(|j| serde_json::from_str(&j).ok()).unwrap_or_default())
    }

    /// Keeps a person's reading choices; none at all keeps nothing.
    pub fn put_settings(&self, user: &str, values: &Map<String, Value>) -> Result<(), Error> {
        let c = self.c();
        if values.is_empty() {
            c.execute("DELETE FROM reader_settings WHERE user_id = ?", [user])?;
        } else {
            let json = serde_json::to_string(values).unwrap_or_else(|_| "{}".to_owned());
            c.execute(
                "INSERT INTO reader_settings(user_id, json) VALUES(?, ?) ON CONFLICT(user_id) DO UPDATE SET json = excluded.json",
                params![user, json],
            )?;
        }
        Ok(())
    }

    /// A word's definitions kept from before, if they are younger than `max_age` seconds.
    pub fn definition(&self, word: &str, max_age: i64) -> Result<Option<String>, Error> {
        let oldest = (self.now)() - max_age;
        Ok(self.c().query_row("SELECT json FROM definitions WHERE word = ? AND at >= ?", params![word, oldest], |r| r.get(0)).optional()?)
    }

    /// Keeps a word's definitions, and forgets the oldest words past [`MAX_CACHED_WORDS`].
    pub fn keep_definition(&self, word: &str, json: &str) -> Result<(), Error> {
        let at = (self.now)();
        let mut c = self.c();
        let tx = c.transaction()?;
        tx.execute("INSERT OR REPLACE INTO definitions(word, json, at) VALUES(?, ?, ?)", params![word, json, at])?;
        tx.execute(
            "DELETE FROM definitions WHERE word IN (SELECT word FROM definitions ORDER BY at DESC LIMIT -1 OFFSET ?)",
            [MAX_CACHED_WORDS],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Forgets everything of a person: their notes, places and choices.
    pub fn forget_user(&self, user: &str) -> Result<(), Error> {
        let c = self.c();
        c.execute("DELETE FROM annotations WHERE user_id = ?", [user])?;
        c.execute("DELETE FROM reader_settings WHERE user_id = ?", [user])?;
        c.execute("DELETE FROM places WHERE user_id = ?", [user])?;
        Ok(())
    }

    /// How many rows a query counts, for tests.
    #[doc(hidden)]
    pub fn count(&self, sql: &str) -> i64 {
        self.c().query_row(sql, [], |r| r.get(0)).unwrap()
    }
}

pub(crate) fn on_book(tx: &rusqlite::Transaction<'_>, user: &str, item: &str) -> rusqlite::Result<usize> {
    tx.query_row("SELECT COUNT(*) FROM annotations WHERE user_id = ? AND item_id = ?", params![user, item], |r| r.get::<_, i64>(0))
        .map(|n| n as usize)
}

pub(crate) fn in_all(tx: &rusqlite::Transaction<'_>, user: &str) -> rusqlite::Result<usize> {
    tx.query_row("SELECT COUNT(*) FROM annotations WHERE user_id = ?", [user], |r| r.get::<_, i64>(0)).map(|n| n as usize)
}

fn insert(tx: &rusqlite::Transaction<'_>, user: &str, item: &str, n: &Note, created: i64, changed: i64) -> rusqlite::Result<()> {
    tx.prepare_cached(INSERT)?
        .execute(params![user, item, n.kind, n.chapter, n.pos, n.quote, n.prefix, n.suffix, n.color, n.note, n.data, created, changed])?;
    Ok(())
}

fn make_folder(dir: &Path) -> std::io::Result<()> {
    let mut b = std::fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    b.create(dir)
}
