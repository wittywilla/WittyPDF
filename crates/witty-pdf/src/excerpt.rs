// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 WittyWilla and contributors

//! One page of a document as a small PDF of its own: the page and everything it is drawn with, byte for byte as the file has
//! them, and nothing of the other pages. So a scan of hundreds of megabytes is read a page at a time, with the memory of one.

use crate::error::{Error, Result};
use crate::head::{Head, Raw};
use crate::index::Index;
use crate::limits::{MAX_PAGE, MAX_PAGE_OBJECTS, MAX_PICTURE};
use crate::object::{Dict, Lexer, Obj};
use std::collections::{BTreeMap, HashSet};

/// What a page takes from the branch it is on.
const GIVEN: [&str; 4] = ["Resources", "MediaBox", "CropBox", "Rotate"];

/// The small file while it is written.
struct Excerpt<'h, 's> {
    head: &'h Head<'s>,
    /// The pictures are wanted too.
    pictures: bool,
    out: Vec<u8>,
    /// Where each object begins, with its generation.
    at: BTreeMap<u32, (usize, u16)>,
    /// Objects that were looked at.
    seen: HashSet<u32>,
    /// Objects still to be looked at.
    next: Vec<u32>,
}

/// Every object an object names.
fn named(o: &Obj, out: &mut Vec<u32>) {
    match o {
        Obj::Ref(n) => out.push(*n),
        Obj::List(l) => l.iter().for_each(|o| named(o, out)),
        Obj::Dict(d) => d.values().for_each(|o| named(o, out)),
        _ => {}
    }
}

/// Every object some entries of a dictionary name.
fn named_but(d: &Dict, not: &[&str], out: &mut Vec<u32>) {
    d.iter().filter(|(k, _)| !not.contains(&k.as_str())).for_each(|(_, o)| named(o, out));
}

impl Excerpt<'_, '_> {
    fn write(&mut self, number: u32, raw: &Raw) -> Result<()> {
        let stream = raw.stream.map_or(0, |s| s.1);
        if self.at.len() >= MAX_PAGE_OBJECTS || self.out.len() as u64 + raw.written.len() as u64 + stream > MAX_PAGE {
            return Err(Error::TooBig);
        }
        self.at.insert(number, (self.out.len(), raw.generation));
        self.out.extend(format!("{number} {} obj\n", raw.generation).bytes());
        self.out.extend(&raw.written);
        if let Some((at, len)) = raw.stream {
            self.out.extend(b"\nstream\n");
            self.out.extend(self.head.bytes(at, len)?);
            self.out.extend(b"\nendstream");
        }
        self.out.extend(b"\nendobj\n");
        Ok(())
    }

    /// An object the page is drawn with, and what it names in turn.
    fn take(&mut self, number: u32) -> Result<()> {
        if !self.seen.insert(number) {
            return Ok(());
        }
        let Some(raw) = self.head.raw(number, MAX_PAGE)? else { return Ok(()) };
        if let Obj::Dict(d) = &raw.is {
            // Another page, or the document's own list of its parts, is not part of this one.
            if matches!(d.get("Type").and_then(Obj::name), Some("Page" | "Pages" | "Catalog" | "StructElem" | "StructTreeRoot")) {
                return Ok(());
            }
            if raw.stream.is_some() && d.get("Subtype").and_then(Obj::name) == Some("Image") {
                if !self.pictures {
                    return Ok(());
                }
                let side = |key: &str| Ok::<_, Error>(self.head.value(d, key)?.whole().unwrap_or(0).min(1 << 31) as i64);
                // A picture is unpacked whole to be drawn: one that would take more memory than there is isn't.
                if side("Width")?.saturating_mul(side("Height")?) > MAX_PICTURE {
                    return Err(Error::TooBig);
                }
            }
            if raw.stream.is_some() {
                named_but(d, &["Metadata", "PieceInfo", "Parent"], &mut self.next);
            } else {
                named(&raw.is, &mut self.next);
            }
        } else {
            named(&raw.is, &mut self.next);
        }
        self.write(number, &raw)
    }

    /// An entry of an object as it is written, when it has it, and what it names.
    fn entry(&mut self, raw: &Raw, key: &str) -> Option<Vec<u8>> {
        let place = Lexer::new(&raw.written, 0).entries()?.into_iter().rfind(|(k, _)| k == key)?.1;
        named(raw.is.dict()?.get(key)?, &mut self.next);
        Some(raw.written[place].to_vec())
    }
}

