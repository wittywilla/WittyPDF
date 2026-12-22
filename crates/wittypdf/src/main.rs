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

//! WittyPDF, a module for WittyMediaServer (module API 7). The pages of a PDF are drawn by the
//! reader view, from the file the server gives it. This program keeps what a person writes on them
//! (highlights, notes, bookmarks, ink) and their reading choices, per person, and looks up words.
//! It runs only while someone is reading, and stops when it has been idle.

mod define;
mod host;
mod model;
mod routes;
mod state;
mod store;
#[cfg(test)]
mod tests;

use routes::App;
use std::sync::Arc;
use witty::{
    Module, Problem, events,
    module::{BackupPrepared, Event, Uninstall},
};

/// An account was deleted: what the module kept of it goes too.
async fn forget(app: Arc<App>, event: Event) -> Result<(), Problem> {
    Ok(app.state.heard(&event.r#type, &event.data)?)
}

/// The module is being removed.
async fn uninstall(app: Arc<App>, u: Uninstall) -> Result<(), Problem> {
    app.state.uninstall(u.remove_data).map_err(|e| Problem::new(500, "PDF500", "WittyPDF couldn't remove its data", e.to_string()))
}

// One thread is enough for work that is mostly waiting, and it keeps the module small.
#[tokio::main(flavor = "current_thread")]
async fn main() -> std::process::ExitCode {
    let app = Arc::new(App { state: state::State::new(witty::data()) });
    // Each handler holds the app, and hands a copy to every call.
    let [a, b, c, d, e] = std::array::from_fn::<Arc<App>, 5, _>(|_| app.clone());
    Module::new()
        .routes(routes::router(app.clone()))
        .event(events::USER_DELETED, move |_, ev| forget(a.clone(), ev))
        .backup(move |_| {
            let app = b.clone();
            async move { Ok(app.state.flush().map(|()| BackupPrepared::default())?) }
        })
        .quiesce(move |_| {
            let app = c.clone();
            async move { Ok(app.state.quiesce()?) }
        })
        .restore(move |_| {
            let app = d.clone();
            async move {
                app.state.restore();
                Ok(())
            }
        })
        .uninstall(move |_, u| uninstall(e.clone(), u))
        .run()
        .await
}
