// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 WittyWilla and contributors

//! Drawing pages and reading their words in a program of their own, over one stream of bytes there and one back.
//!
//! What draws a page unpacks its pictures and letters, which a made-up file can make take for ever or all memory there is. So
//! the program that has the document takes the page out of it ([`crate::Document::excerpt`]) and gives only that to another
//! one, which has no file, no network and no permission, and which can be ended at any moment. The other one runs [`serve`]
//! until its input ends. Each side takes nothing the other says on trust: every length has a limit.
//!
//! A job is a byte for its kind, a number, the length of the page and the page; numbers are 32 bits, the smallest byte first.
//! An answer is a byte (0: done, else which [`Error`]), a length and what was asked for.

use crate::document::{self, Size, Word};
use crate::error::{Error, Result};
use crate::limits::{MAX_PAGE, MAX_PAGE_TEXT, MAX_WORDS};
use std::io::{self, Read, Write};
use std::sync::Arc;

/// The most an answer may be, in bytes.
pub const MAX_ANSWER: usize = 16 << 20;

/// What to do with a page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Job {
    /// A JPEG of this size.
    Picture(Size),
    /// A JPEG of at most so many bytes, to stand for the document.
    Cover(u32),
    /// Its words ([`Said::read`]).
    Words,
}

impl Job {
    /// Whether the page is needed with its pictures.
    pub fn pictures(self) -> bool {
        self != Job::Words
    }

    /// What goes before the page of `len` bytes.
    pub fn head(self, len: usize) -> [u8; 9] {
        let (kind, n) = match self {
            Job::Picture(Size::Across(n)) => (1, n),
            Job::Picture(Size::Side(n)) => (2, n),
            Job::Cover(n) => (3, n),
            Job::Words => (4, 0),
        };
        let mut out = [kind; 9];
        out[1..5].copy_from_slice(&n.to_le_bytes());
        out[5..].copy_from_slice(&u32::try_from(len).unwrap_or(u32::MAX).to_le_bytes());
        out
    }

    fn read(head: [u8; 9]) -> Option<(Self, usize)> {
        let n = u32::from_le_bytes([head[1], head[2], head[3], head[4]]);
        let len = u32::from_le_bytes([head[5], head[6], head[7], head[8]]);
        let job = match head[0] {
            1 => Job::Picture(Size::Across(n)),
            2 => Job::Picture(Size::Side(n)),
            3 => Job::Cover(n),
            4 => Job::Words,
            _ => return None,
        };
        // The page itself and the little that is written around it.
        (u64::from(len) <= MAX_PAGE * 2).then_some((job, len as usize))
    }

    /// Does it, here.
    pub fn run(self, page: Vec<u8>) -> Result<Vec<u8>> {
        let out = match self {
            Job::Picture(size) => document::drawn(&Arc::new(page), size)?.jpeg()?,
            Job::Cover(most) => document::cover(page, most as usize)?,
            Job::Words => {
                let w = document::said(page)?;
                Said { text: w.text, words: w.words }.write()
            }
        };
        if out.len() > MAX_ANSWER { Err(Error::TooBig) } else { Ok(out) }
    }
}

/// What can go wrong with a page, as an answer says it.
const WRONG: [Error; 5] = [Error::Damaged, Error::TooBig, Error::Unsupported, Error::TooLong, Error::Encrypted];

/// What an answer says before what was asked for: how much of that follows.
pub fn answered(head: [u8; 5]) -> Result<usize> {
    let len = u32::from_le_bytes([head[1], head[2], head[3], head[4]]) as usize;
    match head[0] {
        0 if len <= MAX_ANSWER => Ok(len),
        n => Err(WRONG.get(usize::from(n).wrapping_sub(1)).cloned().unwrap_or(Error::Damaged)),
    }
}

