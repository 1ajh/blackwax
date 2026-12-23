//! The plugins the app runs, and their sign-ins. The sign-ins are encrypted for this Windows
//! account; reading them and asking the services happens off the interface thread.

use crate::{on_ui, App};
use anyhow::{Context, Result};
use farfromthetree_plugins::discord::Discord;
use farfromthetree_plugins::lastfm::{self, Key, LastFm, Session};
use farfromthetree_plugins::listenbrainz::ListenBrainz;
use farfromthetree_plugins::scrobble::Scrobbler;
use farfromthetree_plugins::{Handle, Now, Report};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// Farfromthetree's application at Discord. Not a secret: Discord shows it to everyone.
const DISCORD_APP: &str = "1585405456724000960";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Id {
    ListenBrainz = 0,
    LastFm = 1,
    Discord = 2,
}

impl Id {
    const ALL: [Id; 3] = [Id::ListenBrainz, Id::LastFm, Id::Discord];

    fn name(self) -> &'static str {
        ["ListenBrainz", "Last.fm", "Discord"][self as usize]
    }

    /// Where its sign-in is kept, encrypted.
    fn file(self) -> PathBuf {
        farfromthetree_apple::config_dir().join(["listenbrainz.dat", "lastfm.dat", "discord.dat"][self as usize])
    }

    /// Where the scrobbles that wait are kept.
    fn backlog(self) -> PathBuf {
        farfromthetree_apple::config_dir().join(["listenbrainz-waiting.json", "lastfm-waiting.json", ""][self as usize])
    }
}

#[derive(Default)]
pub struct Plugins {
    running: RefCell<[Option<Handle>; 3]>,
    /// Goes up when one is switched on or off, so an answer to an older request is ignored.
    turn: [Cell<u64>; 3],
    approving: RefCell<Option<Arc<AtomicBool>>>,
}

/// Something typed or approved that a plugin can start with.
enum With {
    ListenBrainz(String),
    LastFm(Session),
    Discord(String),
}

impl Plugins {
    pub fn update(&self, now: &Now) {
        for handle in self.running.borrow().iter().flatten() {
            handle.update(now);
        }
    }

    pub fn any(&self) -> bool {
        self.running.borrow().iter().any(Option::is_some)
    }

    /// Whether Last.fm and Discord need the user's own key or application id.
    pub fn needs_own() -> (bool, bool) {
        (Key::built_in().is_none(), DISCORD_APP.is_empty())
    }

    /// Starts those that are signed in.
    pub fn resume(discord: bool) {
        std::thread::spawn(move || {
            for id in Id::ALL {
                let stored = match id {
                    Id::Discord if !discord => None,
                    Id::Discord if !DISCORD_APP.is_empty() => Some(DISCORD_APP.to_string()),
                    _ => farfromthetree_secrets::load(&id.file()).unwrap_or_else(|e| {
                        eprintln!("{}: {e:#}", id.name());
                        None
                    }),
                };
                let with = match (stored, id) {
                    (None, _) => continue,
                    (Some(s), Id::ListenBrainz) => With::ListenBrainz(s),
                    (Some(s), Id::Discord) => With::Discord(s),
                    (Some(s), Id::LastFm) => match lastfm::session(&s) {
                        Ok(session) => With::LastFm(session),
                        Err(e) => {
                            eprintln!("{e:#}");
                            continue;
                        }
                    },
                };
                on_ui(move |app| app.plugins.run(app, id, with, "On"));
            }
        });
    }

    fn run(&self, app: &App, id: Id, with: With, status: &str) {
        let turn = self.turn[id as usize].get() + 1;
        self.turn[id as usize].set(turn);
        let report: Report = Arc::new(move |text| {
            let text = text.to_string();
            on_ui(move |app| {
                if app.plugins.turn[id as usize].get() == turn {
                    app.plugin_status(id, true, &text);
                }
            });
        });
        // The old one goes first: two must not share a file.
        self.running.borrow_mut()[id as usize] = None;
        let started = match with {
            With::ListenBrainz(token) => {
                farfromthetree_plugins::start(id.name(), Scrobbler::new(ListenBrainz::new(&token), &id.backlog(), report))
            }
            With::LastFm(session) => farfromthetree_plugins::start(id.name(), Scrobbler::new(LastFm::new(session), &id.backlog(), report)),
            With::Discord(application) => farfromthetree_plugins::start(id.name(), Discord::new(&application, report)),
        };
        match started {
            Ok(handle) => {
                self.running.borrow_mut()[id as usize] = Some(handle);
                app.plugin_status(id, true, status);
            }
            Err(e) => app.plugin_status(id, false, &e.to_string()),
        }
    }

