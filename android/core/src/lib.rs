//! Kikya Browser core for Android. The Java shell owns the WebViews and only
//! executes commands; tabs, history, bookmarks, theme and URL safety live here,
//! built from the same modules and the same `chrome.html` as the desktop app.
//! Protocol: one JSON event in, a JSON array of commands out.

#![allow(dead_code)] // shared desktop modules are used only in part

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

#[path = "../../../src/config.rs"]
mod config;
#[path = "../../../src/security.rs"]
mod security;
#[path = "../../../src/storage.rs"]
mod storage;
#[path = "../../../src/theme.rs"]
mod theme;
#[path = "../../../src/util.rs"]
mod util;

mod profiles {
    pub(crate) fn base_profile_dir() -> std::path::PathBuf {
        // Android passes the app-private directory in the `init` event.
        std::path::PathBuf::new()
    }
}

use config::Config;
use security::SecurityState;
use storage::{Entry, Session, Settings, load_json, save_json, write_session_file};
use theme::Theme;
use util::*;

pub(crate) const HOME_URL: &str = "kikya://home";

pub(crate) fn is_start_url(url: &str) -> bool {
    let u = url.trim().to_ascii_lowercase();
    u == HOME_URL || u == "kikya://newtab" || u == "kikya://start"
}

const CHROME_HTML: &str = include_str!("../../../src/chrome.html");

/// Touch adjustments on top of the desktop UI: no window controls, larger
/// close buttons, full-width panels.
const TOUCH_CSS: &str = "<meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
<style>#caption,.edge,#dragspace,#dl{display:none!important}#tabs{overflow-x:auto}\
.tab{min-width:120px;flex-shrink:0}.tab .x{width:28px;height:28px}\
#panel{right:8px;width:calc(100vw - 16px)}.item{min-height:44px}</style>";

struct Tab {
    id: u64,
    url: String,
    title: String,
    loading: bool,
    can_back: bool,
    can_forward: bool,
    /// Has a WebView on the Java side.
    live: bool,
    used: u64,
    /// Token of the security warning currently shown, with the blocked URL.
    threat: Option<(String, String)>,
}

struct Core {
    dir: PathBuf,
    cfg: Config,
    settings: Settings,
    bookmarks: Vec<Entry>,
    history: Vec<Entry>,
    security: Arc<Mutex<SecurityState>>,
    tabs: Vec<Tab>,
    active: u64,
    next_id: u64,
    clock: u64,
    panel: Option<String>,
    out: Vec<Value>,
}

fn ipc_attr(msg: Value) -> String {
    html_escape(&msg.to_string())
}

fn item(label: &str, msg: Value) -> String {
    format!(
        "<div class=\"item\" data-ipc=\"{}\" data-close=\"1\"><span class=\"ti\">{}</span></div>",
        ipc_attr(msg),
        html_escape(label)
    )
}

fn link_list<'a>(items: impl Iterator<Item = &'a Entry>) -> String {
    let mut out: String = items
        .map(|e| {
            let title = if e.title.trim().is_empty() { &e.url } else { &e.title };
            format!(
                "<div class=\"item\" data-ipc=\"{}\" data-close=\"1\"><span class=\"ti\">{}</span><span class=\"ur\">{}</span></div>",
                ipc_attr(json!({"type": "open_url", "url": e.url})),
                html_escape(title),
                html_escape(&e.url),
            )
        })
        .collect();
    if out.is_empty() {
        out.push_str("<div class=\"empty\">Nothing here yet</div>");
    }
    out
}

