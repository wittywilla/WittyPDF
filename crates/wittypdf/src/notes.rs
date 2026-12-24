// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 WittyWilla and contributors

//! A person's notes on a PDF: the reader's own routes, their files (`docs/FORMAT.md` of WittyInk), and the shared feature
//! `notes.pdf`, which WittyInk's page of every reader's notes asks. Everything is the notes of the person who asks, on
//! books the server lets them open at that moment; anything else is nothing found.

use crate::host::{FileId, HostSource, Hosting, ItemInfo};
use crate::model::Fail;
use crate::routes::App;
use crate::scan::pdf_file;
use crate::sources::{Library, Viewer};
use serde::Deserialize;
use serde_json::{Value, json};
use std::io::Read;
use std::time::{Duration, Instant};
use witty_pdf::formats::FORMAT;
use witty_pdf::ink::file::{self, Book, File, Fingerprint, Known, MOST_FILE};
use witty_pdf::ink::markdown::{self, Meanings, place_name};
use witty_pdf::ink::notes::{COLOURS, MOST_BODY, MOST_WORDS, Note, clip, colour_ok};
use witty_pdf::ink::places::Place;
use witty_pdf::ink::shared::{Add, Added, List, Listed, MOST_BATCH, MOST_LIST, Remove};
use witty_pdf::kept::{self, MOST_KEPT};
use witty_pdf::shelf;
use witty_pdf::{MAX_READ, Source};

/// An item's id, as a host writes one: letters, digits, "-" and "_".
pub fn item_id(id: &str) -> Result<&str, Fail> {
    let fits = !id.is_empty() && id.len() <= 128 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if fits { Ok(id) } else { Err(Fail::not_found()) }
}

/// A note's number.
fn note_id(id: &str) -> Result<i64, Fail> {
    id.parse::<i64>().ok().filter(|&n| n > 0).ok_or_else(Fail::not_found)
}

/// What a request to change a note says; what it leaves out stays.
#[derive(Deserialize, Default)]
#[serde(default)]
struct Patch {
    color: Option<String>,
    note: Option<String>,
}

// ---------------------------------------------------------------- the reader's routes

/// GET /reader/{item}/annotations: the person's notes in the book, in its order.
pub async fn list<H: Hosting>(app: &App, host: &H, user: &str, item: &str) -> Result<Value, Fail> {
    let item = item_id(item)?;
    host.visible(item).await?;
    Ok(json!({"annotations": app.state.db()?.notes(user, item)?}))
}

/// POST /reader/{item}/annotations: adds a note.
pub async fn add<H: Hosting>(app: &App, host: &H, user: &str, item: &str, body: &[u8]) -> Result<Value, Fail> {
    let item = item_id(item)?;
    if body.len() > MOST_BODY {
        return Err(Fail::too_big("the note is too large"));
    }
    let note = serde_json::from_slice::<Note>(body).map_err(|_| Fail::bad("that isn't a note"))?.check()?;
    host.visible(item).await?;
    Ok(json!({"annotation": app.state.db()?.add(user, item, &note)?}))
}

/// PUT /reader/{item}/annotations/{id}: changes a note's colour or words, and nothing else of it.
pub async fn update<H: Hosting>(app: &App, host: &H, user: &str, item: &str, id: &str, body: &[u8]) -> Result<Value, Fail> {
    let (item, id) = (item_id(item)?, note_id(id)?);
    if body.len() > MOST_BODY {
        return Err(Fail::too_big("the note is too large"));
    }
    let patch: Patch = serde_json::from_slice(body).map_err(|_| Fail::bad("that isn't a note"))?;
    if patch.color.as_deref().is_some_and(|c| !colour_ok(c)) {
        return Err(Fail::bad("unknown colour"));
    }
    host.visible(item).await?;
    app.state.db()?.update(user, item, id, patch.color.as_deref(), patch.note.map(|n| clip(&n, MOST_WORDS)).as_deref())?;
    Ok(json!({}))
}

/// DELETE /reader/{item}/annotations/{id}: removes one of the person's notes.
pub async fn remove<H: Hosting>(app: &App, host: &H, user: &str, item: &str, id: &str) -> Result<Value, Fail> {
    let (item, id) = (item_id(item)?, note_id(id)?);
    host.visible(item).await?;
    app.state.db()?.delete(user, item, id)?;
    Ok(json!({}))
}

