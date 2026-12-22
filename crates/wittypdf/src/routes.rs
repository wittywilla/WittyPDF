// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 WittyWilla and contributors

//! The module's own routes (`api.json`): a person's notes on a book and their place in it ([`notes`]), their reading
//! choices and the dictionary. The server passes them on at /api/v2/modules/wittypdf/..., once it has checked that
//! someone is signed in. Everything is that person's own: a number that is someone else's is
//! nothing found.

use crate::define::{self, Dictionary, Online};
use crate::host::{ClientHost, Hosting};
use crate::model::{Fail, MAX_SETTINGS};
use crate::notes;
use crate::pages;
use crate::scan::{self, Work};
use crate::sources::{Shelves, escape};
use crate::state::State;
use bytes::Bytes;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::sync::Arc;
use witty::{
    Cx,
    module::PersonKindsOff,
    web::{BodyStream, IntoResponse, Path, Query, Response, Router, StatusCode, get, header, put},
};
use witty_pdf::ink::file::MOST_FILE;
use witty_pdf::kept::MOST_KEPT;
use witty_pdf::store::Db;

/// Every route, as `api.json` names them: the method, the path and the operation.
#[cfg(test)]
pub const ROUTES: &[(&str, &str, &str)] = &[
    ("GET", "/reader/{item}/info", "readerInfo"),
    ("GET", "/reader/{item}/pages/{n}", "readerPage"),
    ("GET", "/reader/{item}/pages/{n}/words", "readerWords"),
    ("GET", "/reader/{item}/chapter", "readerChapter"),
    ("GET", "/reader/{item}/search", "readerSearch"),
    ("GET", "/reader/{item}/annotations", "listAnnotations"),
    ("POST", "/reader/{item}/annotations", "addAnnotation"),
    ("PUT", "/reader/{item}/annotations/{id}", "updateAnnotation"),
    ("DELETE", "/reader/{item}/annotations/{id}", "removeAnnotation"),
    ("GET", "/reader/{item}/check", "checkBook"),
    ("GET", "/reader/{item}/notes.md", "exportNotes"),
    ("GET", "/reader/{item}/notes.json", "saveNotesFile"),
    ("POST", "/reader/{item}/notes.json", "addNotesFile"),
    ("GET", "/reader/{item}/place", "getPlace"),
    ("PUT", "/reader/{item}/place", "putPlace"),
    ("GET", "/reader/settings", "getReaderSettings"),
    ("PUT", "/reader/settings", "putReaderSettings"),
    ("GET", "/reader/define", "define"),
    ("GET", "/kept", "exportKept"),
    ("POST", "/kept", "importKept"),
];

/// The choices `settings.json` has, which the server keeps and its settings page draws: the reader
/// reads and writes them through the same route as the choices only it has.
pub const PERSON_KEYS: &[&str] = &["zoom", "twoPages", "pageColour"];

/// What the routes share.
pub struct App {
    /// The data folder and its database.
    pub state: State,
    /// Drawing covers and summing files, one at a time.
    pub work: Work,
    /// The shelves people have open.
    pub shelves: Shelves,
    /// The book whose pages were asked for last.
    pub last: pages::Last,
}

impl App {
    /// An app over the module's data folder.
    pub fn new(state: State) -> Self {
        Self { state, work: Work::default(), shelves: Shelves::default(), last: pages::Last::default() }
    }
}

/// Who is asking: the server's id for the person. A profile that may not read is given nothing, as on the shelf.
pub fn who_of(person: Option<&witty::module::Person>) -> Result<&str, Fail> {
    let p = person.filter(|p| !p.id.is_empty()).ok_or_else(Fail::signed_out)?;
    if p.kinds_off.contains(&PersonKindsOff::Read) { Err(Fail::not_found()) } else { Ok(&p.id) }
}

/// The server, as the module and as the person who asked.
pub fn host(cx: &Cx) -> ClientHost {
    ClientHost { module: cx.host_as_module().clone(), person: cx.host().clone() }
}

/// An answer in JSON that nobody keeps.
fn reply(status: u16, v: &Value) -> Response {
    let body = serde_json::to_vec(v).unwrap_or_default();
    let status = StatusCode::from_u16(status).unwrap_or(StatusCode::OK);
    (status, [(header::CONTENT_TYPE, "application/json"), (header::CACHE_CONTROL, "no-store")], body).into_response()
}

