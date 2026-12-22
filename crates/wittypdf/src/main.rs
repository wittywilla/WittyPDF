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

// The shelf's pages name them as the other readers do.
pub(crate) use witty_pdf::shelf;

use model::Fail;
use routes::App;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use sources::Viewer;
use std::sync::Arc;
use witty::{
    Cx, Module, Problem, events,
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
        Ok(scan::Cover::Refused) => tracing::debug!(cat = "library", "the server doesn't let the module set a book's picture"),
        Ok(_) => {}
        // A PDF that can't be read has no cover; the reader says why when someone opens it.
        Err(f) if f.status < 500 => tracing::debug!(cat = "library", code = f.code, "no cover for a PDF"),
        Err(f) => return Err(f.into()),
    }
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
    let [a, b, c, d, e, f, g, h, i] = std::array::from_fn::<Arc<App>, 9, _>(|_| app.clone());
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