/// GET /reader/{item}/place: where the person is in the book.
pub async fn get_place<H: Hosting>(app: &App, host: &H, user: &str, item: &str) -> Result<Value, Fail> {
    let item = item_id(item)?;
    host.visible(item).await?;
    let own = app.state.db()?.place(user, item)?;
    // Another app may have told only the host: the newer place is the person's.
    let place = match (own, host.progress(item, user).await?) {
        (Some(o), Some(h)) if h.at > o.at => Some(Place { total: o.total.max(h.position), ..h }),
        (None, Some(h)) => Some(Place { total: h.position, ..h }),
        (o, _) => o,
    };
    Ok(place.map_or_else(|| json!({}), |p| json!({"place": p})))
}

/// A place a reader sent. An object only: a list would be read as one too, the start of the book.
pub fn place_of(body: &[u8]) -> Option<Place> {
    let sent: serde_json::Map<String, Value> = serde_json::from_slice(body).ok()?;
    serde_json::from_value(Value::Object(sent)).ok().filter(Place::fits)
}

/// PUT /reader/{item}/place: the reader keeps where the person is. When is the module's to say.
pub async fn put_place<H: Hosting>(app: &App, host: &H, user: &str, item: &str, body: &[u8]) -> Result<Value, Fail> {
    let item = item_id(item)?;
    let place = place_of(body).ok_or_else(|| Fail::bad("that isn't a place in a book"))?;
    host.visible(item).await?;
    app.state.db()?.put_place(user, item, &place)?;
    app.shelves.clear();
    Ok(json!({}))
}

// ---------------------------------------------------------------- what moves to another computer

/// Whether the person may open the book now. That it couldn't be asked is a failure, never a no.
async fn theirs<H: Hosting>(host: &H, item: &str) -> Result<bool, Fail> {
    match host.visible(item).await {
        Ok(()) => Ok(true),
        Err(f) if f.status == 404 => Ok(false),
        Err(f) => Err(f),
    }
}

/// GET /kept: everything the person keeps, of the books they may open now.
pub async fn export_kept<H: Hosting>(app: &App, host: &H, user: &str) -> Result<Vec<u8>, Fail> {
    let mut items = app.state.db()?.kept(user)?;
    for id in items.keys().cloned().collect::<Vec<_>>() {
        if !theirs(host, &id).await? {
            items.remove(&id);
        }
    }
    kept::write(&items).ok_or_else(|| Fail::too_big("there is more than one document holds: save the notes of each book as a file"))
}

/// POST /kept: joins such a document with what the person has. A book they may not open gets nothing.
pub async fn import_kept<H: Hosting>(app: &App, host: &H, user: &str, body: &[u8]) -> Result<Value, Fail> {
    if body.len() > MOST_KEPT {
        return Err(Fail::too_big("the document is more than 32 MB"));
    }
    let items = kept::read(body).ok_or_else(|| Fail::bad("that isn't a document of notes"))?;
    let mut taken = 0;
    for (item, k) in &items {
        if item_id(item).is_ok() && theirs(host, item).await? {
            taken += app.state.db()?.take_kept(user, item, k)?;
        }
    }
    app.shelves.clear();
    Ok(json!({"taken": taken}))
}

// ---------------------------------------------------------------- which copy a book is

/// A file read from its start to its end.
struct Whole<S> {
    source: S,
    at: u64,
    until: Instant,
}

impl<S: Source> Read for Whole<S> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if Instant::now() > self.until {
            return Err(std::io::ErrorKind::TimedOut.into());
        }
        let n = self.source.read_at(self.at, buf)?;
        // A file that ends early has no sum of its own.
        if n == 0 && self.at < self.source.len() {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        self.at += n as u64;
        Ok(n)
    }
}

/// How long an answer waits for the sums of its books. What isn't known by then is left out, and is there the next time.
const PATIENCE: Duration = Duration::from_secs(15);

/// The sum of a book's file, kept once it was made. None: it couldn't be read, or not in time.
async fn fingerprint<H: Hosting>(app: &App, host: &H, it: &ItemInfo, until: Instant) -> Option<Fingerprint> {
    let (db, file) = (app.state.db().ok()?, pdf_file(it)?);
    if let Ok(Some(sha256)) = db.print(&it.id, file.size, &it.updated) {
        return Some(Fingerprint { sha256, size: file.size });
    }
    if Instant::now() > until {
        return None;
    }
    let source = HostSource::new(host.clone(), FileId { item: it.id.clone(), index: file.index, scan: None }, file.size);
    let whole = std::io::BufReader::with_capacity(MAX_READ, Whole { source, at: 0, until });
    let print = app.work.run(move || Fingerprint::of(whole)).await.ok()?.ok()?;
    // Keeping it only saves making it again.
    if let Err(e) = db.keep_print(&it.id, file.size, &it.updated, &print.sha256) {
        tracing::debug!(cat = "library", err = %e, "a book's sum wasn't kept");
    }
    Some(print)
}

