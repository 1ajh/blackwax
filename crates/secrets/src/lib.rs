//! Sign-ins at rest, encrypted by Windows (DPAPI) so only this Windows account can read them.
//! Nothing here prints or logs a secret, and no error holds one.

use anyhow::{Context, Result};
use std::io::Write;
use std::path::Path;
use windows::Win32::Foundation::{LocalFree, HLOCAL};
use windows::Win32::Security::Cryptography::{CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB};

/// Encrypts `secret` into `path`, replacing what is there only once the new file is whole.
pub fn save(path: &Path, secret: &str) -> Result<()> {
    let sealed = crypt(secret.as_bytes(), true).context("Windows could not encrypt the sign-in")?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("tmp");
    let mut file = std::fs::File::create(&tmp)?;
    file.write_all(&sealed)?;
    // On the disk before it takes the old one's place, or a power cut can leave it empty.
    file.sync_all()?;
    drop(file);
    std::fs::rename(&tmp, path)?;
    Ok(())
}

/// The secret in `path`: None when there is none. A file another account wrote, or a damaged one,
/// is an error.
pub fn load(path: &Path) -> Result<Option<String>> {
    let sealed = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let open = crypt(&sealed, false).context("Windows could not decrypt the saved sign-in")?;
    let text = String::from_utf8(open).ok().context("the saved sign-in is damaged")?;
    Ok(Some(text).filter(|t| !t.is_empty()))
}

/// Removes the secret in `path`; one that is not there is fine.
pub fn delete(path: &Path) -> Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

fn crypt(data: &[u8], seal: bool) -> windows::core::Result<Vec<u8>> {
    let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
    let mut out = CRYPT_INTEGER_BLOB::default();
    // SAFETY: `input` points at `data`, which outlives the calls and is only read. On success
    // `out` is a LocalAlloc buffer of `cbData` bytes: copied, then freed once.
    unsafe {
        if seal {
            CryptProtectData(&input, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out)?;
        } else {
            CryptUnprotectData(&input, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out)?;
        }
        let bytes = if out.cbData == 0 { Vec::new() } else { std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec() };
        LocalFree(Some(HLOCAL(out.pbData.cast())));
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_secret_round_trips_and_is_not_readable_on_disk() {
        let dir = std::env::temp_dir().join(format!("farfromthetree-secrets-{}", std::process::id()));
        let file = dir.join("token.dat");
        assert_eq!(load(&file).unwrap(), None);
        save(&file, "stand-in-token").unwrap();
        save(&file, "stand-in-token-2").unwrap();
        assert_eq!(load(&file).unwrap().as_deref(), Some("stand-in-token-2"));
        let raw = std::fs::read(&file).unwrap();
        assert!(!raw.windows(8).any(|w| w == b"stand-in"));
        std::fs::write(&file, b"not sealed").unwrap();
        let e = format!("{:#}", load(&file).unwrap_err());
        assert!(!e.contains("not sealed"), "{e}");
        delete(&file).unwrap();
        delete(&file).unwrap();
        assert_eq!(load(&file).unwrap(), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
