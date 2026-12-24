// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 WittyWilla and contributors

//! The pages of a PDF for an app that draws them itself instead of showing the reader view: how many there are and its
//! contents, a page as a picture, its words with where they are, and a search. Each is asked for a person, about a book they
//! may open. Only one page of the file is held at a time, whatever its size, and it is drawn and read in a [`Room`].

use crate::host::{FileId, HostSource, Hosting};
use crate::model::{Fail, refused};
use crate::notes::item_id;
use crate::room::Room;
use crate::routes::App;
use crate::scan::pdf_file;
use serde_json::{Value, json};
use std::collections::HashSet;
use std::ops::RangeInclusive;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use witty_pdf::draw::{Job, Said};
use witty_pdf::{Buffered, Document, Hit, Index, Size, Word};

/// How wide a page's picture may be asked for, in pixels.
const WIDTHS: RangeInclusive<u32> = 64..=3000;
/// How wide it is when nobody says: sharp on a screen of 1080 lines.
const WIDTH: u32 = 1600;
/// The most a page's picture may be, as the host takes it.
const MOST_PAGE: usize = 16 << 20;
/// The most matches of a search, as the host takes them.
const MOST_HITS: usize = 200;
/// The most words of a page, and the most letters of one, as the host takes them.
const MOST_WORDS: usize = 20_000;
const LONGEST_WORD: usize = 1000;
/// The most text of one book that is kept for its next search, in bytes.
const MOST_TEXT: usize = 16 << 20;
/// How long a book is read before others have a turn.
const TURN: Duration = Duration::from_secs(1);
/// How long a search may take: the host waits 30 seconds.
const PATIENCE: Duration = Duration::from_secs(20);

/// What is kept of the book read last, so turning a page doesn't go through all of them, and a second search is quick.
struct Known {
    /// Which file this is: one that changed is another.
    key: String,
    index: Arc<Index>,
    /// The words of its first pages, as far as a search has come.
    texts: Mutex<Vec<String>>,
    /// Pages that ended the room they were drawn in or read in (true: drawn): they aren't tried again.
    ended: Mutex<HashSet<(usize, bool)>>,
}

impl Known {
    /// Has a page drawn or read, unless it ended a room before.
    fn ask(&self, d: &Document<'_>, n: usize, job: Job, room: &mut Room) -> Result<Vec<u8>, Fail> {
        let page = (n, job.pictures());
        if held(&self.ended).contains(&page) {
            return Err(Fail::undrawn());
        }
        let small = d.excerpt(n, job.pictures()).map_err(refused)?;
        room.ask(job, small).inspect_err(|e| {
            if *e == Fail::undrawn() {
                held(&self.ended).insert(page);
            }
        })
    }
}

/// The book read last.
#[derive(Default)]
pub struct Last(Mutex<Option<Arc<Known>>>);

fn held<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Last {
    /// Lets it go.
    pub fn clear(&self) {
        *held(&self.0) = None;
    }
}

/// A book the person may open.
struct Opened<H: Hosting> {
    host: H,
    file: FileId,
    size: u64,
    known: Arc<Known>,
}

impl<H: Hosting> Opened<H> {
    /// Does something with the document, when it is its turn.
    async fn read<T: Send + 'static>(
        &self,
        app: &App,
        f: impl FnOnce(&Document<'_>, &Known, &mut Room) -> Result<T, Fail> + Send + 'static,
    ) -> Result<T, Fail> {
        let source = Buffered::new(HostSource::new(self.host.clone(), self.file.clone(), self.size));
        let known = self.known.clone();
        app.work.draw(move |room| f(&Document::again(&source, known.index.clone()).map_err(refused)?, &known, room)).await?
    }
}