// ---------------------------------------------------------------- one book as a file

/// What each colour means to the person, by the colour's name.
async fn meanings<H: Hosting>(host: &H) -> Meanings {
    let ink = host.ink().await.unwrap_or_default();
    let of = |name: &str| {
        let key = format!("meaning{}{}", name[..1].to_uppercase(), &name[1..]);
        ink.get(&key).and_then(Value::as_str).map(str::trim).filter(|m| !m.is_empty()).map(str::to_owned)
    };
    COLOURS.iter().filter_map(|(n, _)| of(n).map(|m| ((*n).to_owned(), m))).collect()
}

/// A book of the person's shelf as a file has it, with no notes in it yet.
fn as_book(b: &shelf::Book) -> Book {
    Book { title: b.title.clone(), author: b.by(), year: b.year, format: FORMAT.into(), ..Book::default() }
}

/// The book the person has open: refused as nothing found when they may not see it, or it isn't a PDF.
async fn opened(lib: &dyn Library, item: &str) -> Result<shelf::Book, Fail> {
    let it = lib.get(item_id(item)?).await.map_err(|p| Fail::from_host(&p))?;
    let book = crate::sources::book_of(&it);
    if book.format.is_none() { Err(Fail::not_found()) } else { Ok(book) }
}

/// GET /reader/{item}/notes.md: the notes in the book, to read: the file's name and its text.
pub async fn save_markdown<H: Hosting>(app: &App, host: &H, lib: &dyn Library, user: &str, item: &str) -> Result<(String, String), Fail> {
    let b = opened(lib, item).await?;
    let notes = app.state.db()?.some_notes(user, &b.id, 0, usize::MAX, usize::MAX, false)?.0;
    let text = markdown::book(&Book { notes, ..as_book(&b) }, &meanings(host).await, |c| place_name(FORMAT, c));
    Ok((markdown::file_name(&b.title, "md"), text))
}

/// GET /reader/{item}/notes.json: everything the person has on the book, to bring back: the file's name and its text.
pub async fn save_file<H: Hosting>(app: &App, host: &H, lib: &dyn Library, user: &str, item: &str) -> Result<(String, String), Fail> {
    let b = opened(lib, item).await?;
    let db = app.state.db()?;
    let (notes, more) = db.some_notes(user, &b.id, 0, usize::MAX, MOST_FILE, true)?;
    let too_much = || Fail::too_big("there is more handwriting on this book than one file holds");
    if more {
        return Err(too_much());
    }
    let it = host.item(&b.id).await?;
    let fingerprint = fingerprint(app, host, &it, Instant::now() + PATIENCE).await;
    let book = Book { fingerprint, place: db.place(user, &b.id)?, notes, ..as_book(&b) };
    let text = File::new(db.now(), meanings(host).await, vec![book]).write();
    if text.len() > MOST_FILE {
        return Err(too_much());
    }
    Ok((markdown::file_name(&b.title, "json"), text))
}

/// POST /reader/{item}/notes.json: adds the notes of a file to this book, when they are of this book.
pub async fn add_file<H: Hosting>(app: &App, host: &H, lib: &dyn Library, user: &str, item: &str, body: &[u8]) -> Result<Value, Fail> {
    let (file, _) = File::read(body).map_err(|e| match e {
        file::Unread::TooLarge => Fail::too_big(e.to_string()),
        _ => Fail::bad(e.to_string()),
    })?;
    let b = opened(lib, item).await?;
    let mut known = known(&b);
    if file.books.iter().any(|f| !file::candidates(f, std::slice::from_ref(&known)).is_empty()) {
        let it = host.item(&b.id).await?;
        known.sha256 = fingerprint(app, host, &it, Instant::now() + PATIENCE).await.map(|f| f.sha256);
    }
    let shelf = [known];
    let mine: Vec<Book> = file.books.into_iter().filter(|f| file::find(f, &shelf).is_some()).collect();
    if mine.is_empty() {
        return Err(Fail::bad("this file has no notes on this book"));
    }
    let mut added = 0;
    for f in mine {
        added += keep(app, user, &b.id, f)?;
    }
    Ok(json!({"added": added}))
}

/// Keeps what a file has on a book: the notes that are new, and a newer place.
fn keep(app: &App, user: &str, item: &str, book: Book) -> Result<usize, Fail> {
    let db = app.state.db()?;
    let added = db.add_new(user, item, book.notes)?;
    if let Some(p) = book.place {
        db.bring_place(user, item, &p)?;
        app.shelves.clear();
    }
    Ok(added)
}

