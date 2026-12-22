// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 WittyWilla and contributors

//! Where pages are drawn and their words read: another run of this program, which is given one page and nothing else, holds
//! only so much memory, and is ended when a page takes too long. A made-up file ends its own page there, never the module.
//!
//! The two speak over the program's input and output ([`witty_pdf::draw`]), one stream each way, so any host that can start a
//! closed room with such a channel can stand in for [`Rooms::Own`].

use crate::model::{Fail, refused};
use cap::Cap;
use std::alloc::System;
use std::process::{ExitCode, Stdio};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::runtime::Handle;
use witty_pdf::Error;
use witty_pdf::draw::{Job, answered, serve};

/// What makes this program draw, and do nothing else.
pub const ARG: &str = "--draw-pages";
/// The most memory it may hold, in bytes: a page's part of the file, its picture unpacked, and what is drawn.
const MEMORY: usize = 192 << 20;
/// How long one page may take.
const PATIENCE: Duration = Duration::from_secs(10);
/// How much longer it is waited for: it ends itself first.
const GRACE: Duration = Duration::from_secs(2);

/// The whole life of the program that draws.
pub fn draw(memory: &Cap<System>) -> ExitCode {
    // More than this isn't given, and the program ends.
    if memory.set_limit(MEMORY).is_err() {
        return ExitCode::FAILURE;
    }
    let began: Arc<Mutex<Option<Instant>>> = Arc::default();
    let seen = began.clone();
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(Duration::from_millis(200));
            if seen.lock().unwrap_or_else(PoisonError::into_inner).is_some_and(|b| b.elapsed() > PATIENCE) {
                std::process::exit(3);
            }
        }
    });
    let begun = |now: bool| *began.lock().unwrap_or_else(PoisonError::into_inner) = now.then(Instant::now);
    match serve(std::io::stdin().lock(), std::io::stdout().lock(), begun) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

/// Where rooms come from.
#[derive(Clone, Copy, Default)]
pub enum Rooms {
    /// This program, started again.
    #[default]
    Own,
    /// No other program: tests of everything around it.
    #[cfg(test)]
    Here,
    /// One that ends as soon as it is asked for anything.
    #[cfg(test)]
    Ends,
}

impl Rooms {
    /// A room, which is only opened when something is drawn in it.
    pub fn room(self) -> Room {
        Room { from: self, handle: Handle::current(), open: None }
    }
}

struct Open {
    child: Child,
    to: ChildStdin,
    from: ChildStdout,
}

impl Open {
    fn start() -> std::io::Result<Self> {
        let mut c = Command::new(std::env::current_exe()?);
        c.arg(ARG).env_clear().stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).kill_on_drop(true);
        #[cfg(windows)]
        {
            if let Some(root) = std::env::var_os("SystemRoot") {
                c.env("SystemRoot", root);
            }
            // No window, and after everything else.
            c.creation_flags(0x0800_0000 | 0x0000_4000);
        }
        let mut child = c.spawn()?;
        match (child.stdin.take(), child.stdout.take()) {
            (Some(to), Some(from)) => Ok(Self { child, to, from }),
            _ => Err(std::io::ErrorKind::BrokenPipe.into()),
        }
    }

    /// A job there and its answer back. The outer failure is the room's.
    async fn ask(&mut self, job: Job, page: Vec<u8>) -> std::io::Result<Result<Vec<u8>, Error>> {
        self.to.write_all(&job.head(page.len())).await?;
        self.to.write_all(&page).await?;
        self.to.flush().await?;
        drop(page);
        let mut head = [0; 5];
        self.from.read_exact(&mut head).await?;
        let len = match answered(head) {
            Ok(len) => len,
            Err(e) => return Ok(Err(e)),
        };
        let mut out = vec![0; len];
        self.from.read_exact(&mut out).await?;
        Ok(Ok(out))
    }
}

/// A room to draw in, for one turn. It ends with it.
pub struct Room {
    from: Rooms,
    handle: Handle,
    open: Option<Open>,
}

impl Room {
    /// Has a page drawn or read. It waits, so it is only for a thread that may. A page that ends the room is [`Fail::undrawn`],
    /// and the next page has a new one.
    pub fn ask(&mut self, job: Job, page: Vec<u8>) -> Result<Vec<u8>, Fail> {
        match self.from {
            Rooms::Own => {}
            #[cfg(test)]
            Rooms::Here => return job.run(page).map_err(refused),
            #[cfg(test)]
            Rooms::Ends => return Err(Fail::undrawn()),
        }
        let _in = self.handle.enter();
        let mut open = match self.open.take() {
            Some(o) => o,
            None => Open::start().map_err(|e| {
                tracing::warn!(cat = "reader", err = %e, "the program that draws pages couldn't be started");
                Fail::new(503, "PDF503", "pages can't be drawn here just now")
            })?,
        };
        match self.handle.block_on(tokio::time::timeout(PATIENCE + GRACE, open.ask(job, page))) {
            Ok(Ok(answer)) => {
                self.open = Some(open);
                answer.map_err(refused)
            }
            _ => {
                let _ = self.handle.block_on(open.child.kill());
                tracing::info!(cat = "reader", "a page took more time or memory than it may, and was given up");
                Err(Fail::undrawn())
            }
        }
    }
}
