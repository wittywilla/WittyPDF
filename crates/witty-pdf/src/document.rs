// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 WittyWilla and contributors

//! An open document: its pages' words and where they are, a search through them, and a page drawn as a picture. Only one page
//! is ever held, as a small file of its own ([`crate::excerpt`]), and `hayro` reads and draws it.

use crate::contents::{self, Entry};
use crate::details::{self, Details};
use crate::error::{Error, Result};
use crate::excerpt;
use crate::head::Head;
use crate::index::Index;
use crate::limits::{MAX_DRAWN, MAX_PAGE_TEXT, MAX_QUERY, MAX_SIDE, MAX_WORDS};
use crate::source::Source;
use hayro::hayro_interpret::font::{Glyph, GlyphRun};
use hayro::hayro_interpret::hayro_cmap::BfString;
use hayro::hayro_interpret::{
    BlendMode, ClipPath, Context, Device, DrawMode, DrawProps, Image, ImageDrawProps, InterpreterCache, InterpreterSettings, SoftMask,
    TransformExt, interpret_page,
};
use hayro::hayro_syntax::Pdf;
use hayro::hayro_syntax::page::Page;
use hayro::kurbo::{Affine, BezPath, Point, Rect};
use hayro::vello_cpu::color::palette::css::WHITE;
use hayro::{PixmapSettings, RenderCache, RenderSettings, render};
use image::RgbImage;
use image::codecs::jpeg::JpegEncoder;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;

/// One match of a search.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    /// The page, from 0.
    pub page: usize,
    /// The match with the words around it.
    pub snippet: String,
    /// The words that matched, as they are written.
    pub quote: String,
    /// A little text before it.
    pub prefix: String,
    /// A little text after it.
    pub suffix: String,
}

/// A word of a page and where it is, in points from the top left corner of the page as it is shown.
#[derive(Debug, Clone, PartialEq)]
pub struct Word {
    /// The word.
    pub text: String,
    /// Its left side.
    pub x: f32,
    /// Its top.
    pub y: f32,
    /// How wide it is.
    pub width: f32,
    /// How tall it is.
    pub height: f32,
}

/// An open document.
pub struct Document<'s> {
    head: Head<'s>,
    index: Arc<Index>,
}

/// Runs what reads a hostile file: whatever goes wrong in it is a damaged file.
fn guarded<T>(f: impl FnOnce() -> T) -> Result<T> {
    catch_unwind(AssertUnwindSafe(f)).map_err(|_| Error::Damaged)
}

impl<'s> Document<'s> {
    /// Opens a document of any size. One locked with a password is [`Error::Encrypted`] and is not unlocked. Many small reads
    /// are made: a source that is far away is best given as a [`crate::Buffered`].
    pub fn open(source: &'s dyn Source) -> Result<Self> {
        let head = Head::read(source)?;
        let index = Arc::new(Index::read(&head)?);
        if index.pages() == 0 {
            return Err(Error::Damaged);
        }
        Ok(Self { head, index })
    }

    /// Opens a document whose pages are known from before: the same file, unchanged.
    pub fn again(source: &'s dyn Source, index: Arc<Index>) -> Result<Self> {
        Ok(Self { head: Head::read(source)?, index })
    }

    /// Its pages, to open it with again.
    pub fn index(&self) -> Arc<Index> {
        self.index.clone()
    }

    /// What it says about itself.
    pub fn details(&self) -> Result<Details> {
        let mut d = details::of(&self.head)?;
        d.pages = self.pages();
        Ok(d)
    }

    /// Its contents.
    pub fn contents(&self) -> Result<Vec<Entry>> {
        contents::of(&self.head, Some(&self.index))
    }

    /// How many pages it has.
    pub fn pages(&self) -> usize {
        self.index.pages()
    }

    /// A page's width and height as it is shown, in points (72 to an inch).
    pub fn size(&self, page: usize) -> Result<(f32, f32)> {
        self.index.size(page).ok_or(Error::NotFound)
    }

    /// One page as a small PDF of its own, to be drawn or read somewhere else ([`crate::draw`]). Without `pictures` it has only
    /// its words.
    pub fn excerpt(&self, page: usize, pictures: bool) -> Result<Vec<u8>> {
        excerpt::one(&self.head, &self.index, page, pictures)
    }

