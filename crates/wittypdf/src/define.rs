// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 WittyWilla and contributors

//! Definitions of a word, for the reader's Define button: a free English dictionary on the
//! internet (the one host in `witty.json`'s `network`), asked once for each word and kept.

use crate::model::Fail;
use serde_json::{Value, json};
use std::future::Future;
use witty_pdf::store::Db;

/// The dictionary's address; the word is added to it.
pub const ENTRIES: &str = "https://api.dictionaryapi.dev/api/v2/entries/en/";

/// How long an answer is kept, in seconds.
pub const KEEP_SECONDS: i64 = 30 * 24 * 3600;

/// The most characters of a word.
pub const MAX_WORD: usize = 40;

/// The most the dictionary may say, in bytes: more is cut off and not read.
const MAX_ANSWER: u64 = 512 * 1024;

/// Where definitions come from.
pub trait Dictionary: Send + Sync {
    /// What the dictionary says of a word, as it says it: a list of entries, `None` when it knows
    /// no such word, an error when it can't be asked.
    fn entries(&self, word: &str) -> impl Future<Output = Result<Option<Value>, Fail>> + Send;
}

/// The dictionary on the internet, asked through the host's egress proxy (the standard proxy
/// variables, which the sandbox sets for a module with `network`).
pub struct Online;

impl Dictionary for Online {
    async fn entries(&self, word: &str) -> Result<Option<Value>, Fail> {
        let url = format!("{ENTRIES}{}", encode(word));
        tokio::task::spawn_blocking(move || ask(&url)).await.map_err(Fail::failed)?
    }
}

fn ask(url: &str) -> Result<Option<Value>, Fail> {
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(std::time::Duration::from_secs(10))).build().into();
    match agent.get(url).header("accept", "application/json").call() {
        Ok(mut r) => {
            let text = r.body_mut().with_config().limit(MAX_ANSWER).read_to_string().map_err(|e| no_answer(&e))?;
            Ok(serde_json::from_str(&text).ok())
        }
        Err(ureq::Error::StatusCode(404)) => Ok(None),
        Err(e) => Err(no_answer(&e)),
    }
}

fn no_answer(e: &dyn std::fmt::Display) -> Fail {
    tracing::warn!("the dictionary on the internet didn't answer: {e}");
    Fail::new(502, "PDF502", "the dictionary didn't answer")
}

/// A word as it is looked up: letters, apostrophes and hyphens are kept, in lower case, and
/// whatever else is dropped. A word of more than [`MAX_WORD`] letters, or none, is no word.
pub fn clean(word: &str) -> Result<String, Fail> {
    let kept: String =
        word.chars().filter(|c| c.is_alphabetic() || matches!(c, '\'' | '-' | '\u{2019}')).flat_map(char::to_lowercase).collect();
    let kept = kept.replace('\u{2019}', "'");
    let n = kept.chars().count();
    if n == 0 || n > MAX_WORD { Err(Fail::bad("the word is 1 to 40 letters")) } else { Ok(kept) }
}

/// A word written into an address.
fn encode(word: &str) -> String {
    let mut out = String::new();
    for b in word.bytes() {
        if b.is_ascii_alphanumeric() || b == b'-' {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn short(v: &Value, key: &str, most: usize) -> Option<String> {
    v.get(key).and_then(Value::as_str).map(|s| s.chars().take(most).collect::<String>()).filter(|s| !s.is_empty())
}

/// What the reader is given of the dictionary's entries: a few entries, each with a few meanings
/// of a few definitions, cut to a length.
pub fn trim(entries: &Value) -> Vec<Value> {
    let Some(list) = entries.as_array() else { return vec![] };
    list.iter()
        .filter(|e| e.is_object())
        .take(3)
        .map(|e| {
            let meanings: Vec<Value> = e
                .get("meanings")
                .and_then(Value::as_array)
                .map(|m| {
                    m.iter()
                        .take(6)
                        .map(|m| {
                            let defs: Vec<Value> = m
                                .get("definitions")
                                .and_then(Value::as_array)
                                .map(|d| {
                                    d.iter()
                                        .take(4)
                                        .filter_map(|d| {
                                            let definition = short(d, "definition", 500)?;
                                            let mut out = json!({ "definition": definition });
                                            if let Some(x) = short(d, "example", 300) {
                                                out["example"] = json!(x);
                                            }
                                            Some(out)
                                        })
                                        .collect()
                                })
                                .unwrap_or_default();
                            json!({ "partOfSpeech": short(m, "partOfSpeech", 40).unwrap_or_default(), "definitions": defs })
                        })
                        .collect()
                })
                .unwrap_or_default();
            let mut out = json!({ "meanings": meanings });
            if let Some(w) = short(e, "word", MAX_WORD * 4) {
                out["word"] = json!(w);
            }
            if let Some(p) = short(e, "phonetic", 100) {
                out["phonetic"] = json!(p);
            }
            out
        })
        .collect()
}

/// Whether the administrator has the dictionary on (it is, until they say otherwise). A setting that can't be read is off:
/// a word is never sent anywhere on a guess.
pub async fn dictionary_on<H: crate::host::Hosting>(host: &H) -> bool {
    host.settings().await.is_ok_and(|s| s.get("dictionary").and_then(Value::as_bool).unwrap_or(true))
}

/// The definitions of a word: what was kept of it, or what the dictionary says now, kept. A word
/// the dictionary doesn't know has none, which is kept too, so it isn't asked again.
pub async fn define<D: Dictionary>(db: &Db, dict: &D, word: &str) -> Result<Vec<Value>, Fail> {
    let word = clean(word)?;
    if let Some(kept) = db.definition(&word, KEEP_SECONDS)? {
        return Ok(serde_json::from_str(&kept).unwrap_or_default());
    }
    let defs = match dict.entries(&word).await? {
        Some(entries) => trim(&entries),
        None => vec![],
    };
    db.keep_definition(&word, &serde_json::to_string(&defs).unwrap_or_else(|_| "[]".to_owned()))?;
    Ok(defs)
}
