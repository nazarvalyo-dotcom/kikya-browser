//! The browser UI: every string the user sees is rendered here.

use serde_json::{Value, json};

use crate::config::Config;
use crate::storage::{Entry, Theme};
use crate::util::*;
use crate::{Core, is_start_url, theme};

const CHROME: &str = include_str!("mobile.html");
const DESKTOP_CHROME: &str = include_str!("../../../src/chrome.html");
const ICON: &[u8] = include_bytes!("icon.png");

/// Part of the desktop UI between two markers, so both stay identical.
fn shared(from: &str, to: &str) -> &'static str {
    let start = DESKTOP_CHROME.find(from).unwrap_or(0);
    let end = DESKTOP_CHROME[start..].find(to).map_or(start, |i| start + i);
    &DESKTOP_CHROME[start..end]
}

fn icon_uri() -> String {
    const ABC: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::from("data:image/png;base64,");
    for chunk in ICON.chunks(3) {
        let mut b = [0u8; 3];
        b[..chunk.len()].copy_from_slice(chunk);
        let n = u32::from_be_bytes([0, b[0], b[1], b[2]]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ABC[(n >> (18 - 6 * i)) as usize & 63] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

pub(crate) fn chrome_html() -> String {
    // Default variables and the theme editor of the desktop UI.
    let css = format!(
        "{}{}",
        shared(":root{", "/* --- ambient background"),
        shared(".cz-top{", "</style><style id=\"customCss\">"),
    );
    let js = format!(
        "{}{}",
        shared("  function paintRange", "  function ensureThemeStyle"),
        shared("  function syncCustomize", "  function onPanelClick"),
    );
    CHROME
        .replace("/*__SHARED_CSS__*/", &css)
        .replace("/*__SHARED_JS__*/", &js)
        .replace("__ICON__", &icon_uri())
}

/// The shared start page with the app icon instead of the letter mark.
pub(crate) fn start_page(bookmarks: &[Entry], history: &[Entry], theme: &Theme, cfg: &Config) -> String {
    // No keyboard hints or config.txt on a phone.
    let page = ntp_html(bookmarks, history, theme, cfg)
        .replace("</head>", "<style>.foot{display:none}</style></head>")
        .replace(" autofocus ", " ");
    page.replace(
        "<span class=\"mark\">K</span>",
        &format!("<img src=\"{}\" width=\"40\" height=\"40\" alt=\"\">", icon_uri()),
    )
}

fn attr(msg: Value) -> String {
    html_escape(&msg.to_string())
}

fn item(title: &str, sub: &str, msg: Value) -> String {
    let sub = if sub.is_empty() {
        String::new()
    } else {
        format!("<span class=\"ur\">{}</span>", html_escape(sub))
    };
    format!(
        "<div class=\"item\" data-ipc=\"{}\"><span class=\"ti\">{}</span>{sub}</div>",
        attr(msg),
        html_escape(title)
    )
}

fn links<'a>(entries: impl Iterator<Item = &'a Entry>) -> String {
    let out: String = entries
        .map(|e| {
            let title = if e.title.trim().is_empty() { &e.url } else { &e.title };
            item(title, &e.url, json!({"type": "open_url", "url": e.url}))
        })
        .collect();
    if out.is_empty() {
        "<div class=\"empty\">Nothing here yet</div>".into()
    } else {
        out
    }
}

fn icon(path: &str) -> String {
    format!("<svg viewBox=\"0 0 24 24\"><path d=\"{path}\"/></svg>")
}

fn cell(label: &str, path: &str, msg: Value, on: bool) -> String {
    format!(
        "<div class=\"cell{}\" data-ipc=\"{}\">{}<span>{}</span></div>",
        if on { " on" } else { "" },
        attr(msg),
        icon(path),
        html_escape(label)
    )
}

fn panel(kind: &str) -> Value {
    json!({"type": "panel", "open": true, "kind": kind})
}

fn menu(core: &Core) -> String {
    let marked = core
        .active_tab()
        .is_some_and(|t| core.bookmarks.iter().any(|b| b.url == t.url));
    let zoom = core.active_tab().map_or(100, |t| t.zoom);
    let mut h = String::from("<div class=\"grid\">");
    for (label, path, msg, on) in [
        ("Home", "M4 11l8-7 8 7v9h-5v-6H9v6H4z", json!({"type": "home"}), false),
        ("Bookmarks", "M6 3h12v18l-6-4-6 4z", panel("bookmarks"), false),
        ("History", "M12 7v5l3 2M3 12a9 9 0 1 0 3-6.7L3 8M3 3v5h5", panel("history"), false),
        ("Downloads", "M12 4v11M7 11l5 5 5-5M5 20h14", panel("downloads"), false),
        ("Bookmark", "M12 3l2.8 5.7 6.2.9-4.5 4.4 1.1 6.2L12 17.3 6.4 20.2 7.5 14 3 9.6l6.2-.9z", json!({"type": "toggle_bookmark"}), marked),
        ("Find", "M11 4a7 7 0 1 0 0 14 7 7 0 0 0 0-14zM20 20l-4-4", json!({"type": "find_open"}), false),
        ("Share", "M12 15V4M8 8l4-4 4 4M5 13v7h14v-7", json!({"type": "share"}), false),
        ("Copy link", "M9 9h11v11H9zM5 15H4V4h11v1", json!({"type": "copy"}), false),
        ("Smaller", "M5 12h14", json!({"type": "zoom", "step": -1}), false),
        (&format!("{zoom}%"), "M4 6h16M12 6v14M8 20h8", json!({"type": "zoom", "step": 0}), zoom != 100),
        ("Bigger", "M12 5v14M5 12h14", json!({"type": "zoom", "step": 1}), false),
        ("Theme", "M12 3a9 9 0 1 0 0 18c1.5 0 2-1 1.5-2s0-3 2-3H18a3 3 0 0 0 3-3c0-5.5-4-10-9-10zM7.5 11h.01M10.5 7.5h.01M15 8h.01", panel("customize"), false),
    ] {
        h.push_str(&cell(label, path, msg, on));
    }
    h.push_str("</div>");
    h.push_str(&item("Settings", "Search engine, memory, privacy", panel("settings")));
    h
}

fn tabs(core: &Core) -> String {
    let mut h: String = core
        .tabs
        .iter()
        .map(|t| {
            let sub = if is_start_url(&t.url) { "Start page".into() } else { web_host(&t.url) };
            format!(
                "<div class=\"card{}\"><span class=\"l\">{}</span>{}<button data-ipc=\"{}\" aria-label=\"Close tab\">{}</button></div>",
                if t.id == core.active { " sel" } else { "" },
                html_escape(&monogram(&t.title, &t.url)),
                item(&t.title, &sub, json!({"type": "activate_tab", "id": t.id})),
                attr(json!({"type": "close_tab", "id": t.id})),
                icon("M6 6l12 12M18 6L6 18"),
            )
        })
        .collect();
    h.push_str(&format!(
        "<button class=\"primary\" data-ipc=\"{}\">New tab</button>",
        attr(json!({"type": "new_tab"}))
    ));
    h
}

fn settings(core: &Core) -> String {
    let mut h = String::from("<div class=\"label\">Search engine</div>");
    for engine in ["google", "duckduckgo", "bing", "brave", "startpage"] {
        let row = item(&search_engine_name(engine), "", json!({"type": "set_search", "engine": engine}));
        h.push_str(&if core.cfg.search_engine == engine {
            row.replace("class=\"item\"", "class=\"item sel\"")
        } else {
            row
        });
    }
    h.push_str("<div class=\"label\">Memory</div>");
    let state = if core.cfg.memory_saver { "On" } else { "Off" };
    h.push_str(&item(
        &format!("Memory saver: {state}"),
        &format!("Keeps at most {} tabs loaded", core.cfg.max_live_tabs),
        json!({"type": "toggle_memory_saver"}),
    ));
    h.push_str("<div class=\"label\">Privacy</div>");
    h.push_str(&item("Clear history", "", json!({"type": "clear_history"})));
    h.push_str(&item("Clear cookies and cache", "Signs you out of sites", json!({"type": "clear_data"})));
    let security = core.security.lock().unwrap_or_else(|e| e.into_inner()).summary();
    h.push_str(&format!(
        "<div class=\"tz-hint\">{}<br>Kikya Browser {}</div>",
        html_escape(&security),
        env!("CARGO_PKG_VERSION")
    ));
    h
}

/// Title and content of the open bottom sheet.
pub(crate) fn sheet(core: &Core) -> (&'static str, String) {
    match core.sheet.as_deref() {
        Some("menu") => ("Kikya Browser", menu(core)),
        Some("tabs") => ("Tabs", tabs(core)),
        Some("bookmarks") => ("Bookmarks", links(core.bookmarks.iter())),
        Some("history") => ("History", links(core.history.iter().take(100))),
        Some("downloads") => {
            let mut h: String = core
                .downloads
                .iter()
                .map(|d| item(&d.name, &d.url, json!({"type": "open_download", "download": d.id})))
                .collect();
            if h.is_empty() {
                h.push_str("<div class=\"empty\">No downloads yet</div>");
            }
            h.push_str(&item("Open the system Downloads app", "", json!({"type": "show_downloads"})));
            ("Downloads", h)
        }
        Some("customize") => ("Theme", theme::customize_panel_html(&core.settings.theme)),
        Some("settings") => ("Settings", settings(core)),
        Some("suggest") => {
            let q = core.query.trim().to_lowercase();
            let matches = |e: &&Entry| {
                q.is_empty() || e.url.to_lowercase().contains(&q) || e.title.to_lowercase().contains(&q)
            };
            let mut seen: Vec<&str> = Vec::new();
            let found: Vec<&Entry> = core
                .bookmarks
                .iter()
                .chain(core.history.iter())
                .filter(matches)
                .filter(|e| {
                    let new = !seen.contains(&e.url.as_str());
                    seen.push(&e.url);
                    new
                })
                .take(8)
                .collect();
            ("Suggestions", links(found.into_iter()))
        }
        Some("link") => {
            let url = core.link.as_str();
            let mut h = format!("<div class=\"tz-hint\">{}</div>", html_escape(url));
            h.push_str(&item("Open in new tab", "", json!({"type": "new_tab", "url": url})));
            h.push_str(&item("Copy link", "", json!({"type": "copy", "url": url})));
            h.push_str(&item("Share", "", json!({"type": "share", "url": url})));
            h.push_str(&item("Download", "", json!({"type": "download", "url": url})));
            ("Link", h)
        }
        _ => ("", String::new()),
    }
}

/// The bars. Theme and sheet content are added only when they change.
pub(crate) fn state(core: &Core) -> Value {
    let active = core.active_tab();
    let address = active
        .filter(|t| !is_start_url(&t.url))
        .map(|t| t.url.clone())
        .unwrap_or_default();
    json!({
        "sheet": core.sheet,
        "display": display_address(&address),
        "secure": address.starts_with("https://"),
        "address": address,
        "loading": active.is_some_and(|t| t.loading),
        "progress": active.map_or(0, |t| t.progress),
        "canBack": active.is_some_and(|t| t.can_back),
        "canForward": active.is_some_and(|t| t.can_forward),
        "bookmarked": active.is_some_and(|t| core.bookmarks.iter().any(|b| b.url == t.url)),
        "tabCount": core.tabs.len(),
        "find": core.find,
    })
}