    /// A page's words, line by line, in the order the page has them. A scan has none.
    pub fn text(&self, page: usize) -> Result<String> {
        said(self.excerpt(page, false)?).map(|w| w.text)
    }

    /// A page's words, in the same order, each with where it is.
    pub fn words(&self, page: usize) -> Result<Vec<Word>> {
        said(self.excerpt(page, false)?).map(|w| w.words)
    }

    /// Where the words are, at most `most` matches from `from` on, whatever the case. The page to go on from is the second
    /// answer when there may be more: a long document is searched a part at a time.
    pub fn search(&self, query: &str, from: usize, pages: usize, most: usize) -> Result<(Vec<Hit>, Option<usize>)> {
        let mut out = vec![];
        let end = from.saturating_add(pages).min(self.pages());
        for page in from..end {
            // A page that can't be read has no words; the rest are still searched.
            let text = match self.text(page) {
                Err(e @ Error::Io(_)) => return Err(e),
                r => r.unwrap_or_default(),
            };
            find(&text, query, page, most, &mut out);
            if out.len() >= most {
                return Ok((out, Some(page + 1).filter(|p| *p < self.pages())));
            }
        }
        Ok((out, Some(end).filter(|p| *p < self.pages())))
    }

    /// A page drawn on white, as large as `size` says.
    pub fn picture(&self, page: usize, size: Size) -> Result<Picture> {
        drawn(&Arc::new(self.excerpt(page, true)?), size)
    }

    /// The first page as a JPEG of at most `most` bytes, to stand for the document on a shelf.
    pub fn cover(&self, most: usize) -> Result<Vec<u8>> {
        cover(self.excerpt(0, true)?, most)
    }
}

/// How large a page is drawn, in pixels. It is smaller when that would be more than a picture may have ([`MAX_SIDE`],
/// [`MAX_DRAWN`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Size {
    /// So wide.
    Across(u32),
    /// Its longer side.
    Side(u32),
}

/// Does something with a page that is a file of its own.
fn with<T>(small: Arc<Vec<u8>>, f: impl FnOnce(&Page<'_>) -> Result<T>) -> Result<T> {
    guarded(move || {
        let pdf = Pdf::new(small).map_err(|_| Error::Damaged)?;
        f(pdf.pages().first().ok_or(Error::Damaged)?)
    })?
}

/// The words of a page that is a file of its own.
pub(crate) fn said(small: Vec<u8>) -> Result<Words> {
    with(Arc::new(small), |page| {
        let cache = InterpreterCache::new();
        let (w, h) = page.render_dimensions();
        let settings = InterpreterSettings::default();
        let bounds = Rect::new(0.0, 0.0, f64::from(w), f64::from(h));
        let mut cx = Context::new(page.initial_transform(true).to_kurbo(), bounds, &cache, page.xref(), settings);
        let mut words = Words::default();
        interpret_page(page, &mut cx, &mut words);
        // What lies beside the page isn't seen.
        words.words.retain(|w| {
            let b = w.place();
            b.x0 < bounds.x1 && b.x1 > 0.0 && b.y0 < bounds.y1 && b.y1 > 0.0
        });
        Ok(words)
    })
}

/// The picture of a page that is a file of its own.
pub(crate) fn drawn(small: &Arc<Vec<u8>>, size: Size) -> Result<Picture> {
    with(small.clone(), |page| {
        let (w, h) = page.render_dimensions();
        if !(w.is_finite() && h.is_finite() && w >= 1.0 && h >= 1.0) {
            return Err(Error::Damaged);
        }
        let scale = match size {
            Size::Across(n) => n.clamp(16, MAX_SIDE) as f32 / w,
            Size::Side(n) => n.clamp(16, MAX_SIDE) as f32 / w.max(h),
        };
        let scale = scale.min(MAX_SIDE as f32 / w.max(h)).min((MAX_DRAWN / (w * h)).sqrt());
        if w * scale < 1.0 || h * scale < 1.0 {
            return Err(Error::Damaged);
        }
        let cache = RenderCache::new();
        let settings = PixmapSettings { x_scale: scale, y_scale: scale, bg_color: WHITE };
        let drawn = render(page, &cache, &InterpreterSettings::default(), &RenderSettings::default(), &settings);
        let mut rgb = Vec::with_capacity(usize::from(drawn.width()) * usize::from(drawn.height()) * 3);
        drawn.data_as_u8_slice().chunks_exact(4).for_each(|p| rgb.extend_from_slice(&p[..3]));
        Ok(Picture { width: drawn.width().into(), height: drawn.height().into(), rgb })
    })
}

/// A page that is a file of its own, as a JPEG of at most `most` bytes.
pub(crate) fn cover(small: Vec<u8>, most: usize) -> Result<Vec<u8>> {
    let small = Arc::new(small);
    for side in [1600, 1200, 900, 600] {
        let jpeg = drawn(&small, Size::Side(side))?.jpeg()?;
        if jpeg.len() <= most {
            return Ok(jpeg);
        }
    }
    Err(Error::TooBig)
}

/// A page as a picture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    /// Pixels across.
    pub width: u32,
    /// Pixels down.
    pub height: u32,
    /// Red, green and blue of each pixel, row by row.
    pub rgb: Vec<u8>,
}

