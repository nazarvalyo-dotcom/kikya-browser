//! Unpacked browser extensions stored in `<profile>/extensions/<name>/`.
//!
//! On Windows WebView2 loads every subfolder of that directory through
//! `WebViewBuilderExtWindows::with_browser_extensions_enabled/with_extensions_path`.
//! Extensions use the standard Chromium Manifest V3 layout (`manifest.json`).

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Serialize, Deserialize, Debug)]
pub(crate) struct ExtensionInfo {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) version: String,
    #[serde(default)]
    pub(crate) description: String,
    pub(crate) path: String,
    pub(crate) valid: bool,
}

pub(crate) fn extensions_dir(profile: &Path) -> PathBuf {
    profile.join("extensions")
}

pub(crate) fn ensure_dir(profile: &Path) -> PathBuf {
    let dir = extensions_dir(profile);
    let _ = std::fs::create_dir_all(&dir);
    dir
}

fn read_manifest(dir: &Path) -> Option<serde_json::Value> {
    let text = std::fs::read_to_string(dir.join("manifest.json")).ok()?;
    serde_json::from_str(&text).ok()
}

pub(crate) fn scan(profile: &Path) -> Vec<ExtensionInfo> {
    let root = extensions_dir(profile);
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(&root) else {
        return out;
    };
    for e in entries.flatten() {
        let path = e.path();
        if !path.is_dir() {
            continue;
        }
        let id = e.file_name().to_string_lossy().to_string();
        if id.starts_with('.') {
            continue;
        }
        let manifest = read_manifest(&path);
        let name = manifest
            .as_ref()
            .and_then(|m| m.get("name"))
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
            .map(|s| s.trim().to_string())
            .unwrap_or_else(|| id.clone());
        let version = manifest
            .as_ref()
            .and_then(|m| m.get("version"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let description = manifest
            .as_ref()
            .and_then(|m| m.get("description"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        out.push(ExtensionInfo {
            id,
            name,
            version,
            description,
            path: path.to_string_lossy().into_owned(),
            valid: manifest.is_some(),
        });
    }
    out.sort_by_key(|a| a.name.to_lowercase());
    out
}

fn copy_dir(src: &Path, dst: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let from = entry.path();
        let to = dst.join(entry.file_name());
        // Use the entry's own type so symlinks are not followed (a symlinked
        // directory could escape the extension folder or loop forever).
        let file_type = entry.file_type()?;
        if file_type.is_dir() {
            copy_dir(&from, &to)?;
        } else if file_type.is_file() {
            std::fs::copy(&from, &to)?;
        }
    }
    Ok(())
}

/// Installs an unpacked extension by copying a local folder into the profile's
/// extensions directory. Needs a browser restart so WebView2 registers it.
pub(crate) fn install_from_folder(profile: &Path, source: &str) -> Result<ExtensionInfo, String> {
    let src = PathBuf::from(source.trim().trim_matches('"'));
    if !src.is_dir() {
        return Err("Folder not found".into());
    }
    let manifest = read_manifest(&src).ok_or_else(|| "No valid manifest.json in that folder".to_string())?;
    let name = manifest
        .get("name")
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .or_else(|| src.file_name().and_then(|s| s.to_str()))
        .unwrap_or("extension");
    let mut id = String::new();
    for ch in name.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            id.push(ch);
        } else if (ch == ' ' || ch == '-' || ch == '_')
            && !id.ends_with('-') {
                id.push('-');
            }
    }
    // Cap the folder name and avoid Windows reserved device names.
    let mut id: String = id.trim_matches('-').chars().take(64).collect();
    while id.ends_with('-') {
        id.pop();
    }
    if id.is_empty() {
        id = "extension".to_string();
    }
    let upper = id.to_ascii_uppercase();
    let reserved = matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (upper.len() == 4
            && (upper.starts_with("COM") || upper.starts_with("LPT"))
            && upper.as_bytes()[3].is_ascii_digit());
    if reserved {
        id.push_str("-ext");
    }
    let root = ensure_dir(profile);
    let dst = root.join(&id);
    if dst.exists() {
        std::fs::remove_dir_all(&dst).map_err(|e| format!("Could not replace extension: {e}"))?;
    }
    copy_dir(&src, &dst).map_err(|e| format!("Copy failed: {e}"))?;
    scan(profile)
        .into_iter()
        .find(|x| x.id == id)
        .ok_or_else(|| "Extension copied but could not be read back".into())
}
