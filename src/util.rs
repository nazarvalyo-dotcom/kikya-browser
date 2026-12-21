//! URL / text helpers + the built-in start page.

use std::path::{Path, PathBuf};

use crate::config::Config;
use crate::storage::{Entry, Theme};
use crate::theme::{parse_hex, rel_lum};

const HEX: &[u8; 16] = b"0123456789ABCDEF";

#[inline]
fn push_pct(out: &mut String, b: u8) {
    out.push('%');
    out.push(HEX[(b >> 4) as usize] as char);
    out.push(HEX[(b & 15) as usize] as char);
}

pub(crate) fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    for &b in s.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            b' ' => out.push('+'),
            _ => push_pct(&mut out, b),
        }
    }
    out
}

/// Strict percent-encode for `data:` URLs (space as %20, not '+').
pub(crate) fn percent_encode_data(s: &str) -> String {
    // Worst case is 3 bytes per input byte for the hot data: URL path.
    let mut out = String::with_capacity(s.len() + s.len() / 2);
    for &b in s.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => push_pct(&mut out, b),
        }
    }
    out
}

/// Single-pass HTML escape (used for every Rust-generated panel/template).
pub(crate) fn html_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
    out
}

/// Search engine templates. A custom URL containing `{query}` is accepted too.
pub(crate) fn search_url(query: &str, engine: &str) -> String {
    let q = percent_encode(query);
    let e = engine.trim().to_ascii_lowercase();
    let template = match e.as_str() {
        "" | "google" => "https://www.google.com/search?q={query}",
        "duckduckgo" | "ddg" => "https://duckduckgo.com/?q={query}",
        "bing" => "https://www.bing.com/search?q={query}",
        "brave" | "bravesearch" => "https://search.brave.com/search?q={query}",
        "startpage" => "https://www.startpage.com/sp/search?query={query}",
        "wikipedia" | "wiki" => "https://en.wikipedia.org/w/index.php?search={query}",
        "yandex" => "https://yandex.com/search/?text={query}",
        other if other.contains("{query}") => engine.trim(),
        _ => "https://www.google.com/search?q={query}",
    };
    template.replace("{query}", &q)
}

pub(crate) fn search_engine_name(engine: &str) -> String {
    match engine.trim().to_ascii_lowercase().as_str() {
        "" | "google" => "Google".into(),
        "duckduckgo" | "ddg" => "DuckDuckGo".into(),
        "bing" => "Bing".into(),
        "brave" | "bravesearch" => "Brave Search".into(),
        "startpage" => "Startpage".into(),
        "wikipedia" | "wiki" => "Wikipedia".into(),
        "yandex" => "Yandex".into(),
        _ => "the web".into(),
    }
}

/// Address bar like Chrome: looks like a host — open it, otherwise search
/// with the configured engine. Empty input opens the home page.
pub(crate) fn normalize_url_with(input: &str, cfg: &Config, engine_override: Option<&str>) -> String {
    let s = input.trim();
    if s.is_empty() {
        return cfg.home_target();
    }
    let lower = s.to_lowercase();
    if lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("about:")
        || lower.starts_with("file://")
        || lower.starts_with("data:")
        || lower.starts_with("kikya://")
        || lower.starts_with("view-source:")
    {
        return s.into();
    }
    if is_local_address(&lower) {
        return format!("http://{s}");
    }
    let first = s.split(&['/', '?', '#'][..]).next().unwrap_or("");
    if !s.contains(' ') && first.contains('.') && !first.starts_with('.') {
        return format!("https://{s}");
    }
    let engine = engine_override.unwrap_or(&cfg.search_engine);
    search_url(s, engine)
}

