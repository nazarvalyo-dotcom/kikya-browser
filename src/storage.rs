//! Persisted data model + profile storage (extracted from main.rs in 0.7.0).

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Serialize, Deserialize, Debug)]
pub(crate) struct Entry {
    pub(crate) url: String,
    pub(crate) title: String,
    /// Tab zoom (session/closed tabs only); 0 = unset.
    #[serde(default)]
    pub(crate) zoom: f32,
}

#[derive(Clone, Serialize, Deserialize, Debug)]
pub(crate) struct DownloadItem {
    pub(crate) url: String,
    pub(crate) path: String,
    pub(crate) status: String, // "downloading" | "completed" | "failed"
    /// File size in bytes (filled in on completion).
    #[serde(default)]
    pub(crate) size: u64,
    /// Completion/start time, seconds since the Unix epoch.
    #[serde(default)]
    pub(crate) time: u64,
}

/// Session for restore after restart: URL/title of open tabs
/// and active index. Stored in profile/session.json.
#[derive(Clone, Serialize, Deserialize, Debug)]
pub(crate) struct Session {
    pub(crate) tabs: Vec<Entry>,
    pub(crate) active: usize,
}

/// Builds a restorable session from one window's tabs. Start pages, `data:`
/// URLs and empty URLs are skipped; `active_pos` is the index in `tabs` of
/// the active tab (if it is savable), otherwise the first saved tab becomes
/// active. Returns `None` when nothing is restorable.
pub(crate) fn session_from_tabs(
    tabs: impl IntoIterator<Item = (String, String, f32)>,
    active_pos: Option<usize>,
) -> Option<Session> {
    let mut entries: Vec<Entry> = Vec::new();
    let mut active: Option<usize> = None;
    for (i, (url, title, zoom)) in tabs.into_iter().enumerate() {
        if url.is_empty() || url.starts_with("data:") || crate::is_start_url(&url) {
            continue;
        }
        if active_pos == Some(i) && active.is_none() {
            active = Some(entries.len());
        }
        entries.push(Entry { url, title, zoom });
    }
    if entries.is_empty() {
        return None;
    }
    let active = active.unwrap_or(0).min(entries.len().saturating_sub(1));
    Some(Session {
        tabs: entries,
        active,
    })
}