impl Core {
    fn new(dir: PathBuf) -> Self {
        let _ = std::fs::create_dir_all(&dir);
        let cfg = Config::load_or_create(&dir.join("config.txt"));
        let mut settings: Settings = load_json(&dir.join("settings.json"));
        settings.theme.sanitize_theme();
        let mut sec = SecurityState {
            antiphishing: cfg.antiphishing,
            feed_enabled: cfg.antiphishing && cfg.phishing_feed,
            ..Default::default()
        };
        security::load_blocklist(&dir, &mut sec);
        if sec.feed_enabled {
            security::load_cached_feed(&dir, &mut sec);
        }
        let security = Arc::new(Mutex::new(sec));
        if cfg.antiphishing && cfg.phishing_feed {
            security::spawn_feed_refresh(dir.clone(), security.clone());
        }
        Core {
            bookmarks: load_json(&dir.join("bookmarks.json")),
            history: load_json(&dir.join("history.json")),
            dir,
            cfg,
            settings,
            security,
            tabs: Vec::new(),
            active: 0,
            next_id: 1,
            clock: 0,
            panel: None,
            out: Vec::new(),
        }
    }

    fn cmd(&mut self, v: Value) {
        self.out.push(v);
    }

    fn tab(&mut self, id: u64) -> Option<&mut Tab> {
        self.tabs.iter_mut().find(|t| t.id == id)
    }

    fn start(&mut self, url: Option<&str>) {
        let html = CHROME_HTML
            .replace("__KIKYA_NATIVE_DECOR__", "true")
            .replace("</head>", &format!("{TOUCH_CSS}</head>"));
        self.cmd(json!({"cmd": "chrome_html", "html": html}));
        let session: Option<Session> = load_json(&self.dir.join("session.json"));
        if let Some(s) = session {
            for e in &s.tabs {
                self.add_tab(e.url.clone(), e.title.clone());
            }
            if let Some(t) = self.tabs.get(s.active) {
                let id = t.id;
                self.activate(id);
            }
        }
        match url {
            Some(u) => self.new_tab(Some(u)),
            None if self.tabs.is_empty() => self.new_tab(None),
            None if self.active == 0 => {
                let id = self.tabs[0].id;
                self.activate(id);
            }
            None => {}
        }
    }