/// What a route answers: the status and the JSON.
pub type Done = Result<(u16, Value), Fail>;

/// A choice's name: letters, digits and a few marks, 1 to 64 of them.
fn valid_name(k: &str) -> bool {
    (1..=64).contains(&k.len()) && k.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | ':' | '-'))
}

/// Whether a value is one the settings page has for `key` (or null, which puts the default back).
pub fn valid_choice(key: &str, v: &Value) -> bool {
    match (key, v) {
        (_, Value::Null) => true,
        ("zoom", Value::String(s)) => matches!(s.as_str(), "width" | "page"),
        ("twoPages", Value::Bool(_)) => true,
        ("pageColour", Value::String(s)) => matches!(s.as_str(), "normal" | "sepia" | "dark"),
        _ => false,
    }
}

fn written(values: &Map<String, Value>) -> usize {
    serde_json::to_string(values).map_or(usize::MAX, |s| s.len())
}

/// The reading choices of a person: what the module keeps, with the server's own for the choices
/// `settings.json` has laid over it, so the reader and the settings page can't disagree.
async fn choices<H: Hosting>(db: &Db, host: &H, user: &str) -> Result<Map<String, Value>, Fail> {
    let mut out = db.settings(user)?;
    for (k, v) in host.my_settings().await? {
        if PERSON_KEYS.contains(&k.as_str()) {
            out.insert(k, v);
        }
    }
    // The study tools' choices are WittyInk's, the same in every reader; without WittyInk the reader has its own defaults.
    out.extend(host.ink().await.unwrap_or_default());
    Ok(out)
}

/// GET /reader/settings: `{values, define, files}`; `define` says there is a dictionary, so the reader offers Define, and
/// `files` that notes can be saved as a file and brought back.
pub async fn do_get_settings<H: Hosting>(db: &Db, host: &H, user: &str) -> Done {
    let define = define::dictionary_on(host).await;
    Ok((200, json!({ "values": choices(db, host, user).await?, "define": define, "files": true })))
}

#[derive(Deserialize)]
struct PutSettings {
    values: Map<String, Value>,
}

/// PUT /reader/settings {values}: puts these in, and leaves the rest. A `null` forgets a choice.
/// Answers `{values}` as the person has them now.
pub async fn do_put_settings<H: Hosting>(db: &Db, host: &H, user: &str, body: &[u8]) -> Done {
    if body.len() > MAX_SETTINGS {
        return Err(Fail::too_big("the settings are more than 16 KB"));
    }
    let put: PutSettings = serde_json::from_slice(body).map_err(|_| Fail::bad("the body is {values}"))?;
    let mut mine = Map::new();
    let mut ink = Map::new();
    let mut own = db.settings(user)?;
    for (k, v) in put.values {
        if witty_ink::is_ink_key(&k) {
            // WittyInk checks the value; what it refuses is passed on as this module's own 400.
            if !v.is_null() {
                ink.insert(k, v);
            }
            continue;
        }
        if !valid_name(&k) {
            return Err(Fail::bad(format!("{k:?} is not a name for a choice")));
        }
        if PERSON_KEYS.contains(&k.as_str()) {
            if !valid_choice(&k, &v) {
                return Err(Fail::bad(format!("{k} is not one of the choices")));
            }
            mine.insert(k, v);
        } else if v.is_null() {
            own.remove(&k);
        } else {
            own.insert(k, v);
        }
    }
    if written(&own) > MAX_SETTINGS {
        return Err(Fail::too_big("the settings are more than 16 KB"));
    }
    if !ink.is_empty() {
        host.set_ink(ink).await?;
    }
    db.put_settings(user, &own)?;
    if !mine.is_empty() {
        host.set_my_settings(mine).await?;
    }
    do_get_settings(db, host, user).await
}

/// GET /reader/define?word=: `{definitions}`; none for a word the dictionary doesn't know.
/// Nothing at all when an administrator switched the dictionary off.
pub async fn do_define<H: Hosting, D: Dictionary>(db: &Db, host: &H, dict: &D, word: Option<&str>) -> Done {
    if !define::dictionary_on(host).await {
        return Err(Fail::no_dictionary());
    }
    let defs = define::define(db, dict, word.ok_or_else(|| Fail::bad("word is what to look up"))?).await?;
    Ok((200, json!({ "definitions": defs })))
}

fn done(d: Done) -> Result<Response, Fail> {
    d.map(|(status, v)| reply(status, &v))
}

