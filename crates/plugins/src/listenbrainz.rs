//! ListenBrainz, with the token from the user's settings page there.

use crate::scrobble::{Scrobble, Sent, Service};
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};

const API: &str = "https://api.listenbrainz.org/1";

pub struct ListenBrainz {
    agent: ureq::Agent,
    token: String,
}

impl ListenBrainz {
    pub fn new(token: &str) -> Self {
        ListenBrainz { agent: crate::agent(farfromthetree_net::LISTENBRAINZ), token: token.trim().to_string() }
    }

    /// The name of the account the token belongs to.
    pub fn user(&self) -> Result<String> {
        let mut answer = self.agent.get(format!("{API}/validate-token")).header("Authorization", self.auth()).call()?;
        let body: Value = answer.body_mut().read_json().context("reading ListenBrainz's answer")?;
        match body["user_name"].as_str() {
            Some(name) if body["valid"] == true => Ok(name.to_string()),
            _ => bail!("ListenBrainz does not know this token"),
        }
    }

    fn auth(&self) -> String {
        format!("Token {}", self.token)
    }

    fn post(&self, body: &Value) -> Sent {
        match self.agent.post(format!("{API}/submit-listens")).header("Authorization", self.auth()).send_json(body) {
            Ok(answer) => outcome(answer.status().as_u16()),
            Err(e) => Sent::Later(e.to_string()),
        }
    }
}

fn outcome(status: u16) -> Sent {
    match status {
        200..=299 => Sent::Done,
        401 | 403 => Sent::SignedOut,
        400 | 413 | 422 => Sent::Refused(format!("HTTP {status}")),
        _ => Sent::Later(format!("HTTP {status}")),
    }
}

fn payload(kind: &str, batch: &[Scrobble]) -> Value {
    let listens: Vec<Value> = batch
        .iter()
        .map(|s| {
            let mut listen = json!({ "track_metadata": {
                "track_name": s.title,
                "artist_name": s.artist,
                "additional_info": {
                    "duration_ms": u64::from(s.duration) * 1000,
                    "media_player": "Farfromthetree",
                    "submission_client": "Farfromthetree",
                    "submission_client_version": env!("CARGO_PKG_VERSION"),
                    "music_service": "music.apple.com",
                },
            }});
            if !s.album.is_empty() {
                listen["track_metadata"]["release_name"] = json!(s.album);
            }
            // ListenBrainz refuses a time on what plays now.
            if kind != "playing_now" {
                listen["listened_at"] = json!(s.started);
            }
            listen
        })
        .collect();
    json!({ "listen_type": kind, "payload": listens })
}

impl Service for ListenBrainz {
    fn now_playing(&mut self, s: &Scrobble) -> Sent {
        self.post(&payload("playing_now", std::slice::from_ref(s)))
    }
    fn submit(&mut self, batch: &[Scrobble]) -> Sent {
        self.post(&payload(if batch.len() == 1 { "single" } else { "import" }, batch))
    }
}

impl std::fmt::Debug for ListenBrainz {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("ListenBrainz { token hidden }")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listens_carry_a_time_and_what_plays_now_does_not() {
        let s = Scrobble { title: "T".into(), artist: "A".into(), album: "".into(), album_artist: None, duration: 61, started: 7 };
        let one = payload("single", std::slice::from_ref(&s));
        assert_eq!((&one["listen_type"], &one["payload"][0]["listened_at"]), (&json!("single"), &json!(7)));
        assert_eq!(one["payload"][0]["track_metadata"]["additional_info"]["duration_ms"], 61000);
        assert!(one["payload"][0]["track_metadata"].get("release_name").is_none());
        assert!(payload("playing_now", &[s])["payload"][0].get("listened_at").is_none());
    }

    #[test]
    fn only_a_bad_request_loses_a_listen() {
        assert_eq!(outcome(200), Sent::Done);
        assert_eq!(outcome(401), Sent::SignedOut);
        assert!(matches!(outcome(400), Sent::Refused(_)));
        assert!(matches!((outcome(429), outcome(503)), (Sent::Later(_), Sent::Later(_))));
    }

    #[test]
    fn the_token_is_never_printed() {
        assert!(!format!("{:?}", ListenBrainz::new("abc123")).contains("abc123"));
    }
}

#[cfg(test)]
mod live {
    /// Asks the real service: `cargo test -p farfromthetree-plugins -- --ignored`.
    #[test]
    #[ignore = "needs the network"]
    fn a_made_up_token_is_turned_down() {
        let e = super::ListenBrainz::new("00000000-0000-0000-0000-000000000000").user().unwrap_err();
        assert!(e.to_string().contains("does not know this token"), "{e:#}");
    }
}
