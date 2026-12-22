// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 WittyWilla and contributors

//! The table of objects of a PDF, and its objects one at a time, from ranged reads: a file of any size gives its title and
//! contents without being read whole.

use crate::error::{Error, Result};
use crate::limits::{MAX_OBJECT, MAX_OBJECTS, MAX_REBUILD, MAX_STREAM, MAX_TABLE, MAX_TABLES, MAX_TIME, MAX_WORK};
use crate::object::{Dict, Lexer, Obj};
use crate::source::{Source, read_all, read_range};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::rc::Rc;
use std::time::Instant;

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

/// An object as the file has it, byte for byte.
pub(crate) struct Raw {
    /// Its generation: a number a reference repeats.
    pub(crate) generation: u16,
    /// What it is.
    pub(crate) is: Obj,
    /// How it is written, up to its stream.
    pub(crate) written: Vec<u8>,
    /// Where its stream's bytes are, and how many there are.
    pub(crate) stream: Option<(u64, u64)>,
}

/// How many streams of packed objects are kept unpacked.
const KEPT: usize = 4;

/// What one piece of work may still do.
struct Budget {
    left: Cell<u64>,
    until: Cell<Instant>,
}

impl Budget {
    fn new() -> Self {
        Self { left: Cell::new(MAX_WORK), until: Cell::new(Instant::now() + MAX_TIME) }
    }

    /// Takes `n` bytes of work, and a little for the step itself.
    fn take(&self, n: u64) -> Result<()> {
        let left = self.left.get().saturating_sub(n.saturating_add(64));
        self.left.set(left);
        if left == 0 || Instant::now() > self.until.get() {
            // Spent for good: whatever is tried next with it ends at once.
            self.left.set(0);
            return Err(Error::TooLong);
        }
        Ok(())
    }
}

/// A PDF's table of objects.
pub(crate) struct Head<'s> {
    src: &'s dyn Source,
    table: HashMap<u32, Where>,
    /// Root, Info and the like: the newest of each.
    trailer: Dict,
    /// Bytes before the file's own beginning, which its offsets don't count.
    base: u64,
    packed: RefCell<Vec<(u32, Packed)>>,
    budget: Budget,
}

