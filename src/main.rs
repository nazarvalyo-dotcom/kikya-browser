//! chromium-rust — справжній десктопний браузер, написаний на Rust.
//!
//! Архітектура (як у Chromium, тільки компоненти інші):
//!   //chrome/browser  -> цей Rust-процес: вікно, вкладки, адресний рядок,
//!                        закладки, історія, завантаження (winit + wry)
//!   //content/render  -> production-рушій WebView2 (Blink + V8), вбудований
//!                        через wry. Тобто JavaScript, сучасні HTML/CSS,
//!                        GPU-прискорення і мережа — справжні, від Chromium.
//!   Серфінг (куки, storage, кеш) — спільний персистентний WebContext із
//!   каталогом профілю на диску, тому сесії переживають перезапуск.
//!
//! Вкладки (як у Chromium):
//!   1. Перемикання вкладок НЕ вивантажує сторінку: неактивна вкладка
//!      заморожується (`set_visible(false)` — WebView2 ставить документ у
//!      `visibilityState=hidden`, тож Blink тротлить таймери/rAF/медіа),
//!      а при поверненні розморожується на місці: скрол, форми, JS-стан
//!      і навігаційна історія зберігаються. WebView знищується ЛИШЕ при
//!      закритті вкладки.
//!   2. Після перезапуску вкладки відновлюються з session.json як ліниві
//!      (`engine = None`): вантажться лише активна, решта — на першу активацію.
//!   3. WebView2 запускається з урізаними аргументами (BROWSER_ARGS):
//!      малі кеші, без розширень/синхронізації/оновлень компонентів, Heap V8 cap.
//!   4. Стартова/нова вкладка — google.com (HOME_URL).
//!
//! Чому не Servo: Servo — реальний Rust-рушій (Stylo/WebRender/SpiderMonkey),
//! але він збирається лише через mach як цілий браузер (ports/servoshell),
//! готового embeddable Cargo-API немає, а збірка на Windows вимагає важкого
//! тулчейну. Тому рушій тут абстраговано за трейтом `BrowserEngine`:
//! WebView2-реалізація робоча зараз, Servo можна підключити туди ж пізніше.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};
use winit::{
    application::ApplicationHandler,
    event::WindowEvent,
    event_loop::{ActiveEventLoop, EventLoop, EventLoopProxy},
    window::{Window, WindowAttributes, WindowId},
};
#[cfg(windows)]
use wry::WebViewBuilderExtWindows;
use wry::{
    dpi::{LogicalPosition, LogicalSize},
    http::Request,
    NewWindowResponse, PageLoadEvent, Rect, WebContext, WebView, WebViewBuilder,
};

const CHROME_H: u32 = 92;
const CHROME_H_POPUP: u32 = 470;
const DEFAULT_W: u32 = 1300;
const DEFAULT_H: u32 = 850;
/// Головна сторінка: стартова вкладка і нові вкладки.
const HOME_URL: &str = "https://www.google.com/";
/// Аргументи WebView2 для мінімального споживання ресурсів.
/// Однакові для chrome-UI і всіх вкладок (спільний WebContext вимагає цього).
/// Перший блок --disable-features містить і стандартні wry-аргументи.
const BROWSER_ARGS: &str = "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection,Translate,MediaRouter,OptimizationHints \
--disable-domain-reliability --disable-background-networking --disable-component-update \
--disable-sync --disable-default-apps --no-first-run --disable-extensions \
--disk-cache-size=8388608 --media-cache-size=8388608 \
--js-flags=--max-old-space-size=512";

/// Додає "рам-еко" аргументи WebView2 (Windows); на інших платформах — no-op.
fn with_ram_tuned_args(builder: WebViewBuilder) -> WebViewBuilder {
    #[cfg(windows)]
    {
        builder.with_additional_browser_args(BROWSER_ARGS)
    }
    #[cfg(not(windows))]
    {
        builder
    }
}

/// Скрипт для контентних вкладок: перехоплює браузерні хоткеї у capture-фазі
/// та форвардить їх хосту через IPC. Працює разом із
/// `with_browser_accelerator_keys(false)` — інакше WebView2 ковтає Ctrl+T/W тощо.
const SHORTCUT_SCRIPT: &str = r##"(() => {
  const send = (action, extra) => {
    try {
      window.ipc.postMessage(JSON.stringify(Object.assign({type:'shortcut', action}, extra || {})));
    } catch (e) {}
  };
  document.addEventListener('keydown', (e) => {
    const ctrl = e.ctrlKey || e.metaKey;
    let action = null, extra = null;
    if (ctrl && !e.altKey) {
      const k = (e.key || '').toLowerCase();
      const m = /^Digit([1-9])$/.exec(e.code || '');
      if (k === 'l') action = 'focus_addr';
      else if (k === 't') action = 'new_tab';
      else if (k === 'r') action = 'reload';
      else if (k === 'w') action = 'close_active';
      else if (k === 'd') action = 'toggle_bookmark';
      else if (k === 'h') action = 'home';
      else if (e.key === 'Tab') action = e.shiftKey ? 'prev_tab' : 'next_tab';
      else if (m) { action = 'activate_index'; extra = {digit: parseInt(m[1], 10)}; }
    } else if (e.altKey && !ctrl) {
      if (e.key === 'ArrowLeft') action = 'back';
      else if (e.key === 'ArrowRight') action = 'forward';
    }
    if (action) {
      e.preventDefault();
      e.stopPropagation();
      e.stopImmediatePropagation();
      send(action, extra);
    }
  }, true);
})();"##;

