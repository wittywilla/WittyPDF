// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 WittyWilla and contributors

//! Which files are PDFs, by their ending.

/// The kind of item a PDF is.
pub const BOOK_KIND: &str = "book";

/// The format's id, as a library names it.
pub const FORMAT: &str = "pdf";

/// The ending of its files, with the dot.
pub const EXTENSION: &str = ".pdf";

/// The format of a file, from its ending.
pub fn id_of(path: &str) -> Option<&'static str> {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let dot = name.rfind('.').filter(|&i| i > 0)?;
    name[dot..].eq_ignore_ascii_case(EXTENSION).then_some(FORMAT)
}

/// What a format is called.
pub fn format_name(id: &str) -> &'static str {
    if id == FORMAT { "PDF" } else { "Other" }
}

/// The part of a path before its ending, and the file's name without it.
pub fn stem(path: &str) -> (&str, &str) {
    let name_at = path.rfind('/').map_or(0, |i| i + 1);
    let end = path[name_at..].rfind('.').filter(|&i| i > 0).map_or(path.len(), |i| name_at + i);
    (&path[..end], &path[name_at..end])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endings_name_the_format() {
        assert_eq!((id_of("a/B.PDF"), id_of("x.epub"), id_of(".pdf"), id_of("pdf")), (Some("pdf"), None, None, None));
        assert_eq!(stem("a/b/Name.v2.pdf"), ("a/b/Name.v2", "Name.v2"));
    }
}