    /// Switches one on with what the user typed, or off when it runs.
    pub fn switch(&self, app: &App, id: i32, typed: String, secret: String) {
        let Some(id) = Id::ALL.into_iter().find(|i| *i as i32 == id) else { return };
        let turn = self.turn[id as usize].get() + 1;
        self.turn[id as usize].set(turn);
        let was_approving = id == Id::LastFm && self.approving.borrow_mut().take().is_some_and(|stop| !stop.swap(true, Ordering::Relaxed));
        if self.running.borrow_mut()[id as usize].take().is_some() {
            if let Err(e) = farfromthetree_secrets::delete(&id.file()) {
                app.plugin_status(id, false, &format!("Off, but its sign-in could not be deleted: {e:#}"));
                return;
            }
            app.plugin_status(id, false, "");
            return;
        }
        if was_approving {
            app.plugin_status(id, false, "");
            return;
        }
        let (typed, secret) = (typed.trim().to_string(), secret.trim().to_string());
        let stop = Arc::new(AtomicBool::new(false));
        let connect: Box<dyn FnOnce() -> Result<(With, String)> + Send> = match id {
            Id::ListenBrainz if typed.is_empty() => return app.plugin_status(id, false, "Paste your user token first"),
            Id::ListenBrainz => Box::new(move || {
                let user = ListenBrainz::new(&typed).user()?;
                farfromthetree_secrets::save(&id.file(), &typed)?;
                Ok((With::ListenBrainz(typed), format!("Connected as {user}")))
            }),
            Id::LastFm => {
                let own = (!typed.is_empty() && !secret.is_empty()).then_some(Key { key: typed, secret });
                let Some(key) = own.or_else(Key::built_in) else {
                    return app.plugin_status(id, false, "Enter an API key and its shared secret first");
                };
                *self.approving.borrow_mut() = Some(stop.clone());
                Box::new(move || {
                    let session = lastfm::connect(key, browse, || stop.load(Ordering::Relaxed))?;
                    if stop.load(Ordering::Relaxed) {
                        anyhow::bail!("cancelled");
                    }
                    farfromthetree_secrets::save(&id.file(), &serde_json::to_string(&session)?)?;
                    let status = format!("Connected as {}", session.user);
                    Ok((With::LastFm(session), status))
                })
            }
            Id::Discord => {
                let application = if typed.is_empty() { DISCORD_APP.to_string() } else { typed };
                if application.is_empty() || !application.bytes().all(|b| b.is_ascii_digit()) {
                    return app.plugin_status(id, false, "Enter an application ID first");
                }
                Box::new(move || {
                    farfromthetree_secrets::save(&id.file(), &application)?;
                    Ok((With::Discord(application), "On".into()))
                })
            }
        };
        app.plugin_status(id, false, if id == Id::LastFm { "Approve Farfromthetree in your browser" } else { "Connecting..." });
        std::thread::spawn(move || {
            let done = connect();
            on_ui(move |app| {
                if app.plugins.turn[id as usize].get() != turn {
                    return;
                }
                app.plugins.approving.borrow_mut().take();
                match done {
                    Ok((with, status)) => app.plugins.run(app, id, with, &status),
                    Err(e) => app.plugin_status(id, false, &format!("{e:#}")),
                }
            });
        });
    }
}

/// Opens an https page in the user's browser.
fn browse(url: &str) {
    let opened =
        std::process::Command::new("rundll32.exe").args(["url.dll,FileProtocolHandler", url]).spawn().context("opening the browser");
    if let Err(e) = opened {
        eprintln!("{e:#}");
    }
}
