// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 WittyWilla and contributors

//! The objects a PDF is written in, read from bytes. Only what a file says about itself is read here (its table of
//! objects, titles, contents); drawing a page is `hayro`'s work.

use crate::limits::MAX_DEPTH;
use std::collections::BTreeMap;

/// A dictionary, by its keys without the slash.
pub(crate) type Dict = BTreeMap<String, Obj>;

/// One object.
#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) enum Obj {
    /// Nothing, or something of no use here.
    #[default]
    Null,
    /// True or false.
    Bool,
    /// A number.
    Num(f64),
    /// A string's bytes.
    Text(Vec<u8>),
    /// A name, without the slash.
    Name(String),
    /// An array.
    List(Vec<Obj>),
    /// A dictionary.
    Dict(Dict),
    /// Another object, by its number.
    Ref(u32),
}

impl Obj {
    /// A whole number of at least 0.
    pub(crate) fn whole(&self) -> Option<u64> {
        match self {
            Obj::Num(n) if *n >= 0.0 && *n < 9e15 => Some(*n as u64),
            _ => None,
        }
    }

    pub(crate) fn dict(&self) -> Option<&Dict> {
        match self {
            Obj::Dict(d) => Some(d),
            _ => None,
        }
    }

    pub(crate) fn list(&self) -> Option<&[Obj]> {
        match self {
            Obj::List(l) => Some(l),
            _ => None,
        }
    }

    pub(crate) fn name(&self) -> Option<&str> {
        match self {
            Obj::Name(n) => Some(n),
            _ => None,
        }
    }
}

/// Reads objects one after another. What can't be read, or runs past the end, is `None`.
pub(crate) struct Lexer<'a> {
    data: &'a [u8],
    /// Where the next byte is.
    pub(crate) at: usize,
}

fn blank(b: u8) -> bool {
    matches!(b, 0 | 9 | 10 | 12 | 13 | 32)
}