/// True when the typed authority is exactly `localhost`, a valid `127.0.0.0/8`
/// IPv4 literal, or `[::1]`, optionally followed by `:port`. Rejects lookalikes
/// such as `localhost.evil.com` or `127.evil.com`.
fn is_local_address(input: &str) -> bool {
    let authority = input.split(['/', '?', '#']).next().unwrap_or("");
    let (host, port) = if let Some(rest) = authority.strip_prefix('[') {
        let Some(end) = rest.find(']') else {
            return false;
        };
        let host = &rest[..end];
        let after = &rest[end + 1..];
        let port = if after.is_empty() {
            None
        } else if let Some(p) = after.strip_prefix(':') {
            Some(p)
        } else {
            return false;
        };
        (format!("[{host}]"), port)
    } else {
        let mut parts = authority.splitn(2, ':');
        let host = parts.next().unwrap_or("");
        let port = parts.next();
        if authority.contains(':') && port.is_none() {
            return false;
        }
        (host.to_string(), port)
    };
    let port_ok = match port {
        None => true,
        Some(p) => !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()) && p.parse::<u16>().is_ok(),
    };
    if !port_ok {
        return false;
    }
    if host.eq_ignore_ascii_case("[::1]") || host.eq_ignore_ascii_case("localhost") {
        return true;
    }
    let octets: Vec<&str> = host.split('.').collect();
    octets.len() == 4
        && octets[0] == "127"
        && octets
            .iter()
            .all(|o| !o.is_empty() && o.chars().all(|c| c.is_ascii_digit()) && o.parse::<u8>().is_ok())
}

/// Case-insensitive http(s) scheme check.
pub(crate) fn is_http_url(url: &str) -> bool {
    let u = url.trim().to_ascii_lowercase();
    u.starts_with("http://") || u.starts_with("https://")
}

/// Host (with optional port) from a URL authority, stripping `user:pass@`.
/// Bracketed IPv6 literals keep their brackets and port.
fn authority_host(auth: &str) -> &str {
    auth.rsplit('@').next().unwrap_or(auth)
}

/// Host without port from an authority (`[::1]:8080` -> `[::1]`).
fn authority_hostname(auth: &str) -> &str {
    let host = authority_host(auth);
    if host.starts_with('[') {
        match host.find(']') {
            Some(end) => &host[..=end],
            None => host,
        }
    } else {
        host.split(':').next().unwrap_or(host)
    }
}

pub(crate) fn host_of(url: &str) -> String {
    let s = url.trim();
    let lower = s.to_ascii_lowercase();
    let rest = if lower.starts_with("https://") {
        &s[8..]
    } else if lower.starts_with("http://") {
        &s[7..]
    } else {
        s
    };
    let auth = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    authority_host(auth).to_string()
}

fn host_hash(host: &str) -> u32 {
    let mut h: u32 = 2166136261;
    for b in host.bytes() {
        h ^= b as u32;
        h = h.wrapping_mul(16777619);
    }
    h % 360
}

pub(crate) fn monogram(title: &str, url: &str) -> String {
    let source = if title.trim().is_empty() { host_of(url) } else { title.trim().to_string() };
    source
        .chars()
        .find(|c| c.is_alphanumeric())
        .map(|c| c.to_uppercase().collect::<String>())
        .unwrap_or_else(|| "?".into())
}

/// Host name (no scheme, credentials, port or path) for http(s) URLs; empty
/// for internal/data URLs so they get a letter monogram instead of a favicon.
pub(crate) fn web_host(url: &str) -> String {
    let s = url.trim();
    let lower = s.to_ascii_lowercase();
    let rest = if lower.starts_with("https://") {
        &s[8..]
    } else if lower.starts_with("http://") {
        &s[7..]
    } else {
        return String::new();
    };
    let auth = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    authority_hostname(auth).to_string()
}

/// Address-bar display form: drop http(s) scheme and a bare trailing slash.
pub(crate) fn display_address(full: &str) -> String {
    let a = full
        .strip_prefix("https://")
        .or_else(|| full.strip_prefix("http://"))
        .unwrap_or(full);
    if a.ends_with('/') && a.find('/') == Some(a.len() - 1) {
        a[..a.len() - 1].to_string()
    } else {
        a.to_string()
    }
}

/// File name of a download (from its saved path, falling back to the URL).
pub(crate) fn download_name(path: &str, url: &str) -> String {
    if !path.is_empty()
        && let Some(seg) = path.rsplit(['/', '\\']).find(|s| !s.is_empty()) {
            return seg.to_string();
        }
    let u = url.split(['?', '#']).next().unwrap_or(url);
    if let Some(last) = u.rsplit('/').find(|s| !s.is_empty()) {
        let decoded = percent_decode(last);
        if !decoded.is_empty() {
            return decoded;
        }
    }
    "download".into()
}

