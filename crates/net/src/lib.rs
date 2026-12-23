//! The only way Farfromthetree makes HTTP requests: an agent that can reach nothing but the hosts it
//! was made for. The check runs where names are resolved, so it also covers every redirect.

use std::time::Duration;
use ureq::config::Config;
use ureq::http::Uri;
use ureq::unversioned::resolver::{DefaultResolver, ResolvedSocketAddrs, Resolver};
use ureq::unversioned::transport::{DefaultConnector, NextTimeout};

/// Apple Music: its API, license server, audio and artwork.
pub const APPLE: &[&str] = &["apple.com", "mzstatic.com"];
/// Last.fm's API.
pub const LASTFM: &[&str] = &["ws.audioscrobbler.com"];
/// ListenBrainz's API.
pub const LISTENBRAINZ: &[&str] = &["api.listenbrainz.org"];

/// Whether `host` is one of `allowed` or a subdomain of one.
pub fn host_allowed(host: &str, allowed: &[&str]) -> bool {
    let host = host.to_ascii_lowercase();
    allowed.iter().any(|a| host == *a || host.strip_suffix(a).is_some_and(|sub| sub.ends_with('.')))
}

#[derive(Debug)]
struct Allow {
    hosts: &'static [&'static str],
    inner: DefaultResolver,
}

impl Resolver for Allow {
    fn resolve(&self, uri: &Uri, config: &Config, timeout: NextTimeout) -> Result<ResolvedSocketAddrs, ureq::Error> {
        let host = uri.host().unwrap_or_default();
        if !host_allowed(host, self.hosts) {
            return Err(ureq::Error::Other(format!("Farfromthetree does not connect to {host}").into()));
        }
        self.inner.resolve(uri, config, timeout)
    }
}

/// An https-only agent for `hosts` and their subdomains. HTTP error statuses are answers, not
/// errors.
pub fn agent(hosts: &'static [&'static str], user_agent: &str, timeout: Duration) -> ureq::Agent {
    let config = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .https_only(true)
        .proxy(None)
        .timeout_global(Some(timeout))
        .user_agent(user_agent)
        .build();
    ureq::Agent::with_parts(config, DefaultConnector::default(), Allow { hosts, inner: DefaultResolver::default() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_named_hosts_and_their_subdomains_are_allowed() {
        for ok in ["apple.com", "amp-api.music.apple.com", "PLAY.itunes.apple.com", "is1-ssl.mzstatic.com"] {
            assert!(host_allowed(ok, APPLE), "{ok}");
        }
        for no in ["", "evilapple.com", "apple.com.evil.example", "google-analytics.com", "api.listenbrainz.org", "com"] {
            assert!(!host_allowed(no, APPLE), "{no}");
        }
    }

    #[test]
    fn a_request_elsewhere_fails_before_it_leaves_the_pc() {
        let a = agent(APPLE, "test", Duration::from_secs(5));
        let e = a.get("https://tracker.invalid/pixel").call().unwrap_err().to_string();
        assert!(e.contains("does not connect to tracker.invalid"), "{e}");
    }

    #[test]
    fn plain_http_is_refused() {
        assert!(agent(APPLE, "test", Duration::from_secs(5)).get("http://music.apple.com/").call().is_err());
    }
}
