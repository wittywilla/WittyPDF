// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 WittyWilla and contributors

//! The table of objects of a PDF, and its objects one at a time, from ranged reads: a file of any size gives its title and
//! contents without being read whole.

use crate::error::{Error, Result};
use crate::limits::{MAX_OBJECT, MAX_OBJECTS, MAX_REBUILD, MAX_STREAM, MAX_TABLE, MAX_TABLES};
use crate::object::{Dict, Lexer, Obj};
use crate::source::{Source, read_all, read_range};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

/// Where an object is.
#[derive(Debug, Clone, Copy)]
enum Where {
    /// Its first byte in the file.
    At(u64),
    /// Packed into the stream of that number.
    In(u32),
    /// Taken out of the file.
    Gone,
}

/// The objects packed into one stream, by their numbers.
type Packed = Rc<(Vec<u8>, HashMap<u32, usize>)>;

/// How many streams of packed objects are kept unpacked.
const KEPT: usize = 4;

/// A PDF's table of objects.
pub(crate) struct Head<'s> {
    src: &'s dyn Source,
    table: HashMap<u32, Where>,
    /// Root, Info and the like: the newest of each.
    trailer: Dict,
    /// Bytes before the file's own beginning, which its offsets don't count.
    base: u64,
    packed: RefCell<Vec<(u32, Packed)>>,
}

/// Something of the file and where it ends, read with as many bytes as it takes.
fn grow<T>(src: &dyn Source, at: u64, most: usize, read: impl Fn(&[u8]) -> Option<(T, usize)>) -> Result<Option<(T, u64)>> {
    let left = src.len().saturating_sub(at);
    let mut want = 4096usize;
    loop {
        let len = want.min(most).min(usize::try_from(left).unwrap_or(usize::MAX));
        let bytes = read_range(src, at, len)?;
        let whole = len as u64 == left;
        // What touches the end of what was read may go on past it.
        if let Some((v, end)) = read(&bytes)
            && (end < len || whole)
        {
            return Ok(Some((v, at + end as u64)));
        }
        if whole || len >= most {
            return Ok(None);
        }
        want *= 8;
    }
}

impl<'s> Head<'s> {
    /// Reads the table. A file locked with a password is [`Error::Encrypted`]; nothing of it is read.
    pub(crate) fn read(src: &'s dyn Source) -> Result<Self> {
        let first = read_range(src, 0, src.len().min(1024) as usize)?;
        let base = first.windows(5).position(|w| w == b"%PDF-").ok_or(Error::NotAPdf)? as u64;
        let mut head = Self { src, table: HashMap::new(), trailer: Dict::new(), base, packed: RefCell::default() };
        let sound = match head.tables() {
            Err(e @ (Error::Io(_) | Error::Encrypted)) => return Err(e),
            r => r.is_ok() && head.root().is_some(),
        };
        if !sound {
            head.rebuild()?;
        }
        head.unlocked()?;
        Ok(head)
    }

    fn unlocked(&self) -> Result<()> {
        if self.trailer.get("Encrypt").is_some_and(|e| *e != Obj::Null) { Err(Error::Encrypted) } else { Ok(()) }
    }

    /// The tables, from the newest back to the first.
    fn tables(&mut self) -> Result<()> {
        let len = self.src.len();
        let tail = len.min(2048);
        let end = read_range(self.src, len - tail, tail as usize)?;
        let at = end.windows(9).rposition(|w| w == b"startxref").ok_or(Error::Damaged)?;
        let start = Lexer::new(&end, at + 9).number().ok_or(Error::Damaged)?;
        let (mut next, mut read) = (vec![start], HashSet::new());
        while let Some(at) = next.pop() {
            if !read.insert(at) {
                continue;
            }
            if read.len() > MAX_TABLES {
                return Err(Error::Damaged);
            }
            let trailer = self.one_table(at + self.base)?;
            // The older table is read after the hybrid one that belongs to this.
            for key in ["Prev", "XRefStm"] {
                next.extend(trailer.get(key).and_then(Obj::whole));
            }
            for (k, v) in trailer {
                self.trailer.entry(k).or_insert(v);
            }
            self.unlocked()?;
        }
        Ok(())
    }