type AppState = witty::web::State<Arc<App>>;

async fn list_annotations(witty::web::State(app): AppState, cx: Cx, Path(item): Path<String>) -> Result<Response, Fail> {
    Ok(reply(200, &notes::list(&app, &host(&cx), who_of(cx.person())?, &item).await?))
}

async fn add_annotation(witty::web::State(app): AppState, cx: Cx, Path(item): Path<String>, body: Bytes) -> Result<Response, Fail> {
    Ok(reply(201, &notes::add(&app, &host(&cx), who_of(cx.person())?, &item, &body).await?))
}

async fn update_annotation(
    witty::web::State(app): AppState,
    cx: Cx,
    Path((item, id)): Path<(String, String)>,
    body: Bytes,
) -> Result<Response, Fail> {
    Ok(reply(200, &notes::update(&app, &host(&cx), who_of(cx.person())?, &item, &id, &body).await?))
}

async fn delete_annotation(witty::web::State(app): AppState, cx: Cx, Path((item, id)): Path<(String, String)>) -> Result<Response, Fail> {
    Ok(reply(200, &notes::remove(&app, &host(&cx), who_of(cx.person())?, &item, &id).await?))
}

/// A file to save under a name.
fn as_file((name, text): (String, String), mime: &str) -> Response {
    let ascii: String = name.chars().map(|c| if c.is_ascii_graphic() && !matches!(c, '"' | '\\') || c == ' ' { c } else { '_' }).collect();
    let h = [
        (header::CONTENT_TYPE, mime.to_owned()),
        (header::CONTENT_DISPOSITION, format!("attachment; filename=\"{ascii}\"; filename*=UTF-8''{}", escape(&name))),
        (header::CACHE_CONTROL, "no-store".to_owned()),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_owned()),
    ];
    (StatusCode::OK, h, text).into_response()
}

async fn export_notes(witty::web::State(app): AppState, cx: Cx, Path(item): Path<String>) -> Result<Response, Fail> {
    let user = who_of(cx.person())?;
    Ok(as_file(notes::save_markdown(&app, &host(&cx), cx.host(), user, &item).await?, "text/markdown; charset=utf-8"))
}

async fn save_notes_file(witty::web::State(app): AppState, cx: Cx, Path(item): Path<String>) -> Result<Response, Fail> {
    let user = who_of(cx.person())?;
    Ok(as_file(notes::save_file(&app, &host(&cx), cx.host(), user, &item).await?, "application/json"))
}

/// A body read by its pieces: as `Bytes` it is only taken up to 2 MB. It ends over `most`, for the reader to refuse it as too large.
async fn whole(mut body: BodyStream, most: usize) -> Result<Vec<u8>, Fail> {
    let mut text = Vec::new();
    while text.len() <= most
        && let Some(piece) = body.next().await
    {
        text.extend_from_slice(&piece.map_err(|_| Fail::bad("the file didn't arrive whole"))?);
    }
    Ok(text)
}

async fn add_notes_file(witty::web::State(app): AppState, cx: Cx, Path(item): Path<String>, body: BodyStream) -> Result<Response, Fail> {
    let user = who_of(cx.person())?;
    let text = whole(body, MOST_FILE).await?;
    Ok(reply(200, &notes::add_file(&app, &host(&cx), cx.host(), user, &item, &text).await?))
}

/// A value of an address's query.
fn asked(q: Vec<(String, String)>, name: &str) -> Option<String> {
    q.into_iter().find(|(k, _)| k == name).map(|(_, v)| v)
}

type Asked = Query<Vec<(String, String)>>;

async fn reader_info(witty::web::State(app): AppState, cx: Cx, Path(item): Path<String>) -> Result<Response, Fail> {
    who_of(cx.person())?;
    Ok(reply(200, &pages::info(&app, &host(&cx), &item).await?))
}

async fn reader_page(
    witty::web::State(app): AppState,
    cx: Cx,
    Path((item, n)): Path<(String, usize)>,
    Query(q): Asked,
) -> Result<Response, Fail> {
    who_of(cx.person())?;
    let width = pages::width(asked(q, "width").as_deref())?;
    let h = [(header::CONTENT_TYPE, "image/jpeg"), (header::CACHE_CONTROL, "no-store"), (header::X_CONTENT_TYPE_OPTIONS, "nosniff")];
    Ok((StatusCode::OK, h, pages::page(&app, &host(&cx), &item, n, width).await?).into_response())
}