// ===================== BrowserEngine (шар абстракції рушія) =====================

/// Мінімальний API, який оболонка вимагає від рушія сторінки.
/// Зараз реалізовано поверх wry/WebView2; сюди ж лягає майбутній Servo-бекенд.
trait BrowserEngine {
    fn load(&self, url: &str);
    fn reload(&self);
    fn stop(&self);
    fn back(&self);
    fn forward(&self);
    fn can_back(&self) -> bool;
    fn can_forward(&self) -> bool;
    fn set_bounds(&self, rect: Rect);
    fn set_visible(&self, visible: bool);
    fn focus(&self);
}

struct WryEngine(WebView);

impl BrowserEngine for WryEngine {
    fn load(&self, url: &str) {
        let _ = self.0.load_url(url);
    }
    fn reload(&self) {
        let _ = self.0.reload();
    }
    fn stop(&self) {
        let _ = self.0.evaluate_script("window.stop()");
    }
    fn back(&self) {
        let _ = self.0.go_back();
    }
    fn forward(&self) {
        let _ = self.0.go_forward();
    }
    fn can_back(&self) -> bool {
        self.0.can_go_back().unwrap_or(false)
    }
    fn can_forward(&self) -> bool {
        self.0.can_go_forward().unwrap_or(false)
    }
    fn set_bounds(&self, rect: Rect) {
        let _ = self.0.set_bounds(rect);
    }
    fn set_visible(&self, visible: bool) {
        let _ = self.0.set_visible(visible);
    }
    fn focus(&self) {
        let _ = self.0.focus();
    }
}

// ===================== Події між WebView і головним циклом =====================

#[derive(Debug)]
enum AppEvent {
    /// Повідомлення від chrome-UI (адресний рядок, кнопки, панелі).
    Ipc(String),
    /// Контентна вкладка почала навігацію на URL.
    Navigated(u64, String),
    /// Змінилася назва документа у вкладці.
    TitleChanged(u64, String),
    /// Сторінка почала/закінчила завантаження (Started=true).
    PageLoad(u64, bool),
    /// Запит на завершення застосунку (закриття останньої вкладки або вікна).
    Exit,
    /// Сторінка викликала window.open(...) — відкриваємо нову вкладку.
    NewWindow(String),
    DownloadStarted(String, String),
    DownloadCompleted(String, Option<String>, bool),
}

// ===================== Модель даних =====================

#[derive(Clone, Serialize, Deserialize, Debug)]
struct Entry {
    url: String,
    title: String,
}

#[derive(Clone, Serialize, Deserialize, Debug)]
struct DownloadItem {
    url: String,
    path: String,
    status: String, // "downloading" | "completed" | "failed"
}

/// Сесія для відновлення після перезапуску: URL/title відкритих вкладок
/// та індекс активної. Зберігається у profile/session.json.
#[derive(Clone, Serialize, Deserialize, Debug)]
struct Session {
    tabs: Vec<Entry>,
    active: usize,
}

/// Вкладка. `engine = Some(..)` — живий (заморожений, якщо неактивний) WebView:
/// сторінка не перезавантажується при перемиканні. `engine = None` — лише
/// відновлена з сесії вкладка, яку ще не відкривали в цьому запуску
/// (ліниве завантаження при першій активації).
struct Tab {
    id: u64,
    title: String,
    url: String,
    engine: Option<WryEngine>,
    loading: bool,
}

// ===================== Утиліти =====================

fn profile_dir() -> PathBuf {
    if let Ok(p) = std::env::var("CHROMIUM_RUST_PROFILE") {
        return PathBuf::from(p);
    }
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        return PathBuf::from(local).join("chromium-rust");
    }
    PathBuf::from(".").join("chromium-rust-profile")
}

fn downloads_dir() -> PathBuf {
    let dir = if let Ok(u) = std::env::var("USERPROFILE") {
        PathBuf::from(u).join("Downloads")
    } else {
        profile_dir().join("downloads")
    };
    let _ = std::fs::create_dir_all(&dir);
    dir
}