/// Human-readable byte size (same rounding rules the old JS used).
pub(crate) fn human_size(n: u64) -> String {
    if n == 0 {
        return String::new();
    }
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = n as f64;
    let mut i = 0usize;
    while v >= 1024.0 && i + 1 < UNITS.len() {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        return format!("{n} B");
    }
    let s = if v >= 100.0 {
        format!("{}", v.round() as u64)
    } else {
        let r = (v * 10.0).round() / 10.0;
        if (r.fract()).abs() < 0.0001 {
            format!("{}", r as u64)
        } else {
            format!("{r:.1}")
        }
    };
    format!("{s} {}", UNITS[i])
}

fn ago(num: u64, unit: &str) -> String {
    format!("{num} {unit}{} ago", if num == 1 { "" } else { "s" })
}

/// Relative completion time shown in the Downloads panel.
pub(crate) fn download_when(time: u64, now: u64) -> String {
    if time == 0 {
        return "Done".into();
    }
    let diff = now.saturating_sub(time);
    if diff < 60 {
        return "Done".into();
    }
    if diff < 3600 {
        ago(diff / 60, "min")
    } else if diff < 86_400 {
        ago(diff / 3600, "hour")
    } else {
        ago(diff / 86_400, "day")
    }
}

pub(crate) fn download_sub(status: &str, size: u64, time: u64, now: u64) -> String {
    if status == "downloading" {
        return "Downloading…".into();
    }
    if status == "failed" {
        return "Failed".into();
    }
    let mut parts: Vec<String> = Vec::new();
    let s = human_size(size);
    if !s.is_empty() {
        parts.push(s);
    }
    parts.push(download_when(time, now));
    parts.join(" • ")
}

