// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 WittyWilla and contributors

//! A cover is shown on a card two wide and three high, which cuts off what is wider or taller than that. A page of
//! another shape is put whole in the middle of such a card, with clear margins.

use image::codecs::png::PngEncoder;
use image::{ImageEncoder, ImageFormat, RgbaImage, imageops};

/// The largest card made, in pixels.
const WIDE: u32 = 600;
/// See [`WIDE`].
const HIGH: u32 = 900;
/// The largest poster the server takes, in bytes.
const MOST: usize = 2_000_000;

/// How many of a book's first pages are looked at for one with a drawing.
pub const LEAVES: usize = 5;

/// Whether a page is nearly one flat colour, as a plain binding or a blank leaf is: all but one in a hundred of its
/// pixels, made small, are close to the middle one.
pub fn flat(jpeg: &[u8]) -> bool {
    let Ok(page) = image::load_from_memory_with_format(jpeg, ImageFormat::Jpeg) else { return false };
    let small = page.thumbnail(64, 96).to_rgb8();
    let middle = [0, 1, 2].map(|c| {
        let mut all: Vec<u8> = small.pixels().map(|p| p.0[c]).collect();
        all.sort_unstable();
        all.get(all.len() / 2).copied().unwrap_or_default()
    });
    let far = small.pixels().filter(|p| (0..3).any(|c| p.0[c].abs_diff(middle[c]) > 40)).count();
    far * 100 < small.pixels().count()
}

/// The first of a book's first pages that has a drawing, else the first page. `draw` gives a page as a JPEG; only the
/// first one's failure is the book's.
pub fn first_drawn<E>(mut draw: impl FnMut(usize) -> Result<Vec<u8>, E>) -> Result<Vec<u8>, E> {
    let first = draw(0)?;
    if !flat(&first) {
        return Ok(first);
    }
    for n in 1..LEAVES {
        let Ok(page) = draw(n) else { break };
        if !flat(&page) {
            return Ok(page);
        }
    }
    Ok(first)
}

/// The poster for a JPEG page: the page itself when it has a card's shape already (or can't be read), else a PNG of
/// the whole page on a card. Gives the content type with the bytes.
pub fn on_a_card(jpeg: Vec<u8>) -> (&'static str, Vec<u8>) {
    match card(&jpeg) {
        Some(png) => ("image/png", png),
        None => ("image/jpeg", jpeg),
    }
}

fn card(jpeg: &[u8]) -> Option<Vec<u8>> {
    let page = image::load_from_memory_with_format(jpeg, ImageFormat::Jpeg).ok()?;
    let shape = f64::from(page.width()) * 3.0 / (f64::from(page.height()) * 2.0);
    if (shape - 1.0).abs() <= 0.01 {
        return None;
    }
    let mut wide = WIDE;
    loop {
        let high = wide / WIDE * HIGH + (wide % WIDE) * HIGH / WIDE;
        let small = page.thumbnail(wide, high).to_rgba8();
        let mut card = RgbaImage::new(wide, high);
        imageops::replace(&mut card, &small, i64::from((wide - small.width()) / 2), i64::from((high - small.height()) / 2));
        let mut out = Vec::new();
        PngEncoder::new(&mut out).write_image(card.as_raw(), wide, high, image::ExtendedColorType::Rgba8).ok()?;
        if out.len() <= MOST {
            return Some(out);
        }
        wide = wide * 3 / 4;
        if wide < 100 {
            return None;
        }
    }
}

#[cfg(test)]
mod whole_tests {
    use super::*;

    fn jpeg(w: u32, h: u32) -> Vec<u8> {
        let mut out = Vec::new();
        let page = image::RgbImage::from_pixel(w, h, image::Rgb([200, 30, 30]));
        image::codecs::jpeg::JpegEncoder::new(&mut out).encode_image(&page).unwrap();
        out
    }

    #[test]
    fn a_page_of_any_shape_is_seen_whole() {
        // Portrait, landscape and square: the page keeps its shape, inside the card.
        for (w, h, seen) in [(850, 1100, (600, 776)), (1200, 800, (600, 400)), (700, 700, (600, 600))] {
            let (kind, bytes) = on_a_card(jpeg(w, h));
            assert_eq!(kind, "image/png");
            let card = image::load_from_memory(&bytes).unwrap().to_rgba8();
            assert_eq!(card.dimensions(), (600, 900));
            let solid: Vec<_> = card.enumerate_pixels().filter(|p| p.2[3] == 255).map(|p| (p.0, p.1)).collect();
            let across = solid.iter().map(|p| p.0).max().unwrap() - solid.iter().map(|p| p.0).min().unwrap() + 1;
            let down = solid.iter().map(|p| p.1).max().unwrap() - solid.iter().map(|p| p.1).min().unwrap() + 1;
            assert!(across.abs_diff(seen.0) <= 1 && down.abs_diff(seen.1) <= 1, "{w}x{h}: {across}x{down}");
        }
        // One of the card's shape stays as it is.
        assert_eq!(on_a_card(jpeg(600, 900)).0, "image/jpeg");
    }

    #[test]
    fn the_first_page_with_a_drawing_is_the_cover() {
        let binding = jpeg(600, 900);
        let drawing = {
            let page = image::RgbImage::from_fn(600, 900, |x, y| image::Rgb(if x < 300 && y < 400 { [20, 20, 20] } else { [230; 3] }));
            let mut out = Vec::new();
            image::codecs::jpeg::JpegEncoder::new(&mut out).encode_image(&page).unwrap();
            out
        };
        assert!(flat(&binding) && !flat(&drawing));
        let pick = |book: &[&Vec<u8>]| first_drawn(|n| book.get(n).map(|p| (*p).clone()).ok_or(())).unwrap();
        assert_eq!(pick(&[&binding, &binding, &drawing]), drawing);
        assert_eq!(pick(&[&binding, &binding]), binding);
        assert_eq!(pick(&[&binding, &binding, &binding, &binding, &binding, &drawing]), binding);
    }
}
