//! Last.fm. The user approves Farfromthetree in their own browser; Farfromthetree never sees a password.

use crate::scrobble::{Scrobble, Sent, Service};
use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::time::{Duration, Instant};

const API: &str = "https://ws.audioscrobbler.com/2.0/";
/// How long the user has to approve in the browser.
const APPROVAL: Duration = Duration::from_secs(300);
/// Last.fm's "not approved yet".
const NOT_YET: i64 = 14;

/// What identifies this program to Last.fm. A release build has one; others need the user's own.
#[derive(Clone, Serialize, Deserialize)]
pub struct Key {
    pub key: String,
    pub secret: String,
}

impl Key {
    pub fn built_in() -> Option<Key> {
        let get = |v: Option<&str>| v.filter(|v| !v.is_empty()).map(str::to_string);
        Some(Key { key: get(option_env!("FARFROMTHETREE_LASTFM_KEY"))?, secret: get(option_env!("FARFROMTHETREE_LASTFM_SECRET"))? })
    }
}

/// An approved sign-in, for encrypted storage. It has no Debug, so it cannot end up in a log.
#[derive(Clone, Serialize, Deserialize)]
pub struct Session {
    #[serde(flatten)]
    pub key: Key,
    pub session: String,
    pub user: String,
}

/// The parameters with their signature: every name and value in order of the name, then the secret.
fn signed(mut params: Vec<(String, String)>, key: &Key) -> Vec<(String, String)> {
    params.push(("api_key".into(), key.key.clone()));
    params.sort();
    let text: String = params.iter().map(|(k, v)| format!("{k}{v}")).collect();
    params.push(("api_sig".into(), format!("{:x}", md5::compute(text + &key.secret))));
    params.push(("format".into(), "json".into()));
    params
}

fn call(agent: &ureq::Agent, params: Vec<(String, String)>, key: &Key) -> Result<Value, ureq::Error> {
    let mut answer = agent.post(API).send_form(signed(params, key))?;
    // A page instead of an answer is Last.fm being down; null reads as "later".
    Ok(answer.body_mut().read_json().unwrap_or(Value::Null))
}

fn pair(k: &str, v: impl ToString) -> (String, String) {
    (k.to_string(), v.to_string())
}

/// Asks the user, through `open`, to approve Farfromthetree in their browser, and waits until they have.
/// `give_up` is asked every few seconds.
pub fn connect(key: Key, open: impl FnOnce(&str), give_up: impl Fn() -> bool) -> Result<Session> {
    let agent = crate::agent(farfromthetree_net::LASTFM);
    let got = call(&agent, vec![pair("method", "auth.getToken")], &key)?;
    let token = got["token"].as_str().ok_or_else(|| said(&got))?.to_string();
    if !key.key.chars().chain(token.chars()).all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        bail!("Last.fm's answer makes no sense");
    }
    open(&format!("https://www.last.fm/api/auth/?api_key={}&token={token}", key.key));
    let began = Instant::now();
    while began.elapsed() < APPROVAL && !give_up() {
        std::thread::sleep(Duration::from_secs(3));
        let Ok(got) = call(&agent, vec![pair("method", "auth.getSession"), pair("token", &token)], &key) else { continue };
        if let (Some(session), Some(user)) = (got["session"]["key"].as_str(), got["session"]["name"].as_str()) {
            return Ok(Session { key, session: session.into(), user: user.into() });
        }
        if got["error"].as_i64().is_some_and(|e| e != NOT_YET) {
            return Err(said(&got));
        }
    }
    bail!("Farfromthetree was not approved in the browser")
}

fn said(answer: &Value) -> anyhow::Error {
    anyhow!("Last.fm said: {}", answer["message"].as_str().unwrap_or("nothing it should have"))
}

pub struct LastFm {
    agent: ureq::Agent,
    session: Session,
}

impl LastFm {
    pub fn new(session: Session) -> Self {
        LastFm { agent: crate::agent(farfromthetree_net::LASTFM), session }
    }

    fn post(&self, mut params: Vec<(String, String)>) -> Sent {
        params.push(pair("sk", &self.session.session));
        match call(&self.agent, params, &self.session.key) {
            Ok(answer) => outcome(&answer),
            Err(e) => Sent::Later(e.to_string()),
        }
    }
}

/// The song's parameters, each name followed by `suffix`.
fn song(s: &Scrobble, suffix: &str) -> Vec<(String, String)> {
    let mut p = vec![pair("track", &s.title), pair("artist", &s.artist), pair("duration", s.duration)];
    if !s.album.is_empty() {
        p.push(pair("album", &s.album));
    }
    if let Some(a) = &s.album_artist {
        p.push(pair("albumArtist", a));
    }
    p.into_iter().map(|(k, v)| (k + suffix, v)).collect()
}

fn outcome(answer: &Value) -> Sent {
    let message = || answer["message"].as_str().unwrap_or("no reason given").to_string();
    match answer["error"].as_i64() {
        None if answer.is_object() => Sent::Done,
        None => Sent::Later("Last.fm is not answering".into()),
        // The session was revoked, or the key was.
        Some(4 | 9 | 10 | 14 | 26) => Sent::SignedOut,
        // Parameters or a method it will never accept.
        Some(3 | 5 | 6 | 7) => Sent::Refused(message()),
        Some(_) => Sent::Later(message()),
    }
}

impl Service for LastFm {
    fn now_playing(&mut self, s: &Scrobble) -> Sent {
        let mut p = song(s, "");
        p.push(pair("method", "track.updateNowPlaying"));
        self.post(p)
    }

    fn submit(&mut self, batch: &[Scrobble]) -> Sent {
        let mut p = vec![pair("method", "track.scrobble")];
        for (i, s) in batch.iter().enumerate() {
            p.extend(song(s, &format!("[{i}]")));
            p.push((format!("timestamp[{i}]"), s.started.to_string()));
        }
        self.post(p)
    }
}

/// Reads a stored [`Session`].
pub fn session(stored: &str) -> Result<Session> {
    serde_json::from_str(stored).context("the saved Last.fm sign-in cannot be read")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn requests_are_signed_in_the_order_of_their_names() {
        let key = Key { key: "xxxxxxxxxx".into(), secret: "ilovecher".into() };
        let got = signed(vec![pair("token", "yyyyyy"), pair("method", "auth.getSession")], &key);
        // The example in Last.fm's documentation.
        let expected = format!("{:x}", md5::compute("api_keyxxxxxxxxxxmethodauth.getSessiontokenyyyyyyilovecher"));
        assert_eq!(got.iter().find(|p| p.0 == "api_sig").unwrap().1, expected);
        assert_eq!(got.last().unwrap(), &pair("format", "json"), "format is not signed");
    }

    #[test]
    fn answers_say_whether_to_try_again() {
        assert_eq!(outcome(&json!({ "scrobbles": {} })), Sent::Done);
        assert_eq!(outcome(&json!({ "error": 9 })), Sent::SignedOut);
        assert!(matches!(outcome(&json!({ "error": 6, "message": "m" })), Sent::Refused(m) if m == "m"));
        for later in [json!({ "error": 11 }), json!({ "error": 16 }), json!({ "error": 29 }), Value::Null] {
            assert!(matches!(outcome(&later), Sent::Later(_)), "{later}");
        }
    }

    #[test]
    fn songs_in_a_batch_are_numbered() {
        let s = Scrobble { title: "T".into(), artist: "A".into(), album: "L".into(), album_artist: None, duration: 1, started: 2 };
        assert!(song(&s, "[3]").contains(&pair("album[3]", "L")));
    }
}