    fn put(&mut self, number: u64, place: Where) -> Result<()> {
        if self.table.len() >= MAX_OBJECTS {
            return Err(Error::TooBig);
        }
        if let Ok(n) = u32::try_from(number) {
            // The newest table is read first, and what it says stands.
            self.table.entry(n).or_insert(place);
        }
        Ok(())
    }

    /// One table, written out or packed into a stream, and its trailer.
    fn one_table(&mut self, at: u64) -> Result<Dict> {
        if at >= self.src.len() {
            return Err(Error::Damaged);
        }
        let plain = grow(self.src, at, MAX_TABLE, |bytes| {
            let mut l = Lexer::new(bytes, 0);
            if !l.takes(b"xref") {
                // Not one of these: nothing more to read for it.
                return Some((None, 0));
            }
            let mut found = vec![];
            while !l.takes(b"trailer") {
                let (first, count) = (l.number()?, l.number()?);
                for i in 0..count {
                    let (offset, _) = (l.number()?, l.number()?);
                    let place = match l.word() {
                        b"n" => Where::At(offset),
                        b"f" => Where::Gone,
                        _ => return None,
                    };
                    if found.len() > MAX_OBJECTS {
                        return None;
                    }
                    found.push((first + i, place));
                }
            }
            let Obj::Dict(d) = l.object()? else { return None };
            Some((Some((found, d)), l.at))
        })?;
        match plain {
            Some((Some((found, trailer)), _)) => {
                for (n, place) in found {
                    let place = if let Where::At(o) = place { Where::At(o + self.base) } else { place };
                    self.put(n, place)?;
                }
                Ok(trailer)
            }
            Some((None, _)) => self.packed_table(at),
            None => Err(Error::Damaged),
        }
    }

    fn packed_table(&mut self, at: u64) -> Result<Dict> {
        let (dict, data) = self.object_at(at, None)?.ok_or(Error::Damaged)?;
        let Obj::Dict(d) = dict else { return Err(Error::Damaged) };
        let data = self.unpack(&d, data.ok_or(Error::Damaged)?, MAX_STREAM)?;
        let w: Vec<usize> = d.get("W").and_then(Obj::list).ok_or(Error::Damaged)?.iter().map(|n| n.whole().unwrap_or(0) as usize).collect();
        let [a, b, c] = w[..] else { return Err(Error::Damaged) };
        if a > 8 || b > 8 || c > 8 || a + b + c == 0 {
            return Err(Error::Damaged);
        }
        let size = d.get("Size").and_then(Obj::whole).unwrap_or(0);
        let index: Vec<u64> = match d.get("Index").and_then(Obj::list) {
            Some(l) => l.iter().filter_map(Obj::whole).collect(),
            None => vec![0, size],
        };
        let mut rows = data.chunks_exact(a + b + c);
        let big = |bytes: &[u8]| bytes.iter().fold(0u64, |n, b| n << 8 | u64::from(*b));
        for run in index.chunks_exact(2) {
            for i in 0..run[1] {
                let Some(row) = rows.next() else { break };
                // With no kind written, it is an object of the file.
                let kind = if a == 0 { 1 } else { big(&row[..a]) };
                let second = big(&row[a..a + b]);
                let place = match kind {
                    1 => Where::At(second.saturating_add(self.base)),
                    2 => Where::In(u32::try_from(second).map_err(|_| Error::Damaged)?),
                    _ => Where::Gone,
                };
                self.put(run[0].saturating_add(i), place)?;
            }
        }
        Ok(d)
    }