fn load_json<T: for<'de> Deserialize<'de>>(path: &Path) -> T
where
    T: Default,
{
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save_json<T: Serialize>(path: &Path, value: &T) {
    if let (Some(parent), Ok(s)) = (path.parent(), serde_json::to_string_pretty(value)) {
        let _ = std::fs::create_dir_all(parent);
        let _ = std::fs::write(path, s);
    }
}

fn percent_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Адресний рядок як у Chrome: схоже на хост — відкриваємо, інакше шукаємо.
/// Порожній ввід — головна сторінка (google.com).
fn normalize_url(input: &str) -> String {
    let s = input.trim();
    if s.is_empty() {
        return HOME_URL.into();
    }
    let lower = s.to_lowercase();
    if lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("about:")
        || lower.starts_with("file://")
    {
        return s.into();
    }
    if lower.starts_with("localhost") || lower.starts_with("127.") || lower.starts_with("[::1]") {
        return format!("http://{s}");
    }
    let first = s.split(&['/', '?', '#'][..]).next().unwrap_or("");
    if !s.contains(' ') && first.contains('.') && !first.starts_with('.') {
        return format!("https://{s}");
    }
    format!("https://html.duckduckgo.com/html/?q={}", percent_encode(s))
}

fn host_of(url: &str) -> String {
    url.trim_start_matches("https://")
        .trim_start_matches("http://")
        .split('/').next().unwrap_or(url)
        .to_string()
}

fn sanitize_file_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| if "\\/:*?\"<>|".contains(c) { '_' } else { c })
        .collect();
    let trimmed = cleaned.trim().trim_matches('.');
    if trimmed.is_empty() { "download".into() } else { trimmed.into() }
}

fn unique_download_path(dir: &Path, url: &str) -> PathBuf {
    let last = url
        .split(['?', '#'])
        .next().unwrap_or(url)
        .rsplit('/')
        .next().unwrap_or("download");
    let decoded = last.replace("%20", " ");
    let mut name = sanitize_file_name(&decoded);
    if !name.contains('.') {
        name.push_str(".bin");
    }
    let mut candidate = dir.join(&name);
    if !candidate.exists() {
        return candidate;
    }
    let (stem, ext) = match name.rsplit_once('.') {
        Some((a, b)) => (a.to_string(), format!(".{b}")),
        None => (name.clone(), String::new()),
    };
    for i in 1..1000 {
        candidate = dir.join(format!("{stem} ({i}){ext}"));
        if !candidate.exists() {
            return candidate;
        }
    }
    candidate
}

// ===================== Chrome UI (src/chrome.html, дизайн 1:1 як Chromium) =====================

const CHROME_HTML: &str = include_str!("chrome.html");

// ===================== Застосунок =====================

struct App {
    proxy: EventLoopProxy<AppEvent>,
    window: Option<Arc<Window>>,
    chrome: Option<WebView>,
    web_context: WebContext,
    tabs: Vec<Tab>,
    active_id: Option<u64>,
    next_id: u64,
    size: (u32, u32),
    popup_open: bool,
    profile: PathBuf,
    bookmarks: Vec<Entry>,
    history: Vec<Entry>,
    downloads: Vec<DownloadItem>,
    down_dir: PathBuf,
    initial_url: Option<String>,
    maximized: bool,
    initial_tabs: Vec<Entry>,
    initial_active: usize,
}

impl App {
    fn chrome_height(&self) -> u32 {
        if self.popup_open {
            CHROME_H_POPUP.min(self.size.1.saturating_sub(120).max(CHROME_H))
        } else {
            CHROME_H
        }
    }

    fn rect(x: u32, y: u32, w: u32, h: u32) -> Rect {
        Rect {
            position: LogicalPosition::new(x as i32, y as i32).into(),
            size: LogicalSize::new(w, h).into(),
        }
    }

    fn content_height(&self) -> u32 {
        self.size.1.saturating_sub(self.chrome_height()).max(10)
    }

    fn active_tab(&self) -> Option<&Tab> {
        self.tabs.iter().find(|t| Some(t.id) == self.active_id)
    }

    /// Розташування: chrome зверху, контент активної вкладки під ним.
    /// Freeze/thaw: неактивні, але живі вкладки лише приховуються
    /// (`set_visible(false)` — сторінка заморожується, стан зберігається),
    /// активна — показується знову на тому самому місці.
    fn apply_layout(&self) {
        let (w, _) = self.size;
        if let Some(chrome) = &self.chrome {
            let _ = chrome.set_bounds(Self::rect(0, 0, w, self.chrome_height()));
        }
        for tab in &self.tabs {
            if let Some(engine) = &tab.engine {
                if Some(tab.id) == self.active_id {
                    engine.set_visible(true);
                    engine.set_bounds(Self::rect(0, self.chrome_height(), w, self.content_height()));
                } else {
                    engine.set_visible(false);
                }
            }
        }
    }

