//! Kikya Browser core for Android. The Java shell owns the WebViews and only
//! executes commands; tabs, the whole browser UI, history, bookmarks, theme and
//! URL safety live here. Protocol: one JSON event in, a JSON array of commands out.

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
        // Android passes the app-private directory with every call.
        std::path::PathBuf::new()
    }
}
mod ui;

use config::Config;
use security::SecurityState;
use storage::{Entry, Session, Settings, load_json, save_json, write_session_file};
use theme::Theme;
use util::*;

pub(crate) const HOME_URL: &str = "kikya://home";

/// Height in dp of the bottom bars (address row and navigation row).
const BAR_HEIGHT: u32 = 108;

pub(crate) fn is_start_url(url: &str) -> bool {
    let u = url.trim().to_ascii_lowercase();
    u == HOME_URL || u == "kikya://newtab" || u == "kikya://start"
}

struct Tab {
    id: u64,
    url: String,
    title: String,
    loading: bool,
    progress: u64,
    can_back: bool,
    can_forward: bool,
    /// Has a WebView on the Java side.
    live: bool,
    used: u64,
    zoom: u64,
    /// The tab whose page opened this one with `window.open`.
    opener: Option<u64>,
    /// Token of the security warning currently shown, with the blocked URL.
    threat: Option<(String, String)>,
}

#[derive(serde::Serialize, serde::Deserialize, Clone)]
struct Download {
    id: i64,
    name: String,
    url: String,
}

/// What the UI already shows, so that only changes are sent to it.
#[derive(Default)]
struct Sent {
    state: String,
    theme: String,
    sheet: (String, String),
    full: Option<bool>,
    session: String,
}

