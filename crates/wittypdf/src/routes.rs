// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 WittyWilla and contributors

//! The module's own routes (`api.json`): a person's notes on a book, their reading choices and the
//! dictionary. The server passes them on at /api/v2/modules/wittypdf/..., once it has checked that
//! someone is signed in. Everything is that person's own: a number that is someone else's is
//! nothing found.

use crate::define::{self, Dictionary, Online};
use crate::host::{CxHost, Hosting};
use crate::model::{Ann, Fail, Input, MAX_PER_BOOK, MAX_PER_PERSON, MAX_SETTINGS};
use crate::state::State;
use crate::store::Db;
use bytes::Bytes;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::sync::Arc;
use witty::{
    Cx,
    web::{IntoResponse, Path, Query, Response, Router, StatusCode, get, header, put},
};

/// Every route, as `api.json` names them: the method, the path and the operation.
#[cfg(test)]
pub const ROUTES: &[(&str, &str, &str)] = &[
    ("GET", "/reader/{item}/annotations", "listAnnotations"),
    ("POST", "/reader/{item}/annotations", "addAnnotation"),
    ("PUT", "/reader/{item}/annotations/{id}", "updateAnnotation"),
    ("DELETE", "/reader/{item}/annotations/{id}", "removeAnnotation"),
    ("GET", "/reader/settings", "getReaderSettings"),
    ("PUT", "/reader/settings", "putReaderSettings"),
    ("GET", "/reader/define", "define"),
];

/// The choices `settings.json` has, which the server keeps and its settings page draws: the reader
/// reads and writes them through the same route as the choices only it has.
pub const PERSON_KEYS: &[&str] = &["zoom", "twoPages", "pageColour"];

/// What the routes share.
pub struct App {
    /// The data folder and its database.
    pub state: State,
}

/// Who is asking: the server's id for the person.
pub fn who_of(person: Option<&witty::module::Person>) -> Result<&str, Fail> {
    person.map(|p| p.id.as_str()).filter(|id| !id.is_empty()).ok_or_else(Fail::signed_out)
}

/// A number in an address, or nothing found.
fn number(s: &str) -> Result<i64, Fail> {
    s.parse::<i64>().ok().filter(|&n| n > 0).ok_or_else(Fail::not_found)
}

/// An answer in JSON that nobody keeps.
fn reply(status: u16, v: &Value) -> Response {
    let body = serde_json::to_vec(v).unwrap_or_default();
    let status = StatusCode::from_u16(status).unwrap_or(StatusCode::OK);
    (status, [(header::CONTENT_TYPE, "application/json"), (header::CACHE_CONTROL, "no-store")], body).into_response()
}

/// What a route answers: the status and the JSON.
pub type Done = Result<(u16, Value), Fail>;

/// GET /reader/{item}/annotations: `{annotations}`, by place.
pub fn do_list(db: &Db, user: &str, item: &str) -> Done {
    let item = number(item)?;
    Ok((200, json!({ "annotations": db.list(user, item)? })))
}

/// POST /reader/{item}/annotations: `{annotation}`.
pub async fn do_add<H: Hosting>(db: &Db, host: &H, user: &str, item: &str, body: &[u8]) -> Done {
    let item = number(item)?;
    let new = Input::parse(body)?.into_new()?;
    if !host.can_open(item).await? {
        return Err(Fail::not_found());
    }
    match db.add(user, item, &new, MAX_PER_BOOK, MAX_PER_PERSON)? {
        Some(a) => Ok((201, json!({ "annotation": a }))),
        None => Err(Fail::full("there are as many notes on this book as may be kept")),
    }
}

