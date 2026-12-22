//! Multiple browser profiles. Each profile has its own cookies/storage
//! (`webview2` / `webkitgtk`), bookmarks, history, session, extensions,
//! config.txt and sync state.
//!
//! The historical profile directory stays the "default" profile so existing
//! data keeps working; extra profiles live under `<base>/profiles/<id>`.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq, Eq)]
pub(crate) struct ProfileInfo {
    pub(crate) id: String,
    pub(crate) name: String,
}

pub(crate) fn base_profile_dir() -> PathBuf {
    if let Ok(p) = std::env::var("CHROMIUM_RUST_PROFILE")
        && !p.trim().is_empty() {
            return PathBuf::from(p);
        }
    #[cfg(windows)]
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        return PathBuf::from(local).join("chromium-rust");
    }
    #[cfg(target_os = "linux")]
    {
        if let Ok(x) = std::env::var("XDG_DATA_HOME") {
            if !x.is_empty() {
                return PathBuf::from(x).join("kikya-browser");
            }
        }
        if let Ok(h) = std::env::var("HOME") {
            return PathBuf::from(h)
                .join(".local")
                .join("share")
                .join("kikya-browser");
        }
    }
    #[cfg(target_os = "macos")]
    if let Ok(h) = std::env::var("HOME") {
        return PathBuf::from(h)
            .join("Library")
            .join("Application Support")
            .join("Kikya Browser");
    }
    PathBuf::from("chromium-rust-profile")
}

fn sanitize_id(raw: &str) -> String {
    let mut out = String::new();
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else if (ch == '-' || ch == '_' || ch == ' ' || ch == '.')
            && !out.ends_with('-') {
                out.push('-');
            }
    }
    let out = out.chars().take(40).collect::<String>();
    let out = out.trim_matches('-').to_string();
    if out.is_empty() || out.starts_with('.') {
        return "profile".into();
    }
    let upper = out.to_ascii_uppercase();
    let reserved = matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (upper.len() == 4
            && (upper.starts_with("COM") || upper.starts_with("LPT"))
            && upper.as_bytes()[3].is_ascii_digit());
    if reserved {
        format!("{out}-profile")
    } else {
        out
    }
}

pub(crate) fn profile_dir_for(base: &Path, id: &str) -> PathBuf {
    if id.eq_ignore_ascii_case("default") || id.trim().is_empty() {
        base.to_path_buf()
    } else {
        base.join("profiles").join(sanitize_id(id))
    }
}

/// Returns the profile list, creating `profiles.json` on first use and
/// discovering folders that were added manually under `<base>/profiles`.
pub(crate) fn load_profiles(base: &Path) -> Vec<ProfileInfo> {
    let path = base.join("profiles.json");
    let mut list: Vec<ProfileInfo> = std::fs::read_to_string(&path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    if !list.iter().any(|p| p.id == "default") {
        list.insert(
            0,
            ProfileInfo {
                id: "default".into(),
                name: "Default".into(),
            },
        );
    }
    if let Ok(entries) = std::fs::read_dir(base.join("profiles")) {
        for e in entries.flatten() {
            if !e.path().is_dir() {
                continue;
            }
            let id = e.file_name().to_string_lossy().to_string();
            if !list.iter().any(|p| p.id == id) {
                list.push(ProfileInfo { name: id.clone(), id });
            }
        }
    }
    list.sort_by(|a, b| {
        (a.id != "default")
            .cmp(&(b.id != "default"))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    save_profiles(base, &list);
    list
}

pub(crate) fn save_profiles(base: &Path, list: &[ProfileInfo]) {
    let _ = std::fs::create_dir_all(base);
    if let Ok(s) = serde_json::to_string_pretty(list) {
        let _ = std::fs::write(base.join("profiles.json"), s);
    }
}

/// Profile id selected on the command line (`--profile work` / `--profile=work`),
/// otherwise the last used profile, otherwise "default".
pub(crate) fn selected_profile_id(base: &Path, args: &[String]) -> String {
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if let Some(v) = a.strip_prefix("--profile=") {
            let v = v.trim();
            if !v.is_empty() {
                return sanitize_id(v);
            }
        }
        if a == "--profile"
            && let Some(v) = args.get(i + 1) {
                let v = v.trim();
                if !v.is_empty() {
                    return sanitize_id(v);
                }
            }
        i += 1;
    }
    if let Ok(last) = std::fs::read_to_string(base.join("last_profile")) {
        let id = sanitize_id(&last);
        if !id.is_empty() {
            return id;
        }
    }
    "default".into()
}

pub(crate) fn remember_profile(base: &Path, id: &str) {
    let _ = std::fs::create_dir_all(base);
    let _ = std::fs::write(base.join("last_profile"), id);
}

pub(crate) fn rename_profile(base: &Path, id: &str, name: &str) -> Result<(), String> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 40 {
        return Err("Enter a name of up to 40 characters".into());
    }
    let mut list = load_profiles(base);
    let profile = list.iter_mut().find(|p| p.id == id).ok_or("Unknown profile")?;
    profile.name = name.to_string();
    save_profiles(base, &list);
    Ok(())
}

/// Removes a profile with all its data. The default profile is the base folder
/// itself and the current one is in use, so neither can be deleted.
pub(crate) fn delete_profile(base: &Path, id: &str, current: &str) -> Result<(), String> {
    let mut list = load_profiles(base);
    if id == "default" || id == current || !list.iter().any(|p| p.id == id) || sanitize_id(id) != id {
        return Err("This profile cannot be deleted".into());
    }
    let dir = profile_dir_for(base, id);
    // A profile that is open in another window keeps its lock file busy.
    if dir.join("instance.lock").exists()
        && std::fs::File::options()
            .write(true)
            .open(dir.join("instance.lock"))
            .is_ok_and(|f| f.try_lock().is_err())
    {
        return Err("Close that profile first".into());
    }
    std::fs::remove_dir_all(&dir).map_err(|e| format!("Could not delete profile: {e}"))?;
    list.retain(|p| p.id != id);
    save_profiles(base, &list);
    Ok(())
}

pub(crate) fn create_profile(base: &Path, name: &str) -> Result<ProfileInfo, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Enter a profile name".into());
    }
    if name.chars().count() > 40 {
        return Err("Profile name is too long".into());
    }
    let mut list = load_profiles(base);
    let mut base_id = sanitize_id(name);
    if base_id == "default" {
        base_id = "profile".into();
    }
    let mut id = base_id.clone();
    let mut n = 2;
    while list.iter().any(|p| p.id == id) || profile_dir_for(base, &id).exists() {
        id = format!("{base_id}-{n}");
        n += 1;
    }
    let info = ProfileInfo {
        id: id.clone(),
        name: name.to_string(),
    };
    let dir = profile_dir_for(base, &id);
    std::fs::create_dir_all(&dir).map_err(|e| format!("Could not create profile: {e}"))?;
    let _ = std::fs::create_dir_all(dir.join(crate::storage::WEB_DATA_SUBDIR));
    list.push(info.clone());
    save_profiles(base, &list);
    Ok(info)
}