    /// The object that begins at `at`, and where its stream's bytes begin when it has one. With a number, only that
    /// object.
    fn object_at(&self, at: u64, number: Option<u32>) -> Result<Option<(Obj, Option<u64>)>> {
        if at >= self.src.len() {
            return Ok(None);
        }
        let got = grow(self.src, at, MAX_OBJECT, |bytes| {
            let mut l = Lexer::new(bytes, 0);
            let n = l.number()?;
            l.number()?;
            if !l.takes(b"obj") {
                return None;
            }
            let o = l.object()?;
            let stream = l.takes(b"stream").then(|| {
                match (bytes.get(l.at), bytes.get(l.at + 1)) {
                    (Some(b'\r'), Some(b'\n')) => l.at += 2,
                    (Some(b'\r' | b'\n'), _) => l.at += 1,
                    _ => {}
                }
                l.at as u64
            });
            Some(((n, o, stream), l.at))
        })?;
        let Some(((n, o, stream), _)) = got else { return Ok(None) };
        if number.is_some_and(|want| u64::from(want) != n) {
            return Ok(None);
        }
        Ok(Some((o, stream.map(|s| at + s))))
    }

    /// A stream's bytes, unpacked, at most `most` of them.
    fn unpack(&self, d: &Dict, at: u64, most: usize) -> Result<Vec<u8>> {
        let len = match d.get("Length") {
            Some(Obj::Ref(n)) => match self.at_top(*n)? {
                Some((Obj::Num(n), _)) if n >= 0.0 => n as u64,
                _ => return Err(Error::Damaged),
            },
            Some(o) => o.whole().ok_or(Error::Damaged)?,
            None => return Err(Error::Damaged),
        };
        if len > most as u64 {
            return Err(Error::TooBig);
        }
        let raw = read_range(self.src, at, len as usize)?;
        let filters: Vec<&str> = match d.get("Filter") {
            None | Some(Obj::Null) => vec![],
            Some(Obj::Name(n)) => vec![n],
            Some(Obj::List(l)) => l.iter().filter_map(Obj::name).collect(),
            _ => return Err(Error::Unsupported),
        };
        match filters[..] {
            [] => Ok(raw),
            ["FlateDecode" | "Fl"] => {
                let out = match miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(&raw, most) {
                    Ok(v) => v,
                    // A stream cut short still has what came before.
                    Err(e) if !e.output.is_empty() && e.output.len() < most => e.output,
                    Err(e) if e.output.len() >= most => return Err(Error::TooBig),
                    Err(_) => return Err(Error::Damaged),
                };
                let parms = match d.get("DecodeParms") {
                    Some(Obj::List(l)) => l.first().and_then(Obj::dict),
                    Some(o) => o.dict(),
                    None => None,
                };
                let ask = |key: &str, usual: u64| parms.and_then(|p| p.get(key)).and_then(Obj::whole).unwrap_or(usual);
                match ask("Predictor", 1) {
                    0 | 1 => Ok(out),
                    10..=15 => rows(&out, ask("Columns", 1), ask("Colors", 1), ask("BitsPerComponent", 8)),
                    _ => Err(Error::Unsupported),
                }
            }
            _ => Err(Error::Unsupported),
        }
    }

    /// An object that stands in the file itself, not in a stream.
    fn at_top(&self, number: u32) -> Result<Option<(Obj, Option<u64>)>> {
        match self.table.get(&number) {
            Some(Where::At(at)) => self.object_at(*at, Some(number)),
            _ => Ok(None),
        }
    }

    fn packed(&self, stream: u32) -> Result<Packed> {
        if let Some((_, p)) = self.packed.borrow().iter().find(|(n, _)| *n == stream) {
            return Ok(p.clone());
        }
        let Some((Obj::Dict(d), Some(at))) = self.at_top(stream)? else { return Err(Error::Damaged) };
        let data = self.unpack(&d, at, MAX_STREAM)?;
        let (count, first) = (d.get("N").and_then(Obj::whole), d.get("First").and_then(Obj::whole));
        let (Some(count), Some(first)) = (count, first) else { return Err(Error::Damaged) };
        let mut l = Lexer::new(&data, 0);
        let mut found = HashMap::new();
        for _ in 0..count.min(MAX_OBJECTS as u64) {
            let (Some(n), Some(at)) = (l.number(), l.number()) else { break };
            if let (Ok(n), Ok(at)) = (u32::try_from(n), usize::try_from(first.saturating_add(at))) {
                found.insert(n, at);
            }
        }
        let p: Packed = Rc::new((data, found));
        let mut kept = self.packed.borrow_mut();
        if kept.len() >= KEPT {
            kept.remove(0);
        }
        kept.push((stream, p.clone()));
        Ok(p)
    }