/// File-type icon used by the Downloads panel.
pub(crate) fn download_icon(name: &str) -> String {
    let lower = name.to_ascii_lowercase();
    let ext = lower.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
    let inner = match ext {
        "zip" | "rar" | "7z" | "tar" | "gz" | "bz2" | "xz" => {
            r#"<path d="M22 19a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5l2 3h9a2 2 0 0 1 2 2z"/>"#
        }
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "bmp" | "ico" | "avif" => {
            r#"<rect x="3" y="3" width="18" height="18" rx="2"/><circle cx="8.5" cy="8.5" r="1.5"/><path d="M21 15l-5-5L5 21"/>"#
        }
        "mp3" | "wav" | "flac" | "ogg" | "m4a" => {
            r#"<path d="M9 18V5l12-2v13"/><circle cx="6" cy="18" r="3"/><circle cx="18" cy="16" r="3"/>"#
        }
        "mp4" | "mov" | "mkv" | "webm" | "avi" => {
            r#"<rect x="2" y="5" width="14" height="14" rx="2"/><path d="M16 10l6-3v10l-6-3"/>"#
        }
        "exe" | "msi" | "appx" | "apk" => {
            r#"<rect x="3" y="3" width="18" height="18" rx="2"/><path d="M3 9h18"/><path d="M7 6h.01"/>"#
        }
        _ => r#"<path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z"/><path d="M14 2v6h6"/>"#,
    };
    format!(r#"<svg viewBox="0 0 24 24">{inner}</svg>"#)
}

/// Built-in start page (`kikya://home` / new tab). Fully offline: no external
/// fonts, scripts or favicon requests, so it paints instantly. Follows the
/// user's theme and search engine from config.txt.
pub(crate) fn ntp_html(
    bookmarks: &[Entry],
    history: &[Entry],
    theme: &Theme,
    cfg: &Config,
) -> String {
    let surface = parse_hex(&theme.surface).unwrap_or((19, 18, 25));
    let accent = parse_hex(&theme.accent).unwrap_or((184, 166, 255));
    let dark_surface = rel_lum(surface) < 0.35;
    let surface_css = html_escape(&theme.surface);
    let accent_css = html_escape(&theme.accent);
    let accent2_css = html_escape(&theme.accent2);
    let on_text = if dark_surface { "#f2f0f7" } else { "#17161d" };
    let muted = if dark_surface {
        "rgba(242,240,247,.60)"
    } else {
        "rgba(23,22,29,.58)"
    };
    let faint = if dark_surface {
        "rgba(242,240,247,.38)"
    } else {
        "rgba(23,22,29,.40)"
    };
    let card = if dark_surface {
        "rgba(255,255,255,.038)"
    } else {
        "rgba(0,0,0,.028)"
    };
    let card_hover = if dark_surface {
        "rgba(255,255,255,.075)"
    } else {
        "rgba(0,0,0,.055)"
    };
    let border_a = 0.035 + (theme.border_strength as f32 / 100.0) * 0.09;
    let border = if dark_surface {
        format!("rgba(255,255,255,{border_a:.3})")
    } else {
        format!("rgba(0,0,0,{border_a:.3})")
    };
    let glow = theme.glow_strength as f32 / 100.0;
    let glow_pct = |base: f32| -> i32 { (base * glow).round().clamp(0.0, 100.0) as i32 };
    let background_css = match theme.background.as_str() {
        "minimal" => "var(--surface)".to_string(),
        "aurora" => format!(
            "linear-gradient(135deg, color-mix(in srgb, var(--accent2) {a}%, transparent) 0%, transparent 34%),\
             linear-gradient(315deg, color-mix(in srgb, var(--accent) {b}%, transparent) 0%, transparent 40%),\
             linear-gradient(45deg, transparent 45%, color-mix(in srgb, var(--accent2) {c}%, transparent) 60%, transparent 85%),\
             var(--surface)",
            a = glow_pct(if dark_surface { 22.0 } else { 14.0 }),
            b = glow_pct(if dark_surface { 18.0 } else { 12.0 }),
            c = glow_pct(if dark_surface { 10.0 } else { 7.0 }),
        ),
        _ => format!(
            "radial-gradient(1000px 540px at 10% -10%, color-mix(in srgb, var(--accent2) {a}%, transparent), transparent 64%),\
             radial-gradient(900px 500px at 94% 112%, color-mix(in srgb, var(--accent) {b}%, transparent), transparent 62%),\
             var(--surface)",
            a = glow_pct(if dark_surface { 14.0 } else { 9.0 }),
            b = glow_pct(if dark_surface { 9.0 } else { 7.0 }),
        ),
    };
    let font = html_escape(&theme.font_family);
    let field = if dark_surface {
        "rgba(255,255,255,.048)"
    } else {
        "rgba(0,0,0,.036)"
    };
    let field_focus = if dark_surface {
        "rgba(255,255,255,.078)"
    } else {
        "rgba(0,0,0,.052)"
    };
    let on_accent = if rel_lum(accent) > 0.42 { "#15111f" } else { "#ffffff" };
    let scheme = if dark_surface { "dark" } else { "light" };

    let mut shortcuts: Vec<(&Entry, String)> = Vec::new();
    let mut seen: Vec<&str> = Vec::new();
    for b in bookmarks.iter().filter(|e| e.url.starts_with("http")) {
        if seen.contains(&b.url.as_str()) {
            continue;
        }
        seen.push(&b.url);
        shortcuts.push((b, b.url.clone()));
        if shortcuts.len() >= 8 {
            break;
        }
    }
    if shortcuts.is_empty() {
        for h in history.iter().filter(|e| e.url.starts_with("http")) {
            if seen.contains(&h.url.as_str()) {
                continue;
            }
            seen.push(&h.url);
            shortcuts.push((h, h.url.clone()));
            if shortcuts.len() >= 8 {
                break;
            }
        }
    }

    let mut tiles = String::new();
    for (e, url) in &shortcuts {
        let host = host_of(url);
        let hue = host_hash(&host);
        let letter = html_escape(&monogram(&e.title, url));
        let title = html_escape(if e.title.trim().is_empty() { &host } else { e.title.trim() });
        let (badge_bg, badge_fg, badge_border) = if dark_surface {
            (
                format!("hsl({hue} 34% 25%)"),
                format!("hsl({hue} 72% 84%)"),
                format!("hsl({hue} 55% 70% / .18)"),
            )
        } else {
            (
                format!("hsl({hue} 58% 89%)"),
                format!("hsl({hue} 52% 30%)"),
                format!("hsl({hue} 45% 40% / .16)"),
            )
        };
        tiles.push_str(&format!(
            r##"<button class="tile" data-url="{url}" title="{full}"><span class="badge" style="background:{bbg};color:{bfg};border-color:{bbd}">{letter}</span><span class="tile-name">{title}</span></button>"##,
            url = html_escape(url),
            full = html_escape(url),
            bbg = badge_bg,
            bfg = badge_fg,
            bbd = badge_border,
            letter = letter,
            title = title,
        ));
    }

    let mut recent = String::new();
    let mut recent_count = 0;
    let mut recent_seen: Vec<&str> = Vec::new();
    for h in history.iter().filter(|e| e.url.starts_with("http")) {
        if recent_seen.contains(&h.url.as_str())
            || shortcuts.iter().any(|(_, u)| u == &h.url)
        {
            continue;
        }
        recent_seen.push(&h.url);
        let host = host_of(&h.url);
        let title = html_escape(if h.title.trim().is_empty() { &host } else { h.title.trim() });
        let host_s = html_escape(&host);
        let letter = html_escape(&monogram(&h.title, &h.url));
        recent.push_str(&format!(
            r##"<button class="recent-row" data-url="{url}" title="{full}"><span class="recent-dot">{letter}</span><span class="recent-main"><span class="recent-title">{title}</span><span class="recent-host">{host}</span></span></button>"##,
            url = html_escape(&h.url),
            full = html_escape(&h.url),
            letter = letter,
            title = title,
            host = host_s,
        ));
        recent_count += 1;
        if recent_count >= 6 {
            break;
        }
    }

    let shortcuts_block = if tiles.is_empty() {
        String::from(
            r##"<div class="empty-hint">Bookmarks and pages you visit will show up here.</div>"##,
        )
    } else {
        format!(r##"<div class="tiles">{tiles}</div>"##)
    };
    let recent_block = if recent.is_empty() {
        String::new()
    } else {
        format!(
            r##"<section class="recent"><div class="sec-title">Recent</div><div class="recent-list">{recent}</div></section>"##
        )
    };

    let engine_label = html_escape(&search_engine_name(&cfg.search_engine));
    let placeholder = format!("Search with {} or type a URL", engine_label);
    // Small, self-contained, offline script: one delegated click listener
    // handles every tile/recent row, no per-row closures or global functions.
    let ntp_script = r#"(function(){
  var send=function(o){try{window.ipc.postMessage(JSON.stringify(o));}catch(e){}};
  var q=document.getElementById('q');
  var dt=new Date(), h=dt.getHours();
  document.getElementById('greet').textContent=h<5?'Good night':h<12?'Good morning':h<18?'Good afternoon':'Good evening';
  try{document.getElementById('hello').textContent=dt.toLocaleDateString(undefined,{weekday:'long',month:'long',day:'numeric'});}catch(e){}
  document.getElementById('f').addEventListener('submit',function(e){
    e.preventDefault();
    var v=(q.value||'').trim();
    if(v) send({type:'ntp_navigate',url:v});
  });
  document.addEventListener('click',function(e){
    var t=e.target&&e.target.closest?e.target.closest('[data-url]'):null;
    if(t){ e.preventDefault(); send({type:'ntp_navigate',url:t.dataset.url}); }
  });
  document.addEventListener('keydown',function(e){
    if(e.key==='/'&&document.activeElement!==q){ e.preventDefault(); q.focus(); q.select(); }
  });
})();"#;

    format!(
        r##"<!doctype html>
<html lang="en"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<meta name="color-scheme" content="{scheme}">
<title>New Tab</title>
<style>
:root{{color-scheme:{scheme};--surface:{surface_css};--on:{on_text};--muted:{muted};--faint:{faint};
  --card:{card};--card-hover:{card_hover};--border:{border};--field:{field};--field-focus:{field_focus};
  --accent:{accent_css};--accent2:{accent2_css};--on-accent:{on_accent};}}
*{{box-sizing:border-box}}
html,body{{height:100%}}
body{{margin:0;background:{background_css};color:var(--on);
  font-family:"{font}","Segoe UI Variable Text",system-ui,-apple-system,"Helvetica Neue",Arial,sans-serif;
  -webkit-font-smoothing:antialiased;text-rendering:optimizeLegibility;
  display:flex;justify-content:center;overflow-y:auto}}
.page{{width:min(760px,100% - 48px);min-height:100%;padding:clamp(44px,10vh,96px) 0 44px;display:flex;flex-direction:column;align-self:flex-start}}
.brand{{display:flex;align-items:center;gap:10px;font-size:13.5px;font-weight:650;letter-spacing:.015em;color:var(--muted);margin-bottom:30px}}
.mark{{width:26px;height:26px;border-radius:8px;background:linear-gradient(140deg,var(--accent),var(--accent2));display:inline-flex;align-items:center;justify-content:center;color:var(--on-accent);font-size:13px;font-weight:800;line-height:1;box-shadow:inset 0 1px 0 rgba(255,255,255,.28),0 4px 14px color-mix(in srgb,var(--accent2) 32%,transparent)}}
.hello{{margin:0 0 6px;font-size:13px;color:var(--muted);font-weight:500;letter-spacing:.005em}}
h1{{margin:0 0 26px;font-size:clamp(28px,3.8vw,38px);line-height:1.12;letter-spacing:-.03em;font-weight:660}}
.search{{display:flex;align-items:center;gap:10px;height:58px;padding:0 8px 0 18px;border-radius:16px;
  background:linear-gradient(180deg,color-mix(in srgb,var(--on) 3%,transparent),transparent),var(--field);
  border:1px solid var(--border);
  box-shadow:inset 0 1px 0 color-mix(in srgb,var(--on) 6%,transparent),0 1px 2px rgba(0,0,0,.08),0 14px 36px rgba(0,0,0,.14);
  transition:background .18s ease,border-color .18s ease,box-shadow .18s ease}}
.search:focus-within{{background:linear-gradient(180deg,color-mix(in srgb,var(--on) 4%,transparent),transparent),var(--field-focus);
  border-color:color-mix(in srgb,var(--accent) 68%,var(--border));
  box-shadow:0 0 0 3px color-mix(in srgb,var(--accent) 18%,transparent),inset 0 1px 0 color-mix(in srgb,var(--on) 7%,transparent),0 16px 40px rgba(0,0,0,.18)}}
.search svg{{width:19px;height:19px;flex:0 0 auto;fill:none;stroke:var(--muted);stroke-width:1.9;stroke-linecap:round}}
.search input{{flex:1;min-width:0;height:100%;border:none;outline:none;background:transparent;color:var(--on);font:inherit;font-size:15.5px;caret-color:var(--accent)}}
.search input::placeholder{{color:var(--faint)}}
.search .go{{flex:0 0 auto;border:none;border-radius:11px;height:40px;padding:0 19px;background:var(--accent);color:var(--on-accent);
  font:inherit;font-size:13.5px;font-weight:650;cursor:pointer;box-shadow:inset 0 1px 0 rgba(255,255,255,.22),0 2px 8px color-mix(in srgb,var(--accent2) 28%,transparent);
  transition:filter .15s ease,transform .12s ease}}
.search .go:hover{{filter:brightness(1.05)}}
.search .go:active{{transform:scale(.97)}}
.tiles{{display:grid;grid-template-columns:repeat(auto-fill,minmax(96px,1fr));gap:10px;margin-top:32px}}
.tile{{appearance:none;border:1px solid transparent;background:transparent;color:var(--on);font:inherit;cursor:pointer;
  display:flex;flex-direction:column;align-items:center;gap:10px;padding:16px 8px 13px;border-radius:15px;
  transition:background .16s ease,border-color .16s ease,transform .16s ease}}
.tile:hover{{background:var(--card-hover);border-color:var(--border);transform:translateY(-2px)}}
.tile:active{{transform:scale(.97)}}
.tile .badge{{width:46px;height:46px;border-radius:14px;border:1px solid transparent;display:flex;align-items:center;justify-content:center;
  font-size:17px;font-weight:700;letter-spacing:-.01em;flex:0 0 auto;box-shadow:inset 0 1px 0 rgba(255,255,255,.18)}}
.tile-name{{width:100%;font-size:12.5px;line-height:1.3;color:var(--muted);white-space:nowrap;overflow:hidden;text-overflow:ellipsis;text-align:center}}
.tile:hover .tile-name{{color:var(--on)}}
.empty-hint{{margin-top:32px;padding:20px 22px;border:1px dashed var(--border);border-radius:15px;color:var(--muted);font-size:13.5px;background:var(--card)}}
.sec-title{{font-size:10.5px;text-transform:uppercase;letter-spacing:.1em;font-weight:650;color:var(--faint);margin:38px 4px 12px}}
.recent-list{{display:flex;flex-direction:column;gap:2px;padding:6px;border-radius:16px;background:var(--card);border:1px solid var(--border)}}
.recent-row{{appearance:none;border:none;background:transparent;color:var(--on);font:inherit;cursor:pointer;text-align:left;
  display:flex;align-items:center;gap:12px;padding:10px 12px;border-radius:11px;transition:background .14s ease}}
.recent-row:hover{{background:var(--card-hover)}}
.recent-dot{{flex:0 0 auto;width:32px;height:32px;border-radius:10px;background:var(--field);border:1px solid var(--border);
  display:flex;align-items:center;justify-content:center;font-size:12px;font-weight:700;color:var(--muted)}}
.recent-main{{min-width:0;display:flex;flex-direction:column;gap:2px}}
.recent-title{{font-size:13.5px;font-weight:500;white-space:nowrap;overflow:hidden;text-overflow:ellipsis;max-width:58ch}}
.recent-host{{font-size:11.5px;color:var(--faint);white-space:nowrap;overflow:hidden;text-overflow:ellipsis}}
.foot{{margin-top:auto;padding-top:42px;font-size:11.5px;color:var(--faint);display:flex;justify-content:space-between;gap:16px;flex-wrap:wrap}}
kbd{{font:inherit;font-size:10.5px;padding:2px 7px;border-radius:6px;border:1px solid var(--border);background:var(--card);color:var(--muted)}}
@media (max-width:520px){{.search .go{{display:none}}}}
@media (prefers-reduced-motion:reduce){{*{{transition:none!important;animation:none!important}}}}
</style></head>
<body><main class="page">
<div class="brand"><span class="mark">K</span><span>Kikya</span></div>
<p class="hello" id="hello">Welcome back</p>
<h1 id="greet">Where to?</h1>
<form class="search" id="f">
<svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="11" cy="11" r="7"/><path d="M20 20l-3.6-3.6"/></svg>
<input id="q" placeholder="{placeholder}" autocomplete="off" spellcheck="false" autofocus aria-label="Search or enter address">
<button class="go" type="submit">Search</button>
</form>
{shortcuts_block}
{recent_block}
<div class="foot"><span>{engine_label} · configured in config.txt</span><span><kbd>/</kbd> to search</span></div>
</main>
<script>{ntp_script}</script></body></html>"##,
        scheme = scheme,
        surface_css = surface_css,
        background_css = background_css,
        font = font,
        on_text = on_text,
        muted = muted,
        faint = faint,
        card = card,
        card_hover = card_hover,
        border = border,
        field = field,
        field_focus = field_focus,
        accent_css = accent_css,
        accent2_css = accent2_css,
        on_accent = on_accent,
        placeholder = html_escape(&placeholder),
        shortcuts_block = shortcuts_block,
        recent_block = recent_block,
        engine_label = engine_label,
        ntp_script = ntp_script,
    )
}

