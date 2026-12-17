//! Built-in updater (GitHub releases) — extracted from main.rs in 0.7.0.

use std::path::Path;

use serde_json::Value;
use winit::event_loop::EventLoopProxy;

use crate::{AppEvent, APP_VERSION, RELEASES_LATEST_URL};

/// "1.2.3" vs "1.10.0" numeric dotted compare; leading 'v' ignored.
pub(crate) fn version_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let parse = |s: &str| {
        s.trim()
            .trim_start_matches('v')
            .split('.')
            .map(|p| p.parse::<u64>().unwrap_or(0))
            .collect::<Vec<_>>()
    };
    let (va, vb) = (parse(a), parse(b));
    for i in 0..va.len().max(vb.len()) {
        let ord = va
            .get(i)
            .copied()
            .unwrap_or(0)
            .cmp(&vb.get(i).copied().unwrap_or(0));
        if ord != std::cmp::Ordering::Equal {
            return ord;
        }
    }
    std::cmp::Ordering::Equal
}

fn update_agent(timeout_secs: u64) -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(std::time::Duration::from_secs(timeout_secs)))
        .build()
        .new_agent()
}

/// Ok(Some((version, installer_url))) — newer release available.
/// Ok(None) — already up to date. Err(()) — network/parse failure.
pub(crate) fn check_latest_release() -> Result<Option<(String, String)>, ()> {
    let agent = update_agent(15);
    let mut resp = agent
        .get(RELEASES_LATEST_URL)
        .header("User-Agent", format!("KikyaBrowser/{APP_VERSION}"))
        .header("Accept", "application/vnd.github+json")
        .call()
        .map_err(|_| ())?;
    let text = resp.body_mut().read_to_string().map_err(|_| ())?;
    let v: Value = serde_json::from_str(&text).map_err(|_| ())?;
    let tag = v.get("tag_name").and_then(Value::as_str).ok_or(())?;
    let version = tag.trim_start_matches('v').to_string();
    if version_cmp(&version, APP_VERSION) != std::cmp::Ordering::Greater {
        return Ok(None);
    }
    let assets = v.get("assets").and_then(Value::as_array).ok_or(())?;
    fn url_of(a: &Value) -> Option<&str> {
        a.get("browser_download_url").and_then(Value::as_str)
    }
    // Pick the best-ranked asset for this platform rather than the first
    // matching one: Windows prefers the Setup installer over the portable exe,
    // Linux prefers an AppImage over the portable tarball and packages.
    fn asset_score(n: &str) -> u8 {
        #[cfg(windows)]
        {
            if n.ends_with(".exe") || n.ends_with(".msi") {
                if n.contains("setup") {
                    100
                } else if n.ends_with(".exe") {
                    60
                } else {
                    40
                }
            } else {
                0
            }
        }
        #[cfg(target_os = "linux")]
        {
            if n.ends_with(".appimage") {
                100
            } else if n.ends_with(".tar.gz") {
                80
            } else if n.ends_with(".deb") {
                50
            } else if n.ends_with(".rpm") {
                40
            } else {
                0
            }
        }
        #[cfg(not(any(windows, target_os = "linux")))]
        {
            if n.is_empty() { 0 } else { 1 }
        }
    }
    let mut best: Option<(u8, &str)> = None;
    for a in assets {
        let Some(name) = a.get("name").and_then(Value::as_str) else {
            continue;
        };
        let Some(url) = url_of(a) else { continue };
        let score = asset_score(&name.to_ascii_lowercase());
        if score > 0 && best.is_none_or(|(s, _)| score > s) {
            best = Some((score, url));
        }
    }
    let (_, pick) = best.ok_or(())?;
    Ok(Some((version, pick.to_string())))
}

pub(crate) fn download_installer(url: &str, dest: &Path) -> bool {
    let agent = update_agent(300);
    let Ok(mut resp) = agent
        .get(url)
        .header("User-Agent", format!("KikyaBrowser/{APP_VERSION}"))
        .call()
    else {
        return false;
    };
    let Ok(bytes) = resp.body_mut().read_to_vec() else {
        return false;
    };
    !bytes.is_empty() && std::fs::write(dest, bytes).is_ok()
}

pub(crate) fn spawn_update_check(proxy: EventLoopProxy<AppEvent>) {
    std::thread::spawn(move || {
        let ev = match check_latest_release() {
            Ok(Some((version, url))) => AppEvent::UpdateFound(version, url),
            Ok(None) => AppEvent::UpdateNone,
            Err(()) => AppEvent::UpdateFailed,
        };
        let _ = proxy.send_event(ev);
    });
}