    fn add_tab(&mut self, url: String, title: String) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        self.tabs.push(Tab {
            id,
            url,
            title,
            loading: false,
            can_back: false,
            can_forward: false,
            live: false,
            used: 0,
            threat: None,
        });
        id
    }

    fn new_tab(&mut self, url: Option<&str>) {
        let target = match url {
            Some(u) => normalize_url_with(u, &self.cfg, None),
            None => self.cfg.new_tab_target(),
        };
        let id = self.add_tab(target, "New Tab".into());
        self.activate(id);
    }

    /// Shows a tab, creating its WebView on demand, and unloads the least
    /// recently used ones beyond `max_live_tabs`.
    fn activate(&mut self, id: u64) {
        self.clock += 1;
        let clock = self.clock;
        let Some(t) = self.tab(id) else { return };
        t.used = clock;
        let load = (!t.live).then(|| t.url.clone());
        t.live = true;
        self.active = id;
        if load.is_some() {
            self.cmd(json!({"cmd": "create", "id": id}));
        }
        self.cmd(json!({"cmd": "show", "id": id}));
        if let Some(url) = load {
            self.load(id, &url);
        }
        let max = self.cfg.max_live_tabs.max(1);
        while self.cfg.memory_saver && self.tabs.iter().filter(|t| t.live).count() > max {
            let Some(old) = self
                .tabs
                .iter_mut()
                .filter(|t| t.live && t.id != id)
                .min_by_key(|t| t.used)
            else {
                break;
            };
            old.live = false;
            (old.loading, old.can_back, old.can_forward) = (false, false, false);
            let old_id = old.id;
            self.cmd(json!({"cmd": "destroy", "id": old_id}));
        }
    }

    fn close(&mut self, id: u64) {
        let Some(i) = self.tabs.iter().position(|t| t.id == id) else { return };
        let tab = self.tabs.remove(i);
        if tab.live {
            self.cmd(json!({"cmd": "destroy", "id": id}));
        }
        if self.tabs.is_empty() {
            self.new_tab(None);
        } else if self.active == id {
            let next = self.tabs[i.min(self.tabs.len() - 1)].id;
            self.activate(next);
        }
    }

    /// The warning page for `url` if the shared security rules reject it.
    fn block(&mut self, id: u64, url: &str) -> bool {
        let threat = {
            let st = self.security.lock().unwrap_or_else(|e| e.into_inner());
            security::check_url(&st, url)
        };
        let Some(threat) = threat else { return false };
        let token = security::new_token();
        let html = security::warning_html(url, &threat.reason, &self.settings.theme, &token);
        if let Some(t) = self.tab(id) {
            t.url = url.to_string();
            t.title = "Security warning".into();
            t.loading = false;
            t.threat = Some((token, url.to_string()));
        }
        self.cmd(json!({"cmd": "load_html", "id": id, "html": html}));
        true
    }

    fn load(&mut self, id: u64, url: &str) {
        if is_start_url(url) {
            let html = ntp_html(&self.bookmarks, &self.history, &self.settings.theme, &self.cfg);
            if let Some(t) = self.tab(id) {
                t.url = url.to_string();
                t.title = "New Tab".into();
                t.threat = None;
            }
            self.cmd(json!({"cmd": "load_html", "id": id, "html": html}));
        } else if is_http_url(url) && !self.block(id, url) {
            if let Some(t) = self.tab(id) {
                t.url = url.to_string();
                t.title = host_of(url);
                t.threat = None;
            }
            self.cmd(json!({"cmd": "load", "id": id, "url": url}));
        }
    }

    fn navigate(&mut self, input: &str) {
        let url = normalize_url_with(input, &self.cfg, None);
        let id = self.active;
        self.load(id, &url);
    }

    fn record_history(&mut self, url: &str, title: &str) {
        if !is_http_url(url) || self.history.first().is_some_and(|e| e.url == url) {
            return;
        }
        let title = if title.is_empty() { host_of(url) } else { title.to_string() };
        self.history.retain(|e| e.url != url);
        self.history.insert(0, Entry { url: url.into(), title, zoom: 0.0 });
        self.history.truncate(500);
        save_json(&self.dir.join("history.json"), &self.history);
    }

    fn set_theme(&mut self, mut theme: Theme) {
        theme.sanitize_theme();
        self.settings.theme = theme;
        save_json(&self.dir.join("settings.json"), &self.settings);
    }

    fn back(&mut self) {
        let id = self.active;
        self.cmd(json!({"cmd": "back", "id": id}));
    }

    /// Messages from the browser UI (`chrome.html`). Trusted.
    fn ui(&mut self, v: &Value) {
        let id = self.active;
        let num = v["id"].as_u64();
        match v["type"].as_str().unwrap_or("") {
            "navigate" | "open_url" => self.navigate(v["url"].as_str().unwrap_or("")),
            "home" => {
                let home = self.cfg.home_target();
                self.navigate(&home);
            }
            "back" => self.back(),
            "forward" => self.cmd(json!({"cmd": "forward", "id": id})),
            "reload" => self.cmd(json!({"cmd": "reload", "id": id})),
            "stop" => self.cmd(json!({"cmd": "stop", "id": id})),
            "new_tab" => self.new_tab(v["url"].as_str()),
            "close_tab" => self.close(num.unwrap_or(0)),
            "activate_tab" => self.activate(num.unwrap_or(0)),
            "panel" => {
                self.panel = v["open"]
                    .as_bool()
                    .unwrap_or(false)
                    .then(|| v["kind"].as_str().unwrap_or("").to_string());
            }
            "toggle_bookmark" => {
                if let Some((url, title)) = self.tab(id).map(|t| (t.url.clone(), t.title.clone()))
                    && is_http_url(&url)
                {
                    match self.bookmarks.iter().position(|b| b.url == url) {
                        Some(i) => {
                            self.bookmarks.remove(i);
                        }
                        None => self.bookmarks.insert(0, Entry { url, title, zoom: 0.0 }),
                    }
                    save_json(&self.dir.join("bookmarks.json"), &self.bookmarks);
                }
            }
            "theme_patch" => {
                let mut theme = self.settings.theme.clone();
                if theme.apply_patch(v["key"].as_str().unwrap_or(""), &v["value"]) {
                    self.set_theme(theme);
                }
            }
            "theme_preset" => {
                if let Some(theme) = theme::preset_by_id(v["id"].as_str().unwrap_or("")) {
                    self.set_theme(theme);
                }
            }
            "theme_reset" => self.set_theme(Theme::default()),
            "set_theme" => {
                if let Ok(theme) = serde_json::from_value::<Theme>(v["theme"].clone()) {
                    self.set_theme(theme);
                }
            }
            _ => {}
        }
    }

    /// Messages from a page. Untrusted: only the start page and the warning
    /// page of that very tab get any effect.
    fn page_ipc(&mut self, id: u64, v: &Value) {
        let Some(t) = self.tab(id) else { return };
        match v["type"].as_str().unwrap_or("") {
            "ntp_navigate" if is_start_url(&t.url) && t.threat.is_none() => {
                let url = normalize_url_with(v["url"].as_str().unwrap_or(""), &self.cfg, None);
                self.load(id, &url);
            }
            kind @ ("security_back" | "security_continue") => {
                let Some((token, blocked)) = t.threat.clone() else { return };
                if kind == "security_back" {
                    let home = self.cfg.home_target();
                    self.load(id, &home);
                } else if v["token"].as_str() == Some(&token) {
                    self.security
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .allow_once(&blocked);
                    self.load(id, &blocked);
                }
            }
            _ => {}
        }
    }

    fn event(&mut self, v: &Value) {
        let id = v["id"].as_u64().unwrap_or(0);
        let url = v["url"].as_str().unwrap_or("");
        let body = || serde_json::from_str::<Value>(v["body"].as_str().unwrap_or("")).ok();
        match v["ev"].as_str().unwrap_or("") {
            "start" => self.start(v["url"].as_str()),
            "ui" => {
                if let Some(msg) = body() {
                    self.ui(&msg);
                }
            }
            "page" => {
                if let Some(msg) = body() {
                    self.page_ipc(id, &msg);
                }
            }
            "open" => self.new_tab(Some(url)),
            "should_load" => {
                if !is_http_url(url) || self.block(id, url) {
                    self.cmd(json!({"cmd": "block"}));
                }
            }
            // `loadDataWithBaseURL` pages report data:/about: URLs: ignore them.
            "page_started" if is_http_url(url) => {
                if !self.block(id, url)
                    && let Some(t) = self.tab(id)
                {
                    t.url = url.to_string();
                    t.loading = true;
                    t.threat = None;
                }
            }
            "page_done" => {
                let mut visit = None;
                if let Some(t) = self.tab(id) {
                    t.loading = false;
                    t.can_back = v["back"].as_bool().unwrap_or(false);
                    t.can_forward = v["forward"].as_bool().unwrap_or(false);
                    if is_http_url(url) && t.threat.is_none() {
                        t.url = url.to_string();
                        visit = Some((t.url.clone(), t.title.clone()));
                    }
                }
                if let Some((url, title)) = visit {
                    self.record_history(&url, &title);
                }
            }
            "title" => {
                let title = v["title"].as_str().unwrap_or("").to_string();
                if let Some(t) = self.tab(id)
                    && is_http_url(&t.url)
                    && t.threat.is_none()
                {
                    t.title = title;
                }
            }
            // System Back: close the panel, then page back, then leave the app.
            "sys_back" if self.panel.take().is_none() => {
                let active = self.active;
                if self.tab(active).is_some_and(|t| t.can_back) {
                    self.back();
                } else {
                    self.cmd(json!({"cmd": "exit"}));
                }
            }
            _ => {}
        }
    }

    fn panel_content(&self) -> (&'static str, String) {
        match self.panel.as_deref() {
            Some("menu") => {
                let mut h = item("New tab", json!({"type": "new_tab"}));
                h.push_str(&item("Home page", json!({"type": "home"})));
                h.push_str(&item("Add / remove bookmark", json!({"type": "toggle_bookmark"})));
                for (label, kind) in [
                    ("Bookmarks", "bookmarks"),
                    ("History", "history"),
                    ("Customize appearance", "customize"),
                ] {
                    h.push_str(&format!(
                        "<div class=\"item\" data-panel=\"{kind}\"><span class=\"ti\">{label}</span></div>"
                    ));
                }
                ("Menu", h)
            }
            Some("bookmarks") => ("Bookmarks", link_list(self.bookmarks.iter())),
            Some("history") => ("History", link_list(self.history.iter().take(80))),
            Some("customize") => ("Customize", theme::customize_panel_html(&self.settings.theme)),
            _ => ("", String::new()),
        }
    }

    /// Same state shape as the desktop shell sends to `chrome.html`.
    fn state_js(&self) -> String {
        let tabs: Vec<Value> = self
            .tabs
            .iter()
            .map(|t| {
                let host = web_host(&t.url);
                let letter = monogram(&t.title, &t.url);
                let (icon_key, favicon) = if host.is_empty() {
                    (format!("l:{letter}"), String::new())
                } else {
                    (
                        format!("h:{host}"),
                        format!("https://www.google.com/s2/favicons?domain={}&sz=32", percent_encode(&host)),
                    )
                };
                json!({
                    "id": t.id, "title": t.title, "url": t.url, "loading": t.loading,
                    "frozen": !t.live, "host": host, "letter": letter,
                    "iconKey": if t.loading { "spin".into() } else { icon_key },
                    "favicon": favicon,
                })
            })
            .collect();
        let active = self.tabs.iter().find(|t| t.id == self.active);
        let address = active
            .filter(|t| !is_start_url(&t.url))
            .map(|t| t.url.clone())
            .unwrap_or_default();
        let theme = &self.settings.theme;
        let (name, preset) = theme::preset_info(theme);
        let (title, html) = self.panel_content();
        let state = json!({
            "tabs": tabs,
            "activeId": self.active,
            "nativeDecor": true,
            "addrDisplay": display_address(&address),
            "address": address,
            "loading": active.is_some_and(|t| t.loading),
            "canBack": active.is_some_and(|t| t.can_back),
            "canForward": active.is_some_and(|t| t.can_forward),
            "bookmarked": active.is_some_and(|t| self.bookmarks.iter().any(|b| b.url == t.url)),
            "theme": theme,
            "themeKey": serde_json::to_string(theme).unwrap_or_default(),
            "themeCss": theme::theme_css(theme),
            "themeName": name,
            "themePresetId": preset,
            "panelKind": self.panel,
            "panelTitle": title,
            "panelHtml": html,
            "version": env!("CARGO_PKG_VERSION"),
        });
        format!("window.__rustSetState && window.__rustSetState({state});")
    }

    fn handle(&mut self, input: &str) -> String {
        let Ok(v) = serde_json::from_str::<Value>(input) else {
            return "[]".into();
        };
        self.event(&v);
        // `should_load` with nothing to change needs no UI refresh.
        if v["ev"] != "should_load" || !self.out.is_empty() {
            let height = self.settings.theme.chrome_height();
            let full = self.panel.is_some();
            self.cmd(json!({"cmd": "chrome", "height": height, "full": full}));
            let js = self.state_js();
            self.cmd(json!({"cmd": "chrome_js", "js": js}));
            let tabs: Vec<Entry> = self
                .tabs
                .iter()
                .filter(|t| is_http_url(&t.url))
                .map(|t| Entry { url: t.url.clone(), title: t.title.clone(), zoom: 0.0 })
                .collect();
            let active = self
                .tabs
                .iter()
                .filter(|t| is_http_url(&t.url))
                .position(|t| t.id == self.active)
                .unwrap_or(0);
            let session = (!tabs.is_empty()).then_some(Session { tabs, active });
            write_session_file(&self.dir, session.as_ref());
        }
        Value::Array(std::mem::take(&mut self.out)).to_string()
    }
}

