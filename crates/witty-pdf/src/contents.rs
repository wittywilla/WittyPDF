// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 WittyWilla and contributors

//! A document's contents: its outline, each entry with the page it opens.

use crate::error::Result;
use crate::head::Head;
use crate::limits::{MAX_CONTENTS, MAX_CONTENTS_DEPTH, MAX_DEPTH, MAX_PAGES};
use crate::object::{Dict, Obj, words};
use crate::source::Source;
use std::collections::{HashMap, HashSet};

/// One entry of the contents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// Its words.
    pub title: String,
    /// How deep it is: 0 for a chapter, 1 for a part of one.
    pub level: usize,
    /// The page it opens, from 0; none when it opens nothing in the document.
    pub page: Option<usize>,
}

/// The contents of a PDF, in order; none when it has none.
pub fn contents(source: &dyn Source) -> Result<Vec<Entry>> {
    of(&Head::read(source)?)
}

pub(crate) fn of(head: &Head<'_>) -> Result<Vec<Entry>> {
    let root = head.root().unwrap_or_default();
    let outline = head.dict(&root, "Outlines")?;
    if !outline.contains_key("First") {
        return Ok(vec![]);
    }
    let finder = Finder {
        head,
        pages: pages(head, &root)?,
        named: head.dict(&root, "Dests")?,
        names: head.dict(&head.dict(&root, "Names")?, "Dests")?,
    };
    let mut out = vec![];
    let mut seen = HashSet::new();
    // What is still to be read: the entry, and how deep it is.
    let mut next = vec![(outline.get("First").cloned(), 0usize)];
    while let Some((o, level)) = next.pop() {
        let Some(Obj::Ref(n)) = o else { continue };
        if out.len() >= MAX_CONTENTS || !seen.insert(n) {
            continue;
        }
        let Obj::Dict(d) = head.follow(&Obj::Ref(n))? else { continue };
        let title = match head.value(&d, "Title")? {
            Obj::Text(t) => words(&t),
            _ => String::new(),
        };
        if !title.is_empty() {
            out.push(Entry { title, level, page: finder.page(&d)? });
        }
        next.push((d.get("Next").cloned(), level));
        if level + 1 < MAX_CONTENTS_DEPTH {
            next.push((d.get("First").cloned(), level + 1));
        }
    }
    Ok(out)
}

/// Every page's object number, with which page it is.
fn pages(head: &Head<'_>, root: &Dict) -> Result<HashMap<u32, usize>> {
    let mut out = HashMap::new();
    let mut seen = HashSet::new();
    let mut next = vec![root.get("Pages").cloned().unwrap_or_default()];
    while let Some(o) = next.pop() {
        let number = if let Obj::Ref(n) = o { Some(n) } else { None };
        if number.is_some_and(|n| !seen.insert(n)) || seen.len() > MAX_PAGES * 2 {
            continue;
        }
        let Obj::Dict(d) = head.follow(&o)? else { continue };
        match head.value(&d, "Kids")? {
            Obj::List(kids) => next.extend(kids.into_iter().rev()),
            _ => {
                let at = out.len();
                if let Some(n) = number {
                    out.insert(n, at);
                }
            }
        }
    }
    Ok(out)
}

struct Finder<'h, 's> {
    head: &'h Head<'s>,
    pages: HashMap<u32, usize>,
    /// Places by name, the old way: a dictionary.
    named: Dict,
    /// And the new way: a tree of names.
    names: Dict,
}

impl Finder<'_, '_> {
    /// The page an entry opens.
    fn page(&self, entry: &Dict) -> Result<Option<usize>> {
        let mut to = self.head.value(entry, "Dest")?;
        if to == Obj::Null {
            let action = self.head.dict(entry, "A")?;
            // Another file's page isn't one of this document's.
            if action.get("S").and_then(Obj::name) != Some("GoTo") {
                return Ok(None);
            }
            to = self.head.value(&action, "D")?;
        }
        // A name leads to a place, or to a dictionary with one.
        for _ in 0..4 {
            to = match to {
                Obj::Name(n) => self.head.value(&self.named, &n)?,
                Obj::Text(t) => match self.find(&self.names, &t, 0)? {
                    Obj::Null => self.head.value(&self.named, &String::from_utf8_lossy(&t))?,
                    o => o,
                },
                Obj::Dict(d) => self.head.value(&d, "D")?,
                Obj::List(l) => {
                    return Ok(match l.first() {
                        Some(Obj::Ref(n)) => self.pages.get(n).copied(),
                        Some(o) => o.whole().map(|n| n as usize).filter(|n| *n < self.pages.len()),
                        None => None,
                    });
                }
                _ => return Ok(None),
            };
        }
        Ok(None)
    }

    /// A name in a tree of names.
    fn find(&self, node: &Dict, name: &[u8], depth: usize) -> Result<Obj> {
        if depth > MAX_DEPTH {
            return Ok(Obj::Null);
        }
        if let Obj::List(pairs) = self.head.value(node, "Names")? {
            for p in pairs.chunks_exact(2) {
                if matches!(self.head.follow(&p[0])?, Obj::Text(t) if t == name) {
                    return self.head.follow(&p[1]);
                }
            }
        }
        if let Obj::List(kids) = self.head.value(node, "Kids")? {
            for k in &kids {
                let Obj::Dict(k) = self.head.follow(k)? else { continue };
                // A branch says the first and the last name it has.
                if let Obj::List(ends) = self.head.value(&k, "Limits")?
                    && let [Obj::Text(a), Obj::Text(b)] = &ends[..]
                    && !(a.as_slice()..=b.as_slice()).contains(&name)
                {
                    continue;
                }
                let found = self.find(&k, name, depth + 1)?;
                if found != Obj::Null {
                    return Ok(found);
                }
            }
        }
        Ok(Obj::Null)
    }
}
