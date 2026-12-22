// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 WittyWilla and contributors

//! Every route, over an in-memory stand-in for the server's Host API: who may open which book,
//! and what each person has set on `settings.json`. The routes are run through the functions the
//! router calls (`routes::do_*`); `witty test` runs the real process and checks every route against
//! `api.json`.

use crate::define::{self, Dictionary};
use crate::host::Hosting;
use crate::model::{Fail, MAX_ANN_BODY, MAX_DATA, MAX_PER_BOOK, MAX_PER_PERSON, MAX_SETTINGS};
use crate::routes::{self, ROUTES, who_of};
use crate::state::State;
use crate::store::Db;
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use witty::module::Person;

/// The server, as far as the module can tell.
struct Server {
    /// The books anyone may open.
    books: HashSet<i64>,
    /// What each person has set for themselves.
    mine: Mutex<HashMap<&'static str, Map<String, Value>>>,
    /// Whether WittyInk is installed, and what each person has chosen for the study tools there.
    ink_on: bool,
    ink: Mutex<HashMap<&'static str, witty_ink::Values>>,
}

struct FakeHost {
    server: Arc<Server>,
    user: &'static str,
}

impl Hosting for FakeHost {
    async fn can_open(&self, item: i64) -> Result<bool, Fail> {
        Ok(self.server.books.contains(&item))
    }

    async fn my_settings(&self) -> Result<Map<String, Value>, Fail> {
        let mut out: Map<String, Value> = [("zoom", json!("width")), ("twoPages", json!(false)), ("pageColour", json!("normal"))]
            .into_iter()
            .map(|(k, v)| (k.to_owned(), v))
            .collect();
        out.extend(self.server.mine.lock().unwrap().get(self.user).cloned().unwrap_or_default());
        Ok(out)
    }

    async fn set_my_settings(&self, values: Map<String, Value>) -> Result<(), Fail> {
        let mut all = self.server.mine.lock().unwrap();
        let mine = all.entry(self.user).or_default();
        for (k, v) in values {
            if v.is_null() {
                mine.remove(&k);
            } else {
                mine.insert(k, v);
            }
        }
        Ok(())
    }

    async fn ink(&self) -> Option<Map<String, Value>> {
        if !self.server.ink_on {
            return None;
        }
        let chosen = self.server.ink.lock().unwrap().get(self.user).cloned().unwrap_or_default();
        Some(witty_ink::complete(&chosen).into_iter().collect())
    }

    async fn set_ink(&self, values: Map<String, Value>) -> Result<(), Fail> {
        if !self.server.ink_on {
            return Ok(());
        }
        let changes: witty_ink::Values = values.into_iter().collect();
        let clean = witty_ink::clean(&changes).map_err(Fail::bad)?;
        self.server.ink.lock().unwrap().entry(self.user).or_default().extend(clean);
        Ok(())
    }
}

/// A dictionary that knows two words and counts how often it was asked.
#[derive(Default)]
struct FakeDict {
    asked: Mutex<Vec<String>>,
    down: bool,
}

impl Dictionary for FakeDict {
    async fn entries(&self, word: &str) -> Result<Option<Value>, Fail> {
        self.asked.lock().unwrap().push(word.to_owned());
        if self.down {
            return Err(Fail::new(502, "PDF502", "the dictionary didn't answer"));
        }
        Ok(match word {
            "book" => Some(json!([{
                "word": "book", "phonetic": "/bʊk/", "origin": "ignored",
                "meanings": [{ "partOfSpeech": "noun", "synonyms": ["x"], "definitions": [{ "definition": "A set of pages.", "example": "A good book." }] }]
            }])),
            "it's" => Some(json!([{ "word": "it's", "meanings": [] }])),
            _ => None,
        })
    }
}

const ANN: &str = "2";
const BOB: &str = "3";
/// The books the stand-in server lets everyone open.
const BOOK: &str = "10";
const OTHER: &str = "11";

struct TestApp {
    state: State,
    server: Arc<Server>,
    _dir: tempfile::TempDir,
}

