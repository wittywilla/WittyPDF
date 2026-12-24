// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 WittyWilla and contributors

//! What the server's scan asks of the module: which files are PDFs, what a PDF says about itself (from a few reads of its
//! table and first objects, never the whole of it), and its first page, which becomes the item's poster.

use crate::host::{FileId, FileRef, HostSource, Hosting, ItemInfo, Put};
use crate::model::{Fail, refused};
use crate::room::{Room, Rooms};
use serde_json::Value;
use tokio::sync::Semaphore;
use witty::module::{Describe, Described, Identified, Identify};
use witty_pdf::draw::Job;
use witty_pdf::formats::{BOOK_KIND, id_of, stem};
use witty_pdf::{Buffered, Document};

/// The largest poster the server takes, in bytes.
pub const MOST_COVER: u32 = 2_000_000;

/// The file of an item that is a PDF.
pub fn pdf_file(item: &ItemInfo) -> Option<&FileRef> {
    item.files.iter().find(|f| id_of(&f.name).or_else(|| id_of(&f.path)).is_some())
}

/// Says whether a file is a PDF, by its ending.
pub fn identify(r: &Identify) -> Identified {
    if id_of(&r.path).is_none() {
        return Identified::default();
    }
    let (whole, name) = stem(&r.path);
    // Editions of one book in one folder, with the same name, are one item.
    Identified {
        claim: true,
        kind: Some(BOOK_KIND.into()),
        title: Some(name.to_owned()),
        group: Some(whole.to_owned()),
        ..Identified::default()
    }
}

/// How long work waits for its turn.
const WAIT: std::time::Duration = std::time::Duration::from_secs(25);

/// Everything that reads a file, one at a time, on a thread that may wait: a small computer is never taken over by a large file.
/// Each piece ends in time by itself: reading has [`witty_pdf::limits::MAX_WORK`] and [`witty_pdf::limits::MAX_TIME`], and
/// drawing is done in a [`Room`], which is ended.
pub struct Work {
    /// What has been said of PDFs with no cover.
    pub noted: crate::noted::Noted,
    turn: Semaphore,
    rooms: Rooms,
}

impl Default for Work {
    fn default() -> Self {
        Self::with(Rooms::default())
    }
}

impl Work {
    /// Work whose pages are drawn in these rooms.
    pub fn with(rooms: Rooms) -> Self {
        Self { noted: Default::default(), turn: Semaphore::new(1), rooms }
    }

    /// Does it when it is its turn, with a room to draw in.
    pub async fn draw<T: Send + 'static>(&self, f: impl FnOnce(&mut Room) -> T + Send + 'static) -> Result<T, Fail> {
        let mut room = self.rooms.room();
        self.run(move || f(&mut room)).await
    }

    /// Does it when it is its turn.
    pub async fn run<T: Send + 'static>(&self, f: impl FnOnce() -> T + Send + 'static) -> Result<T, Fail> {
        let _turn = tokio::time::timeout(WAIT, self.turn.acquire()).await.map_err(|_| Fail::busy())?.map_err(Fail::failed)?;
        tokio::task::spawn_blocking(f).await.map_err(Fail::failed)
    }
}

/// What a PDF says about itself. One that says nothing, or can't be read, is described by nothing: the file name stays its
/// title.
pub async fn describe<H: Hosting>(work: &Work, host: &H, r: &Describe) -> Result<Described, Fail> {
    let it = host.item(&r.item).await?;
    let Some(file) = pdf_file(&it) else { return Ok(Described::default()) };
    let id = FileId { item: it.id.clone(), index: file.index, scan: Some((it.library.clone(), file.path.clone())) };
    let source = HostSource::new(host.clone(), id, file.size);
    let Ok(d) = work.run(move || witty_pdf::details(&source)).await? else { return Ok(Described::default()) };
    let d = witty_pdf::describe::describe(&d);
    Ok(Described { title: d.title, year: d.year, fields: d.fields })
}