/// Something of the file and where it ends, read with as many bytes as it takes.
fn grow<T>(
    src: &dyn Source,
    budget: &Budget,
    at: u64,
    most: usize,
    read: impl Fn(&[u8]) -> Option<(T, usize)>,
) -> Result<Option<(T, u64)>> {
    let left = src.len().saturating_sub(at);
    let mut want = 4096usize;
    loop {
        let len = want.min(most).min(usize::try_from(left).unwrap_or(usize::MAX));
        budget.take(len as u64)?;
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
        let mut head = Self { src, table: HashMap::new(), trailer: Dict::new(), base, packed: RefCell::default(), budget: Budget::new() };
        let sound = match head.tables() {
            Err(e @ (Error::Io(_) | Error::Encrypted | Error::TooLong)) => return Err(e),
            r => r.is_ok() && head.root().is_some(),
        };
        if !sound {
            head.rebuild()?;
        }
        head.unlocked()?;
        head.in_time()?;
        Ok(head)
    }

    /// Whether the work so far was within what it may be. Much of what can't be read is left out and the rest goes on; that must
    /// not hide that everything after some point was left out.
    pub(crate) fn in_time(&self) -> Result<()> {
        if self.budget.left.get() == 0 { Err(Error::TooLong) } else { Ok(()) }
    }

    /// Another piece of work begins.
    pub(crate) fn begin(&self) {
        self.budget.left.set(MAX_WORK);
        self.budget.until.set(Instant::now() + MAX_TIME);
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
        let plain = grow(self.src, &self.budget, at, MAX_TABLE, |bytes| {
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
        let got = grow(self.src, &self.budget, at, MAX_OBJECT, |bytes| {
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

    /// How long a stream says it is.
    fn length(&self, d: &Dict) -> Result<u64> {
        Ok(match d.get("Length") {
            Some(Obj::Ref(n)) => match self.at_top(*n)? {
                Some((Obj::Num(n), _)) if n >= 0.0 => n as u64,
                _ => return Err(Error::Damaged),
            },
            Some(o) => o.whole().ok_or(Error::Damaged)?,
            None => return Err(Error::Damaged),
        })
    }

    /// A stream's bytes, unpacked, at most `most` of them.
    fn unpack(&self, d: &Dict, at: u64, most: usize) -> Result<Vec<u8>> {
        let len = self.length(d)?;
        if len > most as u64 {
            return Err(Error::TooBig);
        }
        self.budget.take(len)?;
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
                self.budget.take(out.len() as u64)?;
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

    /// Bytes of the file, as they are.
    pub(crate) fn bytes(&self, at: u64, len: u64) -> Result<Vec<u8>> {
        self.budget.take(len)?;
        read_range(self.src, at, usize::try_from(len).map_err(|_| Error::TooBig)?)
    }

    /// Whether the file has an object of this number.
    pub(crate) fn has(&self, number: u32) -> bool {
        self.table.contains_key(&number)
    }

    /// The number of the document's catalogue.
    pub(crate) fn root_number(&self) -> Option<u32> {
        if let Some(Obj::Ref(n)) = self.trailer.get("Root") { Some(*n) } else { None }
    }

    /// An object as it is written, to be put in another file: none for one that isn't there or can't be read. A stream longer
    /// than `most` is [`Error::TooBig`]; its bytes are not read.
    pub(crate) fn raw(&self, number: u32, most: u64) -> Result<Option<Raw>> {
        let at = match self.table.get(&number) {
            Some(Where::At(at)) if *at < self.src.len() => *at,
            Some(Where::In(stream)) => {
                let p = match self.packed(*stream) {
                    Ok(p) => p,
                    Err(e @ (Error::Io(_) | Error::TooLong)) => return Err(e),
                    Err(_) => return Ok(None),
                };
                let Some(at) = p.1.get(&number) else { return Ok(None) };
                return Ok(self.unpacked(&p.0, *at)?.map(|(is, written)| Raw { generation: 0, is, written, stream: None }));
            }
            _ => return Ok(None),
        };
        let got = grow(self.src, &self.budget, at, MAX_OBJECT, |bytes| {
            let mut l = Lexer::new(bytes, 0);
            let (n, generation) = (l.number()?, l.number()?);
            if !l.takes(b"obj") {
                return None;
            }
            let from = l.at;
            let is = l.object()?;
            let written = bytes[from..l.at].to_vec();
            let stream = l.takes(b"stream").then(|| {
                match (bytes.get(l.at), bytes.get(l.at + 1)) {
                    (Some(b'\r'), Some(b'\n')) => l.at += 2,
                    (Some(b'\r' | b'\n'), _) => l.at += 1,
                    _ => {}
                }
                l.at as u64
            });
            Some(((n, generation, is, written, stream), l.at))
        })?;
        let Some(((n, generation, is, written, stream), _)) = got else { return Ok(None) };
        if n != u64::from(number) {
            return Ok(None);
        }
        let stream = match (stream, &is) {
            (Some(s), Obj::Dict(d)) => Some((at + s, self.stream_length(d, at + s, most)?)),
            _ => None,
        };
        Ok(Some(Raw { generation: u16::try_from(generation).unwrap_or(0), is, written, stream }))
    }

    /// How long the stream at `at` is: what it says, when its end is there, and up to its end when it isn't.
    fn stream_length(&self, d: &Dict, at: u64, most: u64) -> Result<u64> {
        const END: &[u8] = b"endstream";
        let left = self.src.len().saturating_sub(at);
        match self.length(d) {
            Err(e @ (Error::Io(_) | Error::TooLong)) => return Err(e),
            Ok(n) if n <= left => {
                let after = self.bytes(at + n, (left - n).min(32))?;
                if Lexer::new(&after, 0).word().starts_with(END) {
                    return if n > most { Err(Error::TooBig) } else { Ok(n) };
                }
            }
            _ => {}
        }
        let mut from = 0;
        while from < left && from <= most {
            // A part goes on into the next, for an end that is on both sides of it.
            let part = self.bytes(at + from, (left - from).min((1 << 20) + END.len() as u64))?;
            if let Some(i) = find(&part, END, 0) {
                return Ok(from + i as u64);
            }
            from += 1 << 20;
        }
        Err(if from > most { Error::TooBig } else { Error::Damaged })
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

    /// An object in an unpacked stream, and how it is written.
    fn unpacked(&self, data: &[u8], at: usize) -> Result<Option<(Obj, Vec<u8>)>> {
        let Some(rest) = data.get(at..) else { return Ok(None) };
        let rest = &rest[..rest.len().min(MAX_OBJECT)];
        let mut l = Lexer::new(rest, 0);
        let o = l.object();
        self.budget.take(l.at as u64)?;
        if let Some(o) = o {
            return Ok(Some((o, rest[..l.at].to_vec())));
        }
        if at + rest.len() < data.len() || l.at < rest.len() {
            return Ok(None);
        }
        // The last object has nothing after it: a blank ends it.
        let mut written = rest.to_vec();
        written.push(b' ');
        self.budget.take(written.len() as u64)?;
        Ok(Lexer::new(&written, 0).object().map(|o| (o, written)))
    }

    /// An object by its number: nothing for one that isn't there or can't be read.
    fn get(&self, number: u32) -> Result<(Obj, Option<u64>)> {
        let got = match self.table.get(&number) {
            Some(Where::At(at)) => self.object_at(*at, Some(number))?,
            Some(Where::In(stream)) => match self.packed(*stream) {
                Ok(p) => match p.1.get(&number) {
                    Some(at) => self.unpacked(&p.0, *at)?.map(|(o, _)| o),
                    None => None,
                },
                Err(e @ (Error::Io(_) | Error::TooLong)) => return Err(e),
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
        self.budget.take(self.src.len())?;
        let all = read_all(self.src, MAX_REBUILD)?;
        // Each object is read by itself, so a bracket that is never closed isn't followed to the end of the file each time.
        let object = |from: usize| {
            let mut l = Lexer::new(&all[from..all.len().min(from + MAX_OBJECT)], 0);
            let o = l.object();
            self.budget.take(l.at as u64).map(|()| o)
        };
        self.table.clear();
        self.packed.borrow_mut().clear();
        self.trailer.clear();
        let (mut found, mut trailer) = (HashMap::new(), Dict::new());
        let mut streams = BTreeSet::new();
        let mut root = None;
        let mut from = 0;
        let mut count = 0;
        while let Some(i) = find(&all, b"obj", from) {
            from = i + 3;
            let Some((number, at)) = header(&all, i) else { continue };
            // A number that comes again counts again.
            count += 1;
            if count > MAX_OBJECTS {
                return Err(Error::TooBig);
            }
            // The one written last stands.
            found.insert(number, Where::At(at as u64));
            let Some(Obj::Dict(d)) = object(i + 3)? else { continue };
            match d.get("Type").and_then(Obj::name) {
                Some("ObjStm") => drop(streams.insert(number)),
                Some("Catalog") => root = Some(number),
                Some("XRef") => keep(&mut trailer, &d),
                _ => {}
            }
        }
        from = 0;
        while let Some(i) = find(&all, b"trailer", from) {
            from = i + 7;
            if let Some(Obj::Dict(d)) = object(from)? {
                keep(&mut trailer, &d);
            }
        }
        self.table = found;
        self.trailer = trailer;
        self.unlocked()?;
        for s in streams {
            let p = match self.packed(s) {
                Ok(p) => p,
                Err(e @ (Error::Io(_) | Error::TooLong)) => return Err(e),
                Err(_) => continue,
            };
            self.budget.take(p.1.len() as u64 * 16)?;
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
}

/// Lays a later trailer over an earlier one.
fn keep(trailer: &mut Dict, d: &Dict) {
    for key in ["Root", "Info", "Encrypt"] {
        if let Some(v) = d.get(key) {
            trailer.insert(key.to_owned(), v.clone());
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

#[cfg(test)]
mod tests {
    use super::*;

    const ROOT: &str = "1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n2 0 obj\n<< /Type /Pages /Kids [] /Count 0 >>\nendobj\n";

    /// A damaged file: no table, so it is mended from its objects.
    fn damaged(rest: &str) -> Vec<u8> {
        format!("%PDF-1.7\n{ROOT}{rest}").into_bytes()
    }

    /// Opens it, and says how long that took.
    fn timed(f: &[u8]) -> (Result<()>, std::time::Duration) {
        let began = Instant::now();
        (Head::read(&f).map(drop), began.elapsed())
    }

    #[test]
    fn a_damaged_file_is_mended() {
        let f = damaged("2 0 obj\n<< /Type /Pages /Kids [] /Count 7 >>\nendobj\n");
        let head = Head::read(&f).unwrap();
        let pages = head.dict(&head.root().unwrap(), "Pages").unwrap();
        assert_eq!(pages["Count"], Obj::Num(7.0), "the one written last stands");
    }

    #[test]
    fn mending_ends_in_time() {
        let most = MAX_TIME + std::time::Duration::from_secs(5);
        for (what, piece) in [
            ("brackets that never close", "3 0 obj ["),
            ("strings that never end", "3 0 obj (a"),
            ("the same number over and over", "3 0 obj << /A 1 >>\n"),
            ("trailers that never close", "trailer << /Root [ "),
            ("packed objects that are the same stream", "3 0 obj << /Type /ObjStm /N 9 /First 9 /Length 9 >> stream\n"),
            ("only the word", "obj"),
        ] {
            let f = damaged(&piece.repeat((24 << 20) / piece.len()));
            let (_, took) = timed(&f);
            assert!(took < most, "{what}: {took:?}");
        }
    }

    #[test]
    fn numbers_that_come_again_are_counted() {
        let f = damaged(&"3 0 obj 1 ".repeat(MAX_OBJECTS + 1));
        assert_eq!(timed(&f).0, Err(Error::TooBig));
    }

    #[test]
    fn work_that_is_spent_stays_spent_until_the_next_begins() {
        let f = damaged("");
        let head = Head::read(&f).unwrap();
        assert_eq!(head.budget.take(MAX_WORK), Err(Error::TooLong));
        assert_eq!(head.in_time(), Err(Error::TooLong));
        assert_eq!(head.bytes(0, 1), Err(Error::TooLong));
        head.begin();
        assert!(head.bytes(0, 1).is_ok());
    }
}