impl TestApp {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let server =
            Arc::new(Server { books: [10, 11].into_iter().collect(), mine: Mutex::default(), ink_on: true, ink: Mutex::default() });
        Self { state: State::new(Some(dir.path().join("data"))), server, _dir: dir }
    }

    fn db(&self) -> Arc<Db> {
        self.state.db().unwrap()
    }

    fn host(&self, user: &'static str) -> FakeHost {
        FakeHost { server: self.server.clone(), user }
    }

    async fn add(&self, user: &'static str, item: &str, body: Value) -> (u16, Value) {
        unpack(routes::do_add(&self.db(), &self.host(user), user, item, &serde_json::to_vec(&body).unwrap()).await)
    }

    fn list(&self, user: &'static str, item: &str) -> Vec<Value> {
        let (status, v) = unpack(routes::do_list(&self.db(), user, item));
        assert_eq!(status, 200);
        v["annotations"].as_array().unwrap().clone()
    }

    fn update(&self, user: &'static str, item: &str, id: &str, body: Value) -> (u16, Value) {
        unpack(routes::do_update(&self.db(), user, item, id, &serde_json::to_vec(&body).unwrap()))
    }

    async fn put(&self, user: &'static str, body: Value) -> (u16, Value) {
        unpack(routes::do_put_settings(&self.db(), &self.host(user), user, &serde_json::to_vec(&body).unwrap()).await)
    }

    async fn get(&self, user: &'static str) -> Value {
        let (status, v) = unpack(routes::do_get_settings(&self.db(), &self.host(user), user).await);
        assert_eq!(status, 200);
        v["values"].clone()
    }
}

/// The status and the JSON of an answer; a refusal is `{"code": ...}` with its status.
fn unpack(d: routes::Done) -> (u16, Value) {
    match d {
        Ok(a) => a,
        Err(f) => (f.status, json!({ "code": f.code, "detail": f.message })),
    }
}

fn highlight(page: i64, y: f64) -> Value {
    json!({ "kind": "highlight", "chapter": page, "pos": page as f64 + y, "quote": "some words", "color": "yellow",
        "data": json!([[page, 0.1, y, 0.5, 0.02]]).to_string() })
}

/// Every route api.json documents is one the program answers, with the same operation id, and the
/// reverse; each is for a signed-in person.
#[test]
fn integration_routes() {
    let api: Value = serde_json::from_str(include_str!("../../../api.json")).unwrap();
    let mut documented = vec![];
    for (path, item) in api["paths"].as_object().unwrap() {
        for (method, op) in item.as_object().unwrap() {
            documented.push((method.to_uppercase(), path.clone(), op["operationId"].as_str().unwrap().to_owned()));
            assert_eq!(op["x-witty-auth"], "user", "{method} {path}");
        }
    }
    let mut answered: Vec<_> = ROUTES.iter().map(|(m, p, o)| ((*m).to_owned(), (*p).to_owned(), (*o).to_owned())).collect();
    documented.sort();
    answered.sort();
    assert_eq!(documented, answered);
}

/// What the manifest says it is and asks for, matching what the program does.
#[test]
fn manifest_matches_the_program() {
    let m: Value = serde_json::from_str(include_str!("../../../witty.json")).unwrap();
    assert!(m["id"] == "wittypdf" && m["api"] == "7" && m["version"] == env!("CARGO_PKG_VERSION"), "{}", m["id"]);
    assert_eq!(m["server"], ">=0.10.0-alpha <0.11.0");
    let caps: Vec<&str> = m["permissions"].as_array().unwrap().iter().map(|p| p["capability"].as_str().unwrap()).collect();
    assert_eq!(caps, ["data", "library.read", "network", "features.use"]);
    assert_eq!(m["permissions"][3]["features"], json!(["reader.ink"]));
    assert_eq!(m["uses"], json!([{ "name": "reader.ink", "range": witty_ink::RANGE, "optional": true }]), "WittyInk is optional");
    for p in m["permissions"].as_array().unwrap() {
        assert!(!p["why"].as_str().unwrap().is_empty());
    }
    let net = m["permissions"].as_array().unwrap().iter().find(|p| p["capability"] == "network").unwrap();
    assert_eq!(net["hosts"], json!(["api.dictionaryapi.dev"]), "the dictionary's host, and no other");
    assert!(net.get("any").is_none());
    assert_eq!(m["data"]["personal"], true, "it keeps people's notes, so it must handle user.deleted");
    assert_eq!(m["data"]["backup"], "library");
    let events: Vec<String> = m["events"]["subscribe"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e.as_str().or_else(|| e["type"].as_str()).unwrap().to_owned())
        .collect();
    assert_eq!(events, [witty::events::USER_DELETED]);
    assert_eq!(m["routes"], "api.json");
    assert_eq!(m["settings"], "settings.json");
    let p = &m["processes"]["main"];
    assert_eq!(p["run"], "on-demand");
    assert_eq!(p["idleStop"], "2m");
    assert!(p["limits"]["memory"].as_str().is_some());
    // pdf is the one format, and the host serves the file: nothing takes the book apart here.
    assert_eq!(m["extends"]["readers"], json!([{ "formats": ["pdf"], "view": "read" }]));
    assert!(m["views"]["read"]["root"] == "web/dist/read" && m["views"]["read"]["fallback"] == false);
}