fn delimiter(b: u8) -> bool {
    matches!(b, b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%')
}

fn hex(b: u8) -> Option<u8> {
    (b as char).to_digit(16).map(|d| d as u8)
}

impl<'a> Lexer<'a> {
    pub(crate) fn new(data: &'a [u8], at: usize) -> Self {
        Self { data, at }
    }

    fn peek(&self) -> Option<u8> {
        self.data.get(self.at).copied()
    }

    /// Past blanks and comments.
    pub(crate) fn skip(&mut self) {
        while let Some(b) = self.peek() {
            if b == b'%' {
                while self.peek().is_some_and(|b| b != b'\n' && b != b'\r') {
                    self.at += 1;
                }
            } else if blank(b) {
                self.at += 1;
            } else {
                break;
            }
        }
    }

    /// The next run of ordinary characters.
    pub(crate) fn word(&mut self) -> &'a [u8] {
        self.skip();
        let from = self.at;
        while self.peek().is_some_and(|b| !blank(b) && !delimiter(b)) {
            self.at += 1;
        }
        &self.data[from..self.at]
    }

    /// The next word, when it is a whole number.
    pub(crate) fn number(&mut self) -> Option<u64> {
        std::str::from_utf8(self.word()).ok()?.parse().ok()
    }

    /// Whether the next word is this one; it is taken only then.
    pub(crate) fn takes(&mut self, word: &[u8]) -> bool {
        let was = self.at;
        if self.word() == word {
            return true;
        }
        self.at = was;
        false
    }

    /// The next object.
    pub(crate) fn object(&mut self) -> Option<Obj> {
        self.nested(0)
    }

    fn nested(&mut self, depth: usize) -> Option<Obj> {
        if depth > MAX_DEPTH {
            return None;
        }
        self.skip();
        match self.peek()? {
            b'/' => self.name().map(Obj::Name),
            b'(' => self.text().map(Obj::Text),
            b'[' => {
                self.at += 1;
                let mut out = vec![];
                loop {
                    self.skip();
                    if self.peek()? == b']' {
                        self.at += 1;
                        return Some(Obj::List(out));
                    }
                    out.push(self.nested(depth + 1)?);
                }
            }
            b'<' if self.data.get(self.at + 1) == Some(&b'<') => {
                self.at += 2;
                let mut out = Dict::new();
                loop {
                    self.skip();
                    match self.peek()? {
                        b'>' if *self.data.get(self.at + 1)? == b'>' => {
                            self.at += 2;
                            return Some(Obj::Dict(out));
                        }
                        b'/' => {
                            let key = self.name()?;
                            let value = self.nested(depth + 1)?;
                            out.insert(key, value);
                        }
                        _ => return None,
                    }
                }
            }
            b'<' => self.hex_text().map(Obj::Text),
            _ => self.plain(),
        }
    }

    /// The entries of the dictionary that comes next, each with where its value is written.
    pub(crate) fn entries(&mut self) -> Option<Vec<(String, std::ops::Range<usize>)>> {
        self.skip();
        if !self.data.get(self.at..)?.starts_with(b"<<") {
            return None;
        }
        self.at += 2;
        let mut out = vec![];
        loop {
            self.skip();
            match self.peek()? {
                b'/' => {
                    let key = self.name()?;
                    self.skip();
                    let from = self.at;
                    self.nested(1)?;
                    out.push((key, from..self.at));
                }
                _ => return Some(out),
            }
        }
    }

    /// A number, a reference to an object, or a word.
    fn plain(&mut self) -> Option<Obj> {
        let word = std::str::from_utf8(self.word()).ok()?;
        if word.is_empty() {
            return None;
        }
        match word {
            "true" | "false" => return Some(Obj::Bool),
            "null" => return Some(Obj::Null),
            _ => {}
        }
        if let Ok(n) = word.parse::<u32>() {
            let was = self.at;
            if self.number().is_some() && self.takes(b"R") {
                return Some(Obj::Ref(n));
            }
            self.at = was;
        }
        word.parse::<f64>().ok().filter(|n| n.is_finite()).map(Obj::Num)
    }

    fn name(&mut self) -> Option<String> {
        self.at += 1;
        let from = self.at;
        while self.peek().is_some_and(|b| !blank(b) && !delimiter(b)) {
            self.at += 1;
        }
        // A name that touches the end may go on past it.
        self.peek()?;
        let raw = &self.data[from..self.at];
        let mut out = Vec::with_capacity(raw.len());
        let mut i = 0;
        while i < raw.len() {
            match (raw[i], raw.get(i + 1).copied().and_then(hex), raw.get(i + 2).copied().and_then(hex)) {
                (b'#', Some(a), Some(b)) => {
                    out.push(a << 4 | b);
                    i += 3;
                }
                (b, ..) => {
                    out.push(b);
                    i += 1;
                }
            }
        }
        Some(String::from_utf8_lossy(&out).into_owned())
    }

    fn hex_text(&mut self) -> Option<Vec<u8>> {
        self.at += 1;
        let mut digits = vec![];
        loop {
            let b = self.peek()?;
            self.at += 1;
            if b == b'>' {
                break;
            }
            digits.extend(hex(b));
        }
        if digits.len() % 2 == 1 {
            digits.push(0);
        }
        Some(digits.chunks(2).map(|p| p[0] << 4 | p[1]).collect())
    }

    fn text(&mut self) -> Option<Vec<u8>> {
        self.at += 1;
        let (mut out, mut open) = (vec![], 1usize);
        loop {
            let b = self.peek()?;
            self.at += 1;
            match b {
                b'(' => open += 1,
                b')' => {
                    open -= 1;
                    if open == 0 {
                        return Some(out);
                    }
                }
                b'\\' => {
                    let c = self.peek()?;
                    self.at += 1;
                    match c {
                        b'n' => out.push(b'\n'),
                        b'r' => out.push(b'\r'),
                        b't' => out.push(b'\t'),
                        b'b' => out.push(8),
                        b'f' => out.push(12),
                        // The line goes on.
                        b'\r' => {
                            if self.peek()? == b'\n' {
                                self.at += 1;
                            }
                        }
                        b'\n' => {}
                        b'0'..=b'7' => {
                            let mut n = u32::from(c - b'0');
                            for _ in 0..2 {
                                match self.peek()? {
                                    d @ b'0'..=b'7' => {
                                        n = n * 8 + u32::from(d - b'0');
                                        self.at += 1;
                                    }
                                    _ => break,
                                }
                            }
                            out.push(n as u8);
                        }
                        c => out.push(c),
                    }
                    continue;
                }
                _ => {}
            }
            out.push(b);
        }
    }
}

