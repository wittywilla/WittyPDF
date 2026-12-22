// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 WittyWilla and contributors

//! What a person keeps, as it moves between an app, a server and another computer: per book its `bookmarks` and `notes`
//! (highlights and handwriting), and `reading`, the place in it. An entry goes by its `id`, which stays the same
//! wherever it is, and the one that was changed last (`at`) stays, so taking the same things in twice changes nothing.

use crate::store::{Db, Error, MOST_PER_PERSON, in_all, on_book};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use witty_ink::notes::{MOST_NOTES, Note, colour_name};
use witty_ink::places::Place;

/// The most bytes of a document that goes out or is taken in.
pub const MOST_KEPT: usize = 32 << 20;
/// The longest an entry's id may be.
const MOST_ID: usize = 64;
/// The most bytes of fields this reader doesn't know that are kept with an entry.
const MOST_MORE: usize = 8 << 10;

/// One bookmark, highlight or stroke.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Entry {
    /// Stays the same wherever the entry goes.
    pub id: String,
    /// When it was last changed, RFC 3339.
    pub at: String,
    /// When it was made, RFC 3339.
    pub made: String,
    /// `bookmark`, `highlight` or `ink`.
    pub kind: String,
    /// The page from 0, and how far down it: `3.25`.
    pub place: String,
    /// The words that are marked, or the first of a bookmarked page.
    pub quote: String,
    /// The text before them.
    pub prefix: String,
    /// The text after them.
    pub suffix: String,
    /// A colour's name, or `#rrggbb`.
    pub colour: String,
    /// What the person wrote.
    pub text: String,
    /// The boxes of a highlight or a stroke, as the reader writes them.
    pub data: String,
    /// What this reader doesn't know: it goes out again as it came.
    #[serde(flatten)]
    pub more: Map<String, Value>,
}

/// What is kept of one book.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Kept {
    /// The bookmarks, in the book's order.
    pub bookmarks: Vec<Entry>,
    /// The highlights and the handwriting, in the book's order.
    pub notes: Vec<Entry>,
    /// The place in it, with the time it was reached.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reading: Option<Reading>,
}

/// A place in a book, and when it was reached.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Reading {
    /// The page from 0, and how far down it.
    pub position: f64,
    /// How many pages the book has.
    pub total: f64,
    /// Whether it was finished.
    pub done: bool,
    /// When, RFC 3339.
    pub at: String,
}

/// A document of what is kept, by book, as JSON; none when it is over [`MOST_KEPT`].
pub fn write(items: &BTreeMap<String, Kept>) -> Option<Vec<u8>> {
    serde_json::to_vec(&json!({"items": items})).ok().filter(|t| t.len() <= MOST_KEPT)
}

/// Reads such a document; none when it isn't one or is too large.
pub fn read(body: &[u8]) -> Option<BTreeMap<String, Kept>> {
    #[derive(Deserialize)]
    struct Document {
        items: BTreeMap<String, Kept>,
    }
    if body.len() > MOST_KEPT { None } else { serde_json::from_slice::<Document>(body).ok().map(|d| d.items) }
}