/// The settings page and the reader share these three, so they are `settings.json`'s own.
#[test]
fn person_keys_are_the_settings_of_the_page() {
    let s: Value = serde_json::from_str(include_str!("../../../settings.json")).unwrap();
    let props = s["properties"].as_object().unwrap();
    let mut names: Vec<&str> = props.keys().map(String::as_str).collect();
    names.sort_unstable();
    let mut keys = routes::PERSON_KEYS.to_vec();
    keys.sort_unstable();
    assert_eq!(names, keys);
    for (k, p) in props {
        assert_eq!(p["x-witty-scope"], "person", "{k}");
        // What the route accepts is what the page offers.
        let offered: Vec<Value> = p["enum"].as_array().cloned().unwrap_or_else(|| vec![json!(true), json!(false)]);
        for v in offered {
            assert!(routes::valid_choice(k, &v), "{k}={v}");
        }
        assert!(!routes::valid_choice(k, &json!("nonsense")), "{k}");
    }
}

#[test]
fn who_is_asking() {
    assert_eq!(who_of(None).unwrap_err().status, 401);
    let nobody = Person { id: String::new(), ..Person::default() };
    assert_eq!(who_of(Some(&nobody)).unwrap_err().status, 401);
    let ann = Person { id: ANN.into(), ..Person::default() };
    assert_eq!(who_of(Some(&ann)).unwrap(), ANN);
}

/// Notes are added, read back by place, changed and removed; the server's number and time are made here.
#[tokio::test]
async fn annotations_round_trip() {
    let t = TestApp::new();
    let (s, a) = t.add(ANN, BOOK, highlight(4, 0.5)).await;
    assert_eq!(s, 201, "{a}");
    let first = &a["annotation"];
    assert!(first["id"].as_i64().unwrap() > 0 && first["created"].as_i64().unwrap() > 1_600_000_000, "{first}");
    assert_eq!(first["kind"], "highlight");
    assert_eq!(first["prefix"], "", "what isn't said is empty");
    let (_, b) = t.add(ANN, BOOK, json!({ "kind": "bookmark", "chapter": 1, "pos": 1, "quote": "Page 2" })).await;
    let (_, c) = t.add(ANN, BOOK, json!({ "kind": "ink", "chapter": 4, "pos": 4.1, "color": "#0a2a7a", "data": "{\"t\":\"pen\"}" })).await;
    let listed = t.list(ANN, BOOK);
    let places: Vec<f64> = listed.iter().map(|a| a["pos"].as_f64().unwrap()).collect();
    assert_eq!(places, [1.0, 4.1, 4.5], "by place in the book");
    assert_eq!(listed[0]["id"], b["annotation"]["id"]);
    assert!(listed[0].get("data").is_none(), "no data, no field");
    assert_eq!(listed[1]["id"], c["annotation"]["id"]);

    let id = first["id"].as_i64().unwrap().to_string();
    let (s, u) = t.update(ANN, BOOK, &id, json!({ "color": "green", "note": "check this" }));
    assert_eq!(s, 200, "{u}");
    assert_eq!(u["annotation"]["color"], "green");
    assert_eq!(u["annotation"]["quote"], "some words", "what the body leaves out stays");
    assert_eq!(u["annotation"]["kind"], "highlight", "the kind can't change");
    let (_, again) = t.update(ANN, BOOK, &id, json!({ "kind": "bookmark", "data": "" }));
    assert_eq!(again["annotation"]["kind"], "highlight");
    assert!(again["annotation"].get("data").is_none(), "an empty data takes it away");
    assert_eq!(unpack(routes::do_delete(&t.db(), ANN, BOOK, &id)).0, 200);
    assert_eq!(t.list(ANN, BOOK).len(), 2);
    assert_eq!(unpack(routes::do_delete(&t.db(), ANN, BOOK, &id)).0, 404, "already gone");

    // A number is never used twice, so an undo that adds again gets a new one.
    let (_, d) = t.add(ANN, BOOK, highlight(0, 0.0)).await;
    assert!(d["annotation"]["id"].as_i64().unwrap() > id.parse::<i64>().unwrap());
}