async fn reader_words(
    witty::web::State(app): AppState,
    cx: Cx,
    Path((item, n)): Path<(String, usize)>,
    Query(q): Asked,
) -> Result<Response, Fail> {
    who_of(cx.person())?;
    let from = asked(q, "from").map_or(Ok(0), |f| f.parse()).map_err(|_| Fail::bad("from is a word's number"))?;
    Ok(reply(200, &pages::words(&app, &host(&cx), &item, n, from).await?))
}

async fn reader_chapter() -> Fail {
    Fail::new(409, "WM4016", "a PDF has pages, not chapters")
}

async fn reader_search(witty::web::State(app): AppState, cx: Cx, Path(item): Path<String>, Query(q): Asked) -> Result<Response, Fail> {
    who_of(cx.person())?;
    Ok(reply(200, &pages::search(&app, &host(&cx), &item, asked(q, "q").unwrap_or_default()).await?))
}

async fn check_book(witty::web::State(app): AppState, cx: Cx, Path(item): Path<String>) -> Result<Response, Fail> {
    who_of(cx.person())?;
    Ok(reply(200, &scan::check(&app.work, &host(&cx), &item).await?))
}

async fn export_kept(witty::web::State(app): AppState, cx: Cx) -> Result<Response, Fail> {
    let text = notes::export_kept(&app, &host(&cx), who_of(cx.person())?).await?;
    Ok((StatusCode::OK, [(header::CONTENT_TYPE, "application/json"), (header::CACHE_CONTROL, "no-store")], text).into_response())
}

async fn import_kept(witty::web::State(app): AppState, cx: Cx, body: BodyStream) -> Result<Response, Fail> {
    let user = who_of(cx.person())?;
    Ok(reply(200, &notes::import_kept(&app, &host(&cx), user, &whole(body, MOST_KEPT).await?).await?))
}

async fn get_place(witty::web::State(app): AppState, cx: Cx, Path(item): Path<String>) -> Result<Response, Fail> {
    Ok(reply(200, &notes::get_place(&app, &host(&cx), who_of(cx.person())?, &item).await?))
}

async fn put_place(witty::web::State(app): AppState, cx: Cx, Path(item): Path<String>, body: Bytes) -> Result<Response, Fail> {
    Ok(reply(200, &notes::put_place(&app, &host(&cx), who_of(cx.person())?, &item, &body).await?))
}

async fn get_settings(witty::web::State(app): AppState, cx: Cx) -> Result<Response, Fail> {
    let user = who_of(cx.person())?;
    let db = app.state.db()?;
    done(do_get_settings(&db, &host(&cx), user).await)
}

async fn put_settings(witty::web::State(app): AppState, cx: Cx, body: Bytes) -> Result<Response, Fail> {
    let user = who_of(cx.person())?;
    let db = app.state.db()?;
    done(do_put_settings(&db, &host(&cx), user, &body).await)
}

async fn define_word(witty::web::State(app): AppState, cx: Cx, Query(q): Query<Vec<(String, String)>>) -> Result<Response, Fail> {
    who_of(cx.person())?;
    let word = q.iter().find(|(k, _)| k == "word").map(|(_, v)| v.as_str());
    let db = app.state.db()?;
    done(do_define(&db, &host(&cx), &Online, word).await)
}

/// The routes, over the module's state.
pub fn router(app: Arc<App>) -> Router {
    Router::new()
        .route("/reader/{item}/info", get(reader_info))
        .route("/reader/{item}/pages/{n}", get(reader_page))
        .route("/reader/{item}/pages/{n}/words", get(reader_words))
        .route("/reader/{item}/chapter", get(reader_chapter))
        .route("/reader/{item}/search", get(reader_search))
        .route("/reader/{item}/annotations", get(list_annotations).post(add_annotation))
        .route("/reader/{item}/annotations/{id}", put(update_annotation).delete(delete_annotation))
        .route("/reader/{item}/check", get(check_book))
        .route("/reader/{item}/notes.md", get(export_notes))
        .route("/reader/{item}/notes.json", get(save_notes_file).post(add_notes_file))
        .route("/reader/{item}/place", get(get_place).put(put_place))
        .route("/reader/settings", get(get_settings).put(put_settings))
        .route("/reader/define", get(define_word))
        .route("/kept", get(export_kept).post(import_kept))
        .with_state(app)
}