/// Writes `session.json` for a snapshot, or removes it when the snapshot is
/// empty. Used both for debounced saves and for the final snapshot captured
/// before the last window/tab is removed on exit.
pub(crate) fn write_session_file(profile: &Path, session: Option<&Session>) {
    let path = profile.join("session.json");
    match session {
        Some(s) => save_json(&path, s),
        None => {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// Persisted preferences (profile/settings.json).
#[derive(Clone, Serialize, Deserialize, Debug, Default)]
pub(crate) struct Settings {
    /// Site language code ("" = system default).
    #[serde(default)]
    pub(crate) lang: String,
    /// Appearance / customization (0.4.0). Missing in old files = Premium Violet defaults.
    #[serde(default)]
    pub(crate) theme: Theme,
    /// Per-site zoom levels (host -> scale), like Chrome's zoom settings.
    #[serde(default)]
    pub(crate) zoom_levels: std::collections::BTreeMap<String, f32>,
}

pub(crate) use crate::theme::Theme;

pub(crate) fn profile_dir() -> PathBuf {
    crate::profiles::base_profile_dir()
}

pub(crate) fn downloads_dir() -> PathBuf {
    #[cfg(windows)]
    let dir = if let Ok(u) = std::env::var("USERPROFILE") {
        PathBuf::from(u).join("Downloads")
    } else {
        profile_dir().join("downloads")
    };
    #[cfg(target_os = "linux")]
    let dir = {
        // $XDG_DOWNLOAD_DIR, else ~/Downloads if that folder exists.
        let xdg = std::env::var("XDG_DOWNLOAD_DIR").ok().filter(|s| !s.is_empty());
        let home_dl = std::env::var("HOME").ok().map(|h| PathBuf::from(h).join("Downloads"));
        match xdg {
            Some(x) => PathBuf::from(x),
            None => match home_dl {
                Some(d) if d.is_dir() => d,
                _ => profile_dir().join("downloads"),
            },
        }
    };
    #[cfg(not(any(windows, target_os = "linux")))]
    let dir = if let Ok(h) = std::env::var("HOME") {
        PathBuf::from(h).join("Downloads")
    } else {
        profile_dir().join("downloads")
    };
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// Opens a file (revealing it in the file manager when `reveal`) or a
/// folder with the OS default handler: Explorer / xdg-open / Finder open.
pub(crate) fn open_path_in_file_manager(path: &str, reveal: bool) {
    #[cfg(windows)]
    {
        let arg = if reveal {
            format!("/select,{path}")
        } else {
            path.to_string()
        };
        let _ = std::process::Command::new("explorer").arg(arg).spawn();
    }
    #[cfg(target_os = "linux")]
    {
        // xdg-open on the file opens it with its default app; on the parent
        // folder it reveals it in the file manager (works everywhere).
        let target = if reveal {
            std::path::Path::new(path)
                .parent()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.to_string())
        } else {
            path.to_string()
        };
        let _ = std::process::Command::new("xdg-open").arg(&target).spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let mut cmd = std::process::Command::new("open");
        if reveal {
            cmd.arg("-R");
        }
        cmd.arg(path);
        let _ = cmd.spawn();
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    {
        let _ = (path, reveal);
    }
}

/// Subdirectory under the profile holding the WebKitGTK/WebView2 storage.
/// Windows keeps the historical "webview2" name so existing profiles
/// (cookies, logins) keep working after the update.
pub(crate) const WEB_DATA_SUBDIR: &str = if cfg!(windows) {
    "webview2"
} else if cfg!(target_os = "macos") {
    "wkwebview"
} else {
    "webkitgtk"
};

pub(crate) fn load_json<T>(path: &Path) -> T
where
    T: for<'de> Deserialize<'de> + Default,
{
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return T::default(),
        Err(e) => {
            eprintln!("Kikya Browser: could not read {}: {e}", path.display());
            return T::default();
        }
    };
    match serde_json::from_str(&text) {
        Ok(value) => value,
        Err(e) => {
            eprintln!(
                "Kikya Browser: ignoring corrupt JSON in {}: {e}",
                path.display()
            );
            // Keep the unreadable file for inspection instead of silently
            // overwriting it on the next save.
            let quarantine = path.with_extension(format!(
                "corrupt-{}.json",
                crate::util::now_millis()
            ));
            if std::fs::rename(path, &quarantine).is_ok() {
                eprintln!(
                    "Kikya Browser: moved corrupt file to {}",
                    quarantine.display()
                );
            }
            T::default()
        }
    }
}

/// Writes JSON atomically: temp file in the same directory, flush + sync to
/// disk, then rename over the destination. On Windows rename cannot replace an
/// existing file, so that case falls back to remove + rename.
pub(crate) fn save_json<T: Serialize>(path: &Path, value: &T) {
    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEMP_ID: AtomicU64 = AtomicU64::new(1);

    let Some(parent) = path.parent() else {
        eprintln!("Kikya Browser: refusing to save {} (no parent)", path.display());
        return;
    };
    let json = match serde_json::to_string_pretty(value) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("Kikya Browser: could not serialize {}: {e}", path.display());
            return;
        }
    };
    if let Err(e) = std::fs::create_dir_all(parent) {
        eprintln!(
            "Kikya Browser: could not create {}: {e}",
            parent.display()
        );
        return;
    }
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "data.json".into());
    let tmp = parent.join(format!(
        ".{name}.tmp-{}-{}",
        std::process::id(),
        TEMP_ID.fetch_add(1, Ordering::Relaxed)
    ));
    let write_result = (|| -> std::io::Result<()> {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(json.as_bytes())?;
        f.sync_all()?;
        drop(f);
        match std::fs::rename(&tmp, path) {
            Ok(()) => Ok(()),
            Err(e) => {
                // Windows: rename over an existing file fails.
                #[cfg(windows)]
                {
                    if path.exists() {
                        std::fs::remove_file(path)?;
                        return std::fs::rename(&tmp, path);
                    }
                }
                Err(e)
            }
        }
    })();
    if let Err(e) = write_result {
        let _ = std::fs::remove_file(&tmp);
        eprintln!("Kikya Browser: could not save {}: {e}", path.display());
    }
}
