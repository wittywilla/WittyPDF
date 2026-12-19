// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 WittyWilla and contributors

//! What the module asks of the server, and how: always as the person who is asking, so nobody
//! keeps notes on a book they couldn't open.

use crate::model::Fail;
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::future::Future;
use witty::{
    Cx,
    host::{GetItemParams, PersonSettings},
};

/// The server, as the person who is asking.
pub trait Hosting: Send + Sync {
    /// Whether the person may open the item: the server answers for them, so a book of a library
    /// they can't see is not one.
    fn can_open(&self, item: i64) -> impl Future<Output = Result<bool, Fail>> + Send;

    /// What the person has set for themselves in `settings.json`, with the defaults filled in.
    fn my_settings(&self) -> impl Future<Output = Result<Map<String, Value>, Fail>> + Send;

    /// Sets some of them; a `null` puts a default back.
    fn set_my_settings(&self, values: Map<String, Value>) -> impl Future<Output = Result<(), Fail>> + Send;

    /// The study tools' choices (handwriting, what the colours mean) from WittyInk, the same in every reader;
    /// nothing when WittyInk isn't installed.
    fn ink(&self) -> impl Future<Output = Option<Map<String, Value>>> + Send;

    /// Sends changed study-tool choices to WittyInk. Dropped when WittyInk isn't installed; a refused value is a 400.
    fn set_ink(&self, values: Map<String, Value>) -> impl Future<Output = Result<(), Fail>> + Send;
}

/// The server, over a handler's [`Cx`].
pub struct CxHost<'a>(pub &'a Cx);

impl Hosting for CxHost<'_> {
    async fn can_open(&self, item: i64) -> Result<bool, Fail> {
        match self.0.host().get_item(&item.to_string(), &GetItemParams::default()).await {
            Ok(_) => Ok(true),
            // Not there, or not for this person: not theirs to open.
            Err(p) if p.status == 404 || p.status == 403 => Ok(false),
            Err(p) => Err(Fail::from_host(&p)),
        }
    }

    async fn my_settings(&self) -> Result<Map<String, Value>, Fail> {
        let s = self.0.host().get_settings().await.map_err(|p| Fail::from_host(&p))?;
        Ok(s.person.into_iter().collect())
    }

    async fn set_my_settings(&self, values: Map<String, Value>) -> Result<(), Fail> {
        let body = PersonSettings { values: values.into_iter().collect::<BTreeMap<_, _>>() };
        self.0.host().put_my_settings(&body).await.map_err(|p| Fail::from_host(&p))
    }

    async fn ink(&self) -> Option<Map<String, Value>> {
        witty_ink::fetch(self.0.host()).await.map(|v| v.into_iter().collect())
    }

    async fn set_ink(&self, values: Map<String, Value>) -> Result<(), Fail> {
        let changes: witty_ink::Values = values.into_iter().collect();
        witty_ink::store(self.0.host(), &changes).await.map(|_| ()).map_err(|p| Fail::from_host(&p))
    }
}
