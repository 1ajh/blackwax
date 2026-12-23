//! Apple's own sign-in, in a window of its own process: the only part of Farfromthetree that uses a
//! webview. It saves the sign-in for the player and exits.
#![cfg_attr(not(test), windows_subsystem = "windows")]

mod login;
mod token;

use login::{Config, Outcome};
use std::sync::Arc;

/// Exit codes the player reads.
const SIGNED_IN: i32 = 0;
const FAILED: i32 = 1;
const CLOSED: i32 = 2;

fn main() {
    let check: login::Validator = Arc::new(|t| farfromthetree_apple::Client::with_user_token(t)?.check_user_token());
    let mut save = |t: &str| farfromthetree_apple::save_user_token(t);
    let code = match login::sign_in(&Config::apple(), Some(check), &mut save, &mut std::io::sink()) {
        Ok(Outcome::Saved { .. }) => SIGNED_IN,
        Ok(Outcome::Cancelled) => CLOSED,
        // Apple could not be asked just now: keep it, and let the player's first request decide.
        Ok(Outcome::Unchecked { token, .. }) if farfromthetree_apple::save_user_token(token.as_str()).is_ok() => SIGNED_IN,
        _ => FAILED,
    };
    std::process::exit(code);
}