    /// An object by its number: nothing for one that isn't there or can't be read.
    fn get(&self, number: u32) -> Result<(Obj, Option<u64>)> {
        let got = match self.table.get(&number) {
            Some(Where::At(at)) => self.object_at(*at, Some(number))?,
            Some(Where::In(stream)) => match self.packed(*stream) {
                Ok(p) => p.1.get(&number).and_then(|at| {
                    // The last object has nothing after it: a blank ends it.
                    let mut l = Lexer::new(&p.0, *at);
                    l.object().or_else(|| {
                        let mut with = p.0.get(*at..)?.to_vec();
                        with.push(b' ');
                        Lexer::new(&with, 0).object()
                    })
                }),
                Err(e @ Error::Io(_)) => return Err(e),
                Err(_) => None,
            }
            .map(|o| (o, None)),
            _ => None,
        };
        Ok(got.unwrap_or_default())
    }

    /// What an object is, through the references that lead to it.
    pub(crate) fn follow(&self, o: &Obj) -> Result<Obj> {
        let mut o = o.clone();
        for _ in 0..16 {
            match o {
                Obj::Ref(n) => o = self.get(n)?.0,
                o => return Ok(o),
            }
        }
        Ok(Obj::Null)
    }

    /// A value of a dictionary, through its references.
    pub(crate) fn value(&self, d: &Dict, key: &str) -> Result<Obj> {
        d.get(key).map_or(Ok(Obj::Null), |o| self.follow(o))
    }

    /// A dictionary of a dictionary; empty when there is none.
    pub(crate) fn dict(&self, d: &Dict, key: &str) -> Result<Dict> {
        Ok(match self.value(d, key)? {
            Obj::Dict(d) => d,
            _ => Dict::new(),
        })
    }

    /// The bytes of the stream a dictionary names.
    pub(crate) fn stream(&self, d: &Dict, key: &str, most: usize) -> Result<Vec<u8>> {
        let Some(Obj::Ref(n)) = d.get(key) else { return Err(Error::NotFound) };
        match self.at_top(*n)? {
            Some((Obj::Dict(d), Some(at))) => self.unpack(&d, at, most),
            _ => Err(Error::Damaged),
        }
    }

    /// The document's catalogue.
    pub(crate) fn root(&self) -> Option<Dict> {
        self.dict(&self.trailer, "Root").ok().filter(|r| r.contains_key("Pages"))
    }

    /// What the file says of itself.
    pub(crate) fn info(&self) -> Result<Dict> {
        self.dict(&self.trailer, "Info")
    }

