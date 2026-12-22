//! Secrets at rest (sign-in token, API keys): encrypted for the current Windows
//! user with DPAPI. Elsewhere a file only the owner can read.

use std::path::Path;

pub(crate) fn save(path: &Path, token: &str) -> std::io::Result<()> {
    let data = protect(token.as_bytes(), true)?;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    std::io::Write::write_all(&mut options.open(path)?, &data)
}

pub(crate) fn load(path: &Path) -> Option<String> {
    let data = std::fs::read(path).ok()?;
    String::from_utf8(protect(&data, false).ok()?).ok()
}

#[cfg(windows)]
fn protect(data: &[u8], encrypt: bool) -> std::io::Result<Vec<u8>> {
    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CryptProtectData, CryptUnprotectData,
    };
    let input = CRYPT_INTEGER_BLOB {
        cbData: data.len() as u32,
        pbData: data.as_ptr().cast_mut(),
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    // SAFETY: `input` outlives the call and is only read; `output` is
    // allocated by the system, copied once and freed once.
    unsafe {
        if encrypt {
            CryptProtectData(&input, None, None, None, None, 0, &mut output)?;
        } else {
            CryptUnprotectData(&input, None, None, None, None, 0, &mut output)?;
        }
        let out = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        LocalFree(Some(HLOCAL(output.pbData.cast())));
        Ok(out)
    }
}

#[cfg(not(windows))]
fn protect(data: &[u8], _encrypt: bool) -> std::io::Result<Vec<u8>> {
    Ok(data.to_vec())
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_secret_round_trips_and_is_not_stored_in_clear_on_windows() {
        let path = std::env::temp_dir().join(format!("kikya-token-{}", std::process::id()));
        super::save(&path, "secret-token").unwrap();
        assert_eq!(super::load(&path).as_deref(), Some("secret-token"));
        if cfg!(windows) {
            let raw = std::fs::read(&path).unwrap();
            assert!(!raw.windows(6).any(|w| w == b"secret"));
        }
        let _ = std::fs::remove_file(path);
    }
}