impl Picture {
    /// The picture as a JPEG.
    pub fn jpeg(self) -> Result<Vec<u8>> {
        let img = RgbImage::from_raw(self.width, self.height, self.rgb).ok_or(Error::Damaged)?;
        let mut out = vec![];
        JpegEncoder::new_with_quality(&mut out, 85).encode_image(&img).map_err(|_| Error::Damaged)?;
        Ok(out)
    }
}

/// Gathers a page's words as they are drawn: a gap between two letters is a blank, and a step down is a new line.
#[derive(Default)]
pub(crate) struct Words {
    pub(crate) text: String,
    /// Where the last letter ended, and how tall it was.
    last: Option<(Point, f64)>,
    /// Each word with where it is.
    pub(crate) words: Vec<Word>,
    /// A blank came after the last word.
    apart: bool,
}

impl Words {
    fn put(&mut self, s: &str, from: Point, to: Point, tall: f64, on: Rect) {
        if self.text.len() + s.len() > MAX_PAGE_TEXT {
            return;
        }
        if let Some((end, was)) = self.last {
            let tall = tall.max(was).max(0.1);
            let (across, down) = (from.x - end.x, (from.y - end.y).abs());
            if down > tall * 0.6 || across < -tall * 2.0 {
                self.text.push('\n');
                self.apart = true;
            } else if across > tall * 0.18 && !self.text.ends_with([' ', '\n']) && !s.starts_with(' ') {
                self.text.push(' ');
                self.apart = true;
            }
        }
        self.place(s, on);
        self.text.push_str(s);
        self.last = Some((to, tall));
    }

    /// Puts a letter to the word it belongs to.
    fn place(&mut self, s: &str, on: Rect) {
        if s.trim().is_empty() {
            self.apart = true;
            return;
        }
        if !on.is_finite() {
            return;
        }
        // A letter that is written with a blank begins a word after it, or ends one before it.
        let begins = self.apart || s.starts_with(char::is_whitespace);
        self.apart = s.ends_with(char::is_whitespace);
        let full = self.words.len() >= MAX_WORDS;
        match self.words.last_mut().filter(|_| !begins) {
            Some(w) => {
                let was = w.place();
                w.text.push_str(s.trim());
                w.on(was.union(on));
            }
            None if !full => {
                let mut w = Word { text: s.trim().to_owned(), x: 0.0, y: 0.0, width: 0.0, height: 0.0 };
                w.on(on);
                self.words.push(w);
            }
            None => {}
        }
    }
}

impl Word {
    fn place(&self) -> Rect {
        Rect::new(self.x.into(), self.y.into(), (self.x + self.width).into(), (self.y + self.height).into())
    }

    fn on(&mut self, r: Rect) {
        (self.x, self.y, self.width, self.height) = (r.x0 as f32, r.y0 as f32, r.width() as f32, r.height() as f32);
    }
}