/// What one person writes is theirs alone, in every route, and a number of another person's, or of
/// another book's, is nothing found.
#[tokio::test]
async fn each_person_has_their_own() {
    let t = TestApp::new();
    let (_, a) = t.add(ANN, BOOK, highlight(2, 0.1)).await;
    let id = a["annotation"]["id"].as_i64().unwrap().to_string();
    assert!(t.list(BOB, BOOK).is_empty(), "bob sees nothing of ann's");
    assert_eq!(t.update(BOB, BOOK, &id, json!({ "note": "mine now" })).0, 404);
    assert_eq!(unpack(routes::do_delete(&t.db(), BOB, BOOK, &id)).0, 404);
    assert_eq!(t.update(ANN, OTHER, &id, json!({ "note": "wrong book" })).0, 404, "another book's number");
    assert_eq!(unpack(routes::do_delete(&t.db(), ANN, OTHER, &id)).0, 404);
    let kept = t.list(ANN, BOOK);
    assert!(kept.len() == 1 && kept[0]["note"] == "", "ann's is untouched: {kept:?}");
    // Both have a first note of their own, and the same page doesn't mix them.
    let (_, b) = t.add(BOB, BOOK, highlight(2, 0.1)).await;
    assert_ne!(a["annotation"]["id"], b["annotation"]["id"]);
    assert_eq!(t.list(ANN, BOOK).len(), 1);
    assert_eq!(t.list(BOB, BOOK).len(), 1);
    assert!(t.list(ANN, OTHER).is_empty(), "notes belong to one book");
}

/// A book that doesn't exist, or one the person can't open, takes no notes; an address that isn't
/// a number is nothing found, never an error of ours.
#[tokio::test]
async fn books_that_are_not_theirs_to_open() {
    let t = TestApp::new();
    assert_eq!(t.add(ANN, "99", highlight(0, 0.0)).await.0, 404, "a book the server won't show");
    for bad in ["abc", "0", "-3", "1.5", "", "99999999999999999999"] {
        assert_eq!(t.add(ANN, bad, highlight(0, 0.0)).await.0, 404, "{bad:?}");
        assert_eq!(unpack(routes::do_list(&t.db(), ANN, bad)).0, 404, "{bad:?}");
        assert_eq!(t.update(ANN, BOOK, bad, json!({})).0, 404, "{bad:?}");
    }
    assert!(t.list(ANN, "99").is_empty(), "nothing kept, nothing to list");
    assert_eq!(t.db().count("SELECT COUNT(*) FROM annotations"), 0);
}

/// Bodies and fields over what a route takes are refused before anything is kept.
#[tokio::test]
async fn sizes_and_limits() {
    let t = TestApp::new();
    let body = |v: &Value| serde_json::to_vec(v).unwrap();
    let db = t.db();
    let host = t.host(ANN);
    // The body as a whole.
    let fat = vec![b' '; MAX_ANN_BODY + 1];
    assert_eq!(unpack(routes::do_add(&db, &host, ANN, BOOK, &fat).await).0, 413);
    assert_eq!(unpack(routes::do_update(&db, ANN, BOOK, "1", &fat)).0, 413);
    // Ink: 256 KB is the most, written out.
    let ink = |n: usize| json!({ "kind": "ink", "chapter": 0, "pos": 0.1, "data": "x".repeat(n) });
    assert_eq!(t.add(ANN, BOOK, ink(MAX_DATA)).await.0, 201);
    assert_eq!(t.add(ANN, BOOK, ink(MAX_DATA + 1)).await.0, 413);
    // Each text has its own.
    for (field, most) in [("quote", 8000), ("prefix", 1000), ("suffix", 1000), ("note", 16000), ("color", 64)] {
        let ok = json!({ "kind": "highlight", field: "é".repeat(most / 2) });
        let over = json!({ "kind": "highlight", field: "é".repeat(most / 2 + 1) });
        assert_eq!(t.add(ANN, BOOK, ok).await.0, 201, "{field}");
        assert_eq!(t.add(ANN, BOOK, over).await.0, 413, "{field}");
    }
    // Shapes.
    for (v, why) in [
        (json!({}), "no kind"),
        (json!({ "kind": "flag" }), "a kind that isn't one"),
        (json!({ "kind": "bookmark", "chapter": -1 }), "a page before the first"),
        (json!({ "kind": "bookmark", "chapter": 1_000_001 }), "a page after the last"),
        (json!({ "kind": "bookmark", "chapter": 1.5 }), "half a page"),
        (json!({ "kind": "bookmark", "pos": -0.5 }), "before the start"),
        (json!({ "kind": "bookmark", "pos": "top" }), "a place in words"),
        (json!({ "kind": "bookmark", "quote": 5 }), "a quote that isn't text"),
    ] {
        assert_eq!(t.add(ANN, BOOK, v).await.0, 400, "{why}");
    }
    assert_eq!(unpack(routes::do_add(&db, &host, ANN, BOOK, b"not json").await).0, 400);
    assert_eq!(unpack(routes::do_add(&db, &host, ANN, BOOK, &body(&json!([1]))).await).0, 400);
    // An update that doesn't fit changes nothing.
    let (_, a) = t.add(ANN, BOOK, highlight(1, 0.2)).await;
    let id = a["annotation"]["id"].as_i64().unwrap().to_string();
    assert_eq!(t.update(ANN, BOOK, &id, json!({ "note": "n".repeat(16001) })).0, 413);
    assert_eq!(t.update(ANN, BOOK, &id, json!({ "chapter": -2 })).0, 400);
    let kept = t.list(ANN, BOOK).into_iter().find(|x| x["id"] == a["annotation"]["id"]).unwrap();
    assert!(kept["note"] == "" && kept["chapter"] == 1, "{kept}");
}