    fn push_state(&self) {
        let Some(chrome) = &self.chrome else { return };
        let active = self.active_tab();
        let bookmarked = active
            .map(|t| self.bookmarks.iter().any(|b| b.url == t.url))
            .unwrap_or(false);
        let state = json!({
            "tabs": self.tabs.iter().map(|t| json!({
                "id": t.id, "title": t.title, "url": t.url,
                "loading": t.loading, "frozen": t.engine.is_none(),
            })).collect::<Vec<_>>(),
            "activeId": self.active_id,
            "maximized": self.maximized,
            "address": active.map(|t| t.url.clone()).unwrap_or_default(),
            "loading": active.map(|t| t.loading).unwrap_or(false),
            "canBack": active.and_then(|t| t.engine.as_ref()).map(|e| e.can_back()).unwrap_or(false),
            "canForward": active.and_then(|t| t.engine.as_ref()).map(|e| e.can_forward()).unwrap_or(false),
            "bookmarked": bookmarked,
            "bookmarks": self.bookmarks,
            "history": self.history.iter().take(80).collect::<Vec<_>>(),
            "downloads": self.downloads.iter().rev().take(60).collect::<Vec<_>>(),
        });
        if let Ok(js) = serde_json::to_string(&state) {
            let _ = chrome.evaluate_script(&format!("window.__rustSetState({js});"));
        }
    }

    fn save_bookmarks(&self) {
        save_json(&self.profile.join("bookmarks.json"), &self.bookmarks);
    }

    fn save_history(&self) {
        save_json(&self.profile.join("history.json"), &self.history);
    }

    /// Зберегти сесію (вкладки + активна) для відновлення після перезапуску.
    /// Порожній список вкладок = сесії немає (файл видаляється).
    fn save_session(&self) {
        let path = self.profile.join("session.json");
        if self.tabs.is_empty() {
            let _ = std::fs::remove_file(path);
            return;
        }
        let active = self
            .tabs
            .iter()
            .position(|t| Some(t.id) == self.active_id)
            .unwrap_or(0);
        let session = Session {
            tabs: self
                .tabs
                .iter()
                .map(|t| Entry { url: t.url.clone(), title: t.title.clone() })
                .collect(),
            active,
        };
        save_json(&path, &session);
    }