fn known(b: &shelf::Book) -> Known {
    Known { id: b.id.clone(), title: b.title.clone(), author: b.by(), size: b.size.max(0) as u64, sha256: None }
}

// ---------------------------------------------------------------- the shared feature

/// `list`: the person's notes in every PDF they may open, by title.
pub async fn shared_list<H: Hosting>(app: &App, host: &H, lib: &dyn Library, who: &Viewer, ask: &List) -> Result<Listed, Fail> {
    let db = app.state.db()?;
    let noted = db.noted(&who.id)?;
    let places = if ask.full { db.places(&who.id)? } else { Default::default() };
    if noted.is_empty() && places.is_empty() {
        return Ok(Listed::default());
    }
    let shelf = app.shelves.books(lib, who, "").await?;
    let mut of: Vec<(&shelf::Book, usize)> = shelf
        .iter()
        .filter(|b| ask.item.is_empty() || b.id == ask.item)
        .map(|b| (b, noted.get(&b.id).copied().unwrap_or(0)))
        // A book with a place and no notes is in a file for keeping, in the first part of it.
        .filter(|(b, n)| *n > 0 || (ask.from == 0 && places.contains_key(&b.id)))
        .collect();
    of.sort_by_cached_key(|(b, _)| (b.title.to_lowercase(), b.id.clone()));
    let until = Instant::now() + PATIENCE;
    let (mut out, mut at, mut taken, mut bytes) = (vec![], 0usize, 0usize, 0usize);
    for (b, count) in of {
        let skip = ask.from.saturating_sub(at).min(count);
        at += count;
        if count > 0 && skip == count {
            continue;
        }
        let (notes, more) = db.some_notes(&who.id, &b.id, skip, MOST_LIST - taken, MOST_BATCH.saturating_sub(bytes), ask.full)?;
        taken += notes.len();
        bytes += notes.iter().map(|n| n.data.len() + n.quote.len() + n.prefix.len() + n.suffix.len() + n.note.len() + 200).sum::<usize>();
        let mut book = Book { item: b.id.clone(), notes, ..as_book(b) };
        if ask.full {
            book.place = places.get(&b.id).copied();
            if let Ok(it) = host.item(&b.id).await {
                book.fingerprint = fingerprint(app, host, &it, until).await;
            }
        }
        out.push(book);
        if more || taken >= MOST_LIST || bytes >= MOST_BATCH {
            break;
        }
    }
    let (end, all) = (ask.from + taken, at);
    let rest = shelf.iter().filter(|b| ask.item.is_empty() || b.id == ask.item).map(|b| noted.get(&b.id).copied().unwrap_or(0));
    let total = all.max(rest.sum());
    Ok(Listed { books: out, next: (taken > 0 && end < total).then_some(end) })
}

/// `remove`: one of the person's notes.
pub async fn shared_remove(app: &App, lib: &dyn Library, who: &Viewer, ask: &Remove) -> Result<(), Fail> {
    let b = opened(lib, &ask.item).await?;
    Ok(app.state.db()?.delete(&who.id, &b.id, ask.id)?)
}

/// The most books of the same size whose sums are made to find one.
const MOST_ALIKE: usize = 8;

/// `add`: a book out of a file goes with the person's own copy of it.
pub async fn shared_add<H: Hosting>(app: &App, host: &H, lib: &dyn Library, who: &Viewer, ask: Add) -> Result<Added, Fail> {
    let mut book = ask.book;
    book.tidy();
    if !matches!(book.format.as_str(), "" | FORMAT) {
        return Ok(Added::default());
    }
    let shelf = app.shelves.books(lib, who, "").await?;
    let mut have: Vec<Known> = shelf.iter().map(known).collect();
    let alike: Vec<String> = file::candidates(&book, &have).into_iter().take(MOST_ALIKE).map(|k| k.id.clone()).collect();
    let until = Instant::now() + PATIENCE;
    for id in alike {
        let Ok(it) = host.item(&id).await else { continue };
        let print = fingerprint(app, host, &it, until).await;
        if let Some(k) = have.iter_mut().find(|k| k.id == id) {
            k.sha256 = print.map(|f| f.sha256);
        }
    }
    let Some(id) = file::find(&book, &have).map(|(k, _)| k.id.clone()) else { return Ok(Added::default()) };
    // The list is a moment old: the server says again whether they may open this one.
    lib.get(&id).await.map_err(|p| Fail::from_host(&p))?;
    Ok(Added { found: true, added: keep(app, &who.id, &id, book)? })
}