/// The characters PDFDocEncoding has where Latin-1 has none, from 0x18 and from 0x80.
const LOW: [char; 8] = ['\u{2d8}', '\u{2c7}', '\u{2c6}', '\u{2d9}', '\u{2dd}', '\u{2db}', '\u{2da}', '\u{2dc}'];
const HIGH: [char; 33] = [
    '\u{2022}', '\u{2020}', '\u{2021}', '\u{2026}', '\u{2014}', '\u{2013}', '\u{192}', '\u{2044}', '\u{2039}', '\u{203a}', '\u{2212}',
    '\u{2030}', '\u{201e}', '\u{201c}', '\u{201d}', '\u{2018}', '\u{2019}', '\u{201a}', '\u{2122}', '\u{fb01}', '\u{fb02}', '\u{141}',
    '\u{152}', '\u{160}', '\u{178}', '\u{17d}', '\u{131}', '\u{142}', '\u{153}', '\u{161}', '\u{17e}', '\u{fffd}', '\u{20ac}',
];

/// A string of the file as words: UTF-16 or UTF-8 when it says so, and PDFDocEncoding when it doesn't.
pub(crate) fn words(raw: &[u8]) -> String {
    let wide = |rest: &[u8], big: bool| {
        let units = rest.chunks_exact(2).map(|p| if big { u16::from_be_bytes([p[0], p[1]]) } else { u16::from_le_bytes([p[0], p[1]]) });
        char::decode_utf16(units).map(|c| c.unwrap_or('\u{fffd}')).collect::<String>()
    };
    let s = match raw {
        [0xfe, 0xff, rest @ ..] => wide(rest, true),
        [0xff, 0xfe, rest @ ..] => wide(rest, false),
        [0xef, 0xbb, 0xbf, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        _ => raw
            .iter()
            .map(|&b| match b {
                0x18..=0x1f => LOW[usize::from(b) - 0x18],
                0x80..=0xa0 => HIGH[usize::from(b) - 0x80],
                b => char::from(b),
            })
            .collect(),
    };
    // Control characters, and the marks that name a language inside UTF-16 text, are not words.
    s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(s: &str) -> Option<Obj> {
        Lexer::new(s.as_bytes(), 0).object()
    }

    #[test]
    fn objects_are_read() {
        let Some(Obj::Dict(d)) = read("<< /A#20b (x\\(y\\)\\101(z)) /N -1.5 /L [1 2 0 R /Q true null <4a4B5>] >> ") else { panic!() };
        assert_eq!(d["A b"], Obj::Text(b"x(y)A(z)".to_vec()));
        assert_eq!(d["N"], Obj::Num(-1.5));
        assert_eq!(
            d["L"],
            Obj::List(vec![Obj::Num(1.0), Obj::Ref(2), Obj::Name("Q".into()), Obj::Bool, Obj::Null, Obj::Text(vec![0x4a, 0x4b, 0x50])])
        );
    }

    #[test]
    fn what_is_cut_off_or_nests_for_ever_is_refused() {
        for s in ["<< /A 1", "(abc", "[1 2", "<4a", "", "/Nam", "<< 1 2 >> "] {
            assert_eq!(read(s), None, "{s}");
        }
        assert_eq!(read(&"[".repeat(100_000)), None);
    }

    #[test]
    fn strings_become_words() {
        assert_eq!(words(b"\xfe\xff\0H\0i\x26\x03"), "Hi\u{2603}");
        assert_eq!(words("\u{feff}Caf\u{e9}".as_bytes()), "Caf\u{e9}");
        assert_eq!(words(b"a\x84b\n c\xa0"), "a\u{2014}b c\u{20ac}");
    }
}
