// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 WittyWilla and contributors

//! Every route, over an in-memory stand-in for the server's Host API: who may open which book,
//! and what each person has set on `settings.json`. The routes are run through the functions the
//! router calls (`routes::do_*`); `witty test` runs the real process and checks every route against
//! `api.json`.

use crate::define::{self, Dictionary};
use crate::host::{FileId, FileRef, Hosting, ItemInfo, Put};
use crate::model::{Fail, MAX_SETTINGS};
use crate::notes;
use crate::pages;
use crate::room::Rooms;
use crate::routes::{self, App, ROUTES, who_of};
use crate::scan::{self, Cover};
use crate::sources::{Fut, Library, Viewer};
use crate::state::State;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex};
use witty::Problem;
use witty::host::{Item, ItemPage, ListItemsParams};
use witty::module::{Person, PersonKindsOff};
use witty_pdf::ink::file::{File, Fingerprint};
use witty_pdf::ink::notes::{MOST_BODY, MOST_DATA, MOST_NOTES, Note};
use witty_pdf::ink::shared::{Add, List, Remove};
use witty_pdf::store::Db;

/// The server, as far as the module can tell.
#[derive(Default)]
struct Server {
    /// Each book and the bytes of its file.
    files: HashMap<String, Vec<u8>>,
    /// Books that a person may not see.
    hidden: Mutex<HashSet<(String, String)>>,
    /// The administrator's settings of the module.
    settings: Mutex<BTreeMap<String, Value>>,
    /// The posters that were set.
    posters: Mutex<HashMap<String, Vec<u8>>>,
    /// What each person has set for themselves.
    mine: Mutex<HashMap<&'static str, Map<String, Value>>>,
    /// Whether WittyInk is installed, and what each person has chosen for the study tools there.
    ink_on: bool,
    ink: Mutex<HashMap<&'static str, witty_ink::Values>>,
    /// Where the host has each person in every book.
    progress: Mutex<HashMap<String, witty_pdf::ink::Place>>,
}

impl Server {
    fn with(books: &[&str], ink_on: bool) -> Arc<Self> {
        let files = books.iter().map(|b| ((*b).to_owned(), format!("the bytes of {b}").into_bytes())).collect();
        Arc::new(Self { files, ink_on, ..Self::default() })
    }

    fn hide(&self, user: &str, item: &str) {
        self.hidden.lock().unwrap().insert((user.into(), item.into()));
    }

    fn sees(&self, user: &str, item: &str) -> bool {
        self.files.contains_key(item) && !self.hidden.lock().unwrap().contains(&(user.into(), item.into()))
    }
}

#[derive(Clone)]
struct FakeHost {
    server: Arc<Server>,
    user: &'static str,
}

impl FakeHost {
    fn item_of(&self, id: &str) -> Item {
        serde_json::from_value(json!({
            "id": id, "library": "1", "kind": "book", "title": format!("Book {id}"),
            "files": [{"index": 0, "name": format!("{id}.pdf"), "path": format!("{id}.pdf"), "size": self.server.files[id].len()}],
            "fields": {"wittypdf.author": "Ann Lee"},
        }))
        .unwrap()
    }
}

impl Library for FakeHost {
    fn list<'a>(&'a self, _: &'a ListItemsParams) -> Fut<'a, Result<ItemPage, Problem>> {
        let mut ids: Vec<&String> = self.server.files.keys().filter(|i| self.server.sees(self.user, i)).collect();
        ids.sort();
        let items: Vec<Item> = ids.into_iter().map(|i| self.item_of(i)).collect();
        Box::pin(async move { Ok(ItemPage { items, ..Default::default() }) })
    }

    fn get<'a>(&'a self, id: &'a str) -> Fut<'a, Result<Item, Problem>> {
        Box::pin(
            async move { if self.server.sees(self.user, id) { Ok(self.item_of(id)) } else { Err(Problem::new(404, "WM2003", "no", "")) } },
        )
    }

    fn mark<'a>(&'a self, _: &'a str, _: &'a str, _: bool) -> Fut<'a, Result<(), Problem>> {
        Box::pin(async { Ok(()) })
    }
}

impl Hosting for FakeHost {
    async fn item(&self, id: &str) -> Result<ItemInfo, Fail> {
        let size = self.server.files.get(id).ok_or_else(Fail::not_found)?.len() as u64;
        let file = FileRef { index: 0, name: format!("{id}.pdf"), path: format!("{id}.pdf"), size };
        Ok(ItemInfo {
            id: id.into(),
            library: "1".into(),
            kind: "book".into(),
            title: format!("Book {id}"),
            files: vec![file],
            ..Default::default()
        })
    }

    async fn visible(&self, id: &str) -> Result<(), Fail> {
        if self.server.sees(self.user, id) { Ok(()) } else { Err(Fail::not_found()) }
    }

    async fn progress(&self, _: &str, person: &str) -> Result<Option<witty_pdf::ink::Place>, Fail> {
        Ok(self.server.progress.lock().unwrap().get(person).cloned())
    }

    async fn read(&self, file: &FileId, start: u64, len: u64) -> Result<Vec<u8>, Fail> {
        let all = self.server.files.get(&file.item).ok_or_else(Fail::not_found)?;
        let from = (start as usize).min(all.len());
        Ok(all[from..(from + len as usize).min(all.len())].to_vec())
    }