pub(crate) fn sanitize_file_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if "\\/:*?\"<>|".contains(c) || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect();
    let trimmed = cleaned.trim().trim_matches('.').trim_end_matches(['.', ' ']);
    let mut out = if trimmed.is_empty() {
        "download".into()
    } else {
        trimmed.to_string()
    };
    // Windows reserved device names are invalid even with an extension.
    let (stem, rest) = match out.split_once('.') {
        Some((s, r)) => (s, Some(r)),
        None => (out.as_str(), None),
    };
    let upper = stem.trim().to_ascii_uppercase();
    let reserved = matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (upper.len() == 4
            && (upper.starts_with("COM") || upper.starts_with("LPT"))
            && upper.as_bytes()[3].is_ascii_digit());
    if reserved {
        out = match rest {
            Some(r) => format!("{stem}_.{r}"),
            None => format!("{stem}_"),
        };
    }
    // Cap overly long names while keeping the extension if possible.
    const MAX_CHARS: usize = 180;
    if out.chars().count() > MAX_CHARS {
        let (base, ext) = match out.rsplit_once('.') {
            Some((b, e)) if e.chars().count() <= 24 => (&out[..b.len()], &out[b.len()..]),
            _ => (out.as_str(), ""),
        };
        let budget = MAX_CHARS.saturating_sub(ext.chars().count());
        let truncated: String = base.chars().take(budget).collect();
        let truncated = truncated.trim_end_matches(['.', ' ']);
        out = format!("{truncated}{ext}");
        if out.is_empty() || out == "." {
            out = "download".into();
        }
    }
    out
}

