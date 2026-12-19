// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 WittyWilla and contributors

//! What the routes take and give, and how they refuse.

use serde::{Deserialize, Serialize};
use witty::{
    Problem,
    web::{IntoResponse, Response},
};

/// Annotations one person may keep on one book (a book is a book: 20,000 is far more than anyone marks).
pub const MAX_PER_BOOK: usize = 20_000;
/// Annotations one person may keep in all.
pub const MAX_PER_PERSON: usize = 200_000;
/// The most an ink stroke or a highlight's boxes (`data`) may be, written out.
pub const MAX_DATA: usize = 256 * 1024;
/// The most a request body for an annotation may be: its data and its words.
pub const MAX_ANN_BODY: usize = MAX_DATA + 64 * 1024;
/// The most a person's reader settings may be, written out, and the most a request may carry.
pub const MAX_SETTINGS: usize = 16 * 1024;
/// A highlight's quote, in bytes.
pub const MAX_QUOTE: usize = 8_000;
/// What came before or after a quote, in bytes.
pub const MAX_AROUND: usize = 1_000;
/// A note, in bytes.
pub const MAX_NOTE: usize = 16_000;
/// A colour: a name or `#rrggbb`, in bytes.
pub const MAX_COLOR: usize = 64;
/// The highest page (or chapter) number.
pub const MAX_CHAPTER: i64 = 1_000_000;

/// A refusal: the status, and the words for the person.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fail {
    /// The HTTP status.
    pub status: u16,
    /// A code for programs.
    pub code: &'static str,
    /// What to tell the person.
    pub message: String,
}

impl Fail {
    /// A refusal.
    pub fn new(status: u16, code: &'static str, message: impl Into<String>) -> Self {
        Self { status, code, message: message.into() }
    }

    /// Nobody is signed in.
    pub fn signed_out() -> Self {
        Self::new(401, "PDF401", "sign in first")
    }

    /// Nothing there, or nothing the person may see.
    pub fn not_found() -> Self {
        Self::new(404, "PDF404", "not found")
    }

    /// The request can't be done as it is written.
    pub fn bad(message: impl Into<String>) -> Self {
        Self::new(400, "PDF400", message)
    }

    /// The request is more than the route takes.
    pub fn too_big(message: impl Into<String>) -> Self {
        Self::new(413, "PDF413", message)
    }

    /// There is already as much as may be kept.
    pub fn full(message: impl Into<String>) -> Self {
        Self::new(409, "PDF409", message)
    }

    /// The server or the database failed. What it was is logged, not told.
    pub fn failed(what: impl std::fmt::Display) -> Self {
        tracing::warn!(err = %what, "a call failed");
        Self::new(500, "PDF500", "WittyPDF couldn't do that just now")
    }

    /// What the host said about a call it refused or failed: nothing found, or not for this person,
    /// is nothing found.
    pub fn from_host(p: &Problem) -> Self {
        match p.status {
            404 | 403 => Self::not_found(),
            // A setting the host refused (WM3002) is the person's to fix.
            400 | 422 => Self::bad("the host didn't take that setting"),
            _ => Self::failed(p),
        }
    }
}

impl From<Fail> for Problem {
    fn from(f: Fail) -> Self {
        Problem::new(f.status, f.code, &f.message, "")
    }
}

impl IntoResponse for Fail {
    fn into_response(self) -> Response {
        let body = serde_json::json!({ "title": self.message, "status": self.status, "detail": self.message, "code": self.code });
        let status = witty::web::StatusCode::from_u16(self.status).unwrap_or(witty::web::StatusCode::INTERNAL_SERVER_ERROR);
        let headers = [(witty::web::header::CONTENT_TYPE, "application/problem+json"), (witty::web::header::CACHE_CONTROL, "no-store")];
        (status, headers, body.to_string()).into_response()
    }
}