async fn open<H: Hosting>(app: &App, host: &H, item: &str) -> Result<Opened<H>, Fail> {
    let item = item_id(item)?;
    host.visible(item).await?;
    let it = host.item(item).await?;
    let file = pdf_file(&it).ok_or_else(Fail::not_found)?;
    let (size, key) = (file.size, format!("{} {} {} {}", it.id, file.index, file.size, it.updated));
    let file = FileId { item: it.id.clone(), index: file.index, scan: None };
    let same = held(&app.last.0).clone().filter(|k| k.key == key);
    let known = match same {
        Some(k) => k,
        None => {
            let source = Buffered::new(HostSource::new(host.clone(), file.clone(), size));
            let index = app.work.run(move || Document::open(&source).map(|d| d.index())).await?.map_err(refused)?;
            let known = Arc::new(Known { key, index, texts: Mutex::default(), ended: Mutex::default() });
            *held(&app.last.0) = Some(known.clone());
            known
        }
    };
    Ok(Opened { host: host.clone(), file, size, known })
}

/// GET /reader/{item}/info: how many pages and how large each is, and the contents, each leading to a page's number (from 0).
pub async fn info<H: Hosting>(app: &App, host: &H, item: &str) -> Result<Value, Fail> {
    let book = open(app, host, item).await?;
    book.read(app, |d, known, _| {
        // Contents that can't be read are none; the pages are still there.
        let toc: Vec<Value> = d
            .contents()
            .unwrap_or_default()
            .iter()
            .filter_map(|e| Some(json!({ "title": format!("{}{}", "  ".repeat(e.level), e.title), "href": e.page?.to_string() })))
            .collect();
        let sizes: Vec<[f32; 2]> = (0..d.pages()).filter_map(|n| known.index.size(n)).map(|(w, h)| [w, h]).collect();
        let mut out = json!({ "pages": d.pages(), "toc": toc, "sizes": sizes });
        let said = d.details().unwrap_or_default();
        for (key, text, most) in [("title", said.title, 1000), ("author", said.author, 1000), ("language", said.language, 64)] {
            if !text.is_empty() && text.chars().count() <= most {
                out[key] = json!(text);
            }
        }
        Ok(out)
    })
    .await
}

/// How wide a page is asked for.
pub fn width(asked: Option<&str>) -> Result<u32, Fail> {
    match asked {
        None => Ok(WIDTH),
        Some(w) => w
            .parse()
            .ok()
            .filter(|w| WIDTHS.contains(w))
            .ok_or_else(|| Fail::bad(format!("a page is {} to {} pixels wide", WIDTHS.start(), WIDTHS.end()))),
    }
}

/// GET /reader/{item}/pages/{n}: a page as a JPEG, so many pixels wide. A very long page is narrower, to fit in memory.
pub async fn page<H: Hosting>(app: &App, host: &H, item: &str, n: usize, width: u32) -> Result<Vec<u8>, Fail> {
    let book = open(app, host, item).await?;
    let jpeg = book.read(app, move |d, known, room| known.ask(d, n, Job::Picture(Size::Across(width)), room)).await?;
    if jpeg.len() > MOST_PAGE { Err(Fail::too_big("this page is too large to be shown here")) } else { Ok(jpeg) }
}

/// The words of a page.
fn said(d: &Document<'_>, known: &Known, n: usize, room: &mut Room) -> Result<Said, Fail> {
    Said::read(&known.ask(d, n, Job::Words, room)?).map_err(refused)
}

/// What comes after each word, as the reader bridge says it: nothing (the next begins at once), a new line, or a new
/// paragraph. `None` is a blank, which needs no saying.
fn afters(text: &str, words: &[Word]) -> Vec<Option<&'static str>> {
    // Where each word begins and ends in the page's text, one after the other.
    let mut at = 0;
    let places: Vec<Option<(usize, usize)>> = words
        .iter()
        .map(|w| {
            let from = at + text.get(at..)?.find(&w.text)?;
            at = from + w.text.len();
            Some((from, at))
        })
        .collect();
    (0..words.len())
        .map(|n| {
            let (now, next) = (&words[n], words.get(n + 1)?);
            let ((_, end), (from, _)) = (places[n]?, places[n + 1]?);
            let between = text.get(end..from)?;
            if between.is_empty() {
                return Some("nothing");
            }
            if !between.contains('\n') {
                return None;
            }
            // More than a line's room below, or back up to the head of another column, is another paragraph.
            let down = next.y - now.y;
            Some(if down > now.height.max(next.height) * 1.8 || down < -now.height { "paragraph" } else { "line" })
        })
        .collect()
}

