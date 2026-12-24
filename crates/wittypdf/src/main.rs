// SPDX-License-Identifier: AGPL-3.0-or-later
//
// WittyPDF - A PDF reader: the notes, highlights, handwriting and choices of each person.
// Copyright (C) 2026 WittyWilla and contributors
//
// This program is free software: you can redistribute it and/or modify
// it under the terms of the GNU Affero General Public License as published
// by the Free Software Foundation, either version 3 of the License, or
// (at your option) any later version.
//
// This program is distributed in the hope that it will be useful,
// but WITHOUT ANY WARRANTY; without even the implied warranty of
// MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE. See the
// GNU Affero General Public License for more details.
//
// You should have received a copy of the GNU Affero General Public License
// along with this program. If not, see <https://www.gnu.org/licenses/>.

//! WittyPDF, a module for WittyMediaServer (module API 7): the reader of PDFs. The reader view draws the pages itself, from
//! the file the server gives it. This program says which files are PDFs and what they say about themselves, draws a first
//! page as the cover, answers the pages of the shelf, and keeps each person's notes, places and reading choices. It runs when
//! something needs it and stops when idle. Reading, the shelf and the database are the `witty-pdf` crate's; what is here
//! stands between it and the server.

mod define;
mod host;
mod model;
mod noted;
mod notes;
mod pages;
mod room;
mod routes;
mod scan;
#[cfg(test)]
mod shelf_tests;
mod sources;
mod state;
#[cfg(test)]
mod tests;
mod this;
mod whole;

// The shelf's pages name them as the other readers do.
pub(crate) use witty_pdf::shelf;

use model::Fail;
use routes::App;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use sources::Viewer;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use std::time::Duration;
use witty::{
    Cx, Module, Problem, events,
    host::ListItemsParams,
    module::{BackupPrepared, Describe, Described, Event, Identified, Identify, Uninstall},
};

