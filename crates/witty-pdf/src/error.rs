// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 WittyWilla and contributors

//! Errors. Each has a stable code; none carries a document's text or a path.

use std::fmt;
use std::io;

/// Why a PDF could not be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// The file is locked with a password. It is never unlocked here.
    Encrypted,
    /// The file is over a limit of this crate.
    TooBig,
    /// The bytes are not a PDF.
    NotAPdf,
    /// The file is damaged: its table of objects or a part it needs doesn't add up.
    Damaged,
    /// Reading it takes more work or time than any real file does ([`crate::limits::MAX_WORK`], [`crate::limits::MAX_TIME`]).
    TooLong,
    /// The file uses something this crate does not read (a kind of compression).
    Unsupported,
    /// No such page.
    NotFound,
    /// The source failed to read; only the kind of failure is kept.
    Io(io::ErrorKind),
}

impl Error {
    /// A stable, lower-case code for logs and answers: `encrypted`, `too_big`, `not_a_pdf`, `damaged`, `too_long`,
    /// `unsupported`, `not_found`, `io`.
    pub fn code(&self) -> &'static str {
        match self {
            Error::Encrypted => "encrypted",
            Error::TooBig => "too_big",
            Error::NotAPdf => "not_a_pdf",
            Error::Damaged => "damaged",
            Error::TooLong => "too_long",
            Error::Unsupported => "unsupported",
            Error::NotFound => "not_found",
            Error::Io(_) => "io",
        }
    }

    /// True for a file's own lock (a password), which is the file's, not a fault.
    pub fn is_locked(&self) -> bool {
        matches!(self, Error::Encrypted)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Error::Encrypted => "this file is protected by a password, so it can't be opened here",
            Error::TooBig => "this file is too large to open",
            Error::NotAPdf => "this isn't a PDF",
            Error::Damaged => "this file is damaged",
            Error::TooLong => "this file takes too long to read, so it was given up; it may be damaged",
            Error::Unsupported => "this file uses something that isn't supported",
            Error::NotFound => "no such page in this file",
            Error::Io(_) => "the file could not be read",
        })
    }
}

impl std::error::Error for Error {}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Error::Io(e.kind())
    }
}

/// The result of this crate.
pub type Result<T> = std::result::Result<T, Error>;