    /// Змонтувати WebView для вкладки (якщо ще не змонтована):
    /// завантажує збережений URL вкладки. Живі вкладки не чіпає —
    /// вони заморожуються/розморожуються через видимість.
    fn mount_tab(&mut self, id: u64) {
        let (url, chrome_h, width, content_h) = {
            let Some(tab) = self.tabs.iter().find(|t| t.id == id) else { return };
            if tab.engine.is_some() {
                return;
            }
            let u = if tab.url.is_empty() { HOME_URL.to_string() } else { tab.url.clone() };
            (u, self.chrome_height(), self.size.0, self.content_height())
        };
        let Some(window) = self.window.clone() else { return };
        let proxy = self.proxy.clone();
        let (p_nav, p_title, p_load, p_new, p_dl_start, p_dl_done) = (
            proxy.clone(), proxy.clone(), proxy.clone(), proxy.clone(), proxy.clone(), proxy.clone(),
        );
        let down_dir = self.down_dir.clone();

        let mut builder = WebViewBuilder::new_with_web_context(&mut self.web_context);
        builder = with_ram_tuned_args(builder);
        #[cfg(windows)]
        {
            // Інакше WebView2 ковтає Ctrl+T/W/R/... як браузерні акселератори,
            // і клавіші не доходять до сторінкового JS (див. SHORTCUT_SCRIPT).
            builder = builder.with_browser_accelerator_keys(false);
        }
        builder = builder
            .with_bounds(Self::rect(0, chrome_h, width, content_h))
            .with_initialization_script(SHORTCUT_SCRIPT)
            .with_navigation_handler(move |u: String| {
                let _ = p_nav.send_event(AppEvent::Navigated(id, u));
                true
            })
            .with_document_title_changed_handler(move |t: String| {
                let _ = p_title.send_event(AppEvent::TitleChanged(id, t));
            })
            .with_on_page_load_handler(move |ev: PageLoadEvent, _url: String| {
                let _ = p_load.send_event(AppEvent::PageLoad(
                    id,
                    matches!(ev, PageLoadEvent::Started),
                ));
            })
            .with_new_window_req_handler(move |u: String, _features| {
                let _ = p_new.send_event(AppEvent::NewWindow(u));
                NewWindowResponse::Deny
            })
            .with_download_started_handler(move |url: String, path: &mut PathBuf| {
                *path = unique_download_path(&down_dir, &url);
                let _ = p_dl_start.send_event(AppEvent::DownloadStarted(
                    url,
                    path.to_string_lossy().into_owned(),
                ));
                true
            })
            .with_download_completed_handler(move |url: String, path: Option<PathBuf>, ok: bool| {
                let _ = p_dl_done.send_event(AppEvent::DownloadCompleted(
                    url,
                    path.map(|p| p.to_string_lossy().into_owned()),
                    ok,
                ));
            })
            .with_url(url);
        let is_active = self.active_id == Some(id);
        match builder.build_as_child(window.as_ref()) {
            Ok(view) => {
                let engine = WryEngine(view);
                if is_active {
                    engine.set_visible(true);
                    engine.set_bounds(Self::rect(0, chrome_h, width, content_h));
                } else {
                    engine.set_visible(false);
                }
                if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) {
                    tab.engine = Some(engine);
                    tab.loading = true;
                }
            }
            Err(e) => {
                eprintln!("mount tab webview failed: {e}");
                if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) {
                    tab.loading = false;
                    tab.title = "Помилка".into();
                }
                self.push_state();
            }
        }
    }
    /// Активувати вкладку: попередня заморожується (приховується, але лишається
    /// живою — `apply_layout` ховає її WebView), цільова розморожується на місці
    /// зі збереженим станом. Ліниву відновлену з сесії монтуємо вперше.
    fn activate_tab(&mut self, id: u64) {
        if self.tabs.iter().all(|t| t.id != id) {
            return;
        }
        if self.active_id != Some(id) {
            self.active_id = Some(id);
            self.mount_tab(id);
        }
        self.apply_layout();
        if let Some(t) = self.active_tab() {
            if let Some(e) = &t.engine {
                e.focus();
            }
        }
        self.save_session();
        self.push_state();
    }

    fn create_tab(&mut self, url: Option<String>) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        let url = url.unwrap_or_else(|| HOME_URL.into());
        let title = host_of(&url);
        self.tabs.push(Tab {
            id,
            title,
            url,
            engine: None,
            loading: true,
        });
        self.active_id = Some(id);
        self.mount_tab(id);
        self.apply_layout();
        self.save_session();
        self.push_state();
        id
    }

    fn close_tab(&mut self, id: u64) {
        if self.tabs.iter().all(|t| t.id != id) {
            return;
        }
        let was_active = self.active_id == Some(id);
        let idx = self.tabs.iter().position(|t| t.id == id).unwrap();
        self.tabs.remove(idx); // єдине місце, де WebView знищується
        if self.tabs.is_empty() {
            // Закриття останньої вкладки = завершення застосунку (як у Chrome).
            self.popup_open = false;
            self.save_session();
            let _ = self.proxy.send_event(AppEvent::Exit);
            return;
        }
        if was_active {
            let next = self
                .tabs
                .get(idx)
                .or_else(|| self.tabs.last())
                .map(|t| t.id)
                .unwrap();
            self.active_id = Some(next);
            self.mount_tab(next);
        }
        self.apply_layout();
        self.save_session();
        self.push_state();
    }

    fn navigate_active(&mut self, raw: &str) {
        let url = normalize_url(raw);
        let Some(id) = self.active_id else { return };
        self.mount_tab(id);
        if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) {
            tab.loading = true;
            if let Some(engine) = &tab.engine {
                engine.load(&url);
            }
        }
        self.push_state();
    }

    fn record_history(&mut self, url: &str, title: &str) {
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            return;
        }
        if self.history.first().map(|e| e.url == url).unwrap_or(false) {
            return;
        }
        let title = if title.is_empty() {
            host_of(url)
        } else {
            title.to_string()
        };
        self.history.retain(|e| e.url != url);
        self.history.insert(0, Entry { url: url.into(), title });
        self.history.truncate(500);
        self.save_history();
    }

    fn toggle_bookmark_active(&mut self) {
        if let Some(t) = self.active_tab() {
            let url = t.url.clone();
            if url.starts_with("http") {
                if let Some(pos) = self.bookmarks.iter().position(|b| b.url == url) {
                    self.bookmarks.remove(pos);
                } else {
                    self.bookmarks.insert(
                        0,
                        Entry {
                            url,
                            title: t.title.clone(),
                        },
                    );
                }
                self.save_bookmarks();
                self.push_state();
            }
        }
    }

    /// Шорткати, надіслані зі сторінкового JS (SHORTCUT_SCRIPT), коли фокус
    /// у контентній WebView і клавіатура не доходить до chrome UI.
    fn handle_shortcut(&mut self, v: &Value) {
        match v.get("action").and_then(Value::as_str) {
            Some("focus_addr") => {
                if let Some(c) = &self.chrome {
                    let _ = c.focus();
                    let _ = c.evaluate_script(
                        "(()=>{const a=document.getElementById('addr'); if(a){a.focus(); a.select();}})();",
                    );
                }
            }
            Some("new_tab") => {
                self.create_tab(None);
            }
            Some("reload") => {
                if let Some(e) = self.active_tab().and_then(|t| t.engine.as_ref()) {
                    e.reload();
                }
            }
            Some("close_active") => {
                if let Some(id) = self.active_id {
                    self.close_tab(id);
                }
            }
            Some("next_tab") | Some("prev_tab") => {
                let forward = v.get("action").and_then(Value::as_str) == Some("next_tab");
                if !self.tabs.is_empty() {
                    let cur = self
                        .tabs
                        .iter()
                        .position(|t| Some(t.id) == self.active_id)
                        .unwrap_or(0);
                    let n = self.tabs.len();
                    let idx = if forward {
                        (cur + 1) % n
                    } else {
                        (cur + n - 1) % n
                    };
                    let id = self.tabs[idx].id;
                    self.activate_tab(id);
                }
            }
            Some("activate_index") => {
                let digit = v.get("digit").and_then(Value::as_u64).unwrap_or(1) as usize;
                if !self.tabs.is_empty() {
                    let n = self.tabs.len();
                    // Як у Chrome: Ctrl+9 — остання вкладка, Ctrl+1..8 — за номером.
                    let idx = if digit >= 9 {
                        n - 1
                    } else {
                        digit.saturating_sub(1).min(n - 1)
                    };
                    let id = self.tabs[idx].id;
                    self.activate_tab(id);
                }
            }
            Some("back") => {
                if let Some(e) = self.active_tab().and_then(|t| t.engine.as_ref()) {
                    e.back();
                }
            }
            Some("forward") => {
                if let Some(e) = self.active_tab().and_then(|t| t.engine.as_ref()) {
                    e.forward();
                }
            }
            Some("home") => self.navigate_active(HOME_URL),
            Some("toggle_bookmark") => self.toggle_bookmark_active(),
            _ => {}
        }
    }

    fn handle_ipc(&mut self, body: &str) {
        let Ok(v) = serde_json::from_str::<Value>(body) else { return };
        match v.get("type").and_then(Value::as_str) {
            Some("ready") => {
                self.apply_layout();
                self.push_state();
            }
            Some("panel") => {
                self.popup_open = v.get("open").and_then(Value::as_bool).unwrap_or(false);
                self.apply_layout();
            }
            Some("navigate") => {
                if let Some(u) = v.get("url").and_then(Value::as_str) {
                    self.navigate_active(u);
                }
            }
            Some("open_url") => {
                if let Some(u) = v.get("url").and_then(Value::as_str) {
                    self.navigate_active(u);
                }
            }
            Some("home") => self.navigate_active(HOME_URL),
            Some("open_file") => {
                #[cfg(windows)]
                if let Some(p) = v.get("path").and_then(Value::as_str) {
                    let _ = std::process::Command::new("explorer")
                        .arg(format!("/select,{p}"))
                        .spawn();
                }
            }
            Some("back") => {
                if let Some(e) = self.active_tab().and_then(|t| t.engine.as_ref()) { e.back(); }
            }
            Some("forward") => {
                if let Some(e) = self.active_tab().and_then(|t| t.engine.as_ref()) { e.forward(); }
            }
            Some("reload") => {
                if let Some(t) = self.active_tab() {
                    if let Some(e) = &t.engine { e.reload(); }
                }
            }
            Some("stop") => {
                if let Some(e) = self.active_tab().and_then(|t| t.engine.as_ref()) { e.stop(); }
                if let Some(id) = self.active_id {
                    if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) {
                        tab.loading = false;
                    }
                }
                self.push_state();
            }
            Some("new_tab") => {
                let url = v.get("url").and_then(Value::as_str).map(|s| normalize_url(s));
                self.create_tab(url);
            }
            Some("close_tab") => {
                if let Some(id) = v.get("id").and_then(Value::as_u64) {
                    self.close_tab(id);
                }
            }
            Some("activate_tab") => {
                if let Some(id) = v.get("id").and_then(Value::as_u64) {
                    self.activate_tab(id);
                }
            }
            Some("toggle_bookmark") => self.toggle_bookmark_active(),
            Some("shortcut") => self.handle_shortcut(&v),
            Some("drag_window") => {
                if let Some(w) = &self.window {
                    let _ = w.drag_window();
                }
            }
            Some("minimize") => {
                if let Some(w) = &self.window {
                    w.set_minimized(true);
                }
            }
            Some("toggle_maximize") => {
                let current = self
                    .window
                    .as_ref()
                    .map(|w| w.is_maximized())
                    .unwrap_or(self.maximized);
                let new_state = !current;
                if let Some(w) = &self.window {
                    w.set_maximized(new_state);
                }
                self.maximized = new_state;
                self.push_state();
            }
            Some("close_window") => {
                let _ = self.proxy.send_event(AppEvent::Exit);
            }
            _ => {}
        }
    }

    fn handle_download_completed(&mut self, url: &str, path: Option<String>, ok: bool) {
        let status = if ok { "completed" } else { "failed" };
        let idx = self
            .downloads
            .iter()
            .rposition(|d| path.as_deref() == Some(d.path.as_str()) && d.url == url)
            .or_else(|| {
                self.downloads
                    .iter()
                    .rposition(|d| d.url == url && d.status == "downloading")
            });
        if let Some(item) = idx.and_then(|i| self.downloads.get_mut(i)) {
            item.status = status.into();
            if let Some(p) = path {
                item.path = p;
            }
        } else {
            self.downloads.push(DownloadItem {
                url: url.into(),
                path: path.unwrap_or_default(),
                status: status.into(),
            });
        }
        self.push_state();
    }
}