/// The numbers: 20,000 a book, and the most a person may keep in all.
#[test]
fn caps_are_the_documented_numbers_and_hold() {
    assert_eq!((MAX_PER_BOOK, MAX_DATA, MAX_SETTINGS), (20_000, 262_144, 16_384));
    const { assert!(MAX_PER_PERSON > MAX_PER_BOOK) };
    let dir = tempfile::tempdir().unwrap();
    let db = Db::open(dir.path()).unwrap();
    let a = crate::model::Input { kind: Some("bookmark".into()), ..Default::default() }.into_new().unwrap();
    for _ in 0..3 {
        assert!(db.add("1", 7, &a, 3, 5).unwrap().is_some());
    }
    assert!(db.add("1", 7, &a, 3, 5).unwrap().is_none(), "a fourth on the book");
    assert!(db.add("1", 8, &a, 3, 5).unwrap().is_some(), "another book has room");
    assert!(db.add("1", 9, &a, 3, 5).unwrap().is_some());
    assert!(db.add("1", 9, &a, 3, 5).unwrap().is_none(), "the sixth in all");
    assert!(db.add("2", 7, &a, 3, 5).unwrap().is_some(), "someone else's count is theirs");
}

#[test]
fn a_full_book_says_so() {
    let f = Fail::full("x");
    assert_eq!((f.status, f.code), (409, "PDF409"));
}

/// What the module keeps is there after the process stops and starts again, and a backup's flush
/// leaves a file that holds it all.
#[tokio::test]
async fn notes_survive_a_restart() {
    let t = TestApp::new();
    t.add(ANN, BOOK, highlight(3, 0.3)).await;
    t.put(ANN, json!({ "values": { "books": { "k": { "zoom": 1.5 } } } })).await;
    t.state.flush().unwrap();
    t.state.restore();
    assert_eq!(t.list(ANN, BOOK).len(), 1);
    assert_eq!(t.get(ANN).await["books"]["k"]["zoom"], 1.5);
    assert_eq!(t.db().count("SELECT COUNT(*) FROM schema"), 1, "the schema isn't run twice");
}

/// The reader's choices: the three of settings.json live at the server, so its settings page and
/// the reader agree; everything else is kept here, a person's own.
#[tokio::test]
async fn settings_are_one_store_for_the_page_and_the_reader() {
    let t = TestApp::new();
    let v = t.get(ANN).await;
    assert_eq!(
        (&v["zoom"], &v["twoPages"], &v["pageColour"]),
        (&json!("width"), &json!(false), &json!("normal")),
        "defaults come from the server"
    );
    assert_eq!(
        v.as_object().unwrap().keys().filter(|k| !witty_ink::is_ink_key(k)).count(),
        3,
        "the page's three, and the study tools' eight from WittyInk"
    );

    // The reader sets a choice of the page and one of its own.
    let (s, v) = t
        .put(ANN, json!({ "values": { "pageColour": "sepia", "twoPages": true, "ink": { "tool": "pen" }, "labels": { "yellow": "Key" } } }))
        .await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["values"]["pageColour"], "sepia");
    assert_eq!(t.server.mine.lock().unwrap()[ANN]["pageColour"], "sepia", "it went to the server's own store");
    assert_eq!(t.server.mine.lock().unwrap()[ANN]["twoPages"], true);
    assert!(!t.server.mine.lock().unwrap()[ANN].contains_key("ink"), "what only the reader has isn't sent there");
    assert_eq!(t.db().settings(ANN).unwrap().len(), 2, "the module keeps those two");
    assert!(!t.db().settings(ANN).unwrap().contains_key("pageColour"), "and not the page's");

    // The settings page changes one: the reader reads it.
    t.server.mine.lock().unwrap().get_mut(&ANN).unwrap().insert("zoom".into(), json!("page"));
    let v = t.get(ANN).await;
    assert_eq!((&v["zoom"], &v["pageColour"], &v["ink"]["tool"]), (&json!("page"), &json!("sepia"), &json!("pen")));

    // Merging, and null.
    t.put(ANN, json!({ "values": { "ink": null, "penSeen": true } })).await;
    let v = t.get(ANN).await;
    assert!(v.get("ink").is_none() && v["penSeen"] == true && v["labels"]["yellow"] == "Key", "{v}");
    t.put(ANN, json!({ "values": { "pageColour": null } })).await;
    assert_eq!(t.get(ANN).await["pageColour"], "normal", "null puts the page's default back");

    // Nobody else's are touched.
    let other = t.get(BOB).await;
    assert!(other.get("labels").is_none() && other["pageColour"] == "normal" && other["twoPages"] == false, "{other}");
}

