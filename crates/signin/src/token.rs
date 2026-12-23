//! The sign-in token while it is in memory: checked, never shown, and wiped when dropped.

const MIN_TOKEN_LEN: usize = 100;
const MAX_TOKEN_LEN: usize = 8 * 1024;
const COOKIE_PREFIX: &str = "media-user-token=";

/// A token in memory: Debug never shows it, and its bytes are overwritten when it goes away.
pub(crate) struct Secret(String);

impl Secret {
    fn with_capacity(n: usize) -> Secret {
        Secret(String::with_capacity(n))
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }

    /// Cuts the text to `len` bytes (a char boundary), zeroing what is cut off.
    fn truncate_zeroed(&mut self, len: usize) {
        if len >= self.0.len() || !self.0.is_char_boundary(len) {
            return;
        }
        // SAFETY: NUL bytes are valid UTF-8, and the cut is at a char boundary.
        unsafe {
            let bytes = self.0.as_mut_vec();
            for b in &mut bytes[len..] {
                std::ptr::write_volatile(b, 0);
            }
            bytes.truncate(len);
        }
    }
}

impl From<String> for Secret {
    fn from(s: String) -> Secret {
        Secret(s)
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        self.truncate_zeroed(0);
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(..)")
    }
}

/// The token in `input`, or why it cannot be one. Surrounding space, the cookie's name in front
/// and quotes or a semicolon around the value (common copy slips) are dropped. The message never
/// contains any of the input.
pub(crate) fn clean_token(input: &str) -> Result<&str, String> {
    // Windows PowerShell 5.1 with UTF-8 output encoding starts piped input with a byte order
    // mark, which `trim` does not treat as space: `Get-Content token.txt | blackwax setup --token-stdin`.
    let mut t = input.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
    if let Some(head) = t.get(..COOKIE_PREFIX.len()) {
        if head.eq_ignore_ascii_case(COOKIE_PREFIX) {
            t = t[COOKIE_PREFIX.len()..].trim_start();
        }
    }
    t = t.trim_end_matches(';').trim_end();
    if t.len() >= 2 && t.starts_with('"') && t.ends_with('"') {
        t = &t[1..t.len() - 1];
    }
    if t.is_empty() {
        return Err("Nothing was entered.".into());
    }
    if t.chars().any(char::is_whitespace) {
        return Err("The token has spaces or line breaks inside it. Copy only the Value of media-user-token, \
                    nothing around it."
            .into());
    }
    if !t.bytes().all(|b| b.is_ascii_graphic()) {
        return Err("That has characters a media-user-token never has. Copy the Value of media-user-token again.".into());
    }
    if t.len() < MIN_TOKEN_LEN {
        return Err(format!(
            "That is too short for a media-user-token ({} characters; real ones have several hundred). \
             Copy the whole Value: double-click it, then Ctrl+C.",
            t.len()
        ));
    }
    if t.len() > MAX_TOKEN_LEN {
        return Err("That is too long for a media-user-token. Copy only the Value of media-user-token.".into());
    }
    Ok(t)
}

/// An error message with the token cut out, should anything ever have quoted it.
pub(crate) fn scrub(text: &str, token: &str) -> String {
    if token.is_empty() {
        text.to_string()
    } else {
        text.replace(token, "[token]")
    }
}

