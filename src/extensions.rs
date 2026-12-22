//! Unpacked browser extensions stored in `<profile>/extensions/<name>/`.
//!
//! On Windows WebView2 loads every subfolder of that directory through
//! `WebViewBuilderExtWindows::with_browser_extensions_enabled/with_extensions_path`.
//! Extensions use the standard Chromium Manifest V3 layout (`manifest.json`).

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Serialize, Deserialize, Debug)]
pub(crate) struct ExtensionInfo {
    /// Popup or options page, empty if it has neither.
    pub(crate) page: String,
    pub(crate) enabled: bool,
    /// Permissions requested in the manifest, comma separated.
    pub(crate) permissions: String,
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

/// Disabled extensions live beside the folder the engine loads from.
fn disabled_dir(profile: &Path) -> PathBuf {
    profile.join("extensions-disabled")
}

/// An extension id is one plain folder name, never a path.
fn checked(id: &str) -> Result<&str, String> {
    let plain = Path::new(id).file_name().is_some_and(|n| n == id) && !id.starts_with('.');
    plain.then_some(id).ok_or_else(|| "Unknown extension".into())
}

pub(crate) fn set_enabled(profile: &Path, id: &str, enabled: bool) -> Result<(), String> {
    let id = checked(id)?;
    let (mut from, mut to) = (disabled_dir(profile), extensions_dir(profile));
    if !enabled {
        std::mem::swap(&mut from, &mut to);
    }
    std::fs::create_dir_all(&to).map_err(|e| e.to_string())?;
    std::fs::rename(from.join(id), to.join(id)).map_err(|e| e.to_string())
}

pub(crate) fn remove(profile: &Path, id: &str) -> Result<(), String> {
    let id = checked(id)?;
    for root in [extensions_dir(profile), disabled_dir(profile)] {
        if root.join(id).is_dir() {
            return std::fs::remove_dir_all(root.join(id)).map_err(|e| e.to_string());
        }
    }
    Err("Unknown extension".into())
}

pub(crate) fn scan(profile: &Path) -> Vec<ExtensionInfo> {
    let mut out = Vec::new();
    let roots = [(extensions_dir(profile), true), (disabled_dir(profile), false)];
    let entries = roots.iter().flat_map(|(root, enabled)| {
        std::fs::read_dir(root).into_iter().flatten().flatten().map(move |e| (e, *enabled))
    });
    for (e, enabled) in entries {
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
        // Store packages keep names and descriptions in their locale files.
        let (name, description) = match &manifest {
            Some(m) => (
                crate::store::localized(&path, m, &name),
                crate::store::localized(&path, m, &description),
            ),
            None => (name, description),
        };
        let permissions = ["permissions", "host_permissions"]
            .iter()
            .filter_map(|key| manifest.as_ref()?.get(*key)?.as_array())
            .flatten()
            .filter_map(|v| v.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        let path = e.path();
        let text = |v: &serde_json::Value| v.as_str().unwrap_or("").to_string();
        let page = manifest.as_ref().map(|m| {
            [&m["action"]["default_popup"], &m["browser_action"]["default_popup"], &m["options_ui"]["page"], &m["options_page"]]
                .into_iter()
                .map(text)
                .find(|p| !p.is_empty())
                .unwrap_or_default()
        });
        out.push(ExtensionInfo {
            page: page.unwrap_or_default().trim_start_matches('/').to_string(),
            enabled,
            permissions,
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
    if !matches!(manifest.get("manifest_version").and_then(|v| v.as_u64()), Some(2 | 3)) {
        return Err("manifest.json has no supported manifest_version (2 or 3)".into());
    }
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
    // Replacing the folder we are copying from would delete the source.
    if dst.exists()
        && let (Ok(a), Ok(b)) = (src.canonicalize(), dst.canonicalize())
        && (a.starts_with(&b) || b.starts_with(&a))
    {
        return Err("That folder is already installed".into());
    }
    if dst.exists() {
        std::fs::remove_dir_all(&dst).map_err(|e| format!("Could not replace extension: {e}"))?;
    }
    copy_dir(&src, &dst).map_err(|e| format!("Copy failed: {e}"))?;
    scan(profile)
        .into_iter()
        .find(|x| x.id == id)
        .ok_or_else(|| "Extension copied but could not be read back".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extensions_can_be_disabled_and_removed_but_never_outside_their_folder() {
        let dir = std::env::temp_dir().join(format!("kikya-ext-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let source = dir.join("source");
        std::fs::create_dir_all(&source).unwrap();
        std::fs::write(source.join("manifest.json"), r#"{"name":"Test","manifest_version":3,"permissions":["tabs"]}"#).unwrap();
        let installed = install_from_folder(&dir, source.to_str().unwrap()).unwrap();
        assert!(installed.enabled && installed.permissions == "tabs");
        // Installing from the installed folder itself must not delete it.
        assert!(install_from_folder(&dir, &installed.path).is_err());
        set_enabled(&dir, &installed.id, false).unwrap();
        assert!(!scan(&dir)[0].enabled);
        assert!(remove(&dir, "..").is_err() && remove(&dir, "a/b").is_err());
        remove(&dir, &installed.id).unwrap();
        assert!(scan(&dir).is_empty() && source.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