/// PUT /reader/{item}/annotations/{id}: `{annotation}`; what the body leaves out stays.
pub fn do_update(db: &Db, user: &str, item: &str, id: &str, body: &[u8]) -> Done {
    let (item, id) = (number(item)?, number(id)?);
    let patch = Input::parse(body)?;
    let was = db.get(user, item, id)?.ok_or_else(Fail::not_found)?;
    let now: Ann = patch.over(was);
    if !db.update(user, item, &now)? {
        return Err(Fail::not_found());
    }
    Ok((200, json!({ "annotation": now })))
}

/// DELETE /reader/{item}/annotations/{id}
pub fn do_delete(db: &Db, user: &str, item: &str, id: &str) -> Done {
    let (item, id) = (number(item)?, number(id)?);
    if db.delete(user, item, id)? { Ok((200, json!({}))) } else { Err(Fail::not_found()) }
}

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

/// GET /reader/settings: `{values, define}`; `define` says this module has a dictionary, so the reader offers Define.
pub async fn do_get_settings<H: Hosting>(db: &Db, host: &H, user: &str) -> Done {
    Ok((200, json!({ "values": choices(db, host, user).await?, "define": true })))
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
pub async fn do_define<D: Dictionary>(db: &Db, dict: &D, word: Option<&str>) -> Done {
    let defs = define::define(db, dict, word.ok_or_else(|| Fail::bad("word is what to look up"))?).await?;
    Ok((200, json!({ "definitions": defs })))
}

fn done(d: Done) -> Result<Response, Fail> {
    d.map(|(status, v)| reply(status, &v))
}

type AppState = witty::web::State<Arc<App>>;

async fn list_annotations(witty::web::State(app): AppState, cx: Cx, Path(item): Path<String>) -> Result<Response, Fail> {
    let user = who_of(cx.person())?;
    let db = app.state.db()?;
    done(do_list(&db, user, &item))
}

async fn add_annotation(witty::web::State(app): AppState, cx: Cx, Path(item): Path<String>, body: Bytes) -> Result<Response, Fail> {
    let user = who_of(cx.person())?;
    let db = app.state.db()?;
    done(do_add(&db, &CxHost(&cx), user, &item, &body).await)
}

async fn update_annotation(
    witty::web::State(app): AppState,
    cx: Cx,
    Path((item, id)): Path<(String, String)>,
    body: Bytes,
) -> Result<Response, Fail> {
    let user = who_of(cx.person())?;
    let db = app.state.db()?;
    done(do_update(&db, user, &item, &id, &body))
}

async fn delete_annotation(witty::web::State(app): AppState, cx: Cx, Path((item, id)): Path<(String, String)>) -> Result<Response, Fail> {
    let user = who_of(cx.person())?;
    let db = app.state.db()?;
    done(do_delete(&db, user, &item, &id))
}

async fn get_settings(witty::web::State(app): AppState, cx: Cx) -> Result<Response, Fail> {
    let user = who_of(cx.person())?;
    let db = app.state.db()?;
    done(do_get_settings(&db, &CxHost(&cx), user).await)
}

async fn put_settings(witty::web::State(app): AppState, cx: Cx, body: Bytes) -> Result<Response, Fail> {
    let user = who_of(cx.person())?;
    let db = app.state.db()?;
    done(do_put_settings(&db, &CxHost(&cx), user, &body).await)
}

async fn define_word(witty::web::State(app): AppState, cx: Cx, Query(q): Query<Vec<(String, String)>>) -> Result<Response, Fail> {
    who_of(cx.person())?;
    let word = q.iter().find(|(k, _)| k == "word").map(|(_, v)| v.as_str());
    let db = app.state.db()?;
    done(do_define(&db, &Online, word).await)
}

/// The routes, over the module's state.
pub fn router(app: Arc<App>) -> Router {
    Router::new()
        .route("/reader/{item}/annotations", get(list_annotations).post(add_annotation))
        .route("/reader/{item}/annotations/{id}", put(update_annotation).delete(delete_annotation))
        .route("/reader/settings", get(get_settings).put(put_settings))
        .route("/reader/define", get(define_word))
        .with_state(app)
}