/// The handwriting and colour choices are WittyInk's, the same in every reader: read from there, sent
/// there, and never kept by this module.
#[tokio::test]
async fn study_tools_are_wittyinks() {
    let t = TestApp::new();
    let v = t.get(ANN).await;
    assert_eq!((&v["pressure"], &v["penOnly"], &v["meaningYellow"]), (&json!(true), &json!(false), &json!("")), "its defaults");
    let (_, answer) = unpack(routes::do_get_settings(&t.db(), &t.host(ANN), ANN).await);
    assert_eq!(answer["define"], true, "this module has a dictionary");

    let (s, v) = t.put(ANN, json!({ "values": { "penOnly": true, "meaningGreen": "  Key idea ", "zoom": "page", "books": {} } })).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!((&v["values"]["penOnly"], &v["values"]["meaningGreen"]), (&json!(true), &json!("Key idea")));
    assert_eq!(t.server.ink.lock().unwrap()[ANN]["penOnly"], true, "it went to WittyInk");
    assert!(!t.db().settings(ANN).unwrap().contains_key("penOnly"), "this module keeps none of it");
    assert!(!t.db().settings(ANN).unwrap().contains_key("meaningGreen"));
    assert_eq!(t.get(BOB).await["penOnly"], false, "another person's are their own");

    // A value WittyInk refuses is a 400, and nothing of the request is kept.
    let (s, _) = t.put(ANN, json!({ "values": { "meaningBlue": "x".repeat(41), "books": { "k": { "zoom": 2 } } } })).await;
    assert_eq!(s, 400);
    let (s, _) = t.put(ANN, json!({ "values": { "pressure": "yes" } })).await;
    assert_eq!(s, 400);
    assert_eq!(t.db().settings(ANN).unwrap()["books"], json!({}), "the request that was refused kept nothing");
}

/// Without WittyInk the reader keeps working: its study-tool choices are its defaults and are dropped.
#[tokio::test]
async fn without_wittyink_the_reader_still_works() {
    let mut t = TestApp::new();
    t.server = Arc::new(Server { books: [10].into_iter().collect(), mine: Mutex::default(), ink_on: false, ink: Mutex::default() });
    let v = t.get(ANN).await;
    assert!(v.get("pressure").is_none(), "nothing of WittyInk's: the kit has its own defaults");
    let (s, v) = t.put(ANN, json!({ "values": { "penOnly": true, "pageColour": "dark" } })).await;
    assert_eq!(s, 200, "{v}");
    assert!(v["values"].get("penOnly").is_none());
    assert_eq!(v["values"]["pageColour"], "dark");
}

#[tokio::test]
async fn settings_refuse_what_does_not_fit() {
    let t = TestApp::new();
    assert_eq!(t.put(ANN, json!({ "values": { "zoom": "huge" } })).await.0, 400);
    assert_eq!(t.put(ANN, json!({ "values": { "zoom": 2 } })).await.0, 400, "a percent isn't the page's choice");
    assert_eq!(t.put(ANN, json!({ "values": { "twoPages": "yes" } })).await.0, 400);
    assert_eq!(t.put(ANN, json!({ "values": { "pageColour": "red" } })).await.0, 400);
    assert_eq!(t.put(ANN, json!({ "values": { "": 1 } })).await.0, 400);
    assert_eq!(t.put(ANN, json!({ "values": { "a b": 1 } })).await.0, 400);
    assert_eq!(t.put(ANN, json!({ "values": { "k".repeat(65): 1 } })).await.0, 400);
    assert_eq!(t.put(ANN, json!({ "nope": {} })).await.0, 400);
    assert_eq!(t.put(ANN, json!({ "values": [] })).await.0, 400);
    // One bad choice means none are kept, the good ones with it.
    assert_eq!(t.put(ANN, json!({ "values": { "labels": { "red": "x" }, "zoom": "huge" } })).await.0, 400);
    assert!(t.db().settings(ANN).unwrap().is_empty());
    assert!(t.server.mine.lock().unwrap().is_empty());
    // The request is at most 16 KB.
    let big = json!({ "values": { "blob": "x".repeat(MAX_SETTINGS) } });
    assert_eq!(t.put(ANN, big).await.0, 413);
    // So is what is kept: two that fit alone, and not together.
    assert_eq!(t.put(ANN, json!({ "values": { "a": "x".repeat(9000) } })).await.0, 200);
    assert_eq!(t.put(ANN, json!({ "values": { "b": "y".repeat(9000) } })).await.0, 413);
    let v = t.get(ANN).await;
    assert!(v.get("a").is_some() && v.get("b").is_none());
    // Replacing a value counts the new one, not both.
    assert_eq!(t.put(ANN, json!({ "values": { "a": "z".repeat(9000) } })).await.0, 200);
    assert_eq!(t.put(ANN, json!({ "values": { "a": null } })).await.0, 200);
    assert_eq!(t.put(ANN, json!({ "values": { "b": "y".repeat(9000) } })).await.0, 200);
}