/// A bookmark, a highlight or an ink stroke, as the reader has it (WittyInk's `Ann`). `chapter` is
/// the page, counting from 0; for a highlight `data` is its boxes and for ink the stroke.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Ann {
    /// Its number, made here and never used again.
    pub id: i64,
    /// `bookmark`, `highlight` or `ink`.
    pub kind: String,
    /// The page.
    pub chapter: i64,
    /// The page plus how far down it, as a fraction.
    pub pos: f64,
    /// The words it marks.
    pub quote: String,
    /// What comes before the quote.
    pub prefix: String,
    /// What comes after it.
    pub suffix: String,
    /// A colour name or `#rrggbb`.
    pub color: String,
    /// What the person wrote.
    pub note: String,
    /// Boxes or a stroke, as JSON text.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<String>,
    /// When it was made, in Unix seconds.
    pub created: i64,
}

/// What a request says about an annotation: every field is optional, so the same shape adds one and
/// changes one.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Input {
    /// `bookmark`, `highlight` or `ink`; only an add reads it.
    pub kind: Option<String>,
    /// The page.
    pub chapter: Option<i64>,
    /// The page plus how far down.
    pub pos: Option<f64>,
    /// The words it marks.
    pub quote: Option<String>,
    /// What comes before.
    pub prefix: Option<String>,
    /// What comes after.
    pub suffix: Option<String>,
    /// A colour.
    pub color: Option<String>,
    /// A note.
    pub note: Option<String>,
    /// Boxes or a stroke.
    pub data: Option<String>,
}

fn text(name: &str, v: &Option<String>, most: usize) -> Result<(), Fail> {
    match v {
        Some(s) if s.len() > most => Err(Fail::too_big(format!("{name} is more than {most} bytes"))),
        _ => Ok(()),
    }
}

impl Input {
    /// Reads a request body.
    pub fn parse(body: &[u8]) -> Result<Self, Fail> {
        if body.len() > MAX_ANN_BODY {
            return Err(Fail::too_big("the annotation is too large"));
        }
        let i: Self = serde_json::from_slice(body).map_err(|_| Fail::bad("the body is not an annotation"))?;
        text("quote", &i.quote, MAX_QUOTE)?;
        text("prefix", &i.prefix, MAX_AROUND)?;
        text("suffix", &i.suffix, MAX_AROUND)?;
        text("note", &i.note, MAX_NOTE)?;
        text("color", &i.color, MAX_COLOR)?;
        text("data", &i.data, MAX_DATA)?;
        if i.chapter.is_some_and(|c| !(0..=MAX_CHAPTER).contains(&c)) {
            return Err(Fail::bad("chapter is a page number"));
        }
        if i.pos.is_some_and(|p| !p.is_finite() || !(0.0..=(MAX_CHAPTER as f64 + 1.0)).contains(&p)) {
            return Err(Fail::bad("pos is a page plus how far down it"));
        }
        Ok(i)
    }

    /// The new annotation this makes, or what is wrong with it.
    pub fn into_new(self) -> Result<Ann, Fail> {
        let kind = match self.kind.as_deref() {
            Some(k @ ("bookmark" | "highlight" | "ink")) => k.to_owned(),
            _ => return Err(Fail::bad("kind is bookmark, highlight or ink")),
        };
        let chapter = self.chapter.unwrap_or(0);
        Ok(Ann {
            id: 0,
            kind,
            chapter,
            pos: self.pos.unwrap_or(chapter as f64),
            quote: self.quote.unwrap_or_default(),
            prefix: self.prefix.unwrap_or_default(),
            suffix: self.suffix.unwrap_or_default(),
            color: self.color.unwrap_or_default(),
            note: self.note.unwrap_or_default(),
            data: self.data.filter(|d| !d.is_empty()),
            created: 0,
        })
    }

    /// Lays what this says over an annotation: the kind, the id and the time stay.
    pub fn over(self, mut a: Ann) -> Ann {
        if let Some(c) = self.chapter {
            a.chapter = c;
        }
        if let Some(p) = self.pos {
            a.pos = p;
        }
        if let Some(v) = self.quote {
            a.quote = v;
        }
        if let Some(v) = self.prefix {
            a.prefix = v;
        }
        if let Some(v) = self.suffix {
            a.suffix = v;
        }
        if let Some(v) = self.color {
            a.color = v;
        }
        if let Some(v) = self.note {
            a.note = v;
        }
        if let Some(v) = self.data {
            a.data = Some(v).filter(|d| !d.is_empty());
        }
        a
    }
}