/// Seconds since the Unix epoch (0 if the clock is before it).
pub(crate) fn now_epoch() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Milliseconds since the Unix epoch (used where sub-second ordering matters).
pub(crate) fn now_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Percent-decode a URL path segment (%XX sequences; '+' stays literal).
pub(crate) fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = |b: u8| -> Option<u8> {
                match b {
                    b'0'..=b'9' => Some(b - b'0'),
                    b'a'..=b'f' => Some(b - b'a' + 10),
                    b'A'..=b'F' => Some(b - b'A' + 10),
                    _ => None,
                }
            };
            if let (Some(hi), Some(lo)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Extension inferred from a URL's final path segment, if it looks safe.
fn url_extension(name: &str) -> Option<String> {
    let (_, ext) = name.rsplit_once('.')?;
    let ext = ext.trim();
    if ext.is_empty() || ext.len() > 16 || !ext.chars().all(|c| c.is_ascii_alphanumeric()) {
        return None;
    }
    Some(format!(".{ext}"))
}

/// File name for a download. The engine-suggested name wins because it carries
/// the server's `Content-Disposition`/`Content-Type` filename (including the
/// real extension, e.g. `.mp4`); the URL path is only a fallback. The result is
/// always sanitized and non-empty.
pub(crate) fn download_file_name(url: &str, suggested_path: Option<&Path>) -> String {
    let suggested = suggested_path
        .and_then(|p| p.file_name())
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|n| !n.trim().is_empty());
    let url_name = url
        .split(['?', '#'])
        .next()
        .unwrap_or(url)
        .rsplit('/')
        .find(|s| !s.is_empty())
        .map(percent_decode)
        .unwrap_or_default();
    let mut name = sanitize_file_name(suggested.as_deref().unwrap_or(&url_name));
    // A suggested name without an extension (rare, but legal) still gets the
    // URL's extension instead of being saved extension-less.
    if suggested.is_some()
        && !name.contains('.')
        && let Some(ext) = url_extension(&url_name)
    {
        name.push_str(&ext);
    }
    name
}

