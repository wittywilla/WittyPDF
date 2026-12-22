// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 WittyWilla and contributors

//! Which pages a document has: their objects' numbers and sizes, and what each takes from the branch it is on.

use crate::error::{Error, Result};
use crate::head::Head;
use crate::limits::MAX_PAGES;
use crate::object::{Dict, Obj};
use std::collections::{HashMap, HashSet};

/// The size of a sheet that says none, in points.
const A4: [f32; 4] = [0.0, 0.0, 595.0, 842.0];

/// One page.
#[derive(Debug, Clone, Copy)]
struct Leaf {
    number: u32,
    branch: usize,
    size: (f32, f32),
}

/// The pages of a document. It holds nothing of the file, so it can be kept, and the document opened with it again
/// ([`crate::Document::again`]) without going through all its pages.
#[derive(Debug, Clone, Default)]
pub struct Index {
    leaves: Vec<Leaf>,
    /// The branches of the tree of pages: the object's number, and the branch it is on.
    branches: Vec<(u32, Option<usize>)>,
}

/// What a page takes from its branch when it doesn't say it.
#[derive(Clone, Copy, Default)]
struct Given {
    media: Option<[f32; 4]>,
    crop: Option<[f32; 4]>,
    turn: Option<i64>,
}

impl Given {
    /// What `d` says, and what it was given for the rest.
    fn with(self, head: &Head<'_>, d: &Dict) -> Result<Self> {
        let turn = match head.value(d, "Rotate")? {
            Obj::Num(n) => Some(n as i64),
            _ => None,
        };
        Ok(Self {
            media: rect(head, d, "MediaBox")?.or(self.media),
            crop: rect(head, d, "CropBox")?.or(self.crop),
            turn: turn.or(self.turn),
        })
    }

    /// The page's width and height as it is shown.
    fn size(self) -> (f32, f32) {
        let media = self.media.unwrap_or(A4);
        let crop = self.crop.unwrap_or(media);
        let w = crop[2].min(media[2]) - crop[0].max(media[0]);
        let h = crop[3].min(media[3]) - crop[1].max(media[1]);
        let (w, h) = if w > 0.001 && h > 0.001 { (w.max(1.0), h.max(1.0)) } else { (A4[2], A4[3]) };
        if matches!(self.turn.unwrap_or(0).rem_euclid(360), 90 | 270) { (h, w) } else { (w, h) }
    }
}

/// A box, with its smaller corner first.
fn rect(head: &Head<'_>, d: &Dict, key: &str) -> Result<Option<[f32; 4]>> {
    let Obj::List(l) = head.value(d, key)? else { return Ok(None) };
    let mut out = [0.0; 4];
    if l.len() < 4 {
        return Ok(None);
    }
    for (to, o) in out.iter_mut().zip(&l) {
        let Obj::Num(n) = head.follow(o)? else { return Ok(None) };
        *to = n as f32;
    }
    let [a, b, c, d] = out;
    Ok(Some([a.min(c), b.min(d), a.max(c), b.max(d)]).filter(|r| r.iter().all(|n| n.is_finite())))
}

impl Index {
    /// Goes through the tree of pages.
    pub(crate) fn read(head: &Head<'_>) -> Result<Self> {
        let root = head.root().unwrap_or_default();
        let mut out = Self::default();
        let mut seen = HashSet::new();
        let mut next = vec![(root.get("Pages").cloned().unwrap_or_default(), None, Given::default())];
        while let Some((o, branch, given)) = next.pop() {
            // A page or a branch that is there twice is there once.
            let Obj::Ref(number) = o else { continue };
            if !seen.insert(number) {
                continue;
            }
            if seen.len() > MAX_PAGES * 2 || out.leaves.len() >= MAX_PAGES {
                return Err(Error::TooBig);
            }
            let Obj::Dict(d) = head.follow(&o)? else { continue };
            let given = given.with(head, &d)?;
            match (head.value(&d, "Kids")?, branch) {
                (Obj::List(kids), _) => {
                    out.branches.push((number, branch));
                    let at = out.branches.len() - 1;
                    next.extend(kids.into_iter().rev().map(|k| (k, Some(at), given)));
                }
                (_, Some(branch)) => out.leaves.push(Leaf { number, branch, size: given.size() }),
                // A tree that is one page.
                (_, None) => {
                    out.branches.push((number, None));
                    out.leaves.push(Leaf { number, branch: 0, size: given.size() });
                }
            }
        }
        head.in_time()?;
        Ok(out)
    }

    /// How many pages there are.
    pub fn pages(&self) -> usize {
        self.leaves.len()
    }

    /// A page's width and height as it is shown, in points (72 to an inch).
    pub fn size(&self, page: usize) -> Option<(f32, f32)> {
        self.leaves.get(page).map(|l| l.size)
    }

    /// Every page's object number, with which page it is.
    pub(crate) fn numbers(&self) -> HashMap<u32, usize> {
        self.leaves.iter().enumerate().map(|(i, l)| (l.number, i)).collect()
    }

    /// A page's object, and the branches it is on, from the nearest up.
    pub(crate) fn way(&self, page: usize) -> Option<(u32, Vec<u32>)> {
        let leaf = self.leaves.get(page)?;
        let (mut out, mut at) = (vec![], Some(leaf.branch));
        while let Some((number, up)) = at.and_then(|i| self.branches.get(i)) {
            out.push(*number);
            at = *up;
        }
        Some((leaf.number, out))
    }
}