/// An account was deleted: what the module kept of it goes too.
async fn forget(app: Arc<App>, event: Event) -> Result<(), Problem> {
    Ok(app.state.heard(&event.r#type, &event.data)?)
}

/// A PDF was added or changed: its first page becomes the item's poster.
async fn item_changed(app: Arc<App>, cx: Cx, event: Event) -> Result<(), Problem> {
    app.last.clear();
    app.shelves.clear();
    match scan::on_item(&app.work, &routes::host(&cx), &event.data).await {
        Ok(_) => {}
        // A book that went in the meantime has no cover to give.
        Err(f) if f.status < 500 => tracing::debug!(cat = "library", code = f.code, "no cover for a PDF"),
        Err(f) => return Err(f.into()),
    }
    Ok(())
}

/// One walk at a time, and how many are asked for: the server leaves the module running while there are any.
static WALK: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
static WALKING: AtomicUsize = AtomicUsize::new(0);

/// How many titles a walk asks the server for at once, and how long it rests after one and after that many, so that
/// a small computer hardly notices it.
const BATCH: i64 = 20;
const REST: Duration = Duration::from_millis(200);
const BETWEEN: Duration = Duration::from_secs(2);

/// Offers a cover to each title with no picture of its own: of one library, or of every books library. The work goes
/// on after the call that asked for it is answered.
fn walk(app: Arc<App>, cx: &Cx, library: Option<String>) {
    let (client, host) = (cx.host_as_module().clone(), routes::host(cx));
    WALKING.fetch_add(1, Ordering::SeqCst);
    tokio::spawn(async move {
        if let Ok(_one) = WALK.acquire().await {
            let kind = library.is_none().then(|| "books".to_owned());
            let mut ask = ListItemsParams { library, library_kind: kind, limit: Some(BATCH), ..Default::default() };
            'walk: loop {
                let Ok(page) = client.list_items(&ask).await else { break };
                for item in page.items {
                    if item.pictures.as_ref().is_some_and(|p| p.poster.is_some()) {
                        continue;
                    }
                    match scan::cover(&app.work, &host, &item.id).await {
                        // A server that refuses one refuses them all.
                        Ok(scan::Cover::Refused) => break 'walk,
                        Ok(scan::Cover::Set) => app.shelves.clear(),
                        Ok(_) => {}
                        Err(f) => tracing::debug!(cat = "library", code = f.code, "no cover for a PDF"),
                    }
                    tokio::time::sleep(REST).await;
                }
                match page.next {
                    Some(next) if ask.cursor.as_ref() != Some(&next) => ask.cursor = Some(next),
                    _ => break,
                }
                tokio::time::sleep(BETWEEN).await;
            }
        }
        WALKING.fetch_sub(1, Ordering::SeqCst);
    });
}

/// A scan finished: what it left without a cover is offered one, so that none waits for its file to change.
async fn scanned(app: Arc<App>, cx: Cx, event: Event) -> Result<(), Problem> {
    if let Some(library) = event.data.get("library").and_then(Value::as_str) {
        walk(app, &cx, Some(library.to_owned()));
    }
    Ok(())
}

/// This version took over from another: the titles already there get their covers with nobody doing anything.
async fn upgraded(app: Arc<App>, cx: Cx) -> Result<(), Problem> {
    app.work.noted.look_again();
    walk(app, &cx, None);
    Ok(())
}

/// A book is gone from the library.
fn item_removed(app: &App, event: &Event) {
    app.last.clear();
    app.shelves.clear();
    if let (Some(item), Some(db)) = (event.data.get("item").and_then(Value::as_str), app.state.open_db())
        && let Err(e) = db.forget_print(item)
    {
        tracing::debug!(cat = "library", err = %e, "a removed book's sum stays");
    }
}

/// The module is being removed.
async fn uninstall(app: Arc<App>, u: Uninstall) -> Result<(), Problem> {
    app.state.uninstall(u.remove_data).map_err(|e| Problem::new(500, "PDF500", "WittyPDF couldn't remove its data", e.to_string()))
}

/// The person behind a call of the shared feature: nobody is refused, and a profile that may not read has no notes.
fn asker(cx: &Cx) -> Result<Viewer, Fail> {
    routes::who_of(cx.person())?;
    sources::viewer(cx).ok_or_else(Fail::not_found)
}

fn asked<T: DeserializeOwned>(request: Value) -> Result<T, Fail> {
    serde_json::from_value(request).map_err(|_| Fail::bad("that isn't what the call takes"))
}

fn said(answer: &impl Serialize) -> Result<Value, Problem> {
    serde_json::to_value(answer).map_err(|e| Fail::failed(e).into())
}

/// The shared feature `notes.pdf`: the person's notes, for WittyInk's page of every reader's notes.
fn share(module: Module, app: &Arc<App>) -> Module {
    const NAME: &str = "notes.pdf";
    let [a, b, c] = std::array::from_fn::<Arc<App>, 3, _>(|_| app.clone());
    module
        .feature(NAME, "list", move |cx: Cx, r: Value| {
            let app = a.clone();
            async move {
                let who = asker(&cx)?;
                said(&notes::shared_list(&app, &routes::host(&cx), cx.host(), &who, &asked(r)?).await?)
            }
        })
        .feature(NAME, "remove", move |cx: Cx, r: Value| {
            let app = b.clone();
            async move {
                let who = asker(&cx)?;
                notes::shared_remove(&app, cx.host(), &who, &asked(r)?).await?;
                Ok::<Value, Problem>(json!({}))
            }
        })
        .feature(NAME, "add", move |cx: Cx, r: Value| {
            let app = c.clone();
            async move {
                let who = asker(&cx)?;
                said(&notes::shared_add(&app, &routes::host(&cx), cx.host(), &who, asked(r)?).await?)
            }
        })
}

/// Counts what this program holds, so the one that draws can be held to its share.
#[global_allocator]
static MEMORY: cap::Cap<std::alloc::System> = cap::Cap::new(std::alloc::System, usize::MAX);

fn main() -> std::process::ExitCode {
    if std::env::args().nth(1).as_deref() == Some(room::ARG) { room::draw(&MEMORY) } else { module() }
}

// One thread is enough for work that is mostly waiting, and it keeps the module small.
#[tokio::main(flavor = "current_thread")]
async fn module() -> std::process::ExitCode {
    let app = Arc::new(App::new(state::State::new(witty::data())));
    // Each handler holds the app, and hands a copy to every call.
    let [a, b, c, d, e, f, g, h, i, j] = std::array::from_fn::<Arc<App>, 10, _>(|_| app.clone());
    share(sources::register(Module::new(), &app), &app)
        .routes(routes::router(app.clone()))
        .identify(|_, r: Identify| async move { Ok::<Identified, Problem>(scan::identify(&r)) })
        .describe(move |cx, r: Describe| {
            let app = a.clone();
            async move { Ok::<Described, Problem>(scan::describe(&app.work, &routes::host(&cx), &r).await?) }
        })
        .event(events::USER_DELETED, move |_, ev| forget(b.clone(), ev))
        .event(events::LIBRARY_ITEM_ADDED, move |cx, ev| item_changed(c.clone(), cx, ev))
        .event(events::LIBRARY_ITEM_CHANGED, move |cx, ev| item_changed(d.clone(), cx, ev))
        .busy(|| WALKING.load(Ordering::SeqCst) > 0)
        .upgrade({
            let app = app.clone();
            move |cx, _| upgraded(app.clone(), cx)
        })
        .event(events::LIBRARY_SCAN_FINISHED, move |cx, ev| scanned(j.clone(), cx, ev))
        .event(events::LIBRARY_ITEM_REMOVED, move |_, ev: Event| {
            item_removed(&e, &ev);
            async { Ok(()) }
        })
        .backup(move |_| {
            let app = f.clone();
            async move { Ok(app.state.flush().map(|()| BackupPrepared::default())?) }
        })
        .quiesce(move |_| {
            let app = g.clone();
            async move { Ok(app.state.quiesce()?) }
        })
        .restore(move |_| {
            let app = h.clone();
            async move {
                app.state.restore();
                Ok(())
            }
        })
        .uninstall(move |_, u| uninstall(i.clone(), u))
        .run()
        .await
}