/// The dictionary: one ask for each word, and what is said is trimmed.
#[tokio::test]
async fn definitions() {
    let dir = tempfile::tempdir().unwrap();
    let db = Db::open(dir.path()).unwrap();
    let dict = FakeDict::default();
    let (s, v) = unpack(routes::do_define(&db, &dict, Some("Book!")).await);
    assert_eq!(s, 200, "{v}");
    let d = &v["definitions"][0];
    assert_eq!((&d["word"], &d["phonetic"]), (&json!("book"), &json!("/bʊk/")));
    assert_eq!(d["meanings"][0]["partOfSpeech"], "noun");
    assert_eq!(d["meanings"][0]["definitions"][0], json!({ "definition": "A set of pages.", "example": "A good book." }));
    assert!(d.get("origin").is_none() && d["meanings"][0].get("synonyms").is_none(), "only what the reader draws");
    // Asked again, in any case, it is kept: the dictionary hears the word once.
    assert_eq!(unpack(routes::do_define(&db, &dict, Some("BOOK")).await).1, v);
    // A word it doesn't know has no definitions, and isn't asked again either.
    assert_eq!(unpack(routes::do_define(&db, &dict, Some("zzyzx")).await).1, json!({ "definitions": [] }));
    unpack(routes::do_define(&db, &dict, Some("zzyzx")).await);
    // The curly apostrophe is the straight one.
    assert_eq!(unpack(routes::do_define(&db, &dict, Some("it\u{2019}s")).await).0, 200);
    assert_eq!(*dict.asked.lock().unwrap(), ["book", "zzyzx", "it's"]);
}

#[tokio::test]
async fn definitions_ask_for_a_word() {
    let dir = tempfile::tempdir().unwrap();
    let db = Db::open(dir.path()).unwrap();
    let dict = FakeDict::default();
    for word in [None, Some(""), Some("123"), Some("  "), Some("!?"), Some(&"a".repeat(41)[..])] {
        assert_eq!(unpack(routes::do_define(&db, &dict, word).await).0, 400, "{word:?}");
    }
    assert_eq!(unpack(routes::do_define(&db, &dict, Some(&"a".repeat(40)[..])).await).0, 200, "40 letters is the most");
    assert_eq!(define::clean("Ré-sumé's 2").unwrap(), "ré-sumé's", "letters, apostrophes and hyphens stay");
    assert_eq!(dict.asked.lock().unwrap().len(), 1, "a refused word is never sent anywhere");
}

#[tokio::test]
async fn a_dictionary_that_is_down_is_a_502_and_is_not_kept() {
    let dir = tempfile::tempdir().unwrap();
    let db = Db::open(dir.path()).unwrap();
    let down = FakeDict { down: true, ..Default::default() };
    assert_eq!(unpack(routes::do_define(&db, &down, Some("book")).await).0, 502);
    let up = FakeDict::default();
    assert_eq!(unpack(routes::do_define(&db, &up, Some("book")).await).0, 200, "asked again when it is back");
    assert_eq!(up.asked.lock().unwrap().len(), 1);
}