static CORE: Mutex<Option<Core>> = Mutex::new(None);

/// `io.github.kikya.browser.MainActivity.core(String dir, String event)`.
#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_kikya_browser_MainActivity_core<'a>(
    mut env: jni::JNIEnv<'a>,
    _class: jni::objects::JClass<'a>,
    dir: jni::objects::JString<'a>,
    event: jni::objects::JString<'a>,
) -> jni::sys::jstring {
    let mut read = |s: &jni::objects::JString<'a>| env.get_string(s).map(String::from).ok();
    let (Some(dir), Some(event)) = (read(&dir), read(&event)) else {
        return std::ptr::null_mut();
    };
    let mut guard = CORE.lock().unwrap_or_else(|e| e.into_inner());
    let out = guard
        .get_or_insert_with(|| Core::new(PathBuf::from(dir)))
        .handle(&event);
    env.new_string(out)
        .map(|s| s.into_raw())
        .unwrap_or(std::ptr::null_mut())
}

#[cfg(test)]
mod core_tests {
    use super::*;

    fn core(name: &str) -> Core {
        let dir = std::env::temp_dir().join(format!("kikya-core-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("config.txt"), "phishing_feed = false\nmax_live_tabs = 2\n").unwrap();
        Core::new(dir)
    }

    fn send(c: &mut Core, v: Value) -> Vec<Value> {
        serde_json::from_str(&c.handle(&v.to_string())).unwrap()
    }

    fn ui(c: &mut Core, msg: Value) -> Vec<Value> {
        send(c, json!({"ev": "ui", "body": msg.to_string()}))
    }

    fn has(out: &[Value], cmd: &str) -> bool {
        out.iter().any(|v| v["cmd"] == cmd)
    }

    #[test]
    fn tabs_unload_beyond_the_limit_and_session_restores_lazily() {
        let mut c = core("tabs");
        assert!(has(&send(&mut c, json!({"ev": "start"})), "chrome_html"));
        ui(&mut c, json!({"type": "navigate", "url": "example.com"}));
        ui(&mut c, json!({"type": "new_tab", "url": "https://example.org/"}));
        let out = ui(&mut c, json!({"type": "new_tab", "url": "https://example.net/"}));
        assert!(has(&out, "destroy"));
        let mut again = Core::new(c.dir.clone());
        let out = send(&mut again, json!({"ev": "start"}));
        assert_eq!(again.tabs.len(), 3);
        assert_eq!(out.iter().filter(|v| v["cmd"] == "create").count(), 1);
    }

    #[test]
    fn pages_cannot_drive_the_browser() {
        let mut c = core("ipc");
        send(&mut c, json!({"ev": "start"}));
        ui(&mut c, json!({"type": "navigate", "url": "https://example.com/"}));
        let id = c.active;
        for msg in [
            json!({"type": "ntp_navigate", "url": "https://evil.test/"}),
            json!({"type": "security_continue", "token": "x"}),
            json!({"type": "new_tab"}),
        ] {
            let out = send(&mut c, json!({"ev": "page", "id": id, "body": msg.to_string()}));
            assert!(!has(&out, "load") && !has(&out, "create"));
        }
    }

    #[test]
    fn lookalike_domain_is_blocked_until_confirmed_with_the_token() {
        let mut c = core("block");
        send(&mut c, json!({"ev": "start"}));
        let out = ui(&mut c, json!({"type": "navigate", "url": "https://paypal-login.example/"}));
        assert!(has(&out, "load_html") && !has(&out, "load"));
        let id = c.active;
        let token = c.tabs[0].threat.clone().unwrap().0;
        let msg = json!({"type": "security_continue", "token": token}).to_string();
        let out = send(&mut c, json!({"ev": "page", "id": id, "body": msg}));
        assert!(has(&out, "load"));
    }
}
