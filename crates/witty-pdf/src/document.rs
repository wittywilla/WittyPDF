// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 WittyWilla and contributors

//! An open document: its pages' words, a search through them, and a page drawn as a picture. The file is held whole, and
//! `hayro` reads and draws its pages.

use crate::contents::{self, Entry};
use crate::details::{self, Details};
use crate::error::{Error, Result};
use crate::head::Head;
use crate::limits::{MAX_FILE, MAX_PAGE_TEXT, MAX_PAGES, MAX_PICTURE, MAX_QUERY, MAX_SIDE};
use crate::source::{FileSource, Source, read_all};
use hayro::hayro_interpret::font::{Glyph, GlyphRun};
use hayro::hayro_interpret::hayro_cmap::BfString;
use hayro::hayro_interpret::{
    BlendMode, ClipPath, Context, Device, DrawMode, DrawProps, Image, ImageDrawProps, InterpreterCache, InterpreterSettings, SoftMask,
    TransformExt, interpret_page,
};
use hayro::hayro_syntax::Pdf;
use hayro::hayro_syntax::object::Stream;
use hayro::hayro_syntax::page::Page;
use hayro::kurbo::{Affine, BezPath, Point, Rect};
use hayro::vello_cpu::color::palette::css::WHITE;
use hayro::{PixmapSettings, RenderCache, RenderSettings, render};
use image::RgbImage;
use image::codecs::jpeg::JpegEncoder;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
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

/// An open document.
pub struct Document {
    data: Arc<Vec<u8>>,
    pdf: Pdf,
}

/// Runs what reads a hostile file: whatever goes wrong in it is a damaged file.
fn guarded<T>(f: impl FnOnce() -> T) -> Result<T> {
    catch_unwind(AssertUnwindSafe(f)).map_err(|_| Error::Damaged)
}

impl Document {
    /// Opens a document. One locked with a password is [`Error::Encrypted`] and is not unlocked.
    pub fn open(source: &dyn Source) -> Result<Self> {
        Self::open_up_to(source, MAX_FILE)
    }

    /// [`Document::open`] for a file of at most `most` bytes.
    pub fn open_up_to(source: &dyn Source, most: u64) -> Result<Self> {
        if source.len() > most {
            return Err(Error::TooBig);
        }
        // The lock is looked for before anything else reads the file, and before all of it is fetched.
        Head::read(source)?;
        let data = Arc::new(read_all(source, most)?);
        let held = data.clone();
        let pdf = guarded(|| Pdf::new(held))?.map_err(|_| Error::Damaged)?;
        if guarded(|| pdf.pages().len())? > MAX_PAGES {
            return Err(Error::TooBig);
        }
        Ok(Self { data, pdf })
    }

    /// Opens a document straight from a file: no library or scan is needed.
    pub fn open_path(path: &Path) -> Result<Self> {
        Self::open(&FileSource::open(path)?)
    }

    /// What it says about itself.
    pub fn details(&self) -> Result<Details> {
        let mut d = details::of(&Head::read(&*self.data)?)?;
        d.pages = self.pages();
        Ok(d)
    }

    /// Its contents.
    pub fn contents(&self) -> Result<Vec<Entry>> {
        contents::of(&Head::read(&*self.data)?)
    }

    /// How many pages it has.
    pub fn pages(&self) -> usize {
        self.pdf.pages().len()
    }

