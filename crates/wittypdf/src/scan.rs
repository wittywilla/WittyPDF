// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 WittyWilla and contributors

//! What the server's scan asks of the module: which files are PDFs, what a PDF says about itself (from a few reads of its
//! table and first objects, never the whole of it), and its first page, which becomes the item's poster.

use crate::host::{FileId, FileRef, HostSource, Hosting, ItemInfo, Put};
use crate::model::Fail;
use serde_json::Value;
use tokio::sync::Semaphore;
use witty::module::{Describe, Described, Identified, Identify};
use witty_pdf::Document;
use witty_pdf::formats::{BOOK_KIND, id_of, stem};

/// The largest file whose first page is drawn, in bytes: drawing one takes the whole file. A larger one has the shelf's
/// own card.
pub const MOST_DRAWN: u64 = 40 << 20;
/// The largest poster the server takes, in bytes.
pub const MOST_COVER: usize = 2_000_000;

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

/// Heavy work, one at a time, on a thread that may wait: a small server is never taken over by a large file.
pub struct Work(Semaphore);

impl Default for Work {
    fn default() -> Self {
        Self(Semaphore::new(1))
    }
}

impl Work {
    /// Does it when it is its turn.
    pub async fn run<T: Send + 'static>(&self, f: impl FnOnce() -> T + Send + 'static) -> Result<T, Fail> {
        let _turn = self.0.acquire().await.map_err(Fail::failed)?;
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

/// What came of looking for a cover.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cover {
    /// The first page is the item's poster.
    Set,
    /// Not a book of the module's.
    NotMine,
    /// The item has a poster already.
    HasPoster,
    /// No page can be drawn: the file is locked, damaged or over [`MOST_DRAWN`].
    None,
    /// An administrator chose the item's picture: left alone.
    Kept,
    /// The server doesn't let the module set this item's picture.
    Refused,
}

/// Draws a PDF's first page and makes it the item's poster.
pub async fn cover<H: Hosting>(work: &Work, host: &H, id: &str) -> Result<Cover, Fail> {
    let it = host.item(id).await?;
    let Some(file) = pdf_file(&it).filter(|_| it.kind == BOOK_KIND) else { return Ok(Cover::NotMine) };
    if it.has_poster {
        return Ok(Cover::HasPoster);
    }
    if file.size > MOST_DRAWN {
        return Ok(Cover::None);
    }
    let source = HostSource::new(host.clone(), FileId { item: it.id.clone(), index: file.index, scan: None }, file.size);
    let drawn = work.run(move || Document::open_up_to(&source, MOST_DRAWN).and_then(|d| d.cover(MOST_COVER))).await?;
    let Ok(jpeg) = drawn else { return Ok(Cover::None) };
    Ok(match host.put_poster(id, "image/jpeg", jpeg).await? {
        Put::Done => Cover::Set,
        Put::Kept => Cover::Kept,
        Put::Refused => Cover::Refused,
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