// ===================== winit ApplicationHandler =====================

impl ApplicationHandler<AppEvent> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let attrs = WindowAttributes::default()
            .with_title("Kikya Browser")
            .with_inner_size(LogicalSize::new(DEFAULT_W, DEFAULT_H))
            .with_window_icon(window_icon())
            // Безрамкове вікно: кастомні caption-кнопки у вкладковій смузі (як у Chrome).
            .with_decorations(false);
        let window = Arc::new(event_loop.create_window(attrs).expect("create window"));
        self.size = {
            let s = window.inner_size().to_logical::<u32>(window.scale_factor());
            (s.width, s.height)
        };
        self.window = Some(window.clone());

        // Chrome UI: окрема WebView поверх вікна (вкладки + адресний рядок у стилі Chromium).
        let proxy = self.proxy.clone();
        let mut chrome_builder = WebViewBuilder::new_with_web_context(&mut self.web_context);
        chrome_builder = with_ram_tuned_args(chrome_builder);
        #[cfg(windows)]
        {
            // Інакше WebView2 ковтає Ctrl+L/T/... і вони не доходять до JS chrome UI.
            chrome_builder = chrome_builder.with_browser_accelerator_keys(false);
        }
        match chrome_builder
            .with_bounds(Self::rect(0, 0, self.size.0, CHROME_H))
            .with_transparent(true)
            .with_html(CHROME_HTML)
            .with_ipc_handler(move |req: Request<String>| {
                let _ = proxy.send_event(AppEvent::Ipc(req.body().clone()));
            })
            .build_as_child(window.as_ref())
        {
            Ok(chrome) => self.chrome = Some(chrome),
            Err(e) => eprintln!("create chrome webview failed: {e}"),
        }

        // Початкові вкладки: явний URL з командного рядка > відновлена сесія > домашня.
        let initial = self.initial_url.take();
        if let Some(url) = initial {
            self.create_tab(Some(url));
        } else if !self.initial_tabs.is_empty() {
            // Відновлюємо всі вкладки як ліниві (engine = None), монтуємо лише активну —
            // решта підвантажаться при першому переході на них (економія RAM).
            let saved_active = self.initial_active;
            for e in std::mem::take(&mut self.initial_tabs) {
                let id = self.next_id;
                self.next_id += 1;
                let title = if e.title.is_empty() {
                    host_of(&e.url)
                } else {
                    e.title
                };
                self.tabs.push(Tab {
                    id,
                    title,
                    url: e.url,
                    engine: None,
                    loading: false,
                });
            }
            let active_idx = saved_active.min(self.tabs.len().saturating_sub(1));
            let active_id = self.tabs[active_idx].id;
            self.active_id = Some(active_id);
            self.mount_tab(active_id);
        } else {
            self.create_tab(None);
        }
        self.apply_layout();
        self.push_state();
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _id: WindowId,
        event: WindowEvent,
    ) {
        match event {
            WindowEvent::Resized(size) => {
                let mut max_changed = false;
                if let Some(w) = &self.window {
                    let ls = size.to_logical::<u32>(w.scale_factor());
                    self.size = (ls.width, ls.height);
                    let m = w.is_maximized();
                    if m != self.maximized {
                        self.maximized = m;
                        max_changed = true;
                    }
                }
                self.apply_layout();
                if max_changed {
                    self.push_state();
                }
            }
            WindowEvent::CloseRequested => event_loop.exit(),
            _ => {}
        }
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: AppEvent) {
        match event {
            AppEvent::Ipc(body) => self.handle_ipc(&body),
            AppEvent::Navigated(id, url) => {
                let is_active = self.active_id == Some(id);
                let mut tab_title = String::new();
                if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) {
                    tab.url = url.clone();
                    tab.loading = true;
                    if tab.title.is_empty() {
                        tab.title = host_of(&url);
                    }
                    tab_title = tab.title.clone();
                }
                if is_active {
                    self.record_history(&url, &tab_title);
                    self.push_state();
                }
            }
            AppEvent::TitleChanged(id, title) => {
                let mut url = String::new();
                if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) {
                    tab.title = title.clone();
                    url = tab.url.clone();
                }
                if !url.is_empty() {
                    if let Some(h) = self.history.iter_mut().find(|e| e.url == url) {
                        h.title = title;
                    }
                }
                self.push_state();
            }
            AppEvent::PageLoad(id, started) => {
                if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) {
                    tab.loading = started;
                }
                self.push_state();
            }
            AppEvent::Exit => event_loop.exit(),
            AppEvent::NewWindow(url) => {
                self.create_tab(Some(normalize_url(&url)));
            }
            AppEvent::DownloadStarted(url, path) => {
                self.downloads.push(DownloadItem { url, path, status: "downloading".into() });
                self.push_state();
            }
            AppEvent::DownloadCompleted(url, path, ok) => {
                self.handle_download_completed(&url, path, ok);
            }
        }
    }
}