struct Core {
    dir: PathBuf,
    cfg: Config,
    settings: Settings,
    bookmarks: Vec<Entry>,
    history: Vec<Entry>,
    downloads: Vec<Download>,
    security: Arc<Mutex<SecurityState>>,
    tabs: Vec<Tab>,
    active: u64,
    next_id: u64,
    clock: u64,
    /// Open bottom sheet.
    sheet: Option<String>,
    /// Text typed in the address bar while the suggestions are open.
    query: String,
    /// Link or image address of the long-press sheet.
    link: String,
    /// Match counter while the find bar is open.
    find: Option<String>,
    sent: Sent,
    out: Vec<Value>,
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
            downloads: load_json(&dir.join("downloads.json")),
            dir,
            cfg,
            settings,
            security,
            tabs: Vec::new(),
            active: 0,
            next_id: 1,
            clock: 0,
            sheet: None,
            query: String::new(),
            link: String::new(),
            find: None,
            sent: Sent::default(),
            out: Vec::new(),
        }
    }

    fn cmd(&mut self, v: Value) {
        self.out.push(v);
    }

    fn tab(&mut self, id: u64) -> Option<&mut Tab> {
        self.tabs.iter_mut().find(|t| t.id == id)
    }

    fn active_tab(&self) -> Option<&Tab> {
        self.tabs.iter().find(|t| t.id == self.active)
    }

    /// Also runs again when Android recreates the activity in the same process:
    /// the WebViews are gone then, but the tabs are still here.
    fn start(&mut self, url: Option<&str>) {
        self.sent = Sent::default();
        self.sheet = None;
        self.find = None;
        self.cmd(json!({"cmd": "chrome_html", "html": ui::chrome_html()}));
        if self.tabs.is_empty() {
            let session: Option<Session> = load_json(&self.dir.join("session.json"));
            if let Some(s) = session {
                for e in &s.tabs {
                    self.add_tab(e.url.clone(), e.title.clone());
                }
                self.active = self.tabs.get(s.active).map(|t| t.id).unwrap_or(0);
            }
        }
        for t in &mut self.tabs {
            t.live = false;
            t.loading = false;
        }
        match url {
            Some(u) => self.new_tab(Some(u)),
            None if self.tabs.is_empty() => self.new_tab(None),
            None => {
                let id = match self.active_tab() {
                    Some(t) => t.id,
                    None => self.tabs[0].id,
                };
                self.activate(id);
            }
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
            progress: 0,
            can_back: false,
            can_forward: false,
            live: false,
            used: 0,
            zoom: 100,
            opener: None,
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

    /// A tab for `window.open`: the engine loads it, so nothing is loaded here.
    fn popup(&mut self, opener: u64) {
        let id = self.add_tab(String::new(), "New Tab".into());
        if let Some(t) = self.tab(id) {
            t.opener = Some(opener);
            t.live = true;
        }
        self.cmd(json!({"cmd": "create", "id": id}));
        self.activate(id);
    }

    /// Shows a tab, creating its WebView on demand, and unloads the least
    /// recently used ones beyond `max_live_tabs`.
    fn activate(&mut self, id: u64) {
        self.clock += 1;
        let clock = self.clock;
        let Some(t) = self.tab(id) else { return };
        t.used = clock;
        let (load, opener, zoom) = ((!t.live).then(|| t.url.clone()), t.opener, t.zoom);
        t.live = true;
        self.active = id;
        self.find = None;
        if load.is_some() {
            self.cmd(json!({"cmd": "create", "id": id}));
        }
        self.cmd(json!({"cmd": "show", "id": id}));
        if let Some(url) = load {
            self.cmd(json!({"cmd": "zoom", "id": id, "percent": zoom}));
            self.load(id, &url);
        }
        let max = (self.cfg.max_live_tabs).max(1);
        while self.cfg.memory_saver && self.tabs.iter().filter(|t| t.live).count() > max {
            let Some(old) = self
                .tabs
                .iter_mut()
                .filter(|t| t.live && t.id != id && Some(t.id) != opener)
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
            let next = tab
                .opener
                .filter(|o| self.tabs.iter().any(|t| t.id == *o))
                .unwrap_or(self.tabs[i.min(self.tabs.len() - 1)].id);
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
            let html = ui::start_page(&self.bookmarks, &self.history, &self.settings.theme, &self.cfg);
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
        // The start page carries its own colors.
        let id = self.active;
        if self.active_tab().is_some_and(|t| is_start_url(&t.url)) {
            self.load(id, HOME_URL);
        }
    }

    fn save_config(&mut self) {
        let _ = self.cfg.write_default(&self.dir.join("config.txt"));
    }

    fn toggle_bookmark(&mut self) {
        let Some((url, title)) = self.active_tab().map(|t| (t.url.clone(), t.title.clone())) else {
            return;
        };
        if !is_http_url(&url) {
            return;
        }
        match self.bookmarks.iter().position(|b| b.url == url) {
            Some(i) => {
                self.bookmarks.remove(i);
            }
            None => self.bookmarks.insert(0, Entry { url, title, zoom: 0.0 }),
        }
        save_json(&self.dir.join("bookmarks.json"), &self.bookmarks);
    }

    fn back(&mut self) {
        let id = self.active;
        self.cmd(json!({"cmd": "back", "id": id}));
    }

    fn close_find(&mut self) {
        if self.find.take().is_some() {
            let id = self.active;
            self.cmd(json!({"cmd": "find_clear", "id": id}));
            self.cmd(json!({"cmd": "keyboard_hide"}));
        }
    }

    /// Messages from the browser UI (`mobile.html`). Trusted.
    fn ui(&mut self, v: &Value) {
        let id = self.active;
        let num = v["id"].as_u64().unwrap_or(0);
        let text = |key: &str| v[key].as_str().unwrap_or("").to_string();
        let kind = v["type"].as_str().unwrap_or("");
        // Everything except these closes the sheet it was chosen from.
        if !matches!(
            kind,
            "panel" | "edit" | "close_tab" | "theme_patch" | "theme_preset" | "theme_reset"
                | "zoom" | "set_search" | "toggle_memory_saver" | "clear_history" | "clear_data"
        ) && self.sheet.take().is_some()
        {
            self.cmd(json!({"cmd": "keyboard_hide"}));
        }
        match kind {
            "navigate" | "open_url" => self.navigate(&text("url")),
            "home" => {
                let home = self.cfg.home_target();
                self.navigate(&home);
            }
            "back" => self.back(),
            "forward" => self.cmd(json!({"cmd": "forward", "id": id})),
            "reload" => self.cmd(json!({"cmd": "reload", "id": id})),
            "stop" => self.cmd(json!({"cmd": "stop", "id": id})),
            "new_tab" => self.new_tab(v["url"].as_str()),
            "close_tab" => self.close(num),
            "activate_tab" => self.activate(num),
            "panel" => {
                self.close_find();
                self.sheet = v["open"].as_bool().unwrap_or(false).then(|| text("kind"));
                self.cmd(json!({"cmd": "keyboard_hide"}));
            }
            "edit" => {
                self.sheet = Some("suggest".into());
                self.query = text("q");
            }
            "toggle_bookmark" => self.toggle_bookmark(),
            "find_open" => self.find = Some(String::new()),
            "find" => self.cmd(json!({"cmd": "find", "id": id, "q": text("q")})),
            "find_next" => self.cmd(json!({"cmd": "find_next", "id": id, "forward": v["forward"]})),
            "find_close" => self.close_find(),
            "zoom" => {
                let step = v["step"].as_i64().unwrap_or(0);
                if let Some(t) = self.tab(id) {
                    t.zoom = match step {
                        0 => 100,
                        s => (t.zoom as i64 + s * 20).clamp(60, 240) as u64,
                    };
                    let percent = t.zoom;
                    self.cmd(json!({"cmd": "zoom", "id": id, "percent": percent}));
                }
            }
            "share" | "copy" => {
                let url = match v["url"].as_str() {
                    Some(u) => u.to_string(),
                    None => self.active_tab().map(|t| t.url.clone()).unwrap_or_default(),
                };
                if is_http_url(&url) {
                    self.cmd(json!({"cmd": kind, "url": url}));
                }
            }
            "download" => self.cmd(json!({"cmd": "download", "id": id, "url": text("url")})),
            "open_download" => self.cmd(json!({"cmd": "open_download", "download": v["download"]})),
            "show_downloads" => self.cmd(json!({"cmd": "show_downloads"})),
            "set_search" => {
                self.cfg.search_engine = text("engine");
                self.save_config();
            }
            "toggle_memory_saver" => {
                self.cfg.memory_saver = !self.cfg.memory_saver;
                self.save_config();
            }
            "clear_history" => {
                self.history.clear();
                save_json(&self.dir.join("history.json"), &self.history);
                self.cmd(json!({"cmd": "toast", "text": "History cleared"}));
            }
            "clear_data" => {
                self.cmd(json!({"cmd": "clear_data"}));
                self.cmd(json!({"cmd": "toast", "text": "Cookies and cache cleared"}));
            }
            "theme_patch" => {
                let mut theme = self.settings.theme.clone();
                if theme.apply_patch(v["key"].as_str().unwrap_or(""), &v["value"]) {
                    self.set_theme(theme);
                }
            }
            "theme_preset" => {
                if let Some(mut theme) = theme::preset_by_id(&text("id")) {
                    theme.custom_css = self.settings.theme.custom_css.clone();
                    self.set_theme(theme);
                }
            }
            "theme_reset" => self.set_theme(Theme::default()),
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
            "popup" => self.popup(id),
            "close_window" if self.tab(id).is_some_and(|t| t.opener.is_some()) => self.close(id),
            "renderer_gone" => self.close(id),
            "should_load" => {
                let scheme = url.split(':').next().unwrap_or("").to_ascii_lowercase();
                if is_http_url(url) {
                    if self.block(id, url) {
                        self.cmd(json!({"cmd": "block"}));
                    }
                } else if !matches!(scheme.as_str(), "about" | "data" | "blob") {
                    // tel:, mailto:, intent: and app links leave the browser,
                    // but only after a tap.
                    self.cmd(json!({"cmd": "block"}));
                    if v["gesture"].as_bool() == Some(true)
                        && !matches!(scheme.as_str(), "file" | "content" | "javascript" | "kikya")
                    {
                        self.cmd(json!({"cmd": "external", "url": url}));
                    }
                }
            }
            // `loadDataWithBaseURL` pages report data:/about: URLs: ignore them.
            "page_started" if is_http_url(url) => {
                if !self.block(id, url)
                    && let Some(t) = self.tab(id)
                {
                    t.url = url.to_string();
                    t.loading = true;
                    t.progress = 0;
                    t.threat = None;
                }
            }
            "progress" => {
                if let Some(t) = self.tab(id) {
                    t.progress = v["value"].as_u64().unwrap_or(0);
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
            // Single-page sites change the address without loading a page.
            "history" if is_http_url(url) => {
                if let Some(t) = self.tab(id)
                    && t.threat.is_none()
                {
                    t.url = url.to_string();
                    t.can_back = v["back"].as_bool().unwrap_or(false);
                    t.can_forward = v["forward"].as_bool().unwrap_or(false);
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
            "find_result" if id == self.active && self.find.is_some() => {
                let total = v["total"].as_u64().unwrap_or(0);
                let current = v["current"].as_u64().unwrap_or(0) + 1;
                self.find = Some(if total == 0 { "0/0".into() } else { format!("{current}/{total}") });
            }
            "longpress" if is_http_url(url) => {
                self.link = url.to_string();
                self.sheet = Some("link".into());
            }
            "download" => {
                let download = Download {
                    id: v["download"].as_i64().unwrap_or(0),
                    name: v["name"].as_str().unwrap_or("download").to_string(),
                    url: url.to_string(),
                };
                self.cmd(json!({"cmd": "toast", "text": format!("Downloading {}", download.name)}));
                self.downloads.insert(0, download);
                self.downloads.truncate(100);
                save_json(&self.dir.join("downloads.json"), &self.downloads);
            }
            // System Back: close what is open, then page back, then the popup
            // tab, then leave the app.
            "sys_back" => {
                if self.sheet.take().is_some() {
                    self.cmd(json!({"cmd": "keyboard_hide"}));
                } else if self.find.is_some() {
                    self.close_find();
                } else if self.active_tab().is_some_and(|t| t.can_back) {
                    self.back();
                } else if self.active_tab().is_some_and(|t| t.opener.is_some()) {
                    self.close(self.active);
                } else {
                    self.cmd(json!({"cmd": "exit"}));
                }
            }
            _ => {}
        }
    }

    /// Commands that bring the UI and the saved session up to date.
    fn refresh(&mut self) {
        let full = self.sheet.is_some();
        if self.sent.full != Some(full) {
            self.sent.full = Some(full);
            self.cmd(json!({"cmd": "chrome", "height": BAR_HEIGHT, "full": full}));
        }
        let mut state = ui::state(self);
        let (title, html) = ui::sheet(self);
        let kind = self.sheet.clone().unwrap_or_default();
        state["title"] = json!(title);
        // Compared without the theme and sheet content, which are added below.
        let bars = state.to_string();
        let theme = &self.settings.theme;
        let theme_key = serde_json::to_string(theme).unwrap_or_default();
        let theme_changed = self.sent.theme != theme_key;
        if theme_changed {
            state["theme"] = json!(theme);
            state["css"] = json!(theme::theme_css(theme));
            let (name, preset) = theme::preset_info(theme);
            state["themeName"] = json!(name);
            state["themePresetId"] = json!(preset);
            let surface = theme.surface.clone();
            let light = !theme::is_dark_surface(&surface);
            self.cmd(json!({"cmd": "colors", "surface": surface, "light": light}));
            self.sent.theme = theme_key;
        }
        // The customize sheet is patched in place: replacing it would drop a
        // slider in the middle of a drag.
        let same_customize = kind == "customize" && self.sent.sheet.0 == kind;
        let new_content =
            !same_customize && (self.sent.sheet.0 != kind || self.sent.sheet.1 != html);
        if new_content {
            state["html"] = json!(html);
        }
        self.sent.sheet = (kind, html);
        if theme_changed || new_content || self.sent.state != bars {
            self.cmd(json!({"cmd": "chrome_js",
                "js": format!("window.__rustSetState && window.__rustSetState({state});")}));
            self.sent.state = bars;
        }
        self.save_session();
    }

    fn save_session(&mut self) {
        let web = || self.tabs.iter().filter(|t| is_http_url(&t.url));
        let tabs: Vec<Entry> = web()
            .map(|t| Entry { url: t.url.clone(), title: t.title.clone(), zoom: 0.0 })
            .collect();
        let active = web().position(|t| t.id == self.active).unwrap_or(0);
        let session = (!tabs.is_empty()).then_some(Session { tabs, active });
        let key = serde_json::to_string(&session).unwrap_or_default();
        if self.sent.session != key {
            write_session_file(&self.dir, session.as_ref());
            self.sent.session = key;
        }
    }

    fn handle(&mut self, input: &str) -> String {
        let Ok(v) = serde_json::from_str::<Value>(input) else {
            return "[]".into();
        };
        self.event(&v);
        // A link that simply loads changes nothing yet.
        if v["ev"] != "should_load" || !self.out.is_empty() {
            self.refresh();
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
mod core_tests;