#[test]
fn what_the_dictionary_says_is_cut_to_size() {
    let long = "w".repeat(2000);
    let entry = json!({ "word": "x", "meanings": (0..10).map(|i| json!({
        "partOfSpeech": format!("kind{i}"),
        "definitions": (0..10).map(|_| json!({ "definition": long, "example": long })).collect::<Vec<_>>()
    })).collect::<Vec<_>>() });
    let out = define::trim(&json!([entry, entry, entry, entry, "not an entry", 5]));
    assert_eq!(out.len(), 3, "three entries");
    assert_eq!(out[0]["meanings"].as_array().unwrap().len(), 6);
    let defs = out[0]["meanings"][0]["definitions"].as_array().unwrap();
    assert_eq!(defs.len(), 4);
    assert_eq!(defs[0]["definition"].as_str().unwrap().len(), 500);
    assert_eq!(defs[0]["example"].as_str().unwrap().len(), 300);
    assert!(define::trim(&json!({ "title": "No Definitions Found" })).is_empty(), "the dictionary's own 'not found' is none");
}

#[test]
fn the_dictionary_remembers_a_month_and_a_couple_of_thousand_words() {
    let dir = tempfile::tempdir().unwrap();
    let clock = Arc::new(Mutex::new(1_000_000_i64));
    let c = clock.clone();
    let db = Db::open_at(dir.path(), Box::new(move || *c.lock().unwrap())).unwrap();
    db.keep_definition("old", "[]").unwrap();
    assert!(db.definition("old", define::KEEP_SECONDS).unwrap().is_some());
    *clock.lock().unwrap() += define::KEEP_SECONDS + 1;
    assert!(db.definition("old", define::KEEP_SECONDS).unwrap().is_none(), "a month on, it is asked again");
    for i in 0..(crate::store::MAX_CACHED_WORDS + 50) {
        *clock.lock().unwrap() += 1;
        db.keep_definition(&format!("w{i}"), "[]").unwrap();
    }
    assert_eq!(db.count("SELECT COUNT(*) FROM definitions"), crate::store::MAX_CACHED_WORDS);
    assert!(db.definition("w0", i64::MAX / 4).unwrap().is_none(), "the oldest went");
    assert!(db.definition(&format!("w{}", crate::store::MAX_CACHED_WORDS + 49), 100).unwrap().is_some());
}

/// An account that is deleted takes its notes and choices; nobody else's.
#[tokio::test]
async fn user_deleted_forgets_a_person() {
    let t = TestApp::new();
    t.add(ANN, BOOK, highlight(1, 0.1)).await;
    t.add(ANN, OTHER, highlight(1, 0.1)).await;
    t.add(BOB, BOOK, highlight(1, 0.1)).await;
    t.put(ANN, json!({ "values": { "labels": { "red": "x" } } })).await;
    t.put(BOB, json!({ "values": { "labels": { "red": "y" } } })).await;
    t.state.heard(witty::events::USER_DELETED, &json!({ "user": ANN })).unwrap();
    assert!(t.list(ANN, BOOK).is_empty() && t.list(ANN, OTHER).is_empty());
    assert!(t.db().settings(ANN).unwrap().is_empty());
    assert_eq!(t.list(BOB, BOOK).len(), 1, "bob's stay");
    assert_eq!(t.db().settings(BOB).unwrap().len(), 1);
    // Other events, and an event with no person, change nothing.
    t.state.heard("library.removed", &json!({ "library": "1" })).unwrap();
    t.state.heard(witty::events::USER_DELETED, &json!({})).unwrap();
    t.state.heard(witty::events::USER_DELETED, &json!({ "user": "" })).unwrap();
    assert_eq!(t.list(BOB, BOOK).len(), 1);
}

#[test]
fn uninstall_and_quiet() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let s = State::new(Some(data.clone()));
    s.db().unwrap().keep_definition("a", "[]").unwrap();
    assert!(data.exists());
    s.uninstall(false).unwrap();
    assert!(data.exists(), "kept when the person keeps it");
    s.quiesce().unwrap();
    assert_eq!(s.db().err().unwrap().status, 503, "no more writes after quiesce");
    s.restore();
    assert!(s.db().is_ok());
    s.uninstall(true).unwrap();
    assert!(!data.exists());
    s.uninstall(true).unwrap();
    assert_eq!(s.db().err().unwrap().status, 503);
    assert_eq!(State::new(None).db().err().unwrap().status, 503, "no data folder, no data");
}

#[test]
fn refusals_are_problems() {
    let p: witty::Problem = Fail::bad("no").into();
    assert_eq!((p.status, p.code.as_str()), (400, "PDF400"));
    assert_eq!(Fail::from_host(&witty::Problem::new(404, "X", "x", "")).status, 404);
    assert_eq!(Fail::from_host(&witty::Problem::new(403, "X", "x", "")).status, 404, "not theirs is not there");
    assert_eq!(Fail::from_host(&witty::Problem::new(500, "X", "x", "")).status, 500);
}