    /// A file whose table is damaged, with the table made again from the objects in it. Read whole, so only up to
    /// [`MAX_REBUILD`].
    fn rebuild(&mut self) -> Result<()> {
        if self.src.len() > MAX_REBUILD {
            return Err(Error::Damaged);
        }
        let all = read_all(self.src, MAX_REBUILD)?;
        self.table.clear();
        self.packed.borrow_mut().clear();
        self.trailer.clear();
        let mut streams = vec![];
        let mut root = None;
        let mut from = 0;
        while let Some(i) = find(&all, b"obj", from) {
            from = i + 3;
            let Some((number, at)) = header(&all, i) else { continue };
            if self.table.len() >= MAX_OBJECTS {
                return Err(Error::TooBig);
            }
            // The one written last stands.
            self.table.insert(number, Where::At(at as u64));
            let Some(Obj::Dict(d)) = Lexer::new(&all, i + 3).object() else { continue };
            match d.get("Type").and_then(Obj::name) {
                Some("ObjStm") => streams.push(number),
                Some("Catalog") => root = Some(number),
                Some("XRef") => self.keep(d),
                _ => {}
            }
        }
        from = 0;
        while let Some(i) = find(&all, b"trailer", from) {
            from = i + 7;
            if let Some(Obj::Dict(d)) = Lexer::new(&all, from).object() {
                self.keep(d);
            }
        }
        self.unlocked()?;
        for s in streams {
            let Ok(p) = self.packed(s) else { continue };
            for n in p.1.keys() {
                self.put(u64::from(*n), Where::In(s))?;
            }
        }
        if self.root().is_none() {
            let number = root.or_else(|| {
                let mut all: Vec<u32> = self.table.keys().copied().collect();
                all.sort_unstable();
                let is =
                    |n: &u32| self.get(*n).is_ok_and(|(o, _)| o.dict().and_then(|d| d.get("Type")).and_then(Obj::name) == Some("Catalog"));
                all.into_iter().rev().find(is)
            });
            self.trailer.insert("Root".into(), Obj::Ref(number.ok_or(Error::Damaged)?));
        }
        self.root().map(drop).ok_or(Error::Damaged)
    }

    /// Lays a later trailer over an earlier one.
    fn keep(&mut self, d: Dict) {
        for key in ["Root", "Info", "Encrypt"] {
            if let Some(v) = d.get(key) {
                self.trailer.insert(key.to_owned(), v.clone());
            }
        }
    }
}

fn find(all: &[u8], what: &[u8], from: usize) -> Option<usize> {
    all.get(from..)?.windows(what.len()).position(|w| w == what).map(|i| from + i)
}

/// The object whose "obj" is at `i`: its number, and where it begins ("12 0 obj").
fn header(all: &[u8], i: usize) -> Option<(u32, usize)> {
    let back = |mut end: usize, digits: bool| {
        let was = end;
        while end > 0 && (if digits { all[end - 1].is_ascii_digit() } else { matches!(all[end - 1], b' ' | b'\r' | b'\n' | b'\t') }) {
            end -= 1;
        }
        (end < was).then_some(end)
    };
    let generation = back(back(i, false)?, true)?;
    let end = back(generation, false)?;
    let at = back(end, true)?;
    Some((std::str::from_utf8(&all[at..end]).ok()?.parse().ok()?, at))
}

/// Undoes PNG's way of writing rows as differences.
fn rows(data: &[u8], columns: u64, colours: u64, bits: u64) -> Result<Vec<u8>> {
    if columns == 0 || columns > 1 << 20 || !(1..=32).contains(&colours) || !matches!(bits, 1 | 2 | 4 | 8 | 16) {
        return Err(Error::Damaged);
    }
    let step = ((colours * bits).div_ceil(8)) as usize;
    let wide = ((columns * colours * bits).div_ceil(8)) as usize;
    let mut out: Vec<u8> = Vec::with_capacity(data.len());
    let mut above = vec![0u8; wide];
    for row in data.chunks(wide + 1) {
        let mut line = vec![0u8; wide];
        line[..row.len() - 1].copy_from_slice(&row[1..]);
        for i in 0..wide {
            let left = if i >= step { line[i - step] } else { 0 };
            let up = above[i];
            let corner = if i >= step { above[i - step] } else { 0 };
            let guess = match row[0] {
                0 => 0,
                1 => left,
                2 => up,
                3 => ((u16::from(left) + u16::from(up)) / 2) as u8,
                4 => {
                    let p = i16::from(left) + i16::from(up) - i16::from(corner);
                    let (a, b, c) = ((p - i16::from(left)).abs(), (p - i16::from(up)).abs(), (p - i16::from(corner)).abs());
                    if a <= b && a <= c {
                        left
                    } else if b <= c {
                        up
                    } else {
                        corner
                    }
                }
                _ => return Err(Error::Damaged),
            };
            line[i] = line[i].wrapping_add(guess);
        }
        out.extend_from_slice(&line);
        above = line;
    }
    Ok(out)
}
