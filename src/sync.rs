//! Folder-based sync for bookmarks, history and preferences.
//!
//! Point `sync_dir` in config.txt at a shared folder (OneDrive, Dropbox,
//! Nextcloud, a network drive, ...) and every profile/device that uses the
//! same folder merges its data with `kikya-sync.json`.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

use crate::config::Config;
use crate::storage::{load_json, save_json, Entry, Settings};
use crate::util::now_millis;

const SYNC_FILE: &str = "kikya-sync.json";

/// Timestamps are stored as Unix milliseconds; older bundles/state files used
/// seconds, so normalize small values to keep them comparable.
fn to_millis(ts: u64) -> u64 {
    if ts > 0 && ts < 100_000_000_000 {
        ts.saturating_mul(1000)
    } else {
        ts
    }
}

#[derive(Serialize, Deserialize, Debug, Default)]
struct SyncState {
    #[serde(default)]
    last_sync: u64,
}

#[derive(Serialize, Deserialize, Debug, Default)]
struct SyncBundle {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    exported_at: u64,
    #[serde(default)]
    bookmarks: Vec<Entry>,
    #[serde(default)]
    history: Vec<Entry>,
    #[serde(default)]
    settings: Option<Settings>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct SyncSummary {
    pub(crate) added_bookmarks: usize,
    pub(crate) added_history: usize,
    pub(crate) pulled_settings: bool,
    pub(crate) dir: String,
}

fn expand_env(input: &str) -> String {
    let chars: Vec<char> = input.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '%' {
            if let Some(rel_end) = chars[i + 1..].iter().position(|&c| c == '%') {
                let end = i + 1 + rel_end;
                let name: String = chars[i + 1..end].iter().collect();
                if !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                    && let Ok(v) = std::env::var(&name) {
                        out.push_str(&v);
                        i = end + 1;
                        continue;
                    }
            }
        } else if chars[i] == '$' {
            let start = i + 1;
            let (name, next) = if chars.get(start) == Some(&'{') {
                let mut end = start + 1;
                while end < chars.len() && chars[end] != '}' {
                    end += 1;
                }
                if end < chars.len() {
                    (chars[start + 1..end].iter().collect::<String>(), end + 1)
                } else {
                    (String::new(), start)
                }
            } else {
                let mut end = start;
                while end < chars.len() && (chars[end].is_ascii_alphanumeric() || chars[end] == '_') {
                    end += 1;
                }
                (chars[start..end].iter().collect::<String>(), end)
            };
            if !name.is_empty()
                && let Ok(v) = std::env::var(&name) {
                    out.push_str(&v);
                    i = next;
                    continue;
                }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

pub(crate) fn resolve_dir(profile: &Path, cfg: &Config) -> PathBuf {
    let raw = cfg.sync_dir.trim();
    if raw.is_empty() {
        profile.join("sync")
    } else {
        let expanded = expand_env(raw);
        let expanded = if expanded == "~" || expanded.starts_with("~/") || expanded.starts_with("~\\") {
            match std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")) {
                Ok(home) => format!("{home}{}", &expanded[1..]),
                Err(_) => expanded,
            }
        } else {
            expanded
        };
        let p = PathBuf::from(expanded);
        if p.is_absolute() {
            p
        } else {
            profile.join(p)
        }
    }
}

fn merge_entries(local: &mut Vec<Entry>, remote: &[Entry], cap: usize) -> usize {
    let mut added = 0;
    for r in remote {
        if local.len() >= cap {
            break;
        }
        if r.url.trim().is_empty() {
            continue;
        }
        if local.iter().any(|l| l.url == r.url) {
            continue;
        }
        let mut e = r.clone();
        if e.title.trim().is_empty() {
            e.title = e.url.clone();
        }
        local.push(e);
        added += 1;
    }
    added
}

/// Merges local data with the shared bundle, writes the merged bundle back,
/// and returns what changed. Creates the sync folder/bundle on first run.
pub(crate) fn sync_now(
    profile: &Path,
    cfg: &Config,
    bookmarks: &mut Vec<Entry>,
    history: &mut Vec<Entry>,
    settings: &mut Settings,
) -> Result<SyncSummary, String> {
    let dir = resolve_dir(profile, cfg);
    std::fs::create_dir_all(&dir).map_err(|e| format!("Cannot create sync folder: {e}"))?;
    let bundle_path = dir.join(SYNC_FILE);
    let state_path = profile.join("sync_state.json");
    let state: SyncState = load_json(&state_path);
    let last_sync = to_millis(state.last_sync);
    let now = now_millis();
    let mut summary = SyncSummary {
        dir: dir.to_string_lossy().into_owned(),
        ..Default::default()
    };

    let remote: Option<SyncBundle> = std::fs::read_to_string(&bundle_path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok());

    // Entries are merged from any bundle but the one we wrote ourselves: that
    // would resurrect bookmarks and history the user has just deleted. A slow
    // cloud folder may deliver an older bundle late, so "not ours" is enough.
    if let Some(remote) = remote
        && to_millis(remote.exported_at) != last_sync
    {
        if to_millis(remote.exported_at) > last_sync
            && let Some(rs) = remote.settings
        {
            // Merge field by field so an empty lang from an old/partial bundle
            // does not wipe the local site language.
            if !rs.lang.is_empty() && rs.lang != settings.lang {
                settings.lang = rs.lang;
                summary.pulled_settings = true;
            }
            if rs.theme != settings.theme {
                settings.theme = rs.theme;
                summary.pulled_settings = true;
            }
            if rs.zoom_levels != settings.zoom_levels {
                settings.zoom_levels = rs.zoom_levels;
                summary.pulled_settings = true;
            }
        }
        summary.added_bookmarks = merge_entries(bookmarks, &remote.bookmarks, 500);
        summary.added_history = merge_entries(history, &remote.history, 500);
    }

    let bundle = SyncBundle {
        version: 1,
        exported_at: now,
        bookmarks: bookmarks.clone(),
        history: history.clone(),
        settings: Some(settings.clone()),
    };
    save_json(&bundle_path, &bundle);
    save_json(&state_path, &SyncState { last_sync: now });
    Ok(summary)
}
