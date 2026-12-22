// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 WittyWilla and contributors

//! Reads PDFs, in pure Rust with no network and no async: on disk, or through any [`Source`] that gives parts of a file.
//!
//! [`details`] and [`contents`] take a few small reads, whatever the size of the file. [`Document`] opens the whole file
//! for its text, a search and pictures of its pages. A file that is locked with a password is refused before anything
//! else of it is read ([`Error::Encrypted`]); it is never unlocked.
//!
//! With the feature `library` there is also what a library keeps of a PDF ([`describe`]) and a shelf of them ([`shelf`]), and
//! with `store` a database of each person's notes, places and reading choices ([`store`]). Notes, places, their file and
//! their Markdown are `witty-ink`'s, the same in every reader. Nothing here knows of a server: the WittyPDF module and a
//! reader app stand on it alike.

mod contents;
mod details;
mod document;
mod error;
pub mod formats;
mod head;
pub mod limits;
mod object;
mod source;

#[cfg(feature = "library")]
pub mod describe;
#[cfg(feature = "library")]
pub mod shelf;
#[cfg(feature = "store")]
pub mod store;

pub use contents::{Entry, contents};
pub use details::{Details, details};
pub use document::{Document, Hit, Picture};
pub use error::{Error, Result};
pub use source::{FileSource, MAX_READ, Source};
#[cfg(feature = "library")]
pub use witty_ink as ink;