    async fn put_poster(&self, item: &str, _: &str, data: Vec<u8>) -> Result<Put, Fail> {
        self.server.posters.lock().unwrap().insert(item.into(), data);
        Ok(Put::Done)
    }

    async fn settings(&self) -> Result<BTreeMap<String, Value>, Fail> {
        Ok(self.server.settings.lock().unwrap().clone())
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
const BOB: &str = "bob";
/// The books the stand-in server lets everyone open.
const BOOK: &str = "10";
const OTHER: &str = "a-name_11";

struct TestApp {
    app: App,
    server: Arc<Server>,
    _dir: tempfile::TempDir,
}

fn bytes(v: &Value) -> Vec<u8> {
    serde_json::to_vec(v).unwrap()
}

/// An answer as a route gives it.
fn got(status: u16, r: Result<Value, Fail>) -> (u16, Value) {
    unpack(r.map(|v| (status, v)))
}

impl TestApp {
    fn new() -> Self {
        Self::over(Server::with(&[BOOK, OTHER], true))
    }

    fn over(server: Arc<Server>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let mut app = App::new(State::new(Some(dir.path().join("data"))));
        app.work = scan::Work::with(Rooms::Here);
        Self { app, server, _dir: dir }
    }

    fn db(&self) -> Arc<Db> {
        self.app.state.db().unwrap()
    }

    fn host(&self, user: &'static str) -> FakeHost {
        FakeHost { server: self.server.clone(), user }
    }

    async fn add(&self, user: &'static str, item: &str, body: Value) -> (u16, Value) {
        got(201, notes::add(&self.app, &self.host(user), user, item, &bytes(&body)).await)
    }

    async fn list(&self, user: &'static str, item: &str) -> Vec<Value> {
        let v = notes::list(&self.app, &self.host(user), user, item).await.unwrap();
        v["annotations"].as_array().unwrap().clone()
    }

    async fn update(&self, user: &'static str, item: &str, id: &str, body: Value) -> (u16, Value) {
        got(200, notes::update(&self.app, &self.host(user), user, item, id, &bytes(&body)).await)
    }

    async fn delete(&self, user: &'static str, item: &str, id: &str) -> u16 {
        got(200, notes::remove(&self.app, &self.host(user), user, item, id).await).0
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
/// reverse; the five an app's own reader asks for are the host's, each other is for a signed-in person.
#[test]
fn integration_routes() {
    let api: Value = serde_json::from_str(include_str!("../../../api.json")).unwrap();
    let mut documented = vec![];
    for (path, item) in api["paths"].as_object().unwrap() {
        for (method, op) in item.as_object().unwrap() {
            documented.push((method.to_uppercase(), path.clone(), op["operationId"].as_str().unwrap().to_owned()));
            let id = op["operationId"].as_str().unwrap();
            let hosts = ["readerInfo", "readerPage", "readerWords", "readerChapter", "readerSearch"].contains(&id);
            assert_eq!(op["x-witty-auth"], if hosts { "host" } else { "user" }, "{method} {path}");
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
    let wanted = [
        "data",
        "features.provide",
        "features.use",
        "history.read",
        "history.write",
        "library.read",
        "library.write",
        "media.read",
        "programs",
        "network",
    ];
    assert_eq!(caps, wanted);
    let of = |cap: &str| m["permissions"].as_array().unwrap().iter().find(|p| p["capability"] == cap).unwrap().clone();
    for cap in ["history.read", "history.write", "network"] {
        assert_eq!(of(cap)["optional"], true, "{cap}: without it the reader still works");
    }
    // The box lets a module start a process only when it asks: without this no page is drawn.
    if include_str!("room.rs").contains("Command::new") {
        assert_eq!(of("programs")["programs"], json!(["main"]));
    }
    assert_eq!(of("features.use")["features"], json!(["reader.ink"]));
    assert_eq!(of("features.provide")["features"], json!(["notes.pdf"]));
    assert_eq!(m["provides"][0]["name"], "notes.pdf");
    assert_eq!(m["provides"][0]["version"], witty_pdf::ink::shared::VERSION);
    assert_eq!(m["uses"], json!([{ "name": "reader.ink", "range": witty_ink::RANGE, "optional": true }]), "WittyInk is optional");
    for p in m["permissions"].as_array().unwrap() {
        assert!(!p["why"].as_str().unwrap().is_empty());
    }
    let net = m["permissions"].as_array().unwrap().iter().find(|p| p["capability"] == "network").unwrap();
    assert_eq!(net["hosts"], json!(["api.dictionaryapi.dev"]), "the dictionary's host, and no other");
    assert!(net.get("any").is_none());
    assert_eq!(m["data"]["personal"], true, "it keeps people's notes, so it must handle user.deleted");
    assert_eq!(m["data"]["backup"], "saves");
    let events: Vec<String> = m["events"]["subscribe"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e.as_str().or_else(|| e["type"].as_str()).unwrap().to_owned())
        .collect();
    use witty::events as ev;
    assert_eq!(
        events,
        [ev::USER_DELETED, ev::LIBRARY_ITEM_ADDED, ev::LIBRARY_ITEM_CHANGED, ev::LIBRARY_ITEM_REMOVED, ev::LIBRARY_SCAN_FINISHED]
    );
    assert_eq!(m["extends"]["scan"]["extensions"], json!([witty_pdf::formats::EXTENSION]));
    assert_eq!(m["routes"], "api.json");
    assert_eq!(m["settings"], "settings.json");
    let p = &m["processes"]["main"];
    assert_eq!(p["run"], "on-demand");
    assert_eq!(p["idleStop"], "2m");
    assert!(p["limits"]["memory"].as_str().is_some());
    // pdf is the one format, and the host asks the module for its pages, words and search.
    assert_eq!(m["extends"]["readers"], json!([{ "formats": ["pdf"], "view": "read", "book": true }]));
    assert!(m["views"]["read"]["root"] == "web/dist/read" && m["views"]["read"]["fallback"] == false);
}

/// Every source and command of the pages is answered, and by nothing else.
#[test]
fn the_pages_ask_for_what_there_is() {
    let s: Value = serde_json::from_str(include_str!("../../../screens.json")).unwrap();
    let names = |list: &str, key: &str| -> Vec<String> {
        s[list].as_array().unwrap().iter().map(|x| x[key].as_str().unwrap()["wittypdf.".len()..].to_owned()).collect()
    };
    assert_eq!(names("sources", "type"), crate::sources::SOURCES);
    assert_eq!(names("commands", "op"), crate::sources::COMMANDS);
}

/// The settings page and the reader share these three, so they are `settings.json`'s own. The dictionary's switch is the
/// administrator's.
#[test]
fn person_keys_are_the_settings_of_the_page() {
    let s: Value = serde_json::from_str(include_str!("../../../settings.json")).unwrap();
    let mut props = s["properties"].as_object().unwrap().clone();
    let dictionary = props.remove("dictionary").unwrap();
    assert!(dictionary.get("x-witty-scope").is_none() && dictionary["default"] == true, "{dictionary}");
    let mut names: Vec<&str> = props.keys().map(String::as_str).collect();
    names.sort_unstable();
    let mut keys = routes::PERSON_KEYS.to_vec();
    keys.sort_unstable();
    assert_eq!(names, keys);
    for (k, p) in &props {
        assert_eq!(p["x-witty-scope"], "person", "{k}");
        // What the route accepts is what the page offers.
        let offered: Vec<Value> = p["oneOf"]
            .as_array()
            .map(|c| c.iter().map(|c| c["const"].clone()).collect())
            .unwrap_or_else(|| vec![json!(true), json!(false)]);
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
    let no_books = Person { kinds_off: vec![PersonKindsOff::Read], ..ann };
    assert_eq!(who_of(Some(&no_books)).unwrap_err().status, 404, "a profile that may not read has no reader");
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
    let listed = t.list(ANN, BOOK).await;
    let places: Vec<f64> = listed.iter().map(|a| a["pos"].as_f64().unwrap()).collect();
    assert_eq!(places, [1.0, 4.1, 4.5], "by place in the book");
    assert_eq!(listed[0]["id"], b["annotation"]["id"]);
    assert!(listed[0].get("data").is_none(), "no data, no field");
    assert_eq!(listed[1]["id"], c["annotation"]["id"]);

    let id = first["id"].as_i64().unwrap().to_string();
    assert_eq!(t.update(ANN, BOOK, &id, json!({ "color": "green", "note": "check this" })).await.0, 200);
    assert_eq!(t.update(ANN, BOOK, &id, json!({ "note": "check that", "quote": "not these", "kind": "bookmark" })).await.0, 200);
    let now = t.list(ANN, BOOK).await.into_iter().find(|a| a["id"] == first["id"]).unwrap();
    assert_eq!((&now["color"], &now["note"]), (&json!("green"), &json!("check that")), "what the body leaves out stays");
    assert_eq!((&now["quote"], &now["kind"]), (&json!("some words"), &json!("highlight")), "nothing else can change");
    assert_eq!(t.delete(ANN, BOOK, &id).await, 200);
    assert_eq!(t.list(ANN, BOOK).await.len(), 2);
    assert_eq!(t.delete(ANN, BOOK, &id).await, 404, "already gone");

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
    assert!(t.list(BOB, BOOK).await.is_empty(), "bob sees nothing of ann's");
    assert_eq!(t.update(BOB, BOOK, &id, json!({ "note": "mine now" })).await.0, 404);
    assert_eq!(t.delete(BOB, BOOK, &id).await, 404);
    assert_eq!(t.update(ANN, OTHER, &id, json!({ "note": "wrong book" })).await.0, 404, "another book's number");
    assert_eq!(t.delete(ANN, OTHER, &id).await, 404);
    let kept = t.list(ANN, BOOK).await;
    assert!(kept.len() == 1 && kept[0]["note"] == "", "ann's is untouched: {kept:?}");
    // Both have a first note of their own, and the same page doesn't mix them.
    let (_, b) = t.add(BOB, BOOK, highlight(2, 0.1)).await;
    assert_ne!(a["annotation"]["id"], b["annotation"]["id"]);
    assert_eq!(t.list(ANN, BOOK).await.len(), 1);
    assert_eq!(t.list(BOB, BOOK).await.len(), 1);
    assert!(t.list(ANN, OTHER).await.is_empty(), "notes belong to one book");
}

/// A book that doesn't exist, or one the person can't open (any more), gives and takes nothing, on every route; an address
/// that isn't an item's id is nothing found, never an error of ours.
#[tokio::test]
async fn books_that_are_not_theirs_to_open() {
    let t = TestApp::new();
    let (_, a) = t.add(ANN, BOOK, highlight(0, 0.0)).await;
    let id = a["annotation"]["id"].as_i64().unwrap().to_string();
    t.server.hide(ANN, BOOK);
    let host = t.host(ANN);
    let place = bytes(&json!({ "position": 1, "total": 2, "done": false }));
    let long = "x".repeat(129);
    for item in [BOOK, "99", "", "a/b", "é", &long] {
        let answers = [
            ("list", got(200, notes::list(&t.app, &host, ANN, item).await).0),
            ("add", t.add(ANN, item, highlight(0, 0.0)).await.0),
            ("update", t.update(ANN, item, &id, json!({ "note": "x" })).await.0),
            ("remove", t.delete(ANN, item, &id).await),
            ("place", got(200, notes::get_place(&t.app, &host, ANN, item).await).0),
            ("put place", got(200, notes::put_place(&t.app, &host, ANN, item, &place).await).0),
            ("markdown", notes::save_markdown(&t.app, &host, &host, ANN, item).await.map_or_else(|f| f.status, |_| 200)),
            ("file", notes::save_file(&t.app, &host, &host, ANN, item).await.map_or_else(|f| f.status, |_| 200)),
        ];
        for (what, status) in answers {
            assert_eq!(status, 404, "{what} of {item:?}");
        }
    }
    for bad in ["abc", "0", "-3", "1.5", ""] {
        assert_eq!(t.delete(BOB, BOOK, bad).await, 404, "{bad:?}");
    }
    assert_eq!(t.db().count("SELECT COUNT(*) FROM annotations"), 1, "ann's note is kept for when she may open it again");
    assert_eq!(t.db().count("SELECT COUNT(*) FROM places"), 0);
}

/// What doesn't fit is refused before anything is kept, and words that are too long are cut.
#[tokio::test]
async fn sizes_and_limits() {
    let t = TestApp::new();
    let host = t.host(ANN);
    let fat = vec![b' '; MOST_BODY + 1];
    assert_eq!(got(201, notes::add(&t.app, &host, ANN, BOOK, &fat).await).0, 413);
    assert_eq!(got(200, notes::update(&t.app, &host, ANN, BOOK, "1", &fat).await).0, 413);
    let ink = |n: usize| json!({ "kind": "ink", "data": format!("\"{}\"", "x".repeat(n - 2)) });
    assert_eq!(t.add(ANN, BOOK, ink(MOST_DATA)).await.0, 201);
    assert_eq!(t.add(ANN, BOOK, ink(MOST_DATA + 1)).await.0, 413);
    let (_, a) = t.add(ANN, BOOK, json!({ "kind": "highlight", "quote": "é".repeat(5000) })).await;
    assert_eq!(a["annotation"]["quote"].as_str().unwrap().chars().count(), 4000);
    for (v, why) in [
        (json!({}), "no kind"),
        (json!({ "kind": "flag" }), "a kind that isn't one"),
        (json!({ "kind": "bookmark", "chapter": -1 }), "a page before the first"),
        (json!({ "kind": "bookmark", "chapter": 1_000_001 }), "a page after the last"),
        (json!({ "kind": "bookmark", "chapter": 1.5 }), "half a page"),
        (json!({ "kind": "bookmark", "pos": -0.5 }), "before the start"),
        (json!({ "kind": "bookmark", "pos": "top" }), "a place in words"),
        (json!({ "kind": "bookmark", "quote": 5 }), "a quote that isn't text"),
        (json!({ "kind": "highlight", "color": "red;" }), "a colour that isn't one"),
        (json!({ "kind": "ink", "data": "{" }), "a stroke that isn't one"),
    ] {
        assert_eq!(t.add(ANN, BOOK, v).await.0, 400, "{why}");
    }
    assert_eq!(got(201, notes::add(&t.app, &host, ANN, BOOK, b"not json").await).0, 400);
    let id = a["annotation"]["id"].as_i64().unwrap().to_string();
    assert_eq!(t.update(ANN, BOOK, &id, json!({ "color": "loud" })).await.0, 400);
    assert_eq!(t.list(ANN, BOOK).await.iter().find(|x| x["id"] == a["annotation"]["id"]).unwrap()["color"], "");
}

/// A book takes as many notes as the format says, and a file never puts in more.
#[test]
fn a_book_holds_so_many_notes() {
    let dir = tempfile::tempdir().unwrap();
    let db = Db::open(dir.path()).unwrap();
    let mark = |n: usize| Note { kind: "bookmark".into(), chapter: n as i64, pos: n as f64, ..Note::default() };
    assert_eq!(db.add_new(ANN, BOOK, (0..MOST_NOTES + 5).map(mark).collect()).unwrap(), MOST_NOTES);
    assert!(matches!(db.add(ANN, BOOK, &mark(1)), Err(witty_pdf::store::Error::Full)));
    assert!(db.add(ANN, OTHER, &mark(1)).is_ok(), "another book has room");
    assert!(db.add(BOB, BOOK, &mark(1)).is_ok(), "someone else's count is theirs");
    let (some, more) = db.some_notes(ANN, BOOK, 10, 5, usize::MAX, true).unwrap();
    assert!(more && some.iter().map(|n| n.chapter).eq(10..15));
}

/// A person's place is theirs, and a file's is taken only when it is newer.
#[tokio::test]
async fn places_are_kept() {
    let t = TestApp::new();
    let host = t.host(ANN);
    let put = async |v: Value| notes::put_place(&t.app, &host, ANN, BOOK, &bytes(&v)).await.map(drop);
    put(json!({ "position": 3.5, "total": 10, "done": false, "at": 5 })).await.unwrap();
    let kept = t.db().place(ANN, BOOK).unwrap().unwrap();
    assert!(kept.position == 3.5 && kept.at > 1_600_000_000, "the module says when: {kept:?}");
    for bad in [json!([]), json!({ "position": 11, "total": 10 }), json!({ "position": -1, "total": 10 }), json!({ "position": "x" })] {
        assert_eq!(put(bad.clone()).await.unwrap_err().status, 400, "{bad}");
    }
    assert_eq!(t.db().place(BOB, BOOK).unwrap(), None);
    let old = witty_pdf::ink::Place { position: 1.0, total: 10.0, done: false, at: 7 };
    t.db().bring_place(ANN, BOOK, &old).unwrap();
    assert_eq!(t.db().place(ANN, BOOK).unwrap().unwrap().position, 3.5);
    t.db().bring_place(ANN, OTHER, &old).unwrap();
    assert_eq!(t.db().place(ANN, OTHER).unwrap().unwrap().at, 7);
    // The host has a newer place for the one, and an older one for the other.
    t.server.progress.lock().unwrap().insert(ANN.into(), witty_pdf::ink::Place { position: 6.0, total: 0.0, done: false, at: 100 });
    let get = async |item| notes::get_place(&t.app, &host, ANN, item).await.unwrap()["place"]["position"].clone();
    assert_eq!((get(OTHER).await, get(BOOK).await), (json!(6.0), json!(3.5)));
}

/// A PDF of two pages, each with a line of words.
fn two_pages(lock: &str) -> Vec<u8> {
    let line = |w: &str| {
        let s = format!("BT /F1 20 Tf 20 60 Td ({w}) Tj ET");
        format!("<< /Length {} >>\nstream\n{s}\nendstream", s.len())
    };
    let all = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 /MediaBox [0 0 200 100] /Resources << /Font << /F1 7 0 R >> >> >>".to_owned(),
        "<< /Type /Page /Parent 2 0 R /Contents 5 0 R >>".to_owned(),
        "<< /Type /Page /Parent 2 0 R /Contents 6 0 R >>".to_owned(),
        line("low tide"),
        line("high water"),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_owned(),
    ];
    let mut out = b"%PDF-1.7\n".to_vec();
    let mut table = "xref\n0 8\n0000000000 65535 f \n".to_owned();
    for (n, o) in all.iter().enumerate() {
        table += &format!("{:010} 00000 n \n", out.len());
        out.extend(format!("{} 0 obj\n{o}\nendobj\n", n + 1).bytes());
    }
    let start = out.len();
    out.extend(format!("{table}trailer\n<< /Size 8 /Root 1 0 R {lock} >>\nstartxref\n{start}\n%%EOF\n").bytes());
    out
}

/// An app that draws the pages itself gets them for a book the person may open, and for no other.
#[tokio::test]
async fn pages_are_given_to_those_who_may_open_the_book() {
    let files = [
        ("free", two_pages("")),
        ("locked", two_pages("/Encrypt << /Filter /Standard /V 1 /R 2 /P -4 >>")),
        ("damaged", b"no longer a document".to_vec()),
    ];
    let t = TestApp::over(Arc::new(Server { files: files.into_iter().map(|(n, f)| (n.to_owned(), f)).collect(), ..Server::default() }));
    let ann = t.host(ANN);
    let info = pages::info(&t.app, &ann, "free").await.unwrap();
    assert_eq!(info, json!({ "pages": 2, "toc": [], "sizes": [[200.0, 100.0], [200.0, 100.0]] }));
    assert!(pages::page(&t.app, &ann, "free", 1, 100).await.unwrap().starts_with(&[0xff, 0xd8]), "a JPEG");
    assert_eq!(pages::page(&t.app, &ann, "free", 2, 100).await.unwrap_err().status, 404);
    let words = pages::words(&t.app, &ann, "free", 0).await.unwrap();
    assert_eq!((words["words"].as_array().unwrap().len(), &words["words"][0]["text"]), (2, &json!("low")));
    let found = async |q: &str| pages::search(&t.app, &ann, "free", q.into()).await.map(|v| v["hits"].clone());
    assert_eq!(found("WATER").await.unwrap()[0]["chapter"], 1);
    assert_eq!(found("snow").await.unwrap(), json!([]));
    assert_eq!(found(" ").await.unwrap_err().status, 400);
    assert_eq!(pages::info(&t.app, &ann, "locked").await.unwrap_err().code, "PDF423");
    assert!(pages::info(&t.app, &ann, "damaged").await.is_err());
    // The book is known from before, and is refused all the same.
    t.server.hide(BOB, "free");
    let bob = t.host(BOB);
    assert_eq!(pages::info(&t.app, &bob, "free").await.unwrap_err().status, 404);
    assert_eq!(pages::page(&t.app, &bob, "free", 0, 100).await.unwrap_err().status, 404);
    assert_eq!(pages::words(&t.app, &bob, "free", 0).await.unwrap_err().status, 404);
    assert_eq!(pages::search(&t.app, &bob, "free", "tide".into()).await.unwrap_err().status, 404);
}

/// A page that ends what draws it fails by itself: it isn't tried again, and the rest of the book and other books go on.
#[tokio::test]
async fn a_page_that_ends_its_room_fails_alone() {
    let mut t = TestApp::over(Arc::new(Server { files: [("a".to_owned(), two_pages(""))].into(), ..Server::default() }));
    let ann = t.host(ANN);
    t.app.work = scan::Work::with(Rooms::Ends);
    assert_eq!(pages::page(&t.app, &ann, "a", 0, 100).await.unwrap_err().status, 422);
    assert_eq!(pages::words(&t.app, &ann, "a", 0).await.unwrap_err().status, 422);
    assert_eq!(scan::cover(&t.app.work, &ann, "a").await.unwrap(), Cover::None);
    assert_eq!(
        pages::search(&t.app, &ann, "a", "tide".into()).await.unwrap(),
        json!({ "hits": [] }),
        "pages that can't be read have no words"
    );
    t.app.work = scan::Work::with(Rooms::Here);
    assert_eq!(pages::page(&t.app, &ann, "a", 0, 100).await.unwrap_err().status, 422, "not tried again");
    assert!(pages::page(&t.app, &ann, "a", 1, 100).await.is_ok());
    // A file that changed is another.
    t.app.last.clear();
    assert!(pages::page(&t.app, &ann, "a", 0, 100).await.is_ok());
}

#[test]
fn a_page_is_drawn_within_bounds() {
    assert_eq!((pages::width(None).unwrap(), pages::width(Some("64")).unwrap(), pages::width(Some("3000")).unwrap()), (1600, 64, 3000));
    for w in ["63", "3001", "-1", "", "wide", "99999999999"] {
        assert_eq!(pages::width(Some(w)).unwrap_err().status, 400, "{w}");
    }
}

/// What a person keeps goes out for the books they may open now, and comes in only for those.
#[tokio::test]
async fn what_is_kept_goes_out_and_comes_in_for_the_books_they_may_open() {
    let t = TestApp::new();
    for item in [BOOK, OTHER] {
        assert_eq!(t.add(ANN, item, highlight(1, 0.5)).await.0, 201);
    }
    t.add(BOB, BOOK, json!({ "kind": "bookmark", "chapter": 3, "pos": 3 })).await;
    let out = async |user| serde_json::from_slice::<Value>(&notes::export_kept(&t.app, &t.host(user), user).await.unwrap()).unwrap();
    let all = out(ANN).await;
    assert_eq!(all["items"].as_object().unwrap().len(), 2);
    assert_eq!(all["items"][BOOK]["notes"][0]["quote"], "some words");
    assert_eq!(out(BOB).await["items"][BOOK]["bookmarks"].as_array().unwrap().len(), 1, "only their own");
    t.server.hide(ANN, OTHER);
    assert_eq!(out(ANN).await["items"].as_object().unwrap().keys().collect::<Vec<_>>(), [BOOK]);
    // Bob may not open the other book, so nothing about it is taken.
    t.server.hide(BOB, OTHER);
    let taken = async |body: Vec<u8>| got(200, notes::import_kept(&t.app, &t.host(BOB), BOB, &body).await);
    assert_eq!(taken(bytes(&all)).await, (200, json!({ "taken": 1 })));
    assert_eq!(taken(bytes(&all)).await, (200, json!({ "taken": 0 })), "twice is once");
    assert_eq!(t.list(BOB, BOOK).await.len(), 2);
    assert!(t.db().notes(BOB, OTHER).unwrap().is_empty());
    assert_eq!(taken(b"[]".to_vec()).await.0, 400);
    assert_eq!(taken(vec![b' '; witty_pdf::kept::MOST_KEPT + 1]).await.0, 413);
}

/// A made-up file with a lock is refused before the reader is given it, and so is its cover.
#[tokio::test]
async fn a_locked_file_is_refused_first() {
    let file = |lock: &str| {
        format!("%PDF-1.7\n1 0 obj\n<< /Type /Catalog >>\nendobj\nxref\n0 2\n0000000000 65535 f \n0000000009 00000 n \ntrailer\n<< /Size 2 /Root 1 0 R {lock} >>\nstartxref\n45\n%%EOF\n").into_bytes()
    };
    let files = [
        ("locked", file("/Encrypt << /Filter /Standard /V 1 /R 2 /P -4 >>")),
        ("free", file("")),
        ("damaged", b"no longer a document".to_vec()),
    ];
    let t = TestApp::over(Arc::new(Server { files: files.into_iter().map(|(n, f)| (n.to_owned(), f)).collect(), ..Server::default() }));
    let no = scan::check(&t.app.work, &t.host(ANN), "locked").await.unwrap_err();
    assert_eq!((no.status, no.code), (423, "PDF423"));
    assert_eq!(no.message, "this file is protected by a password, so it can't be opened here");
    assert_eq!(scan::cover(&t.app.work, &t.host(ANN), "locked").await.unwrap(), Cover::None);
    assert!(scan::check(&t.app.work, &t.host(ANN), "free").await.is_ok());
    assert!(scan::check(&t.app.work, &t.host(ANN), "damaged").await.is_ok(), "the reader says what is wrong with it");
    t.server.hide(ANN, "free");
    assert_eq!(scan::check(&t.app.work, &t.host(ANN), "free").await.unwrap_err().status, 404);
    assert_eq!(scan::check(&t.app.work, &t.host(ANN), "../x").await.unwrap_err().status, 404);
}

/// Notes go out as a file and come back on the same book, once, whoever brings them.
#[tokio::test]
async fn notes_go_out_and_come_back() {
    let t = TestApp::new();
    t.add(ANN, BOOK, highlight(1, 0.5)).await;
    t.add(ANN, BOOK, json!({ "kind": "ink", "chapter": 2, "pos": 2, "data": "[1]" })).await;
    let (ann, bob) = (t.host(ANN), t.host(BOB));
    let (name, text) = notes::save_file(&t.app, &ann, &ann, ANN, BOOK).await.unwrap();
    assert_eq!(name, format!("Book {BOOK} - notes.json"));
    let (file, left) = File::read(text.as_bytes()).unwrap();
    assert_eq!((left, file.books[0].notes.len(), file.books[0].item.as_str()), (0, 2, ""));
    assert_eq!(file.books[0].fingerprint, Some(Fingerprint::of(&t.server.files[BOOK][..]).unwrap()));
    let bring = |item: &'static str, text: String| {
        let (t, bob) = (&t, &bob);
        async move { got(200, notes::add_file(&t.app, bob, bob, BOB, item, text.as_bytes()).await) }
    };
    assert_eq!(bring(BOOK, text.clone()).await, (200, json!({ "added": 2 })));
    assert_eq!(bring(BOOK, text.clone()).await, (200, json!({ "added": 0 })), "nothing twice");
    assert_eq!(bring(OTHER, text.clone()).await.0, 400, "another book's notes don't go here");
    assert_eq!(bring(BOOK, "{}".into()).await.0, 400);
    t.server.hide(BOB, BOOK);
    assert_eq!(bring(BOOK, text).await.0, 404);
    let (_, md) = notes::save_markdown(&t.app, &ann, &ann, ANN, BOOK).await.unwrap();
    assert!(md.contains("> some words") && md.contains("## Page 2"), "{md}");
}

/// The shared feature gives a person their own notes on books they may open, and adds and removes nothing else.
#[tokio::test]
async fn the_shared_feature_keeps_to_the_person() {
    let t = TestApp::new();
    let (_, a) = t.add(ANN, BOOK, highlight(1, 0.5)).await;
    t.add(ANN, OTHER, highlight(1, 0.5)).await;
    let id = a["annotation"]["id"].as_i64().unwrap();
    let (ann, bob) = (t.host(ANN), t.host(BOB));
    // A profile with limits is asked about afresh, so what is hidden is hidden at once.
    let who = |id: &str| Viewer { id: id.into(), limited: true };
    let all = notes::shared_list(&t.app, &ann, &ann, &who(ANN), &List::default()).await.unwrap();
    assert_eq!((all.books.len(), all.next), (2, None));
    assert_eq!(all.books[0].notes[0].data, "", "strokes and boxes only when a file is made");
    let one = List { item: BOOK.into(), full: true, ..List::default() };
    let one = notes::shared_list(&t.app, &ann, &ann, &who(ANN), &one).await.unwrap();
    assert!(one.books.len() == 1 && one.books[0].fingerprint.is_some() && !one.books[0].notes[0].data.is_empty());
    assert!(notes::shared_list(&t.app, &bob, &bob, &who(BOB), &List::default()).await.unwrap().books.is_empty());
    let remove = Remove { item: BOOK.into(), id };
    assert_eq!(notes::shared_remove(&t.app, &bob, &who(BOB), &remove).await.unwrap_err().status, 404);

    let add = || Add { book: witty_pdf::ink::Book { item: String::new(), ..one.books[0].clone() } };
    let kept = notes::shared_add(&t.app, &bob, &bob, &who(BOB), add()).await.unwrap();
    assert_eq!((kept.found, kept.added), (true, 1));
    t.server.hide(BOB, BOOK);
    t.app.shelves.clear();
    assert!(!notes::shared_add(&t.app, &bob, &bob, &who(BOB), add()).await.unwrap().found, "a book bob may not see isn't his");
    t.server.hide(ANN, BOOK);
    t.app.shelves.clear();
    let left = notes::shared_list(&t.app, &ann, &ann, &who(ANN), &List::default()).await.unwrap();
    assert!(left.books.iter().all(|b| b.item != BOOK));
    assert_eq!(notes::shared_remove(&t.app, &ann, &who(ANN), &remove).await.unwrap_err().status, 404);
}

/// A file that isn't a PDF inside gets no cover and no fields, and one with a poster is left alone.
#[tokio::test]
async fn a_file_that_cannot_be_drawn_has_no_cover() {
    let t = TestApp::new();
    let host = t.host(ANN);
    assert_eq!(scan::cover(&t.app.work, &host, BOOK).await.unwrap(), Cover::None);
    assert!(t.server.posters.lock().unwrap().is_empty());
    assert_eq!(scan::on_item(&t.app.work, &host, &json!({ "item": BOOK, "kind": "movie" })).await.unwrap(), Cover::NotMine);
    let r = serde_json::from_value(json!({ "item": BOOK, "library": "1", "kind": "book", "path": "10.pdf" })).unwrap();
    assert!(scan::describe(&t.app.work, &host, &r).await.unwrap().title.is_none());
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
    t.app.state.flush().unwrap();
    t.app.state.restore();
    assert_eq!(t.list(ANN, BOOK).await.len(), 1);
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
    assert_eq!((&answer["define"], &answer["files"]), (&json!(true), &json!(true)), "there is a dictionary, and files of notes");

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
    let t = TestApp::over(Server::with(&[BOOK], false));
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
    let host = FakeHost { server: Server::with(&[], false), user: ANN };
    let dict = FakeDict::default();
    let (s, v) = unpack(routes::do_define(&db, &host, &dict, Some("Book!")).await);
    assert_eq!(s, 200, "{v}");
    let d = &v["definitions"][0];
    assert_eq!((&d["word"], &d["phonetic"]), (&json!("book"), &json!("/bʊk/")));
    assert_eq!(d["meanings"][0]["partOfSpeech"], "noun");
    assert_eq!(d["meanings"][0]["definitions"][0], json!({ "definition": "A set of pages.", "example": "A good book." }));
    assert!(d.get("origin").is_none() && d["meanings"][0].get("synonyms").is_none(), "only what the reader draws");
    // Asked again, in any case, it is kept: the dictionary hears the word once.
    assert_eq!(unpack(routes::do_define(&db, &host, &dict, Some("BOOK")).await).1, v);
    // A word it doesn't know has no definitions, and isn't asked again either.
    assert_eq!(unpack(routes::do_define(&db, &host, &dict, Some("zzyzx")).await).1, json!({ "definitions": [] }));
    unpack(routes::do_define(&db, &host, &dict, Some("zzyzx")).await);
    // The curly apostrophe is the straight one.
    assert_eq!(unpack(routes::do_define(&db, &host, &dict, Some("it\u{2019}s")).await).0, 200);
    assert_eq!(*dict.asked.lock().unwrap(), ["book", "zzyzx", "it's"]);
}

/// With the administrator's switch off, or when it can't be read, no word leaves the server.
#[tokio::test]
async fn an_administrator_can_switch_the_dictionary_off() {
    let t = TestApp::new();
    t.server.settings.lock().unwrap().insert("dictionary".into(), json!(false));
    let dict = FakeDict::default();
    let (s, v) = unpack(routes::do_define(&t.db(), &t.host(ANN), &dict, Some("book")).await);
    assert_eq!((s, &v["code"]), (404, &json!("WM4017")));
    assert!(dict.asked.lock().unwrap().is_empty());
    let (_, answer) = unpack(routes::do_get_settings(&t.db(), &t.host(ANN), ANN).await);
    assert_eq!(answer["define"], false, "the reader leaves the button out");
}

#[tokio::test]
async fn definitions_ask_for_a_word() {
    let dir = tempfile::tempdir().unwrap();
    let db = Db::open(dir.path()).unwrap();
    let host = FakeHost { server: Server::with(&[], false), user: ANN };
    let dict = FakeDict::default();
    for word in [None, Some(""), Some("123"), Some("  "), Some("!?"), Some(&"a".repeat(41)[..])] {
        assert_eq!(unpack(routes::do_define(&db, &host, &dict, word).await).0, 400, "{word:?}");
    }
    assert_eq!(unpack(routes::do_define(&db, &host, &dict, Some(&"a".repeat(40)[..])).await).0, 200, "40 letters is the most");
    assert_eq!(define::clean("Ré-sumé's 2").unwrap(), "ré-sumé's", "letters, apostrophes and hyphens stay");
    assert_eq!(dict.asked.lock().unwrap().len(), 1, "a refused word is never sent anywhere");
}

#[tokio::test]
async fn a_dictionary_that_is_down_is_a_502_and_is_not_kept() {
    let dir = tempfile::tempdir().unwrap();
    let db = Db::open(dir.path()).unwrap();
    let host = FakeHost { server: Server::with(&[], false), user: ANN };
    let down = FakeDict { down: true, ..Default::default() };
    assert_eq!(unpack(routes::do_define(&db, &host, &down, Some("book")).await).0, 502);
    let up = FakeDict::default();
    assert_eq!(unpack(routes::do_define(&db, &host, &up, Some("book")).await).0, 200, "asked again when it is back");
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
    for i in 0..(witty_pdf::store::MAX_CACHED_WORDS + 50) {
        *clock.lock().unwrap() += 1;
        db.keep_definition(&format!("w{i}"), "[]").unwrap();
    }
    assert_eq!(db.count("SELECT COUNT(*) FROM definitions"), witty_pdf::store::MAX_CACHED_WORDS);
    assert!(db.definition("w0", i64::MAX / 4).unwrap().is_none(), "the oldest went");
    assert!(db.definition(&format!("w{}", witty_pdf::store::MAX_CACHED_WORDS + 49), 100).unwrap().is_some());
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
    for user in [ANN, BOB] {
        t.db().put_place(user, BOOK, &witty_pdf::ink::Place { position: 1.0, total: 2.0, ..Default::default() }).unwrap();
    }
    t.app.state.heard(witty::events::USER_DELETED, &json!({ "user": ANN })).unwrap();
    assert!(t.db().places(ANN).unwrap().is_empty() && t.db().places(BOB).unwrap().len() == 1);
    assert!(t.list(ANN, BOOK).await.is_empty() && t.list(ANN, OTHER).await.is_empty());
    assert!(t.db().settings(ANN).unwrap().is_empty());
    assert_eq!(t.list(BOB, BOOK).await.len(), 1, "bob's stay");
    assert_eq!(t.db().settings(BOB).unwrap().len(), 1);
    // Other events, and an event with no person, change nothing.
    t.app.state.heard("library.removed", &json!({ "library": "1" })).unwrap();
    t.app.state.heard(witty::events::USER_DELETED, &json!({})).unwrap();
    t.app.state.heard(witty::events::USER_DELETED, &json!({ "user": "" })).unwrap();
    assert_eq!(t.list(BOB, BOOK).await.len(), 1);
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