/// Reserves a fresh download path atomically with `create_new`, so concurrent
/// downloads or a pre-existing file can never be overwritten.
///
/// If `suggested_path` is provided (from WebView2's default save location),
/// its filename and extension are used as the basis; otherwise the filename is
/// extracted from `url`.
pub(crate) fn unique_download_path(
    dir: &Path,
    url: &str,
    suggested_path: Option<&Path>,
) -> PathBuf {
    use std::fs::OpenOptions;

    let name = download_file_name(url, suggested_path);
    let (stem, ext) = match name.rsplit_once('.') {
        Some((a, b)) if !a.is_empty() => (a.to_string(), format!(".{b}")),
        _ => (name, String::new()),
    };

    let try_reserve = |candidate: &Path| -> bool {
        match OpenOptions::new().write(true).create_new(true).open(candidate) {
            Ok(_) => true,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => false,
            Err(_) => false,
        }
    };

    let mut candidate = dir.join(format!("{stem}{ext}"));
    if try_reserve(&candidate) {
        return candidate;
    }
    for i in 1..1000 {
        candidate = dir.join(format!("{stem} ({i}){ext}"));
        if try_reserve(&candidate) {
            return candidate;
        }
    }
    // Extremely unlikely: all sequential names taken; use a unique timestamped
    // fallback (still never returns an existing path if it can be reserved).
    let stamp = format!("{}-{}", now_millis(), std::process::id());
    for i in 0..100 {
        let cand = dir.join(format!("{stem} ({stamp}-{i}){ext}"));
        if try_reserve(&cand) {
            return cand;
        }
    }
    dir.join(format!("{stem}-{stamp}{ext}"))
}
