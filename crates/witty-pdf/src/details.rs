// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 WittyWilla and contributors

//! What a PDF says about itself: its information dictionary, its metadata packet (XMP), its language and how many pages it
//! has.

use crate::error::Result;
use crate::head::Head;
use crate::limits::{MAX_METADATA, MAX_PAGES};
use crate::object::{Dict, Obj, words};
use crate::source::Source;
use quick_xml::Reader;
use quick_xml::events::Event;

/// What a PDF says about itself; what it doesn't say is empty.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Details {
    /// The title. A name some program made up ("Microsoft Word - draft.doc", "untitled") is none.
    pub title: String,
    /// Who wrote it, separated by "; ".
    pub author: String,
    /// The language, as a code such as `en-GB`.
    pub language: String,
    /// What it is about, as its author put it.
    pub description: String,
    /// Its subjects and keywords.
    pub subjects: Vec<String>,
    /// The series it is in.
    pub series: String,
    /// Its place in the series, as it is written.
    pub series_index: String,
    /// When it was published. The day the file was made is not that, and is left out.
    pub date: String,
    /// How many pages it has; 0 when it doesn't say.
    pub pages: usize,
}

impl Details {
    /// The year of [`Details::date`], when it starts with one of four digits.
    pub fn year(&self) -> Option<i64> {
        let y = self.date.trim().get(..4)?;
        y.bytes().all(|b| b.is_ascii_digit()).then(|| y.parse().ok()).flatten().filter(|y| *y > 0)
    }
}

/// What a PDF says about itself, from a few ranged reads: neither its pages nor its pictures are read.
pub fn details(source: &dyn Source) -> Result<Details> {
    of(&Head::read(source)?)
}

pub(crate) fn of(head: &Head<'_>) -> Result<Details> {
    let info = head.info()?;
    let root = head.root().unwrap_or_default();
    let said = |key: &str| -> Result<String> {
        Ok(match head.value(&info, key)? {
            Obj::Text(t) => words(&t),
            _ => String::new(),
        })
    };
    // Metadata that can't be read is as good as none.
    let mut d = match head.stream(&root, "Metadata", MAX_METADATA) {
        Ok(xml) => packet(&xml),
        Err(e @ crate::Error::Io(_)) => return Err(e),
        Err(_) => Details::default(),
    };
    d.title = [d.title, said("Title")?].into_iter().find(|t| is_title(t)).unwrap_or_default();
    if d.author.is_empty() {
        d.author = said("Author")?;
    }
    if d.description.is_empty() {
        d.description = said("Subject")?;
    }
    if d.subjects.is_empty() {
        d.subjects = said("Keywords")?.split([',', ';']).map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned).collect();
    }
    if let Obj::Text(t) = head.value(&root, "Lang")? {
        d.language = words(&t);
    }
    if d.language.eq_ignore_ascii_case("x-unknown") {
        d.language.clear();
    }
    d.pages = count(head, &root)?;
    Ok(d)
}

/// How many pages the file says it has.
fn count(head: &Head<'_>, root: &Dict) -> Result<usize> {
    let n = head.value(&head.dict(root, "Pages")?, "Count")?.whole().unwrap_or(0) as usize;
    Ok(if n > MAX_PAGES { 0 } else { n })
}

/// Whether a title is one a person gave: programs write the name of the file they were given, or a word for none.
fn is_title(t: &str) -> bool {
    let low = t.trim().to_lowercase();
    let file =
        [".doc", ".docx", ".rtf", ".odt", ".indd", ".qxd", ".qxp", ".pdf", ".tex", ".dvi", ".ps", ".p65", ".fm", ".pub", ".pptx", ".tif"];
    low.chars().any(char::is_alphanumeric)
        && !low.starts_with("microsoft word - ")
        && !low.starts_with("untitled")
        && !matches!(low.as_str(), "title" | "none" | "document" | "document1" | "scan" | "print")
        && !file.iter().any(|e| low.ends_with(e))
}