/// Does job after job until there are no more, or something came that isn't one. `begun` hears when one begins and when it is
/// done, for a program that ends itself when one takes too long.
pub fn serve(mut from: impl Read, mut to: impl Write, begun: impl Fn(bool)) -> io::Result<()> {
    loop {
        let mut head = [0; 9];
        match from.read_exact(&mut head) {
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(()),
            r => r?,
        }
        let (job, len) = Job::read(head).ok_or(io::ErrorKind::InvalidData)?;
        let mut page = vec![0; len];
        from.read_exact(&mut page)?;
        begun(true);
        let done = job.run(page);
        begun(false);
        let (kind, body) = match done {
            Ok(body) => (0, body),
            Err(e) => (WRONG.iter().position(|w| *w == e).unwrap_or(0) as u8 + 1, vec![]),
        };
        to.write_all(&[kind])?;
        to.write_all(&(body.len() as u32).to_le_bytes())?;
        to.write_all(&body)?;
        to.flush()?;
    }
}

/// The words of a page.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Said {
    /// All of them, line by line.
    pub text: String,
    /// Each, with where it is.
    pub words: Vec<Word>,
}

impl Said {
    fn write(&self) -> Vec<u8> {
        let mut out = vec![];
        let put = |out: &mut Vec<u8>, s: &str| {
            out.extend((s.len() as u32).to_le_bytes());
            out.extend(s.bytes());
        };
        put(&mut out, &self.text);
        for w in &self.words {
            [w.x, w.y, w.width, w.height].iter().for_each(|n| out.extend(n.to_le_bytes()));
            put(&mut out, &w.text);
        }
        out
    }

    /// Reads the answer of [`Job::Words`].
    pub fn read(mut from: &[u8]) -> Result<Self> {
        fn four(from: &mut &[u8]) -> Result<[u8; 4]> {
            let (a, rest) = from.split_first_chunk().ok_or(Error::Damaged)?;
            *from = rest;
            Ok(*a)
        }
        fn text(from: &mut &[u8]) -> Result<String> {
            let len = u32::from_le_bytes(four(from)?) as usize;
            let (s, rest) = from.split_at_checked(len).ok_or(Error::Damaged)?;
            *from = rest;
            String::from_utf8(s.to_vec()).map_err(|_| Error::Damaged)
        }
        let mut out = Self { text: text(&mut from)?, words: vec![] };
        // A blank or a new line goes with each letter at most.
        if out.text.len() > MAX_PAGE_TEXT * 2 {
            return Err(Error::TooBig);
        }
        while !from.is_empty() {
            let mut at = [0.0; 4];
            for n in &mut at {
                *n = f32::from_le_bytes(four(&mut from)?);
            }
            if out.words.len() >= MAX_WORDS || !at.iter().all(|n| n.is_finite()) {
                return Err(Error::Damaged);
            }
            let [x, y, width, height] = at;
            out.words.push(Word { text: text(&mut from)?, x, y, width, height });
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_come_back_as_they_went() {
        let one = |text: &str, x| Word { text: text.into(), x, y: 2.0, width: 3.5, height: 4.0 };
        let said = Said { text: "low tide".into(), words: vec![one("low", 1.0), one("tide", 9.0)] };
        let there = said.write();
        assert_eq!(Said::read(&there).unwrap(), said);
        for cut in [0, 3, 11, 13, there.len() - 1] {
            assert!(Said::read(&there[..cut]).is_err(), "{cut}");
        }
        let nowhere = Said { text: String::new(), words: vec![one("a", f32::NAN)] }.write();
        assert_eq!(Said::read(&nowhere), Err(Error::Damaged));
        assert!(Said::read(&[0xff; 40]).is_err());
    }

    #[test]
    fn what_is_no_page_is_answered_and_the_next_is_still_done() {
        let mut jobs = vec![];
        for page in [&b"no page"[..], b""] {
            jobs.extend(Job::Words.head(page.len()));
            jobs.extend(page);
        }
        let mut out = vec![];
        serve(&jobs[..], &mut out, |_| {}).unwrap();
        assert_eq!(out, [1, 0, 0, 0, 0, 1, 0, 0, 0, 0]);
        assert_eq!(answered([1, 0, 0, 0, 0]), Err(Error::Damaged));
        assert_eq!(answered([0, 0xff, 0xff, 0xff, 0xff]), Err(Error::Damaged), "longer than an answer is");
        assert!(serve(&[9; 9][..], &mut out, |_| {}).is_err(), "no such job");
        assert!(serve(&Job::Words.head(usize::MAX)[..], &mut out, |_| {}).is_err(), "a page larger than one is");
    }
}