    fn page(&self, page: usize) -> Result<&Page<'_>> {
        self.pdf.pages().get(page).ok_or(Error::NotFound)
    }

    /// A page's width and height as it is shown, in points (72 to an inch).
    pub fn size(&self, page: usize) -> Result<(f32, f32)> {
        Ok(self.page(page)?.render_dimensions())
    }

    /// A page's words, line by line, in the order the page has them. A scan has none.
    pub fn text(&self, page: usize) -> Result<String> {
        let page = self.page(page)?;
        guarded(|| {
            let cache = InterpreterCache::new();
            let (w, h) = page.render_dimensions();
            let settings = InterpreterSettings::default();
            let bounds = Rect::new(0.0, 0.0, f64::from(w), f64::from(h));
            let mut cx = Context::new(page.initial_transform(true).to_kurbo(), bounds, &cache, page.xref(), settings);
            let mut words = Words::default();
            interpret_page(page, &mut cx, &mut words);
            words.text
        })
    }

    /// Where the words are, at most `most` matches from `from` on, whatever the case. The page to go on from is the second
    /// answer when there may be more: a long document is searched a part at a time.
    pub fn search(&self, query: &str, from: usize, pages: usize, most: usize) -> Result<(Vec<Hit>, Option<usize>)> {
        let mut out = vec![];
        let end = from.saturating_add(pages).min(self.pages());
        for page in from..end {
            // A page that can't be read has no words; the rest are still searched.
            let text = self.text(page).unwrap_or_default();
            find(&text, query, page, most, &mut out);
            if out.len() >= most {
                return Ok((out, Some(page + 1).filter(|p| *p < self.pages())));
            }
        }
        Ok((out, Some(end).filter(|p| *p < self.pages())))
    }

    /// A page drawn on white, `side` pixels on its longer side.
    pub fn picture(&self, page: usize, side: u32) -> Result<Picture> {
        let page = self.page(page)?;
        let (w, h) = page.render_dimensions();
        let long = w.max(h);
        if !(long.is_finite() && w >= 1.0 && h >= 1.0) {
            return Err(Error::Damaged);
        }
        guarded(|| {
            // A picture is unpacked whole to be drawn: one that would take more memory than there is isn't.
            let most = page.resources().x_objects.keys().filter_map(|k| page.resources().get_x_object(&k)).map(|s| pixels(&s)).max();
            if most.unwrap_or(0) > MAX_PICTURE {
                return Err(Error::TooBig);
            }
            let scale = side.clamp(16, MAX_SIDE) as f32 / long;
            let cache = RenderCache::new();
            let settings = PixmapSettings { x_scale: scale, y_scale: scale, bg_color: WHITE };
            let drawn = render(page, &cache, &InterpreterSettings::default(), &RenderSettings::default(), &settings);
            let rgb = drawn.data_as_u8_slice().chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect();
            Ok(Picture { width: drawn.width().into(), height: drawn.height().into(), rgb })
        })?
    }

    /// The first page as a JPEG of at most `most` bytes, to stand for the document on a shelf.
    pub fn cover(&self, most: usize) -> Result<Vec<u8>> {
        for side in [1600, 1200, 900, 600] {
            let jpeg = self.picture(0, side)?.jpeg()?;
            if jpeg.len() <= most {
                return Ok(jpeg);
            }
        }
        Err(Error::TooBig)
    }
}

/// How many pixels a picture says it has.
fn pixels(s: &Stream<'_>) -> i64 {
    let side = |key: &str| s.dict().get::<i32>(key).map_or(0, i64::from);
    side("Width").saturating_mul(side("Height"))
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
struct Words {
    text: String,
    /// Where the last letter ended, and how tall it was.
    last: Option<(Point, f64)>,
}

impl Words {
    fn put(&mut self, s: &str, from: Point, to: Point, tall: f64) {
        if self.text.len() + s.len() > MAX_PAGE_TEXT {
            return;
        }
        if let Some((end, was)) = self.last {
            let tall = tall.max(was).max(0.1);
            let (across, down) = (from.x - end.x, (from.y - end.y).abs());
            if down > tall * 0.6 || across < -tall * 2.0 {
                self.text.push('\n');
            } else if across > tall * 0.18 && !self.text.ends_with([' ', '\n']) && !s.starts_with(' ') {
                self.text.push(' ');
            }
        }
        self.text.push_str(s);
        self.last = Some((to, tall));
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
            match said {
                BfString::Char(c) => self.put(c.encode_utf8(&mut [0; 4]), from, to, tall),
                BfString::String(s) => self.put(&s, from, to, tall),
            }
        }
    }
}

/// The matches of `query` in a page's text. A run of blanks, a new line too, is one blank in both.
fn find(text: &str, query: &str, page: usize, most: usize, out: &mut Vec<Hit>) {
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
}