/// Reads a metadata packet.
fn packet(xml: &[u8]) -> Details {
    let mut d = Details::default();
    let mut authors: Vec<String> = vec![];
    let mut reader = Reader::from_reader(xml);
    let mut open: Vec<String> = vec![];
    let mut text = String::new();
    let mut take = |name: &str, value: &str| {
        let v = value.split_whitespace().collect::<Vec<_>>().join(" ");
        if v.is_empty() {
            return;
        }
        // The first of several languages is the one a packet means for everybody.
        let first = |to: &mut String| {
            if to.is_empty() {
                *to = v.clone();
            }
        };
        match name {
            "dc:title" => first(&mut d.title),
            "dc:creator" if !authors.contains(&v) => authors.push(v),
            "dc:description" => first(&mut d.description),
            "dc:language" => first(&mut d.language),
            "dc:date" | "prism:publicationDate" | "prism:coverDate" => first(&mut d.date),
            "dc:subject" => d.subjects.push(v),
            "calibre:series" => first(&mut d.series),
            "calibreSI:series_index" => first(&mut d.series_index),
            _ => {}
        }
    };
    let name = |n: &[u8]| String::from_utf8_lossy(n).into_owned();
    let mut buf = vec![];
    loop {
        buf.clear();
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                for a in e.attributes().flatten() {
                    take(&name(a.key.as_ref()), &a.unescape_value().unwrap_or_default());
                }
                if open.len() >= 64 {
                    break;
                }
                open.push(name(e.name().as_ref()));
                text.clear();
            }
            Ok(Event::Empty(e)) => {
                for a in e.attributes().flatten() {
                    take(&name(a.key.as_ref()), &a.unescape_value().unwrap_or_default());
                }
            }
            Ok(Event::Text(t)) => text.push_str(&t.decode().unwrap_or_default()),
            Ok(Event::CData(t)) => text.push_str(&t.decode().unwrap_or_default()),
            Ok(Event::GeneralRef(r)) => match r.resolve_char_ref() {
                Ok(Some(c)) => text.push(c),
                _ => text.push_str(match &*r.decode().unwrap_or_default() {
                    "amp" => "&",
                    "lt" => "<",
                    "gt" => ">",
                    "quot" => "\"",
                    "apos" => "'",
                    _ => "",
                }),
            },
            Ok(Event::End(_)) => {
                // A list's words belong to the element the list is in.
                if let Some(of) = open.iter().rev().find(|n| !n.starts_with("rdf:")) {
                    take(of, &text);
                }
                text.clear();
                open.pop();
            }
            // What was read before a packet breaks off still stands.
            Ok(Event::Eof) | Err(_) => break,
            Ok(_) => {}
        }
    }
    d.author = authors.join("; ");
    d
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_packet_is_read() {
        let d = packet(
            br#"<?xpacket begin=""?><x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF><rdf:Description prism:publicationDate="2019-04-02">
            <dc:title><rdf:Alt><rdf:li xml:lang="x-default">Tides &amp; Shores</rdf:li><rdf:li xml:lang="fr">Autre</rdf:li></rdf:Alt></dc:title>
            <dc:creator><rdf:Seq><rdf:li>Ann Lee</rdf:li><rdf:li>Bo Park</rdf:li></rdf:Seq></dc:creator>
            <dc:subject><rdf:Bag><rdf:li>Sea</rdf:li><rdf:li>Maps</rdf:li></rdf:Bag></dc:subject>
            <calibre:series rdf:parseType="Resource"><rdf:value>Coasts</rdf:value><calibreSI:series_index>2.00</calibreSI:series_index></calibre:series>
            </rdf:Description></rdf:RDF></x:xmpmeta>"#,
        );
        assert_eq!((d.title.as_str(), d.author.as_str()), ("Tides & Shores", "Ann Lee; Bo Park"));
        assert_eq!(d.subjects, ["Sea", "Maps"]);
        assert_eq!((d.series.as_str(), d.series_index.as_str(), d.year()), ("Coasts", "2.00", Some(2019)));
    }

    #[test]
    fn a_made_up_title_is_none() {
        for t in ["Microsoft Word - draft.doc", "untitled", "", "  ", "scan0001.tif", "book.indd", "---"] {
            assert!(!is_title(t), "{t}");
        }
        assert!(is_title("Tides"));
    }
}