/// Іконка вікна з вбудованого PNG (assets/icon.png). На не-Windows — None.
fn window_icon() -> Option<winit::window::Icon> {
    #[cfg(windows)]
    {
        use std::io::Cursor;
        let img = image::ImageReader::new(Cursor::new(include_bytes!("../assets/icon.png")))
            .with_guessed_format()
            .ok()?
            .decode()
            .ok()?;
        let (w, h) = (img.width(), img.height());
        let rgba = img.to_rgba8().into_raw();
        winit::window::Icon::from_rgba(rgba, w, h).ok()
    }
    #[cfg(not(windows))]
    {
        None
    }
}

fn main() {
    let initial_url = std::env::args().nth(1).map(|s| normalize_url(&s));
    let profile = profile_dir();
    let _ = std::fs::create_dir_all(&profile);
    let _ = std::fs::create_dir_all(profile.join("webview2"));
    let bookmarks: Vec<Entry> = load_json(&profile.join("bookmarks.json"));
    let history: Vec<Entry> = load_json(&profile.join("history.json"));
    // Сесія попереднього запуску: вкладки відновляться ліниво (лише активна змонтується одразу).
    let session: Option<Session> = load_json(&profile.join("session.json"));
    let (initial_tabs, initial_active) = match session {
        Some(s) if !s.tabs.is_empty() => (s.tabs, s.active),
        _ => (Vec::new(), 0),
    };

    let event_loop = EventLoop::<AppEvent>::with_user_event()
        .build()
        .expect("create event loop");
    let proxy = event_loop.create_proxy();

    let mut app = App {
        proxy,
        window: None,
        chrome: None,
        // Спільний контекст = спільні куки/storage/кеш для всіх вкладок,
        // каталог на диску = персистентність між запусками.
        web_context: WebContext::new(Some(profile.join("webview2"))),
        tabs: Vec::new(),
        active_id: None,
        next_id: 1,
        size: (DEFAULT_W, DEFAULT_H),
        popup_open: false,
        profile,
        bookmarks,
        history,
        downloads: Vec::new(),
        down_dir: downloads_dir(),
        initial_url,
        maximized: false,
        initial_tabs,
        initial_active,
    };
    event_loop.run_app(&mut app).expect("run event loop");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_plain_host_uses_https() {
        assert_eq!(normalize_url("example.com"), "https://example.com");
        assert_eq!(normalize_url("  github.com/foo "), "https://github.com/foo");
    }

    #[test]
    fn normalize_keeps_scheme_and_localhost() {
        assert_eq!(normalize_url("http://192.168.1.1:8080/a"), "http://192.168.1.1:8080/a");
        assert_eq!(normalize_url("localhost:3000/dev"), "http://localhost:3000/dev");
    }

    #[test]
    fn normalize_phrase_becomes_search() {
        let u = normalize_url("rust браузер");
        assert!(u.starts_with("https://html.duckduckgo.com/html/?q="), "{u}");
    }

    #[test]
    fn normalize_empty_is_home_page() {
        assert_eq!(normalize_url(""), HOME_URL);
        assert_eq!(normalize_url("   "), HOME_URL);
    }

    #[test]
    fn download_name_sanitized_and_unique() {
        let dir = std::env::temp_dir().join("chromium-rust-test-dl");
        let _ = std::fs::create_dir_all(&dir);
        let p = unique_download_path(&dir, "https://x.test/a/rep ort.zip?dl=1");
        assert_eq!(p.file_name().unwrap().to_string_lossy(), "rep ort.zip");
    }
}