/// GET /reader/{item}/check: whether the reader may open the book. One with a lock is refused here, before anything draws it,
/// also when it would open without a password. A file whose table can't be read isn't refused: the reader mends more of
/// those, and looks for a lock again itself.
pub async fn check<H: Hosting>(work: &Work, host: &H, item: &str) -> Result<Value, Fail> {
    let item = crate::notes::item_id(item)?;
    host.visible(item).await?;
    let it = host.item(item).await?;
    let file = pdf_file(&it).ok_or_else(Fail::not_found)?;
    let source = HostSource::new(host.clone(), FileId { item: it.id.clone(), index: file.index, scan: None }, file.size);
    match work.run(move || witty_pdf::check(&source)).await? {
        Err(e) if e.is_locked() => Err(Fail::locked(e.to_string())),
        Err(e @ witty_pdf::Error::Io(_)) => Err(Fail::failed(e)),
        _ => Ok(serde_json::json!({})),
    }
}

/// What came of looking for a cover.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cover {
    /// The first page is the item's poster.
    Set,
    /// Not a book of the module's.
    NotMine,
    /// The item has a poster already.
    HasPoster,
    /// No page can be drawn: the file is locked, damaged or too large.
    None,
    /// An administrator chose the item's picture: left alone.
    Kept,
    /// The server doesn't let the module set this item's picture.
    Refused,
}

/// Draws a PDF's first page and makes it the item's poster.
pub async fn cover<H: Hosting>(work: &Work, host: &H, id: &str) -> Result<Cover, Fail> {
    offer(work, host, id, false).await
}

/// [`cover`] for a book that is new to the library: a picture lying beside its file is replaced by the whole first
/// page, since nobody has chosen a picture for it yet.
async fn offer<H: Hosting>(work: &Work, host: &H, id: &str, new: bool) -> Result<Cover, Fail> {
    let it = host.item(id).await?;
    let Some(file) = pdf_file(&it).filter(|_| it.kind == BOOK_KIND) else { return Ok(Cover::NotMine) };
    if it.has_poster && !new {
        return Ok(Cover::HasPoster);
    }
    let (name, size) = (file.name.clone(), file.size);
    if work.noted.hopeless(&it.id, size) {
        return Ok(Cover::None);
    }
    let source = Buffered::new(HostSource::new(host.clone(), FileId { item: it.id.clone(), index: file.index, scan: None }, file.size));
    let drawn = work
        .draw(move |room| {
            let page = Document::open(&source).and_then(|d| d.excerpt(0, true)).map_err(refused)?;
            room.ask(Job::Cover(MOST_COVER), page)
        })
        .await?;
    let jpeg = match drawn {
        Ok(j) => j,
        Err(f) => {
            // Only a file that is wrong in itself stays wrong.
            work.noted.warn(&it.id, &name, size, &f.message, f.status == 422 || f.status == 413);
            return Ok(Cover::None);
        }
    };
    let (kind, picture) = work.run(move || crate::whole::on_a_card(jpeg)).await?;
    Ok(match host.put_poster(id, kind, picture).await? {
        Put::Done => Cover::Set,
        Put::Kept => Cover::Kept,
        Put::Refused => {
            work.noted.warn(&it.id, &name, size, "the server refused the picture", false);
            Cover::Refused
        }
    })
}

/// An item event: a PDF that was added or changed gets its cover.
pub async fn on_item<H: Hosting>(work: &Work, host: &H, data: &Value) -> Result<Cover, Fail> {
    let Some(id) = data.get("item").and_then(Value::as_str).filter(|i| !i.is_empty()) else { return Ok(Cover::NotMine) };
    if data.get("kind").and_then(Value::as_str).is_some_and(|k| k != BOOK_KIND) {
        return Ok(Cover::NotMine);
    }
    cover(work, host, id).await
}

/// [`on_item`] for an item that was added.
pub async fn on_added<H: Hosting>(work: &Work, host: &H, data: &Value) -> Result<Cover, Fail> {
    let Some(id) = data.get("item").and_then(Value::as_str).filter(|i| !i.is_empty()) else { return Ok(Cover::NotMine) };
    if data.get("kind").and_then(Value::as_str).is_some_and(|k| k != BOOK_KIND) {
        return Ok(Cover::NotMine);
    }
    offer(work, host, id, true).await
}
