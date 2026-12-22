// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 WittyWilla and contributors

//! WittyPDF's own database: a SQLite file in the module's folder. It holds what each person keeps
//! of each book (notes, highlights, ink), their reading choices, and the dictionary's answers. A
//! book and a person are the server's numbers, as they are.

use crate::model::Ann;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Map, Value};
use std::path::Path;
use std::sync::Mutex;

/// The database's name in the module's folder.
pub const FILE: &str = "wittypdf.db";

/// How many words of the dictionary are kept.
pub const MAX_CACHED_WORDS: i64 = 2000;

/// What went wrong.
#[derive(Debug)]
pub enum Error {
    /// The database said no.
    Db(rusqlite::Error),
    /// The folder couldn't be made.
    Io(std::io::Error),
    /// There is no data folder.
    NoFolder,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Db(e) => e.fmt(f),
            Self::Io(e) => e.fmt(f),
            Self::NoFolder => f.write_str("no data folder (WITTY_DATA): WittyPDF needs the data permission"),
        }
    }
}

impl std::error::Error for Error {}

impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        Self::Db(e)
    }
}

impl From<Error> for crate::model::Fail {
    fn from(e: Error) -> Self {
        Self::failed(e)
    }
}

/// The schema, in order; each runs once.
const MIGRATIONS: &[&str] = &["CREATE TABLE annotations (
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
	 CREATE INDEX definitions_at ON definitions(at);"];

const COLS: &str = "id, kind, chapter, pos, quote, prefix, suffix, color, note, data, created";

fn ann(r: &rusqlite::Row) -> rusqlite::Result<Ann> {
    Ok(Ann {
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

/// WittyPDF's database.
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

    fn c(&self) -> std::sync::MutexGuard<'_, Connection> {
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

    /// A person's annotations on a book, by place.
    pub fn list(&self, user: &str, item: i64) -> Result<Vec<Ann>, Error> {
        let c = self.c();
        let mut q = c.prepare(&format!("SELECT {COLS} FROM annotations WHERE user_id = ? AND item_id = ? ORDER BY pos, id LIMIT ?"))?;
        let rows = q.query_map(params![user, item, crate::model::MAX_PER_BOOK as i64], ann)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Adds an annotation, unless the person already has `per_book` on the book or `per_person`
    /// in all: then `None`, and nothing changes.
    pub fn add(&self, user: &str, item: i64, a: &Ann, per_book: usize, per_person: usize) -> Result<Option<Ann>, Error> {
        let mut c = self.c();
        let tx = c.transaction()?;
        let book: i64 =
            tx.query_row("SELECT COUNT(*) FROM annotations WHERE user_id = ? AND item_id = ?", params![user, item], |r| r.get(0))?;
        let all: i64 = tx.query_row("SELECT COUNT(*) FROM annotations WHERE user_id = ?", [user], |r| r.get(0))?;
        if book as usize >= per_book || all as usize >= per_person {
            return Ok(None);
        }
        let created = (self.now)();
        tx.execute(
            "INSERT INTO annotations(user_id, item_id, kind, chapter, pos, quote, prefix, suffix, color, note, data, created)
			 VALUES(?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            params![user, item, a.kind, a.chapter, a.pos, a.quote, a.prefix, a.suffix, a.color, a.note, a.data, created],
        )?;
        let id = tx.last_insert_rowid();
        tx.commit()?;
        Ok(Some(Ann { id, created, ..a.clone() }))
    }

    /// One of a person's annotations on a book: `None` when there is none of that number, or it is
    /// someone else's or another book's.
    pub fn get(&self, user: &str, item: i64, id: i64) -> Result<Option<Ann>, Error> {
        Ok(self
            .c()
            .query_row(
                &format!("SELECT {COLS} FROM annotations WHERE id = ? AND user_id = ? AND item_id = ?"),
                params![id, user, item],
                ann,
            )
            .optional()?)
    }

    /// Writes an annotation's changeable parts. False when it isn't the person's on that book.
    pub fn update(&self, user: &str, item: i64, a: &Ann) -> Result<bool, Error> {
        let n = self.c().execute(
            "UPDATE annotations SET chapter = ?, pos = ?, quote = ?, prefix = ?, suffix = ?, color = ?, note = ?, data = ?
			 WHERE id = ? AND user_id = ? AND item_id = ?",
            params![a.chapter, a.pos, a.quote, a.prefix, a.suffix, a.color, a.note, a.data, a.id, user, item],
        )?;
        Ok(n > 0)
    }

    /// Removes an annotation. False when it isn't the person's on that book.
    pub fn delete(&self, user: &str, item: i64, id: i64) -> Result<bool, Error> {
        let n = self.c().execute("DELETE FROM annotations WHERE id = ? AND user_id = ? AND item_id = ?", params![id, user, item])?;
        Ok(n > 0)
    }

    /// What the module keeps of a person's reading choices.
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

    /// Forgets everything of a person: their notes and their choices.
    pub fn forget_user(&self, user: &str) -> Result<(), Error> {
        let c = self.c();
        c.execute("DELETE FROM annotations WHERE user_id = ?", [user])?;
        c.execute("DELETE FROM reader_settings WHERE user_id = ?", [user])?;
        Ok(())
    }

    /// How many rows a query counts (for tests).
    #[cfg(test)]
    pub fn count(&self, sql: &str) -> i64 {
        self.c().query_row(sql, [], |r| r.get(0)).unwrap()
    }
}

fn make_folder(dir: &Path) -> std::io::Result<()> {
    let mut b = std::fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    b.create(dir)
}
