//! One process per profile. Two processes on the same profile overwrote each
//! other's `session.json`, so open tabs were lost or restored twice. A second
//! launch now hands its URL to the running browser and exits.

use std::fs::File;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::time::Duration;

/// Keeps the profile locked for as long as it lives.
pub(crate) struct Guard {
    _lock: File,
    listener: Option<TcpListener>,
    token: String,
}

pub(crate) enum Claim {
    /// This process owns the profile.
    Owner(Guard),
    /// The running browser took over; this process should exit.
    Forwarded,
    /// The owner does not answer (or locking is unsupported): run anyway.
    Unguarded,
}

pub(crate) fn claim(profile: &Path, url: Option<&str>) -> Claim {
    let Ok(lock) = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(profile.join("instance.lock"))
    else {
        return Claim::Unguarded;
    };
    let address = profile.join("instance.addr");
    // A browser that is just closing releases the lock within a moment.
    for _ in 0..20 {
        if lock.try_lock().is_ok() {
            let token = crate::security::new_token();
            let listener = TcpListener::bind(("127.0.0.1", 0)).ok();
            if let Some(port) = listener.as_ref().and_then(|l| l.local_addr().ok()) {
                let _ = std::fs::write(&address, format!("{}\n{token}", port.port()));
            }
            return Claim::Owner(Guard { _lock: lock, listener, token });
        }
        if forward(&address, url) {
            return Claim::Forwarded;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Claim::Unguarded
}

fn forward(address: &Path, url: Option<&str>) -> bool {
    let Ok(text) = std::fs::read_to_string(address) else { return false };
    let Some((port, token)) = text.split_once('\n') else { return false };
    let Ok(port) = port.trim().parse::<u16>() else { return false };
    let Ok(mut stream) = TcpStream::connect(("127.0.0.1", port)) else { return false };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let message = format!("{}\n{}", token.trim(), url.unwrap_or(""));
    if stream.write_all(message.as_bytes()).is_err() {
        return false;
    }
    let _ = stream.shutdown(std::net::Shutdown::Write);
    let mut reply = String::new();
    stream.read_to_string(&mut reply).is_ok() && reply == "ok"
}

impl Guard {
    /// Calls `open` for every later launch of this profile.
    pub(crate) fn serve(&mut self, open: impl Fn(Option<String>) + Send + 'static) {
        let Some(listener) = self.listener.take() else { return };
        let token = self.token.clone();
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let mut message = String::new();
                if (&mut stream).take(16 * 1024).read_to_string(&mut message).is_err() {
                    continue;
                }
                let Some((got, url)) = message.split_once('\n') else { continue };
                if got != token {
                    continue;
                }
                let url = url.trim();
                open((!url.is_empty()).then(|| url.to_string()));
                let _ = stream.write_all(b"ok");
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn second_launch_hands_its_url_to_the_owner() {
        let dir = std::env::temp_dir().join(format!("kikya-instance-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let Claim::Owner(mut guard) = claim(&dir, None) else { panic!("not the owner") };
        let (tx, rx) = std::sync::mpsc::channel();
        guard.serve(move |url| tx.send(url).unwrap());
        assert!(matches!(claim(&dir, Some("https://example.com/")), Claim::Forwarded));
        assert_eq!(rx.recv().unwrap().as_deref(), Some("https://example.com/"));
        drop(guard);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
