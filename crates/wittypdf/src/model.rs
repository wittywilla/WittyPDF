// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 WittyWilla and contributors

//! How a call is refused.

use witty::{
    Problem,
    web::{IntoResponse, Response},
};

/// The most a person's reader settings may be, written out, and the most a request may carry.
pub const MAX_SETTINGS: usize = 16 * 1024;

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

    /// There is no dictionary here: an administrator switched it off.
    pub fn no_dictionary() -> Self {
        Self::new(404, "WM4017", "There is no dictionary here")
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

impl From<witty_pdf::store::Error> for Fail {
    fn from(e: witty_pdf::store::Error) -> Self {
        use witty_pdf::store::Error as E;
        match e {
            E::NotFound => Self::not_found(),
            E::Full => Self::full(e.to_string()),
            _ => Self::failed(e),
        }
    }
}

impl From<witty_pdf::ink::notes::Refused> for Fail {
    fn from(r: witty_pdf::ink::notes::Refused) -> Self {
        use witty_pdf::ink::notes::Refused as R;
        match r {
            R::Bad(why) => Self::bad(why),
            R::TooLarge(why) => Self::too_big(why),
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