impl Device<'_> for Words {
    fn draw_path(&mut self, _: &BezPath, _: DrawProps<'_>, _: &DrawMode) {}
    fn push_clip_path(&mut self, _: &ClipPath) {}
    fn push_transparency_group(&mut self, _: f32, _: Option<SoftMask<'_>>, _: BlendMode, _: bool, _: bool) {}
    fn draw_image(&mut self, _: Image<'_, '_>, _: ImageDrawProps<'_>) {}
    fn pop_clip(&mut self) {}
    fn pop_transparency_group(&mut self) {}

    fn draw_glyph_run(&mut self, run: &GlyphRun<'_, '_>, props: DrawProps<'_>, _: &DrawMode) {
        for g in run.glyphs() {
            let Some(said) = g.as_unicode() else { continue };
            let at: Affine = props.transform * g.transform();
            let from = at * Point::ZERO;
            let tall = (at * Point::new(0.0, 1000.0) - from).hypot();
            let wide = match &**g {
                Glyph::Outline(o) => o.advance_width(),
                Glyph::Type3(t) => t.advance_width(),
            };
            // A font that doesn't say how wide its letters are has them about half as wide as they are tall.
            let to = wide.map(|w| at * Point::new(f64::from(w), 0.0)).unwrap_or(Point::new(from.x + tall * 0.5, from.y));
            // From a little under the line to the top of a capital with a mark on it.
            let across = wide.map_or(500.0, f64::from);
            let on = at.transform_rect_bbox(Rect::new(0.0, -220.0, across, 900.0));
            match said {
                BfString::Char(c) => self.put(c.encode_utf8(&mut [0; 4]), from, to, tall, on),
                BfString::String(s) => self.put(&s, from, to, tall, on),
            }
        }
    }
}

/// The matches of `query` in a page's text ([`Document::text`]), until `out` has `most`. A run of blanks, a new line too, is one blank in both.
pub fn find(text: &str, query: &str, page: usize, most: usize, out: &mut Vec<Hit>) {
    let query: Vec<char> = query.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase().chars().take(MAX_QUERY).collect();
    if query.is_empty() {
        return;
    }
    let mut chars: Vec<char> = vec![];
    for c in text.chars() {
        let c = if c.is_whitespace() { ' ' } else { c };
        // A word broken at the end of a line is one word.
        if !(c == ' ' && chars.last() == Some(&' ')) {
            chars.push(c);
        }
    }
    let low = |c: char| c.to_lowercase().next().unwrap_or(c);
    let words = |from: usize, to: usize| chars[from..to].iter().collect::<String>();
    let mut at = 0;
    while at + query.len() <= chars.len() && out.len() < most {
        if !chars[at..at + query.len()].iter().zip(&query).all(|(a, b)| low(*a) == *b) {
            at += 1;
            continue;
        }
        let end = at + query.len();
        let (before, after) = (at.saturating_sub(40), (end + 40).min(chars.len()));
        out.push(Hit {
            page,
            snippet: words(at.saturating_sub(60), (end + 60).min(chars.len())).trim().to_owned(),
            quote: words(at, end),
            prefix: words(before, at),
            suffix: words(end, after),
        });
        at = end;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_are_found_across_lines_whatever_their_case() {
        let mut out = vec![];
        find("The Tide\n turns. the  tide", "the tide", 3, 10, &mut out);
        assert_eq!(out.iter().map(|h| (h.page, h.quote.as_str())).collect::<Vec<_>>(), [(3, "The Tide"), (3, "the tide")]);
        assert_eq!(out[1].prefix, "The Tide turns. ");
        out.clear();
        find("aaaa", "a", 0, 2, &mut out);
        find("x", "  ", 0, 9, &mut out);
        assert_eq!(out.len(), 2);
    }

    /// How a made-up file has its table of objects.
    #[derive(Clone, Copy, PartialEq, Debug)]
    enum Table {
        /// Written out, with a trailer.
        Plain,
        /// Packed into a stream.
        Stream,
        /// The lock is only in the older of two tables.
        Older,
        /// The place of the table is wrong, so the file has to be gone through.
        Lost,
    }

    /// A file of one page, with this lock.
    fn file(lock: &str, table: Table) -> Vec<u8> {
        let mut out = b"%PDF-1.7\n".to_vec();
        let mut at = vec![];
        for (n, o) in [
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 90 90] >>",
            lock,
        ]
        .iter()
        .enumerate()
        {
            at.push(out.len());
            out.extend(format!("{} 0 obj\n{o}\nendobj\n", n + 1).bytes());
        }
        let id = "[<00112233445566778899aabbccddeeff> <00112233445566778899aabbccddeeff>]";
        let encrypt = if lock.is_empty() { String::new() } else { format!("/Encrypt 4 0 R /ID {id}") };
        let start = out.len();
        if table == Table::Stream {
            let mut rows = vec![0u8, 0, 0];
            for a in at.iter().chain([&start]) {
                rows.push(1);
                rows.extend((*a as u16).to_be_bytes());
            }
            out.extend(
                format!("5 0 obj\n<< /Type /XRef /Size 6 /W [1 2 0] /Root 1 0 R {encrypt} /Length {} >>\nstream\n", rows.len()).bytes(),
            );
            out.extend(rows);
            out.extend(b"\nendstream\nendobj\n");
        } else {
            out.extend(b"xref\n0 5\n0000000000 65535 f \n");
            out.extend(at.iter().flat_map(|a| format!("{a:010} 00000 n \n").into_bytes()));
            out.extend(format!("trailer\n<< /Size 5 /Root 1 0 R {encrypt} >>\n").bytes());
        }
        let last = match table {
            Table::Older => {
                let newer = out.len();
                out.extend(format!("xref\n0 0\ntrailer\n<< /Size 5 /Root 1 0 R /Prev {start} >>\n").bytes());
                newer
            }
            Table::Lost => 7,
            _ => start,
        };
        out.extend(format!("startxref\n{last}\n%%EOF\n").bytes());
        out
    }

    /// The lock of a file: `/U` is what the empty password is checked against. A file that asks for a password has one that
    /// doesn't fit; one with only an owner password has one that does, and other programs open it without asking.
    fn lock(user: &str) -> String {
        let owner = "2055c756c72e1ad702608e8196acad447ad32d17cff583235f6dd15fed7dab67";
        format!("<< /Filter /Standard /V 1 /R 2 /Length 40 /P -3904 /O <{owner}> /U <{user}> >>")
    }

    #[test]
    fn a_file_with_a_password_is_refused_whichever_password_it_is() {
        let asks = lock(&"ab".repeat(32));
        // What /U is of the empty password, for this owner entry, these permissions and this id.
        let owner_only = lock("46c5562d263d49aa988bfdb5a453feec5509b66c15aec80927d90806ddec9e0e");
        for table in [Table::Plain, Table::Stream, Table::Older, Table::Lost] {
            for (kind, lock) in [("a password to open", &asks), ("an owner password only", &owner_only)] {
                let f = file(lock, table);
                assert_eq!(crate::check(&f).unwrap_err(), Error::Encrypted, "{kind}, {table:?}");
                assert_eq!(Document::open(&f).err().unwrap(), Error::Encrypted, "{kind}, {table:?}");
                assert_eq!(crate::details(&f).err().unwrap(), Error::Encrypted, "{kind}, {table:?}");
                assert_eq!(crate::contents(&f).err().unwrap(), Error::Encrypted, "{kind}, {table:?}");
            }
            assert_eq!(crate::check(&file("", table)), Ok(()), "a file with no lock, {table:?}");
        }
        assert_eq!(Error::Encrypted.to_string(), "this file is protected by a password, so it can't be opened here");
    }

    /// A book of three pages: what they are drawn with is on the branch above them, the pages turn, and one links to another.
    fn book() -> Vec<u8> {
        let words = |w: &str| format!("BT /F1 20 Tf 20 60 Td ({w}) Tj ET");
        let stream = |s: String| format!("<< /Length {} >>\nstream\n{s}\nendstream", s.len());
        let all = [
            "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
            "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 3 /MediaBox [0 0 200 100] /Resources << /Font << /F1 9 0 R >> >> >>".to_owned(),
            "<< /Type /Page /Parent 2 0 R /Contents 6 0 R /Annots [<< /Type /Annot /Subtype /Link /Rect [0 0 9 9] /Dest [5 0 R /Fit] >>] >>".to_owned(),
            "<< /Type /Pages /Parent 2 0 R /Kids [5 0 R 10 0 R] /Count 2 /Rotate 90 >>".to_owned(),
            "<< /Type /Page /Parent 4 0 R /Contents 7 0 R >>".to_owned(),
            stream(words("low tide")),
            stream(words("high water")),
            stream(words("slack")),
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_owned(),
            "<< /Type /Page /Parent 4 0 R /Contents 8 0 R /MediaBox [0 0 300 100] >>".to_owned(),
        ];
        let mut out = b"%PDF-1.7\n".to_vec();
        let mut table = "xref\n0 11\n0000000000 65535 f \n".to_owned();
        for (n, o) in all.iter().enumerate() {
            table += &format!("{:010} 00000 n \n", out.len());
            out.extend(format!("{} 0 obj\n{o}\nendobj\n", n + 1).bytes());
        }
        let start = out.len();
        out.extend(format!("{table}trailer\n<< /Size 11 /Root 1 0 R >>\nstartxref\n{start}\n%%EOF\n").bytes());
        out
    }

    #[test]
    fn a_page_is_read_by_itself() {
        let f = book();
        let d = Document::open(&f).unwrap();
        assert_eq!((0..d.pages()).map(|n| d.size(n).unwrap()).collect::<Vec<_>>(), [(200.0, 100.0), (100.0, 200.0), (100.0, 300.0)]);
        assert_eq!((0..3).map(|n| d.text(n).unwrap()).collect::<Vec<_>>(), ["low tide", "high water", "slack"]);
        let one = excerpt::one(&d.head, &d.index, 0, true).unwrap();
        assert!(!one.windows(10).any(|w| w == b"high water"), "nothing of the page a link leads to");
        let words = d.words(0).unwrap();
        assert_eq!(words.iter().map(|w| w.text.as_str()).collect::<Vec<_>>(), ["low", "tide"]);
        // The line is 40 from the top, and its letters are 20 tall.
        assert!((words[0].x - 20.0).abs() < 0.5 && words[0].y > 20.0 && words[0].y + words[0].height < 46.0, "{words:?}");
        assert!(words[1].x > words[0].x + words[0].width);
        let p = d.picture(2, Size::Across(50)).unwrap();
        assert_eq!((p.width, p.height), (50, 150));
        assert_eq!(d.search("WATER", 0, 9, 9).unwrap().0[0].page, 1);
        let again = Document::again(&f, d.index()).unwrap();
        assert_eq!(again.text(2).unwrap(), "slack");
        assert_eq!(again.text(3).unwrap_err(), Error::NotFound);
    }

    #[test]
    fn a_page_larger_than_memory_is_refused() {
        let f = book();
        let text = String::from_utf8(f).unwrap().replace(
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
            "<< /Subtype /Image /Width 9000 /Height 9000 /Length 0 >> stream\nendstream",
        );
        // Its table no longer fits, so it is made again from the objects.
        let f = text.into_bytes();
        let d = Document::open(&f).unwrap();
        assert_eq!(d.picture(0, Size::Side(100)).unwrap_err(), Error::TooBig);
        assert!(d.text(0).is_ok(), "its words are still read");
    }

    #[test]
    fn a_buffered_source_gives_the_same_bytes() {
        let all: Vec<u8> = (0..200_000u32).map(|n| (n % 251) as u8).collect();
        let b = crate::Buffered::new(all.clone());
        for (at, len) in [(0, 10), (65_530, 20), (199_990, 100), (5, 70_000), (65_536, 1), (200_000, 5)] {
            let mut got = vec![];
            while got.len() < len {
                let mut buf = vec![0; len - got.len()];
                let n = b.read_at((at + got.len()) as u64, &mut buf).unwrap();
                if n == 0 {
                    break;
                }
                got.extend_from_slice(&buf[..n]);
            }
            assert_eq!(got, all[at..(at + len).min(all.len())]);
        }
    }
}