/// GET /reader/{item}/pages/{n}/words: a page's words in the order they are read, each with its box in the page's points,
/// for selecting, highlighting and reading aloud. A page that is only a picture has none.
pub async fn words<H: Hosting>(app: &App, host: &H, item: &str, n: usize) -> Result<Value, Fail> {
    let book = open(app, host, item).await?;
    book.read(app, move |d, known, room| {
        d.size(n).map_err(refused)?;
        let all = said(d, known, n, room)?;
        // A hundredth of a point is finer than any screen.
        let short = |v: f32| (f64::from(v) * 100.0).round() / 100.0;
        let some: Vec<Value> = all
            .words
            .iter()
            .zip(afters(&all.text, &all.words))
            .filter(|(w, _)| !w.text.is_empty())
            .take(MOST_WORDS)
            .map(|(w, after)| {
                let text: String = w.text.chars().take(LONGEST_WORD).collect();
                let mut out = json!({ "text": text, "box": [short(w.x), short(w.y), short(w.width), short(w.height)] });
                if let Some(after) = after {
                    out["after"] = json!(after);
                }
                out
            })
            .collect();
        Ok(json!({ "words": some }))
    })
    .await
}

/// GET /reader/{item}/search?q=: where the words are; a hit's `chapter` is its page. A long book is read a part at a time, so
/// others can turn their pages meanwhile. One that takes too long says so, and the next search goes on from there.
pub async fn search<H: Hosting>(app: &App, host: &H, item: &str, q: String) -> Result<Value, Fail> {
    if q.trim().is_empty() {
        return Err(Fail::bad("say what to look for"));
    }
    let book = open(app, host, item).await?;
    let began = Instant::now();
    loop {
        let read = book
            .read(app, |d, known, room| {
                let until = Instant::now() + TURN;
                let mut texts = held(&known.texts);
                let mut size: usize = texts.iter().map(String::len).sum();
                while texts.len() < d.pages() && Instant::now() < until {
                    let text = match said(d, known, texts.len(), room) {
                        Ok(s) => s.text,
                        // The file can't be reached, or nothing can be read here.
                        Err(f) if f.status >= 500 => return Err(f),
                        // A page that can't be read has no words; the rest are still searched.
                        Err(_) => String::new(),
                    };
                    size += text.len();
                    if size > MOST_TEXT {
                        return Ok(None);
                    }
                    texts.push(text);
                }
                Ok(Some(texts.len() >= d.pages()))
            })
            .await?;
        match read {
            Some(true) => break,
            Some(false) if began.elapsed() < PATIENCE => {}
            Some(false) => return Err(Fail::new(503, "PDF503", "this book is still being read; search again in a moment")),
            None => return Err(Fail::too_big("this book has too many words to be searched here")),
        }
    }
    let hits: Vec<Hit> = book
        .read(app, move |_, known, _| {
            let mut out = vec![];
            for (page, text) in held(&known.texts).iter().enumerate() {
                witty_pdf::find(text, &q, page, MOST_HITS, &mut out);
            }
            Ok(out)
        })
        .await?;
    let hits: Vec<Value> =
        hits.into_iter().map(|h| json!({ "chapter": h.page, "snippet": h.snippet, "quote": h.quote, "prefix": h.prefix })).collect();
    Ok(json!({ "hits": hits }))
}