/// Page `page` as a document of one page. Without `pictures` it has only its words.
pub(crate) fn one(head: &Head<'_>, index: &Index, page: usize, pictures: bool) -> Result<Vec<u8>> {
    head.begin();
    let (leaf, branches) = index.way(page).ok_or(Error::NotFound)?;
    let mut x = Excerpt { head, pictures, out: b"%PDF-1.7\n".to_vec(), at: BTreeMap::new(), seen: HashSet::new(), next: vec![] };
    let raw = head.raw(leaf, MAX_PAGE)?.ok_or(Error::Damaged)?;
    let Obj::Dict(d) = &raw.is else { return Err(Error::Damaged) };
    x.seen.insert(leaf);
    x.write(leaf, &raw)?;
    named_but(d, &["Parent", "Annots", "Metadata", "PieceInfo", "Thumb", "B", "AA"], &mut x.next);
    // Of what lies on the page (links, notes), only how it looks: where a link leads is another page.
    let annots = match d.get("Annots") {
        Some(o @ Obj::Ref(n)) => {
            x.seen.insert(*n);
            if let Some(list) = head.raw(*n, MAX_PAGE)? {
                x.write(*n, &list)?;
            }
            head.follow(o)?
        }
        Some(o) => o.clone(),
        None => Obj::Null,
    };
    for a in annots.list().unwrap_or_default() {
        let looks = |a: &Dict, next: &mut Vec<u32>| ["AP", "OC"].iter().filter_map(|k| a.get(*k)).for_each(|o| named(o, next));
        match a {
            Obj::Ref(n) if x.seen.insert(*n) => {
                let Some(raw) = head.raw(*n, MAX_PAGE)? else { continue };
                if let Obj::Dict(a) = &raw.is {
                    looks(a, &mut x.next);
                    x.write(*n, &raw)?;
                }
            }
            Obj::Dict(a) => looks(a, &mut x.next),
            _ => {}
        }
    }
    // What the page takes from the branches it is on, the nearest first.
    let mut given: Vec<(&str, Vec<u8>)> = vec![];
    for b in branches {
        let Some(raw) = head.raw(b, MAX_PAGE)? else { continue };
        for key in GIVEN {
            if b != leaf
                && !d.contains_key(key)
                && !given.iter().any(|(k, _)| *k == key)
                && let Some(value) = x.entry(&raw, key)
            {
                given.push((key, value));
            }
        }
    }
    // Which layers are shown.
    let layers = match head.root_number().map(|n| head.raw(n, MAX_PAGE)).transpose()?.flatten() {
        Some(root) => x.entry(&root, "OCProperties"),
        None => None,
    };
    while let Some(n) = x.next.pop() {
        x.take(n)?;
    }
    head.in_time()?;
    let Excerpt { mut out, mut at, .. } = x;
    let mut free = (1..u32::MAX).filter(|n| !head.has(*n));
    let (Some(root), Some(pages)) = (free.next(), free.next()) else { return Err(Error::Damaged) };
    at.insert(pages, (out.len(), 0));
    out.extend(format!("{pages} 0 obj\n<< /Type /Pages /Count 1 /Kids [{leaf} {} R]", raw.generation).bytes());
    for (key, value) in given {
        out.extend(format!(" /{key} ").bytes());
        out.extend(value);
    }
    out.extend(b" >>\nendobj\n");
    at.insert(root, (out.len(), 0));
    out.extend(format!("{root} 0 obj\n<< /Type /Catalog /Pages {pages} 0 R").bytes());
    if let Some(layers) = layers {
        out.extend(b" /OCProperties ");
        out.extend(layers);
    }
    out.extend(b" >>\nendobj\n");
    let start = out.len();
    let size = at.keys().next_back().map_or(1, |n| u64::from(*n) + 1);
    out.extend(b"xref\n0 1\n0000000000 65535 f \n");
    for (n, (at, generation)) in at {
        out.extend(format!("{n} 1\n{at:010} {generation:05} n \n").bytes());
    }
    out.extend(format!("trailer\n<< /Size {size} /Root {root} 0 R >>\nstartxref\n{start}\n%%EOF\n").bytes());
    Ok(out)
}
