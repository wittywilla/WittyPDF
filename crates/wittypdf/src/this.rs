// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 WittyWilla and contributors

//! What the shelf ([`witty_pdf::shelf`], [`crate::sources`]) needs to know of this module: its name, the format it reads,
//! and the words for its books. The rest of the shelf is the same in every reader module.

use crate::model::Fail;
use crate::state::State;
use witty_pdf::formats;

/// The module's id: its fields, sources, commands and pages begin with it.
pub const MODULE: &str = "wittypdf";
/// The module's name.
pub const NAME: &str = "WittyPDF";
/// The kinds of item its books are.
pub const KINDS: &[&str] = &[formats::BOOK_KIND];
/// One of its books, and more of them.
pub const NOUN: (&str, &str) = ("PDF", "PDFs");
/// The field with who wrote it.
#[cfg(test)]
pub const AUTHOR_FIELD: &str = "author";
/// What the person who wrote it is called.
pub const AUTHOR: &str = "Author";
/// The field with how long it is, and one of those and more.
pub const LENGTH: (&str, &str, &str) = ("pages", "page", "pages");
/// The picture that stands for one with no cover.
pub const ICON: &str = "book";

pub use witty_pdf::formats::{format_name, id_of as format_id};
pub use witty_pdf::ink::Note as Mark;

/// Where a book is in its series, in words.
pub fn place_words(number: &str, _volume: &str) -> String {
    if number.is_empty() { String::new() } else { format!("Book {number}") }
}

/// The person's notes in a book, in reading order, without their strokes.
pub fn marks(state: &State, user: &str, item: &str) -> Result<Vec<Mark>, Fail> {
    Ok(state.db()?.some_notes(user, item, 0, usize::MAX, usize::MAX, false)?.0)
}

/// Removes one of the person's notes.
pub fn remove_mark(state: &State, user: &str, item: &str, id: i64) -> Result<(), Fail> {
    Ok(state.db()?.delete(user, item, id)?)
}

/// What a page is called.
pub fn chapter_words(chapter: i64) -> String {
    witty_pdf::ink::markdown::place_name(formats::FORMAT, chapter)
}
