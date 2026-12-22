// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 WittyWilla and contributors

//! Every limit of this crate, with its number. A real document is far below all of them; a crafted one costs no
//! more than these allow.

/// What is read of a file for one page (its words, letters and pictures), in bytes. The file itself may be of any size: only
/// one page of it is held.
pub const MAX_PAGE: u64 = 32 << 20;
/// How much one piece of work may read and go through of a file, in bytes: opening it (mending a damaged one too), or taking one
/// page out of it. What is gone through twice counts twice, so a file made to be read for ever is given up.
pub const MAX_WORK: u64 = 1 << 30;
/// How long one piece of work may take.
pub const MAX_TIME: std::time::Duration = std::time::Duration::from_secs(15);
/// Objects one page may need.
pub const MAX_PAGE_OBJECTS: usize = 50_000;
/// The largest file a damaged table of objects is made again for, by reading all of it, in bytes.
pub const MAX_REBUILD: u64 = 64 << 20;
/// One object as it is written, in bytes.
pub const MAX_OBJECT: usize = 4 << 20;
/// One part of the table of objects as it is written, in bytes.
pub const MAX_TABLE: usize = 32 << 20;
/// A stream this crate unpacks itself (a table, packed objects, metadata), unpacked, in bytes.
pub const MAX_STREAM: usize = 32 << 20;
/// The metadata packet, unpacked, in bytes.
pub const MAX_METADATA: usize = 2 << 20;
/// Objects in a file.
pub const MAX_OBJECTS: usize = 1_000_000;
/// Tables of objects in a file: each time a file is saved on top of itself adds one.
pub const MAX_TABLES: usize = 512;
/// How deep arrays and dictionaries may nest.
pub const MAX_DEPTH: usize = 64;
/// Entries of the contents.
pub const MAX_CONTENTS: usize = 10_000;
/// How deep the contents may nest.
pub const MAX_CONTENTS_DEPTH: usize = 32;
/// Pages of a document.
pub const MAX_PAGES: usize = 200_000;
/// The picture a page is drawn from, in pixels: a page scanned at 600 dots an inch is 35 million, one at 400 is 15.
pub const MAX_PICTURE: i64 = 24_000_000;
/// The longest side of a page drawn as a picture, in pixels.
pub const MAX_SIDE: u32 = 4096;
/// The most pixels of a page drawn as a picture: a sheet of paper 2,400 across.
pub const MAX_DRAWN: f32 = 8_000_000.0;
/// Words of one page that say where they are.
pub const MAX_WORDS: usize = 100_000;
/// The text of one page, in bytes.
pub const MAX_PAGE_TEXT: usize = 4 << 20;
/// Characters of a search.
pub const MAX_QUERY: usize = 200;