fn id_ok(id: &str) -> bool {
    !id.is_empty() && id.len() <= MOST_ID && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

/// A time as Unix seconds; none for text that is no time.
fn seconds(c: &Connection, time: &str) -> rusqlite::Result<Option<i64>> {
    // SQLite takes words such as "now" for a time too.
    if !time.starts_with(|c: char| c.is_ascii_digit()) || !time.contains('T') {
        return Ok(None);
    }
    c.query_row("SELECT CAST(strftime('%s', ?) AS INTEGER)", [time], |r| r.get(0))
}

/// The entry as a note this reader would take from its own pages; none when it wouldn't.
fn note(e: &Entry, usual: &str) -> Option<Note> {
    let pos: f64 = e.place.trim().parse().ok().filter(|p: &f64| p.is_finite() && *p >= 0.0)?;
    let text = |s: &str| s.to_owned();
    let title = e.more.get("title").and_then(Value::as_str).unwrap_or_default();
    Note {
        kind: text(if e.kind.is_empty() { usual } else { &e.kind }),
        chapter: pos.floor() as i64,
        pos,
        quote: text(if e.quote.is_empty() { title } else { &e.quote }),
        prefix: text(&e.prefix),
        suffix: text(&e.suffix),
        color: colour_name(&e.colour),
        note: text(&e.text),
        data: text(&e.data),
        ..Note::default()
    }
    .check()
    .ok()
}

impl Db {
    /// Everything a person keeps, by book.
    pub fn kept(&self, user: &str) -> Result<BTreeMap<String, Kept>, Error> {
        let c = self.c();
        let mut all: BTreeMap<String, Kept> = BTreeMap::new();
        const TIME: &str = "'%Y-%m-%dT%H:%M:%SZ'";
        let mut q = c.prepare(&format!(
            "SELECT item_id, uid, strftime({TIME}, changed, 'unixepoch'), strftime({TIME}, created, 'unixepoch'), kind, pos, quote, prefix,
             suffix, color, note, data, more FROM annotations WHERE user_id = ? ORDER BY item_id, pos, id"
        ))?;
        let rows = q.query_map([user], |r| {
            let more: String = r.get(12)?;
            let e = Entry {
                id: r.get(1)?,
                at: r.get(2)?,
                made: r.get(3)?,
                kind: r.get(4)?,
                place: r.get::<_, f64>(5)?.to_string(),
                quote: r.get(6)?,
                prefix: r.get(7)?,
                suffix: r.get(8)?,
                colour: r.get(9)?,
                text: r.get(10)?,
                data: r.get(11)?,
                more: serde_json::from_str(&more).unwrap_or_default(),
            };
            Ok((r.get::<_, String>(0)?, e))
        })?;
        for row in rows {
            let (item, e) = row?;
            let k = all.entry(item).or_default();
            if e.kind == "bookmark" { k.bookmarks.push(e) } else { k.notes.push(e) }
        }
        let mut q =
            c.prepare(&format!("SELECT item_id, position, total, done, strftime({TIME}, at, 'unixepoch') FROM places WHERE user_id = ?"))?;
        let rows = q.query_map([user], |r| {
            Ok((r.get::<_, String>(0)?, Reading { position: r.get(1)?, total: r.get(2)?, done: r.get(3)?, at: r.get(4)? }))
        })?;
        for row in rows {
            let (item, r) = row?;
            all.entry(item).or_default().reading = Some(r);
        }
        Ok(all)
    }

    /// Joins what was kept of one book with what the person has, all or none, and says how many entries were new or newer. What
    /// this reader can't keep (no id, no place, one too many) is left out. No time counts as later than now, or it would
    /// stay for good.
    pub fn take_kept(&self, user: &str, item: &str, kept: &Kept) -> Result<usize, Error> {
        let now = self.now();
        let mut taken = 0;
        let mut c = self.c();
        let tx = c.transaction()?;
        let mut room = MOST_NOTES.saturating_sub(on_book(&tx, user, item)?).min(MOST_PER_PERSON.saturating_sub(in_all(&tx, user)?));
        for (e, usual) in kept.bookmarks.iter().map(|e| (e, "bookmark")).chain(kept.notes.iter().map(|e| (e, "highlight"))) {
            let Some(n) = note(e, usual).filter(|_| id_ok(&e.id)) else { continue };
            // An entry without a time is only taken where there is none.
            let at = seconds(&tx, &e.at)?.unwrap_or(0).clamp(0, now);
            let made = seconds(&tx, &e.made)?.unwrap_or(at).clamp(0, now);
            let more = if e.more.is_empty() { String::new() } else { serde_json::to_string(&e.more).unwrap_or_default() };
            let more = if more.len() > MOST_MORE { "" } else { more.as_str() };
            let here: Option<(i64, i64)> = tx
                .prepare_cached("SELECT id, changed FROM annotations WHERE user_id = ? AND item_id = ? AND uid = ?")?
                .query_row(params![user, item, e.id], |r| Ok((r.get(0)?, r.get(1)?)))
                .optional()?;
            match here {
                Some((_, changed)) if at <= changed => continue,
                Some((id, _)) => {
                    tx.prepare_cached(
                        "UPDATE annotations SET kind = ?, chapter = ?, pos = ?, quote = ?, prefix = ?, suffix = ?, color = ?, note = ?,
                         data = ?, changed = ?, more = ? WHERE id = ?",
                    )?
                    .execute(params![n.kind, n.chapter, n.pos, n.quote, n.prefix, n.suffix, n.color, n.note, n.data, at, more, id])?;
                }
                None if room == 0 => continue,
                None => {
                    room -= 1;
                    tx.prepare_cached(
                        "INSERT INTO annotations(user_id, item_id, kind, chapter, pos, quote, prefix, suffix, color, note, data, created,
                         changed, uid, more) VALUES(?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                    )?
                    .execute(params![
                        user, item, n.kind, n.chapter, n.pos, n.quote, n.prefix, n.suffix, n.color, n.note, n.data, made, at, e.id, more
                    ])?;
                }
            }
            taken += 1;
        }
        let place = kept.reading.as_ref().map(|r| (Place { position: r.position, total: r.total, done: r.done, at: 0 }, &r.at));
        let at = match &place {
            Some((p, at)) if p.fits() => seconds(&tx, at)?.map(|at| at.clamp(0, now)),
            _ => None,
        };
        tx.commit()?;
        drop(c);
        if let (Some((p, _)), Some(at)) = (place, at) {
            self.bring_place(user, item, &Place { at, ..p })?;
        }
        Ok(taken)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000; // 15 January 2027

    fn db() -> (tempfile::TempDir, Db) {
        let d = tempfile::tempdir().unwrap();
        let db = Db::open_at(d.path(), Box::new(|| NOW)).unwrap();
        (d, db)
    }

    fn mark(id: &str, at: &str, text: &str) -> Kept {
        let e = Entry { id: id.into(), at: at.into(), place: "3.25".into(), text: text.into(), ..Entry::default() };
        Kept { notes: vec![e], ..Kept::default() }
    }

    #[test]
    fn the_newer_stays_and_twice_is_once() {
        let (_d, db) = db();
        let first = mark("a", "2026-01-02T00:00:00Z", "one");
        assert_eq!(db.take_kept("1", "5", &first).unwrap(), 1);
        assert_eq!(db.take_kept("1", "5", &first).unwrap(), 0);
        assert_eq!(db.take_kept("1", "5", &mark("a", "2026-01-01T00:00:00Z", "older")).unwrap(), 0);
        assert_eq!(db.take_kept("1", "5", &mark("a", "", "no time")).unwrap(), 0);
        assert_eq!(db.take_kept("1", "5", &mark("a", "2026-01-03T01:00:00+01:00", "newer")).unwrap(), 1);
        let k = &db.kept("1").unwrap()["5"];
        assert_eq!((k.notes.len(), k.notes[0].text.as_str(), k.notes[0].at.as_str()), (1, "newer", "2026-01-03T00:00:00Z"));
        assert!(db.kept("2").unwrap().is_empty(), "nobody else's");
    }

    #[test]
    fn a_time_to_come_is_now() {
        let (_d, db) = db();
        db.take_kept("1", "5", &mark("a", "2999-01-01T00:00:00Z", "x")).unwrap();
        assert_eq!(db.kept("1").unwrap()["5"].notes[0].at, "2027-01-15T08:00:00Z");
    }

    #[test]
    fn what_was_kept_moves_whole_to_another_computer() {
        let ((_a, from), (_b, to)) = (db(), db());
        let n = |kind: &str, data: &str| Note {
            kind: kind.into(),
            chapter: 2,
            pos: 2.5,
            data: data.into(),
            color: "blue".into(),
            ..Note::default()
        };
        for n in [n("bookmark", ""), n("highlight", "[[2,0,0,1,1]]"), n("ink", "{}")] {
            from.add("1", "5", &n).unwrap();
        }
        from.put_place("1", "5", &Place { position: 2.5, total: 9.0, done: false, at: 0 }).unwrap();
        let mut k = read(&write(&from.kept("1").unwrap()).unwrap()).unwrap().remove("5").unwrap();
        k.notes[0].more.insert("mood".into(), json!("calm"));
        assert_eq!(to.take_kept("me", "x", &k).unwrap(), 3);
        assert_eq!(to.kept("me").unwrap()["x"], k, "with what this reader doesn't know");
        assert_eq!(to.take_kept("me", "x", &k).unwrap(), 0);
    }

    #[test]
    fn what_the_reader_would_refuse_is_left_out_and_a_person_who_goes_keeps_nothing() {
        let (_d, db) = db();
        let bad = |change: fn(&mut Entry)| {
            let mut k = mark("a", "2026-01-01T00:00:00Z", "");
            change(&mut k.notes[0]);
            db.take_kept("1", "5", &k).unwrap()
        };
        assert_eq!(bad(|e| e.id = "../x".into()), 0);
        assert_eq!(bad(|e| e.id.clear()), 0);
        assert_eq!(bad(|e| e.place = "-1".into()), 0);
        assert_eq!(bad(|e| e.place = "chapter-3".into()), 0);
        assert_eq!(bad(|e| e.colour = "red; x".into()), 0);
        assert_eq!(bad(|e| e.data = "not json".into()), 0);
        assert!(read(b"[]").is_none() && read(b"{}").is_none());
        assert_eq!(bad(|_| ()), 1);
        db.forget_user("1").unwrap();
        assert!(db.kept("1").unwrap().is_empty());
    }
}
