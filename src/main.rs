//! chromium-rust — a real desktop browser written in Rust.
//!
//! Architecture (Chromium-like, different components):
//!   //chrome/browser  -> this Rust process: window, tabs, address bar,
//!                        bookmarks, history, downloads (winit + wry)
//!   //content/render  -> production web engine, embedded via wry:
//!                        WebView2 (Blink + V8) on Windows, WebKitGTK on
//!                        Linux, WKWebView on macOS. JavaScript, modern
//!                        HTML/CSS, GPU acceleration and networking — real.
//!   Browsing (cookies, storage, cache) — a shared persistent WebContext with
//!   a profile directory on disk, so sessions survive restarts.
//!
//! Tabs (as in Chromium):
//!   1. Switching tabs does NOT unload the page: an inactive tab
//!      stays "visible" to the engine but is moved offscreen
//!      (bounds at -10000,-10000). Hiding it with `set_visible(false)`
//!      would put the document into `visibilityState=hidden`, which
//!      throttles timers/rAF and suspends media (background music stops);
//!      offscreen-visible keeps audio/timers running like a Chrome
//!      background tab. State is preserved in place: scroll, forms,
//!      JS state and navigation history survive switching. The WebView
//!      is destroyed ONLY on tab close.
//!   2. After restart tabs are restored from session.json as lazy
//!      (`engine = None`): only the active one loads, the rest on first activation.
//!   3. WebView2 runs with trimmed arguments (BROWSER_ARGS):
//!      small caches, no extensions/sync/component updates, V8 heap cap.
//!   4. Startup/new tab — google.com (HOME_URL).
//!
//! Why not Servo: Servo is a real Rust engine (Stylo/WebRender/SpiderMonkey),
//! but it builds only via mach as a whole browser (ports/servoshell),
//! there is no ready embeddable Cargo API, and building on Windows needs a heavy
//! toolchain. So the engine is abstracted behind the `BrowserEngine` trait:
//! the wry implementation works now (WebView2/WebKitGTK/WKWebView);
//! Servo can be plugged in there later.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    cell::RefCell,
    rc::Rc,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use winit::{
    application::ApplicationHandler,
    event::WindowEvent,
    event_loop::{ActiveEventLoop, EventLoop, EventLoopProxy},
    window::{Window, WindowAttributes, WindowId},
};
#[cfg(windows)]
use wry::{WebViewBuilderExtWindows, WebViewExtWindows};
#[cfg(target_os = "linux")]
use wry::{WebViewBuilderExtUnix, WebViewExtUnix};
// wry's GTK backend embeds webviews into X11 child windows only, so on Linux
// we pin both winit and GDK to X11 (XWayland is present on Wayland desktops).
#[cfg(target_os = "linux")]
use winit::platform::x11::{EventLoopBuilderExtX11, WindowAttributesExtX11};
use wry::{
    dpi::{LogicalPosition, LogicalSize},
    http::Request,
    NewWindowResponse, PageLoadEvent, Rect, WebContext, WebView, WebViewBuilder,
};

const CHROME_H: u32 = 96;
const CHROME_H_POPUP: u32 = 560; /* panel popup overlays below the 96px toolbar */
const CHROME_H_FIND: u32 = 144;
const DEFAULT_W: u32 = 1300;
const DEFAULT_H: u32 = 850;
/// Home page: "Home" button (Ctrl+H / Home).
const HOME_URL: &str = "https://www.google.com/";
/// Marker for the internal new tab page (NTP).
/// Tab.url stores this marker; on mount it is replaced with
/// a `data:text/html` URL containing the NTP HTML.
const NTP_URL: &str = "kikya://newtab";
/// Page zoom steps (as in Chrome).
const ZOOM_STEPS: [f32; 17] = [
    0.25, 0.33, 0.5, 0.67, 0.75, 0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0, 4.0, 5.0,
];
/// WebView2 arguments for minimal resource usage.
/// Same for chrome UI and all tabs (shared WebContext requires it).
/// First --disable-features block also contains standard wry arguments.
const BROWSER_ARGS: &str = "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection,Translate,MediaRouter,OptimizationHints \
--disable-domain-reliability --disable-background-networking --disable-component-update \
--disable-breakpad --disable-field-trial-config \
--disable-sync --disable-default-apps --no-first-run --disable-extensions \
--disk-cache-size=8388608 --media-cache-size=8388608 \
--renderer-process-limit=2 --no-pings \
--disable-device-discovery-notifications --disable-print-preview --disable-speech-api \
--disable-hang-monitor --disable-client-side-phishing-detection \
--js-flags=--max-old-space-size=512";
/// Perimeter inset (px): WebViews are shrunk by this on every side so an
/// 8px frame of the top-level window stays clickable for native resizing.
const FRAME_INSET: u32 = 8;
/// How many tab renderers stay alive at once (the active tab plus the most
/// recently used background tabs). Older background tabs are *discarded* —
/// their WebView is destroyed but title/URL/zoom are kept, and the page is
/// reloaded from its URL when the tab is activated again (Chrome-style
/// discarding; tabs are never closed behind the user's back).
const MAX_LIVE_TABS: usize = 4;
/// Sanitizes a language code for --lang / navigator override (en, uk, zh-CN…).
fn sanitize_lang(lang: &str) -> String {
    lang.trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .take(16)
        .collect()
}
/// JS that makes navigator.language(s) report the chosen site language.
fn lang_init_script(lang: &str) -> String {
    let lang = sanitize_lang(lang);
    if lang.is_empty() {
        return String::new();
    }
    format!(
        "Object.defineProperty(navigator,'language',{{get:()=>{lang:?},configurable:true}});\
         Object.defineProperty(navigator,'languages',{{get:()=>[{lang:?}],configurable:true}});"
    )
}
/// Regular Chrome User-Agent: Google blocks embedded WebViews
/// («This browser or app may not be secure»). With a standard UA,
/// Sign in with Google works like in real Chrome. The platform token
/// matches the host OS so sites serve the right builds/downloads.
#[cfg(windows)]
const CHROME_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
#[cfg(target_os = "linux")]
const CHROME_UA: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
#[cfg(target_os = "macos")]
const CHROME_UA: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
const CHROME_UA: &str = "Mozilla/5.0 AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
/// Built-in updater: latest release of this repo on GitHub.
const RELEASES_LATEST_URL: &str =
    "https://api.github.com/repos/nazarvalyo-dotcom/kikya-browser/releases/latest";
const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Adds RAM-saving WebView2 arguments (Windows) plus the site language
/// (--lang drives Accept-Language; takes full effect next launch, since all
/// WebViews share one WebContext and must agree on browser args).
/// No-op on other platforms.
fn with_ram_tuned_args<'a>(builder: WebViewBuilder<'a>, lang: &str) -> WebViewBuilder<'a> {
    #[cfg(windows)]
    {
        let lang = sanitize_lang(lang);
        if lang.is_empty() {
            builder.with_additional_browser_args(BROWSER_ARGS)
        } else {
            builder.with_additional_browser_args(format!("{BROWSER_ARGS} --lang={lang}"))
        }
    }
    #[cfg(not(windows))]
    {
        builder
    }
}

/// Script for content tabs: intercepts browser hotkeys in capture phase
/// and forwards them to the host via IPC. Works together with
/// `with_browser_accelerator_keys(false)` — otherwise WebView2 swallows Ctrl+T/W etc.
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
      else if (k === 't' && e.shiftKey) action = 'reopen_closed';
      else if (k === 't') action = 'new_tab';
      else if (k === 'f') action = 'find';
      else if (k === '=' || k === '+') action = 'zoom_in';
      else if (k === '-') action = 'zoom_out';
      else if (k === '0') action = 'zoom_reset';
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
  // Find in page: window.find + approximate match counter.
  window.__kikyaFind = function(q, dir) {
    if (!q) {
      try { window.getSelection().removeAllRanges(); } catch (e) {}
      try { window.ipc.postMessage(JSON.stringify({type:'find_result', count:0})); } catch (e) {}
      return false;
    }
    var ok = window.find(q, dir < 0, false, true, false, false, false);
    var count = 0;
    try {
      var t = document.body ? document.body.innerText : '';
      if (t && q) count = t.split(q).length - 1;
    } catch (e) {}
    try { window.ipc.postMessage(JSON.stringify({type:'find_result', count: count})); } catch (e) {}
    return ok;
  };
  // Ctrl + mouse wheel — page zoom (as in Chrome).
  document.addEventListener('wheel', (e) => {
    if (e.ctrlKey || e.metaKey) {
      e.preventDefault();
      send(e.deltaY < 0 ? 'zoom_in' : 'zoom_out');
    }
  }, { passive: false, capture: true });
})();"##;

// ===================== BrowserEngine (engine abstraction layer) =====================

/// Minimal API the shell requires from the page engine.
/// Currently implemented on wry/WebView2; a future Servo backend fits here.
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
    fn set_zoom(&self, scale: f32);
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
    fn set_zoom(&self, scale: f32) {
        let _ = self.0.zoom(scale as f64);
    }
}

// ===================== Events between WebView and main loop =====================

#[derive(Debug)]
enum AppEvent {
    /// Message from chrome UI (address bar, buttons, panels).
    Ipc(String),
    /// Message from page JS of a specific tab (shortcuts, NTP).
    PageIpc(u64, String),
    /// Content tab started navigating to a URL.
    Navigated(u64, String),
    /// Document title changed in a tab.
    TitleChanged(u64, String),
    /// Page started/finished loading (Started=true).
    PageLoad(u64, bool),
    /// Request to quit the app (last tab or window closed).
    Exit,
    /// Page called window.open(...) — open a new tab.
    NewWindow(String),
    /// Popup placeholder created inside the new-window handler
    /// (the tab id is allocated there, before the WebView exists,
    /// so early nav/title events already find the tab).
    PopupOpened(u64, String),
    /// Popup WebView built and stashed in `App::popup_pending`.
    PopupReady(u64),
    /// Popup WebView build failed — drop the placeholder tab.
    PopupFailed(u64),
    DownloadStarted(String, String),
    DownloadCompleted(String, Option<String>, bool),
    /// Update check done: newer version (tag without 'v', installer URL).
    UpdateFound(String, String),
    /// Update check done: up to date.
    UpdateNone,
    /// Update check/download failed (network etc.).
    UpdateFailed,
    /// Installer downloaded to this path: launch it and exit (files unlock).
    UpdateReady(PathBuf),
    /// Coalesced state push is due (sent by a timer thread ~16 ms after
    /// the first `push_state` in a burst).
    FlushState,
    /// Debounced disk saves are due (sent by a timer thread ~250 ms after
    /// the first save request in a burst).
    FlushSaves,
}

// ===================== Data model =====================

#[derive(Clone, Serialize, Deserialize, Debug)]
struct Entry {
    url: String,
    title: String,
    /// Tab zoom (session/closed tabs only); 0 = unset.
    #[serde(default)]
    zoom: f32,
}

#[derive(Clone, Serialize, Deserialize, Debug)]
struct DownloadItem {
    url: String,
    path: String,
    status: String, // "downloading" | "completed" | "failed"
    /// File size in bytes (filled in on completion).
    #[serde(default)]
    size: u64,
    /// Completion/start time, seconds since the Unix epoch.
    #[serde(default)]
    time: u64,
}

/// Session for restore after restart: URL/title of open tabs
/// and active index. Stored in profile/session.json.
#[derive(Clone, Serialize, Deserialize, Debug)]
struct Session {
    tabs: Vec<Entry>,
    active: usize,
}

/// Tab. `engine = Some(..)` — live WebView (kept "visible" offscreen
/// while inactive, so media/timers keep running): page is not reloaded
/// on switch. `engine = None` — not mounted in this run: either a
/// session-restored tab not opened yet, or a tab discarded by the LRU
/// limiter (reloaded from its URL on activation).
struct Tab {
    id: u64,
    title: String,
    url: String,
    engine: Option<WryEngine>,
    loading: bool,
    zoom: f32,
    /// Last (visible, x, y, w, h) sent to the engine — layout skips no-op calls.
    last_bounds: Option<(bool, i32, i32, u32, u32)>,
    /// Last create/activate/navigate moment — drives LRU renderer discarding.
    last_used: Instant,
}

/// Persisted preferences (profile/settings.json).
#[derive(Clone, Serialize, Deserialize, Debug, Default)]
struct Settings {
    /// Site language code ("" = system default).
    #[serde(default)]
    lang: String,
    /// Appearance / customization (0.4.0). Missing in old files = Midnight defaults.
    #[serde(default)]
    theme: Theme,
}

/// User appearance settings (Menu → Customize appearance). The default is the
/// "Midnight" preset. Sent to the chrome UI as part of the state JSON and
/// applied there via CSS variables; persisted in settings.json.
#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
struct Theme {
    /// "dark" | "light"
    #[serde(default = "theme_scheme_dark")]
    scheme: String,
    /// Primary accent colour, "#rrggbb".
    #[serde(default = "theme_accent")]
    accent: String,
    /// Secondary (gradient) accent colour, "#rrggbb".
    #[serde(default = "theme_accent2")]
    accent2: String,
    /// Base background surface colour, "#rrggbb".
    #[serde(default = "theme_surface")]
    surface: String,
    /// Glass panel opacity, 5..=100 (%).
    #[serde(default = "theme_glass_alpha")]
    glass_alpha: u32,
    /// Glass backdrop blur radius, 0..=40 (px).
    #[serde(default = "theme_glass_blur")]
    glass_blur: u32,
    /// Window/panel corner radius, 0..=40 (px).
    #[serde(default = "theme_radius")]
    radius: u32,
    /// Tab corner radius, 0..=24 (px).
    #[serde(default = "theme_tab_radius")]
    tab_radius: u32,
    /// "compact" | "normal" | "spacious"
    #[serde(default = "theme_density")]
    density: String,
    /// "rounded" | "pill" | "flat"
    #[serde(default = "theme_tab_style")]
    tab_style: String,
    /// UI font family (whitelist in sanitize).
    #[serde(default = "theme_font_family")]
    font_family: String,
    /// UI font size, 11..=18 (px).
    #[serde(default = "theme_font_size")]
    font_size: u32,
    /// "full" | "reduced" | "off"
    #[serde(default = "theme_anim")]
    anim: String,
    #[serde(default = "theme_true")]
    show_home: bool,
    #[serde(default = "theme_true")]
    show_bookmarks: bool,
    /// User CSS injected into the chrome UI (advanced), capped in sanitize.
    #[serde(default)]
    custom_css: String,
}

fn theme_scheme_dark() -> String { "dark".to_string() }
fn theme_accent() -> String { "#a8c7fa".to_string() }
fn theme_accent2() -> String { "#4285f4".to_string() }
fn theme_surface() -> String { "#131314".to_string() }
fn theme_glass_alpha() -> u32 { 78 }
fn theme_glass_blur() -> u32 { 18 }
fn theme_radius() -> u32 { 22 }
fn theme_tab_radius() -> u32 { 16 }
fn theme_density() -> String { "normal".to_string() }
fn theme_tab_style() -> String { "rounded".to_string() }
fn theme_font_family() -> String {
    #[cfg(windows)]
    {
        "Segoe UI".to_string()
    }
    #[cfg(target_os = "linux")]
    {
        "Cantarell".to_string()
    }
    #[cfg(target_os = "macos")]
    {
        "SF Pro Text".to_string()
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    {
        "system-ui".to_string()
    }
}
fn theme_font_size() -> u32 { 14 }
fn theme_anim() -> String { "full".to_string() }
fn theme_true() -> bool { true }

impl Default for Theme {
    fn default() -> Self {
        Theme {
            scheme: theme_scheme_dark(),
            accent: theme_accent(),
            accent2: theme_accent2(),
            surface: theme_surface(),
            glass_alpha: theme_glass_alpha(),
            glass_blur: theme_glass_blur(),
            radius: theme_radius(),
            tab_radius: theme_tab_radius(),
            density: theme_density(),
            tab_style: theme_tab_style(),
            font_family: theme_font_family(),
            font_size: theme_font_size(),
            anim: theme_anim(),
            show_home: true,
            show_bookmarks: true,
            custom_css: String::new(),
        }
    }
}

impl Theme {
    /// Clamp numbers, whitelist enums/fonts, validate hex colours (falling
    /// back to the Midnight value), cap the custom CSS size. Runs on every
    /// value coming from the UI or disk so a corrupt settings.json can never
    /// produce broken styles.
    fn sanitize_theme(&mut self) {
        fn hex_ok(s: &str) -> bool {
            s.len() == 7
                && s.starts_with('#')
                && s[1..].chars().all(|c| c.is_ascii_hexdigit())
        }
        if !matches!(self.scheme.as_str(), "dark" | "light") {
            self.scheme = theme_scheme_dark();
        }
        if !hex_ok(&self.accent) { self.accent = theme_accent(); }
        if !hex_ok(&self.accent2) { self.accent2 = theme_accent2(); }
        if !hex_ok(&self.surface) { self.surface = theme_surface(); }
        self.glass_alpha = self.glass_alpha.clamp(5, 100);
        self.glass_blur = self.glass_blur.min(40);
        self.radius = self.radius.min(40);
        self.tab_radius = self.tab_radius.min(24);
        if !matches!(self.density.as_str(), "compact" | "normal" | "spacious") {
            self.density = theme_density();
        }
        if !matches!(self.tab_style.as_str(), "rounded" | "pill" | "flat") {
            self.tab_style = theme_tab_style();
        }
        if !matches!(
            self.font_family.as_str(),
            "Segoe UI" | "Arial" | "Verdana" | "Georgia" | "Tahoma" | "Consolas" | "Cantarell"
                | "Ubuntu" | "Noto Sans" | "DejaVu Sans" | "SF Pro Text" | "system-ui"
        ) {
            self.font_family = theme_font_family();
        }
        self.font_size = self.font_size.clamp(11, 18);
        if !matches!(self.anim.as_str(), "full" | "reduced" | "off") {
            self.anim = theme_anim();
        }
        if self.custom_css.len() > 20_000 {
            let mut end = 20_000;
            while end > 0 && !self.custom_css.is_char_boundary(end) {
                end -= 1;
            }
            self.custom_css.truncate(end);
        }
    }
}

// ===================== Utilities =====================

fn profile_dir() -> PathBuf {
    if let Ok(p) = std::env::var("CHROMIUM_RUST_PROFILE") {
        return PathBuf::from(p);
    }
    #[cfg(windows)]
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        return PathBuf::from(local).join("chromium-rust");
    }
    #[cfg(target_os = "linux")]
    {
        // XDG Base Directory: $XDG_DATA_HOME/kikya-browser, else ~/.local/share/…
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
    PathBuf::from(".").join("chromium-rust-profile")
}

fn downloads_dir() -> PathBuf {
    #[cfg(windows)]
    let dir = if let Ok(u) = std::env::var("USERPROFILE") {
        PathBuf::from(u).join("Downloads")
    } else {
        profile_dir().join("downloads")
    };
    #[cfg(target_os = "linux")]
    let dir = {
        // $XDG_DOWNLOAD_DIR, else ~/Downloads if that folder exists.
        let xdg = std::env::var("XDG_DOWNLOAD_DIR").ok().filter(|s| !s.is_empty());
        let home_dl = std::env::var("HOME").ok().map(|h| PathBuf::from(h).join("Downloads"));
        match xdg {
            Some(x) => PathBuf::from(x),
            None => match home_dl {
                Some(d) if d.is_dir() => d,
                _ => profile_dir().join("downloads"),
            },
        }
    };
    #[cfg(not(any(windows, target_os = "linux")))]
    let dir = if let Ok(h) = std::env::var("HOME") {
        PathBuf::from(h).join("Downloads")
    } else {
        profile_dir().join("downloads")
    };
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// Opens a file (revealing it in the file manager when `reveal`) or a
/// folder with the OS default handler: Explorer / xdg-open / Finder open.
fn open_path_in_file_manager(path: &str, reveal: bool) {
    #[cfg(windows)]
    {
        let arg = if reveal {
            format!("/select,{path}")
        } else {
            path.to_string()
        };
        let _ = std::process::Command::new("explorer").arg(arg).spawn();
    }
    #[cfg(target_os = "linux")]
    {
        // xdg-open on the file opens it with its default app; on the parent
        // folder it reveals it in the file manager (works everywhere).
        let target = if reveal {
            std::path::Path::new(path)
                .parent()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.to_string())
        } else {
            path.to_string()
        };
        let _ = std::process::Command::new("xdg-open").arg(&target).spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let mut cmd = std::process::Command::new("open");
        if reveal {
            cmd.arg("-R");
        }
        cmd.arg(path);
        let _ = cmd.spawn();
    }
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    {
        let _ = (path, reveal);
    }
}

/// Subdirectory under the profile holding the WebKitGTK/WebView2 storage.
/// Windows keeps the historical "webview2" name so existing profiles
/// (cookies, logins) keep working after the update.
const WEB_DATA_SUBDIR: &str = if cfg!(windows) {
    "webview2"
} else if cfg!(target_os = "macos") {
    "wkwebview"
} else {
    "webkitgtk"
};

fn load_json<T>(path: &Path) -> T
where
    T: for<'de> Deserialize<'de> + Default,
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

/// Strict percent-encode for `data:` URLs (space as %20, not '+').
fn percent_encode_data(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Internal new tab page (NTP): search + quick access + history.
/// Rendered as a `data:` URL; navigation via PageIpc `ntp_navigate`.
fn ntp_html(bookmarks: &[Entry], history: &[Entry]) -> String {
    let tile = |url: &str, title: &str| -> String {
        let host = host_of(url);
        let letter: String = title
            .chars()
            .find(|c| c.is_alphanumeric())
            .map(|c| c.to_uppercase().collect())
            .unwrap_or_else(|| "?".into());
        let fav = if url.starts_with("http") {
            format!(
                "<img src=\"https://www.google.com/s2/favicons?domain={}&sz=64\" alt=\"\" onerror=\"this.outerHTML='<span class=\\\"favletter\\\">{} </span>'\">",
                percent_encode(&host),
                html_escape(&letter)
            )
        } else {
            format!("<span class=\"favletter\">{}</span>", html_escape(&letter))
        };
        format!(
            "<div class=\"tile\" data-url=\"{}\">{}<span class=\"tt\">{}</span></div>",
            html_escape(url),
            fav,
            html_escape(title)
        )
    };
    let mut tiles = String::new();
    for b in bookmarks.iter().take(12) {
        tiles.push_str(&tile(&b.url, &b.title));
    }
    if tiles.is_empty() {
        for h in history.iter().take(12) {
            tiles.push_str(&tile(&h.url, &h.title));
        }
    }
    format!(
        r##"<!doctype html><html lang="en"><head><meta charset="utf-8"><title>New Tab</title>
<style>
:root{{color-scheme:dark;--primary:#a8c7fa;--surface:#131314;--container:rgba(30,31,34,.82);--container-high:#282a2d;--on-surface:#e3e3e3;--ease:cubic-bezier(.2,0,0,1)}}
*{{box-sizing:border-box}}body{{margin:0;font-family:Roboto,"Segoe UI Variable Text","Segoe UI",system-ui,sans-serif;color:var(--on-surface);min-height:100vh;display:flex;flex-direction:column;align-items:center;padding:9vh 24px 40px;background:radial-gradient(900px 520px at 18% -8%,rgba(0,74,119,.55),transparent 60%),radial-gradient(900px 560px at 88% 108%,rgba(84,55,102,.45),transparent 60%),var(--surface)}}
.logo{{font-size:44px;font-weight:500;letter-spacing:-.5px;margin:0 0 28px;animation:fadeUp .45s var(--ease) both}}.logo b{{color:var(--primary);font-weight:500}}
form{{width:min(640px,92vw);animation:fadeUp .45s .05s var(--ease) both}}input{{width:100%;height:56px;border-radius:28px;border:none;background:var(--container);backdrop-filter:blur(18px) saturate(1.4);-webkit-backdrop-filter:blur(18px) saturate(1.4);color:var(--on-surface);font-size:16px;padding:0 26px;outline:none;box-shadow:inset 0 0 0 1px rgba(255,255,255,.08),0 4px 16px rgba(0,0,0,.35);transition:box-shadow .25s var(--ease),background .25s var(--ease)}}
input:focus{{background:var(--container-high);box-shadow:inset 0 0 0 2px var(--primary),0 6px 20px rgba(0,0,0,.45)}}
.tiles{{display:flex;flex-wrap:wrap;gap:14px;justify-content:center;margin-top:44px;max-width:760px}}
.tile{{width:112px;padding:18px 10px 14px;background:var(--container);backdrop-filter:blur(14px) saturate(1.3);-webkit-backdrop-filter:blur(14px) saturate(1.3);border-radius:16px;text-align:center;cursor:pointer;transition:transform .25s var(--ease),background .25s var(--ease);animation:fadeUp .4s var(--ease) both}}
.tile:hover{{background:var(--container-high);transform:translateY(-3px)}}.tile:active{{transform:translateY(-1px) scale(.97)}}.tile img,.favletter{{width:40px;height:40px;border-radius:50%;background:#333537}}
.tile img{{object-fit:contain;padding:8px}}.favletter{{display:inline-flex;align-items:center;justify-content:center;font-size:18px;color:var(--primary)}}
.tt{{display:block;margin-top:10px;font-size:12px;white-space:nowrap;overflow:hidden;text-overflow:ellipsis}}
@keyframes fadeUp{{from{{opacity:0;transform:translateY(8px)}}to{{opacity:1;transform:none}}}}
@media (prefers-reduced-motion:reduce){{*{{animation:none!important;transition:none!important}}}}
</style></head><body>
<h1 class="logo">Kikya <b>Browser</b></h1>
<form id="f"><input id="q" placeholder="Search or enter URL" autocomplete="off" autofocus></form>
<div class="tiles">{tiles}</div>
<script>
function send(o){{ try{{ window.ipc.postMessage(JSON.stringify(o)); }}catch(e){{}} }}
document.getElementById('f').addEventListener('submit', function(e){{ e.preventDefault(); send({{type:'ntp_navigate', url: document.getElementById('q').value}}); }});
document.querySelectorAll('.tile').forEach(function(t){{ t.addEventListener('click', function(){{ send({{type:'ntp_navigate', url: t.dataset.url}}); }}); }});
</script></body></html>"##
    )
}

/// Address bar like Chrome: looks like a host — open it, otherwise search.
/// Empty input — home page (google.com).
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
    format!("https://www.google.com/search?q={}", percent_encode(s))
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

/// Seconds since the Unix epoch (0 if the clock is before it).
fn now_epoch() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Percent-decode a URL path segment (%XX sequences; '+' stays literal).
fn percent_decode(s: &str) -> String {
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

fn unique_download_path(dir: &Path, url: &str) -> PathBuf {
    let last = url
        .split(['?', '#'])
        .next().unwrap_or(url)
        .rsplit('/')
        .next()
        .unwrap_or("download");
    let decoded = percent_decode(last);
    let name = sanitize_file_name(&decoded);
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

// ===================== Built-in updater (GitHub releases) =====================

/// "1.2.3" vs "1.10.0" numeric dotted compare; leading 'v' ignored.
fn version_cmp(a: &str, b: &str) -> std::cmp::Ordering {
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
fn check_latest_release() -> Result<Option<(String, String)>, ()> {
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
    // Pick the asset for this platform: Windows prefers the Setup installer,
    // Linux prefers an AppImage (self-contained, launched in place), then
    // the portable tarball. Other platforms fall back to any asset name.
    #[cfg(windows)]
    let prefer = |n: &str| n.contains("setup") || n.ends_with(".exe");
    #[cfg(target_os = "linux")]
    let prefer = |n: &str| {
        n.ends_with(".appimage") || n.ends_with(".tar.gz") || n.ends_with(".deb") || n.ends_with(".rpm")
    };
    #[cfg(not(any(windows, target_os = "linux")))]
    let prefer = |n: &str| !n.is_empty();
    let pick = assets
        .iter()
        .filter(|a| {
            a.get("name")
                .and_then(Value::as_str)
                .is_some_and(|n| prefer(&n.to_ascii_lowercase()))
        })
        .filter_map(url_of)
        .next()
        .or_else(|| assets.iter().filter_map(url_of).next())
        .ok_or(())?;
    Ok(Some((version, pick.to_string())))
}

fn download_installer(url: &str, dest: &Path) -> bool {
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

fn spawn_update_check(proxy: EventLoopProxy<AppEvent>) {
    std::thread::spawn(move || {
        let ev = match check_latest_release() {
            Ok(Some((version, url))) => AppEvent::UpdateFound(version, url),
            Ok(None) => AppEvent::UpdateNone,
            Err(()) => AppEvent::UpdateFailed,
        };
        let _ = proxy.send_event(ev);
    });
}

// ===================== Chrome UI (src/chrome.html, 1:1 Chromium-like design) =====================

const CHROME_HTML: &str = include_str!("chrome.html");

// ===================== Popup (window.open) support =====================

/// Builds a real WebView inside wry's new-window handler so the engine can
/// hand it to the page as the popup (`NewWindowResponse::Create`). This is
/// what makes the common OAuth / `window.open('about:blank')` + redirect
/// pattern work: the opener keeps a live handle (`window.opener`, and the
/// later `popup.location = target` navigation lands in this WebView)
/// instead of a denied popup whose target gets lost.
///
/// wry dispatches the handler on the message loop precisely so building a
/// WebView inside it is safe. The built WebView is stashed in `pending`
/// (it is not `Send`, so it cannot ride the event proxy) and picked up by
/// the App on `AppEvent::PopupReady`, which attaches it to the placeholder
/// tab created from `AppEvent::PopupOpened`.
#[derive(Clone)]
struct PopupFactory {
    proxy: EventLoopProxy<AppEvent>,
    window: Arc<Window>,
    pending: Rc<RefCell<Vec<(u64, WebView)>>>,
    next_id: Arc<AtomicU64>,
    init_script: String,
    lang: String,
    down_dir: PathBuf,
}

impl PopupFactory {
    fn handle_new_window(
        &self,
        url: String,
        features: wry::NewWindowFeatures,
    ) -> NewWindowResponse {
        // Windows (WebView2) and Linux (WebKitGTK) can adopt a WebView we
        // build here. macOS expects a raw WKWebView and wry only exposes
        // its own subclass, so there we keep the old deny + new-tab path.
        #[cfg(any(windows, target_os = "linux"))]
        {
            let id = self.next_id.fetch_add(1, Ordering::Relaxed);
            // Register the placeholder tab BEFORE building: nav/title
            // events from the popup can fire during build, and queued
            // events keep send order, so they will find their tab.
            let _ = self.proxy.send_event(AppEvent::PopupOpened(id, url.clone()));

            let mut builder = WebViewBuilder::new();
            #[cfg(windows)]
            {
                // The created WebView must share the opener's environment
                // (same WebView2 profile/cookies/storage).
                builder = builder.with_environment(features.opener.environment.clone());
            }
            #[cfg(target_os = "linux")]
            {
                // The created WebView must be related to the opener
                // (shared WebKit process/data store).
                builder = builder.with_related_view(features.opener.webview.clone());
            }
            builder = with_ram_tuned_args(builder, &self.lang);
            #[cfg(windows)]
            {
                builder = builder.with_browser_accelerator_keys(false);
            }

            // Approximate bounds; `apply_layout` corrects them on PopupReady.
            let scale = self.window.scale_factor();
            let sz = self.window.inner_size().to_logical::<u32>(scale);
            let inset: u32 = if cfg!(windows) { FRAME_INSET } else { 0 };
            let w = sz.width.saturating_sub(inset * 2).max(10);
            let h = sz
                .height
                .saturating_sub(inset + CHROME_H + inset)
                .max(10);

            let (p_nav, p_title, p_load, p_ipc) = (
                self.proxy.clone(),
                self.proxy.clone(),
                self.proxy.clone(),
                self.proxy.clone(),
            );
            let down_dir = self.down_dir.clone();
            let (p_dl_start, p_dl_done) = (self.proxy.clone(), self.proxy.clone());
            let factory = self.clone();
            builder = builder
                .with_bounds(Rect {
                    position: LogicalPosition::new(inset as i32, (inset + CHROME_H) as i32)
                        .into(),
                    size: LogicalSize::new(w, h).into(),
                })
                .with_user_agent(CHROME_UA)
                .with_initialization_script(self.init_script.clone())
                .with_ipc_handler(move |req: Request<String>| {
                    let _ = p_ipc.send_event(AppEvent::PageIpc(id, req.body().clone()));
                })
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
                .with_new_window_req_handler(move |u: String, f| factory.handle_new_window(u, f))
                .with_download_started_handler(move |url: String, path: &mut PathBuf| {
                    *path = unique_download_path(&down_dir, &url);
                    let _ = p_dl_start.send_event(AppEvent::DownloadStarted(
                        url,
                        path.to_string_lossy().into_owned(),
                    ));
                    true
                })
                .with_download_completed_handler(
                    move |url: String, path: Option<PathBuf>, ok: bool| {
                        let _ = p_dl_done.send_event(AppEvent::DownloadCompleted(
                            url,
                            path.map(|p| p.to_string_lossy().into_owned()),
                            ok,
                        ));
                    },
                )
                .with_url(url.clone());
            match builder.build_as_child(self.window.as_ref()) {
                Ok(view) => {
                    #[cfg(windows)]
                    let core = view.webview();
                    #[cfg(target_os = "linux")]
                    let core = WebViewExtUnix::webview(&view);
                    // Keep the wry WebView alive in `pending` (and later in
                    // the tab): dropping it might tear down the controller
                    // the engine just adopted.
                    self.pending.borrow_mut().push((id, view));
                    let _ = self.proxy.send_event(AppEvent::PopupReady(id));
                    return NewWindowResponse::Create { webview: core };
                }
                Err(e) => {
                    eprintln!("popup webview build failed: {e}");
                    let _ = self.proxy.send_event(AppEvent::PopupFailed(id));
                }
            }
        }
        // Fallback (unsupported platform or build failure): open a plain
        // tab — but never for about:* URLs, a blank popup target has no
        // meaningful tab to show.
        if !url.starts_with("about:") {
            let _ = self.proxy.send_event(AppEvent::NewWindow(url));
        }
        NewWindowResponse::Deny
    }
}

// ===================== Application =====================

struct App {
    proxy: EventLoopProxy<AppEvent>,
    window: Option<Arc<Window>>,
    chrome: Option<WebView>,
    web_context: WebContext,
    tabs: Vec<Tab>,
    active_id: Option<u64>,
    /// Shared with popup factories (new-window handlers run on the main
    /// loop but allocate ids themselves, before the App sees the popup).
    next_id: Arc<AtomicU64>,
    /// Popup WebViews waiting to be attached to their placeholder tabs.
    /// `Rc` is fine: wry handlers run on the main loop, and `WebView`
    /// is not `Send` so it cannot travel through the event proxy.
    popup_pending: Rc<RefCell<Vec<(u64, WebView)>>>,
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
    closed_tabs: Vec<Entry>,
    find_open: bool,
    update_version: Option<String>,
    update_url: Option<String>,
    update_state: String,
    /// Chosen site language ("" = system). Persisted in settings.json.
    lang: String,
    /// Language at startup (the one passed via --lang); differs after a switch.
    startup_lang: String,
    /// Appearance / customization (Menu → Customize appearance).
    theme: Theme,
    /// Last chrome WebView rect — layout skips no-op set_bounds calls.
    last_chrome_rect: Option<(u32, u32, u32, u32)>,
    /// A coalesced `push_state` flush is already scheduled.
    state_pending: bool,
    /// A debounced save flush is already scheduled.
    saves_pending: bool,
    dirty_bookmarks: bool,
    dirty_history: bool,
    dirty_settings: bool,
    dirty_session: bool,
}

impl App {
    /// Height of the permanent chrome strip (tabs + toolbar, +find bar).
    /// Content WebViews are laid out below this and NEVER move when a popup
    /// panel opens — the panel is a transparent overlay on top of the page.
    fn chrome_base_height(&self) -> u32 {
        if self.find_open {
            CHROME_H_FIND.min(self.size.1.saturating_sub(120).max(CHROME_H))
        } else {
            CHROME_H
        }
    }

    /// Chrome WebView *viewport* height: expanded while a popup panel is
    /// open so the panel can overlay the page area (the WebView is
    /// transparent there except for the top strip + panel itself).
    fn chrome_height(&self) -> u32 {
        if self.popup_open {
            CHROME_H_POPUP.min(self.size.1.saturating_sub(120).max(CHROME_H))
        } else {
            self.chrome_base_height()
        }
    }

    fn rect(x: u32, y: u32, w: u32, h: u32) -> Rect {
        Rect {
            position: LogicalPosition::new(x as i32, y as i32).into(),
            size: LogicalSize::new(w, h).into(),
        }
    }

    fn content_height(&self) -> u32 {
        self.size.1.saturating_sub(self.chrome_base_height()).max(10)
    }

    fn active_tab(&self) -> Option<&Tab> {
        self.tabs.iter().find(|t| Some(t.id) == self.active_id)
    }

    /// Perimeter frame width: all WebViews inset by this on every side
    /// (0 when maximized) so the top-level window keeps an 8px grabbable
    /// edge for native resizing + acrylic blur shows through.
    /// Windows-only: Linux/macOS use the WM's decorations and resize border.
    fn frame_inset(&self) -> u32 {
        if self.maximized || !cfg!(windows) {
            0
        } else {
            FRAME_INSET
        }
    }

    /// Layout: chrome on top, active tab content below it.
    /// Inactive but live tabs stay launched ("visible" to the engine)
    /// with bounds parked offscreen — `set_visible(false)` would report
    /// `visibilityState=hidden`, suspending media/timers (background
    /// music stops). Offscreen-visible keeps them running like Chrome
    /// background tabs while the parent window clips them out of sight.
    /// Optimization: bounds are only sent when they changed.
    fn apply_layout(&mut self) {
        let (w, h) = self.size;
        let inset = self.frame_inset();
        let inner_w = w.saturating_sub(inset * 2).max(10);
        let chrome_h = self.chrome_height();
        let chrome_rect = (inset, inset, inner_w, chrome_h);
        if self.last_chrome_rect != Some(chrome_rect) {
            self.last_chrome_rect = Some(chrome_rect);
            if let Some(chrome) = &self.chrome {
                let _ = chrome.set_bounds(Self::rect(
                    chrome_rect.0,
                    chrome_rect.1,
                    chrome_rect.2,
                    chrome_rect.3,
                ));
            }
        }
        /* Content always sits below the BASE chrome strip: opening a popup
           panel must not push/shrink the page (panel overlays the page). */
        let base_h = self.chrome_base_height();
        let content_y = inset + base_h;
        let content_h = h
            .saturating_sub(content_y + inset)
            .max(10);
        #[cfg(windows)]
        if self.popup_open {
            /* Content WebViews are created after the chrome WebView and may
               cover it in the overlap region — raise chrome to the top of
               the sibling z-order so the popup panel is clickable.      */
            if let Some(chrome) = &self.chrome {
                let hwnd = chrome.hwnd();
                unsafe {
                    let _ = SetWindowPos(
                        hwnd.0,
                        /* HWND_TOP == 0 (NULL). -1 would be HWND_TOPMOST,
                           which is a no-op/failure for CHILD windows — that
                           silently left chrome below the content WebViews,
                           so popup panels were drawn but covered. */
                        std::ptr::null_mut(),
                        0, 0, 0, 0,
                        0x0001 | 0x0002, /* SWP_NOSIZE | SWP_NOMOVE */
                    );
                }
            }
        }
        #[cfg(target_os = "linux")]
        if self.popup_open {
            /* Same overlap problem as on Windows, X11 flavour: every
               wry WebView lives in its own X11 child window under the
               toplevel, and siblings stack in creation order — chrome
               was created first (bottom), so the content WebViews cover
               the expanded panel area. Raise chrome's container window
               (wry wraps the X window in a GtkWindow; follow the webview
               widget up to its toplevel) above its siblings. */
            if let Some(chrome) = &self.chrome {
                use gtk::prelude::WidgetExt;
                if let Some(top) = chrome.webview().toplevel() {
                    if let Some(win) = top.window() {
                        win.raise();
                    }
                }
            }
        }
        let active_id = self.active_id;
        for tab in &mut self.tabs {
            let Some(engine) = &tab.engine else { continue };
            let visible = Some(tab.id) == active_id;
            // Inactive tabs stay "visible" but offscreen (-10000,-10000):
            // set_visible(false) would suspend the page (media stops,
            // timers throttle). The parent window clips the child HWND /
            // X window at negative coords out of sight. Size tracks the
            // active tab so returning needs no resize relayout flash.
            let want = if visible {
                (true, inset as i32, content_y as i32, inner_w, content_h)
            } else {
                (true, -10000, -10000, inner_w, content_h)
            };
            if tab.last_bounds == Some(want) {
                continue;
            }
            engine.set_visible(true);
            if visible {
                engine.set_bounds(Self::rect(inset, content_y, inner_w, content_h));
            } else {
                engine.set_bounds(Rect {
                    position: LogicalPosition::new(-10000, -10000).into(),
                    size: LogicalSize::new(inner_w, content_h).into(),
                });
            }
            tab.last_bounds = Some(want);
        }
    }

    /// Schedule a state push ~one frame later. Bursts of events (navigation
    /// + title + load + downloads all firing together) collapse into a
    ///   single full-state JSON build + script evaluation instead of many.
    fn push_state(&mut self) {
        if self.state_pending {
            return;
        }
        self.state_pending = true;
        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(16));
            let _ = proxy.send_event(AppEvent::FlushState);
        });
    }

    fn push_state_now(&self) {
        let Some(chrome) = &self.chrome else { return };
        let active = self.active_tab();
        let bookmarked = active
            .map(|t| self.bookmarks.iter().any(|b| b.url == t.url))
            .unwrap_or(false);
        let state = json!({
            "tabs": self.tabs.iter().map(|t| json!({
                "id": t.id, "title": t.title, "url": t.url,
                // Frozen (dimmed in UI) = not yet mounted after a restart
                // OR a live tab parked offscreen in the background.
                "loading": t.loading,
                "frozen": t.engine.is_none() || Some(t.id) != self.active_id,
            })).collect::<Vec<_>>(),
            "activeId": self.active_id,
            "maximized": self.maximized,
            "address": active
                .map(|t| {
                    if t.url == NTP_URL || t.url.starts_with("data:") {
                        String::new()
                    } else {
                        t.url.clone()
                    }
                })
                .unwrap_or_default(),
            "loading": active.map(|t| t.loading).unwrap_or(false),
            "canBack": active.and_then(|t| t.engine.as_ref()).map(|e| e.can_back()).unwrap_or(false),
            "canForward": active.and_then(|t| t.engine.as_ref()).map(|e| e.can_forward()).unwrap_or(false),
            "bookmarked": bookmarked,
            "zoom": active.map(|t| t.zoom).unwrap_or(1.0),
            "bookmarks": self.bookmarks,
            "history": self.history.iter().take(80).collect::<Vec<_>>(),
            "downloads": self.downloads.iter().rev().take(60).collect::<Vec<_>>(),
            "findOpen": self.find_open,
            "updateVersion": self.update_version,
            "updateState": self.update_state,
            "lang": self.lang,
            "langRestart": self.lang != self.startup_lang,
            "theme": self.theme,
        });
        if let Ok(js) = serde_json::to_string(&state) {
            let _ = chrome.evaluate_script(&format!("window.__rustSetState({js});"));
        }
    }

    /// Debounced saves: mark dirty and schedule one flush ~250 ms later.
    /// Rapid-fire navigation/history/session churn no longer hits the disk
    /// synchronously on the event-loop thread.
    fn schedule_saves(&mut self) {
        if self.saves_pending {
            return;
        }
        self.saves_pending = true;
        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(250));
            let _ = proxy.send_event(AppEvent::FlushSaves);
        });
    }

    fn save_bookmarks(&mut self) {
        self.dirty_bookmarks = true;
        self.schedule_saves();
    }

    fn save_history(&mut self) {
        self.dirty_history = true;
        self.schedule_saves();
    }

    fn save_settings(&mut self) {
        self.dirty_settings = true;
        self.schedule_saves();
    }

    /// Write everything dirty right now (used by the debounced flush and
    /// synchronously on every exit path so nothing is lost on quit).
    fn flush_saves_now(&mut self) {
        self.saves_pending = false;
        if self.dirty_bookmarks {
            self.dirty_bookmarks = false;
            save_json(&self.profile.join("bookmarks.json"), &self.bookmarks);
        }
        if self.dirty_history {
            self.dirty_history = false;
            save_json(&self.profile.join("history.json"), &self.history);
        }
        if self.dirty_settings {
            self.dirty_settings = false;
            save_json(
                &self.profile.join("settings.json"),
                &Settings {
                    lang: self.lang.clone(),
                    theme: self.theme.clone(),
                },
            );
        }
        if self.dirty_session {
            self.dirty_session = false;
            self.write_session();
        }
    }

    /// Switch site language: persist, override navigator.language(s) live on
    /// mounted engines and reload the active tab so server negotiation
    /// (Accept-Language via --lang) also updates. Full --lang effect next launch.
    fn set_language(&mut self, raw: &str) {
        let lang = sanitize_lang(raw);
        if lang == self.lang {
            return;
        }
        self.lang = lang.clone();
        self.save_settings();
        let script = lang_init_script(&lang);
        if !script.is_empty() {
            for tab in &self.tabs {
                if let Some(engine) = &tab.engine {
                    let _ = engine.0.evaluate_script(&script);
                }
            }
        }
        if let Some(id) = self.active_id
            && let Some(t) = self.tabs.iter().find(|t| t.id == id)
                && let Some(e) = &t.engine {
                    e.reload();
                }
        self.push_state();
    }

    /// Apply a new appearance theme from the Customize panel: sanitize,
    /// persist, push to chrome UI and re-apply the native bits (window
    /// corner radius + frame brush colour) that CSS cannot reach.
    fn set_theme(&mut self, raw: &str) {
        let Ok(mut theme) = serde_json::from_str::<Theme>(raw) else {
            return;
        };
        theme.sanitize_theme();
        if theme == self.theme {
            return;
        }
        let radius_changed = theme.radius != self.theme.radius;
        let surface_changed = theme.surface != self.theme.surface;
        self.theme = theme;
        self.save_settings();
        if let Some(w) = &self.window {
            if surface_changed {
                apply_frame_brush(w.as_ref(), &self.theme.surface);
            }
            if radius_changed {
                apply_rounded_corners(w.as_ref(), self.theme.radius);
            }
        }
        self.push_state();
    }

    /// Move a tab to a new index (drag & drop reorder on the tab strip).
    fn move_tab(&mut self, id: u64, index: usize) {
        let Some(from) = self.tabs.iter().position(|t| t.id == id) else {
            return;
        };
        let to = index.min(self.tabs.len().saturating_sub(1));
        if from == to {
            return;
        }
        let tab = self.tabs.remove(from);
        self.tabs.insert(to, tab);
        self.save_session();
        self.push_state();
    }

    /// Tear a tab off into a separate window: spawn this exe with its URL
    /// (main() opens argv[1]) and close our copy. Last tab: open a fresh
    /// Google tab first so the app doesn't quit.
    fn detach_tab(&mut self, id: u64) {
        let Some(tab) = self.tabs.iter().find(|t| t.id == id) else {
            return;
        };
        let url = if tab.url.is_empty() || tab.url == NTP_URL {
            HOME_URL.to_string()
        } else {
            tab.url.clone()
        };
        if self.tabs.len() <= 1 {
            self.create_tab(None);
        }
        if let Ok(exe) = std::env::current_exe() {
            let _ = std::process::Command::new(exe).arg(&url).spawn();
        }
        // Re-activate a neighbour first if needed by close_tab's logic.
        self.close_tab(id);
    }

    /// Save session (tabs + active) for restore after restart.
    /// Empty tab list = no session (file deleted).
    fn save_session(&mut self) {
        self.dirty_session = true;
        self.schedule_saves();
    }

    fn write_session(&self) {
        let path = self.profile.join("session.json");
        // NTP tabs are not saved: a new tab is created automatically after restart.
        let saved: Vec<&Tab> = self
            .tabs
            .iter()
            .filter(|t| t.url != NTP_URL && !t.url.starts_with("data:"))
            .collect();
        if saved.is_empty() {
            let _ = std::fs::remove_file(path);
            return;
        }
        let active = saved
            .iter()
            .position(|t| Some(t.id) == self.active_id)
            .unwrap_or(0);
        let session = Session {
            tabs: saved
                .iter()
                .map(|t| Entry { url: t.url.clone(), title: t.title.clone(), zoom: t.zoom })
                .collect(),
            active,
        };
        save_json(&path, &session);
    }

    /// Mount WebView for a tab (if not mounted yet):
    /// loads the tab's saved URL. Live tabs untouched — inactive ones
    /// stay "visible" offscreen (see apply_layout).
    fn mount_tab(&mut self, id: u64) {
        let (url, chrome_h, width, content_h) = {
            let Some(tab) = self.tabs.iter().find(|t| t.id == id) else { return };
            if tab.engine.is_some() {
                return;
            }
            let u = if tab.url == NTP_URL {
                let html = ntp_html(&self.bookmarks, &self.history);
                format!("data:text/html;charset=utf-8,{}", percent_encode_data(&html))
            } else if tab.url.is_empty() {
                HOME_URL.to_string()
            } else {
                tab.url.clone()
            };
            (u, self.chrome_base_height(), self.size.0, self.content_height())
        };
        let Some(window) = self.window.clone() else { return };
        let proxy = self.proxy.clone();
        let (p_nav, p_title, p_load, p_dl_start, p_dl_done, p_ipc) = (
            proxy.clone(), proxy.clone(), proxy.clone(), proxy.clone(), proxy.clone(), proxy.clone(),
        );
        let down_dir = self.down_dir.clone();

        let lang = self.lang.clone();
        let init_script = {
            let extra = lang_init_script(&lang);
            if extra.is_empty() {
                SHORTCUT_SCRIPT.to_string()
            } else {
                format!("{SHORTCUT_SCRIPT}\n{extra}")
            }
        };
        let inset = self.frame_inset();
        // Factory for window.open popups: builds a real WebView inside
        // wry's new-window handler so the opener keeps a live popup
        // handle (window.opener / location redirect) instead of a
        // denied popup. See PopupFactory.
        let popup_factory = PopupFactory {
            proxy: proxy.clone(),
            window: window.clone(),
            pending: self.popup_pending.clone(),
            next_id: self.next_id.clone(),
            init_script: init_script.clone(),
            lang: lang.clone(),
            down_dir: down_dir.clone(),
        };
        let mut builder = WebViewBuilder::new_with_web_context(&mut self.web_context);
        builder = with_ram_tuned_args(builder, &lang);
        #[cfg(windows)]
        {
            // Otherwise WebView2 swallows Ctrl+T/W/R/... as browser accelerators,
            // and keys never reach page JS (see SHORTCUT_SCRIPT).
            builder = builder.with_browser_accelerator_keys(false);
        }
        builder = builder
            .with_bounds(Self::rect(
                inset,
                inset + chrome_h,
                width.saturating_sub(inset * 2),
                content_h,
            ))
            // Standard Chrome UA: Google blocks embedded WebViews
            // («This browser or app may not be secure») — Sign in with Google
            // only works with a regular browser User-Agent.
            .with_user_agent(CHROME_UA)
            .with_initialization_script(init_script)
            .with_ipc_handler(move |req: Request<String>| {
                let _ = p_ipc.send_event(AppEvent::PageIpc(id, req.body().clone()));
            })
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
            .with_new_window_req_handler({
                let factory = popup_factory.clone();
                move |u: String, features| factory.handle_new_window(u, features)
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
                let z = self.tabs.iter().find(|t| t.id == id).map(|t| t.zoom).unwrap_or(1.0);
                if z != 1.0 { engine.set_zoom(z); }
                if is_active {
                    engine.set_visible(true);
                    engine.set_bounds(Self::rect(
                        inset,
                        inset + chrome_h,
                        width.saturating_sub(inset * 2),
                        content_h,
                    ));
                } else {
                    // Inactive: keep "visible" but parked offscreen so the
                    // page is not suspended (see apply_layout). Setting the
                    // bounds now just avoids a flash over the page;
                    // apply_layout re-sets them right after.
                    engine.set_visible(true);
                    engine.set_bounds(Rect {
                        position: LogicalPosition::new(-10000, -10000).into(),
                        size: LogicalSize::new(width.saturating_sub(inset * 2).max(10), content_h).into(),
                    });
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
                    tab.title = "Error".into();
                }
                self.push_state();
            }
        }
    }
    fn touch_tab(&mut self, id: u64) {
        if let Some(t) = self.tabs.iter_mut().find(|t| t.id == id) {
            t.last_used = Instant::now();
        }
    }

    /// Chrome-style discarding, gentle version: while more than
    /// `MAX_LIVE_TABS` renderers are alive, unload the least recently used
    /// background tab's engine (never the active one, never a loading one).
    /// The tab itself — title, URL, zoom — stays in the tab strip; it just
    /// reloads from its URL when activated again. This is what keeps RAM
    /// bounded with many tabs open, without closing anything.
    fn enforce_live_limit(&mut self) {
        loop {
            let live = self.tabs.iter().filter(|t| t.engine.is_some()).count();
            if live <= MAX_LIVE_TABS {
                return;
            }
            let victim = self
                .tabs
                .iter()
                .filter(|t| {
                    t.engine.is_some() && Some(t.id) != self.active_id && !t.loading
                })
                .min_by_key(|t| t.last_used)
                .map(|t| t.id);
            let Some(victim) = victim else { return };
            if let Some(t) = self.tabs.iter_mut().find(|t| t.id == victim) {
                t.engine = None;
                t.last_bounds = None;
            }
        }
    }

    /// Activate tab: previous one freezes (hidden but stays
    /// alive — `apply_layout` hides its WebView), target thaws in place
    /// with preserved state. Mount a lazy session-restored tab first time.
    fn activate_tab(&mut self, id: u64) {
        if self.tabs.iter().all(|t| t.id != id) {
            return;
        }
        if self.active_id != Some(id) {
            self.active_id = Some(id);
            self.mount_tab(id);
            // Find bar is tied to the page — hide it on another tab.
            if self.find_open {
                self.find_open = false;
                if let Some(c) = &self.chrome {
                    let _ = c.evaluate_script("window.__rustHideFind && window.__rustHideFind();");
                }
            }
        }
        self.apply_layout();
        if let Some(t) = self.active_tab()
            && let Some(e) = &t.engine {
                e.focus();
            }
        self.touch_tab(id);
        self.enforce_live_limit();
        self.save_session();
        self.push_state();
    }

    fn create_tab(&mut self, url: Option<String>) -> u64 {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let url = url.unwrap_or_else(|| HOME_URL.into());
        let title = if url == NTP_URL {
            "New Tab".to_string()
        } else {
            host_of(&url)
        };
        self.tabs.push(Tab {
            id,
            title,
            url,
            engine: None,
            loading: true,
            zoom: 1.0,
            last_bounds: None,
            last_used: Instant::now(),
        });
        self.active_id = Some(id);
        self.mount_tab(id);
        self.apply_layout();
        self.enforce_live_limit();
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
        // Closed-tab stack for Ctrl+Shift+T (skip NTP/empty).
        if let Some(t) = self.tabs.get(idx)
            && !t.url.is_empty() && t.url != NTP_URL && t.url.starts_with("http") {
                self.closed_tabs.push(Entry {
                    url: t.url.clone(),
                    title: t.title.clone(),
                    zoom: t.zoom,
                });
                if self.closed_tabs.len() > 25 {
                    self.closed_tabs.remove(0);
                }
            }
        self.tabs.remove(idx); // only place where the WebView is destroyed
        if self.tabs.is_empty() {
            // Closing the last tab = quit the app (as in Chrome).
            self.popup_open = false;
            self.save_session();
            self.flush_saves_now();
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
            self.touch_tab(next);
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
            tab.last_used = Instant::now();
            tab.loading = true;
            if tab.url == NTP_URL || tab.title.is_empty() {
                tab.title = host_of(&url);
            }
            tab.url = url.clone();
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
        self.history.insert(0, Entry { url: url.into(), title, zoom: 0.0 });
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
                            zoom: 0.0,
                        },
                    );
                }
                self.save_bookmarks();
                self.push_state();
            }
        }
    }


    fn set_active_zoom(&mut self, zoom: f32) {
        let zoom = zoom.clamp(0.25, 5.0);
        if let Some(t) = self.tabs.iter_mut().find(|t| Some(t.id) == self.active_id) {
            t.zoom = zoom;
            if let Some(e) = &t.engine { e.set_zoom(zoom); }
        }
        self.push_state();
    }
    fn zoom_active(&mut self, dir: f32) {
        let cur = self.active_tab().map(|t| t.zoom).unwrap_or(1.0);
        // Steps as in Chrome: 80/90/100/110/125/150/175/200/250/300/400/500
        let steps = &ZOOM_STEPS;
        let next = if dir > 0.0 {
            steps.iter().find(|&&v| v > cur + 0.001).copied().unwrap_or(5.0)
        } else {
            steps.iter().rev().find(|&&v| v < cur - 0.001).copied().unwrap_or(0.25)
        };
        self.set_active_zoom(next.min(5.0));
    }
    fn open_find(&mut self) {
        self.find_open = true;
        self.apply_layout();
        self.push_state();
        if let Some(c) = &self.chrome {
            let _ = c.evaluate_script("window.__rustShowFind && window.__rustShowFind();");
        }
    }
    fn close_find(&mut self) {
        self.find_open = false;
        if let Some(e) = self.active_tab().and_then(|t| t.engine.as_ref()) {
            let _ = e.0.evaluate_script("window.__kikyaFind && window.__kikyaFind('',1);");
        }
        self.apply_layout();
        self.push_state();
        if let Some(c) = &self.chrome {
            let _ = c.evaluate_script("window.__rustHideFind && window.__rustHideFind();");
        }
    }
    fn run_find(&mut self, q: &str, dir: i32) {
        if let Some(e) = self.active_tab().and_then(|t| t.engine.as_ref())
            && let Ok(qj) = serde_json::to_string(q) {
                let _ = e.0.evaluate_script(&format!("window.__kikyaFind && window.__kikyaFind({qj},{dir});"));
            }
    }
    fn reopen_closed(&mut self) {
        if let Some(e) = self.closed_tabs.pop() {
            let id = self.create_tab(Some(e.url.clone()));
            if e.zoom > 0.0 && (e.zoom - 1.0).abs() > 0.001 {
                if let Some(t) = self.tabs.iter_mut().find(|t| t.id == id) {
                    t.zoom = e.zoom;
                    if let Some(en) = &t.engine { en.set_zoom(e.zoom); }
                }
                self.push_state();
            }
        }
    }
    fn handle_page_ipc(&mut self, id: u64, body: &str) {
        let Ok(v) = serde_json::from_str::<Value>(body) else { return };
        match v.get("type").and_then(Value::as_str) {
            Some("shortcut") => self.handle_shortcut(&v),
            Some("zoom_in") => self.zoom_active(1.0),
            Some("zoom_out") => self.zoom_active(-1.0),
            Some("zoom_reset") => self.set_active_zoom(1.0),
            Some("set_zoom") => { if let Some(z)=v.get("zoom").and_then(Value::as_f64) { self.set_active_zoom(z as f32); } }
            Some("reopen_closed") => self.reopen_closed(),
            Some("find_open") => self.open_find(),
            Some("find_close") => self.close_find(),
            Some("find_query") => {
                let q = v.get("q").and_then(Value::as_str).unwrap_or("");
                let dir = v.get("dir").and_then(Value::as_i64).unwrap_or(1);
                self.run_find(q, if dir < 0 { -1 } else { 1 });
            }
            Some("find_result") => {
                let count = v.get("count").and_then(Value::as_u64).unwrap_or(0);
                if let Some(c) = &self.chrome {
                    let _ = c.evaluate_script(&format!("window.__rustFindResult && window.__rustFindResult({count});"));
                }
            }
            Some("ntp_navigate") => {
                if let Some(u) = v.get("url").and_then(Value::as_str) {
                    if self.active_id != Some(id) { self.activate_tab(id); }
                    self.navigate_active(u);
                }
            }
            _ => {}
        }
    }
    /// Shortcuts sent from page JS (SHORTCUT_SCRIPT) when focus
    /// is in the content WebView and keyboard does not reach chrome UI.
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
                    // As in Chrome: Ctrl+9 — last tab, Ctrl+1..8 — by number.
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
            Some("zoom_in") => self.zoom_active(1.0),
            Some("zoom_out") => self.zoom_active(-1.0),
            Some("zoom_reset") => self.set_active_zoom(1.0),
            Some("find") => self.open_find(),
            Some("reopen_closed") => self.reopen_closed(),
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
                if let Some(p) = v.get("path").and_then(Value::as_str) {
                    open_path_in_file_manager(p, true);
                }
            }
            Some("open_downloads_folder") => {
                let dir = self.down_dir.to_string_lossy().into_owned();
                open_path_in_file_manager(&dir, false);
            }
            Some("back") => {
                if let Some(e) = self.active_tab().and_then(|t| t.engine.as_ref()) { e.back(); }
            }
            Some("forward") => {
                if let Some(e) = self.active_tab().and_then(|t| t.engine.as_ref()) { e.forward(); }
            }
            Some("reload") => {
                if let Some(t) = self.active_tab()
                    && let Some(e) = &t.engine { e.reload(); }
            }
            Some("stop") => {
                if let Some(e) = self.active_tab().and_then(|t| t.engine.as_ref()) { e.stop(); }
                if let Some(id) = self.active_id
                    && let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) {
                        tab.loading = false;
                    }
                self.push_state();
            }
            Some("new_tab") => {
                let url = v.get("url").and_then(Value::as_str).map(normalize_url);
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
            Some("move_tab") => {
                let id = v.get("id").and_then(Value::as_u64);
                let index = v.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
                if let Some(id) = id { self.move_tab(id, index); }
            }
            Some("detach_tab") => {
                if let Some(id) = v.get("id").and_then(Value::as_u64) {
                    self.detach_tab(id);
                }
            }
            Some("set_language") => {
                let lang = v.get("lang").and_then(Value::as_str).unwrap_or("");
                self.set_language(lang);
            }
            Some("set_theme") => {
                if let Some(t) = v.get("theme") {
                    self.set_theme(&t.to_string());
                }
            }
            Some("resize_window") => {
                // Fallback edge-drag handles inside chrome (top edge etc.).
                let dir = v.get("dir").and_then(Value::as_str).unwrap_or("North");
                if let Some(w) = &self.window {
                    start_native_resize(w, dir);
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
            Some("check_update") => self.check_for_updates(),
            Some("install_update") => self.install_update(),
            _ => {}
        }
    }

    fn check_for_updates(&mut self) {
        if self.update_state == "checking" || self.update_state == "downloading" {
            return;
        }
        self.update_state = "checking".into();
        self.push_state();
        spawn_update_check(self.proxy.clone());
    }

    fn install_update(&mut self) {
        let Some(url) = self.update_url.clone() else { return };
        if self.update_state == "downloading" {
            return;
        }
        self.update_state = "downloading".into();
        self.push_state();
        // Keep the asset's own file name (the extension tells UpdateReady
        // how to "install" it); fall back per platform if the URL has none.
        let url_name = url.rsplit('/').next().unwrap_or("");
        let fallback = {
            #[cfg(windows)]
            {
                "KikyaBrowser-Setup.exe"
            }
            #[cfg(target_os = "linux")]
            {
                "KikyaBrowser.AppImage"
            }
            #[cfg(not(any(windows, target_os = "linux")))]
            {
                "KikyaBrowser-update"
            }
        };
        let file_name = if url_name.is_empty() || url_name.contains(['?', '#']) {
            fallback
        } else {
            url_name
        };
        let dest = self.profile.join("update").join(file_name);
        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
            if let Some(parent) = dest.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            if download_installer(&url, &dest) {
                let _ = proxy.send_event(AppEvent::UpdateReady(dest));
            } else {
                let _ = proxy.send_event(AppEvent::UpdateFailed);
            }
        });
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
        let final_path = path.unwrap_or_default();
        let size = if final_path.is_empty() {
            0
        } else {
            std::fs::metadata(&final_path).map(|m| m.len()).unwrap_or(0)
        };
        let now = now_epoch();
        if let Some(item) = idx.and_then(|i| self.downloads.get_mut(i)) {
            item.status = status.into();
            if !final_path.is_empty() {
                item.path = final_path;
            }
            item.size = size;
            item.time = now;
        } else {
            self.downloads.push(DownloadItem {
                url: url.into(),
                path: final_path,
                status: status.into(),
                size,
                time: now,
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
            // Frameless window on Windows: custom caption buttons in the
            // tab strip (as in Chrome) + DWM acrylic / native edge resize.
            // Linux/macOS keep native decorations — Wayland/X11 window
            // managers provide move/resize there, and chrome.html hides
            // its caption buttons on those platforms.
            .with_decorations(cfg!(windows))
            .with_resizable(true)
            .with_min_inner_size(LogicalSize::new(480, 360))
            // Opaque top-level window (0.4.0): the old transparent window
            // painted BLACK wherever the undocumented acrylic call failed
            // to show through — corners and the 8px resize frame. Acrylic
            // now comes from the documented DWM system backdrop, which
            // works on an opaque window.
            .with_transparent(false);
        // X11 WM_CLASS / Wayland app_id = "kikya-browser", matching the
        // installed .desktop entry (StartupWMClass) and the icon name.
        #[cfg(target_os = "linux")]
        let attrs = attrs.with_name("kikya-browser", "kikya-browser");
        let window = Arc::new(event_loop.create_window(attrs).expect("create window"));
        self.size = {
            let s = window.inner_size().to_logical::<u32>(window.scale_factor());
            (s.width, s.height)
        };
        self.window = Some(window.clone());
        apply_rounded_corners(window.as_ref(), self.theme.radius);
        apply_window_acrylic(window.as_ref(), &self.theme.surface);

        // Chrome UI: separate WebView over the window (tabs + Chromium-style address bar).
        let proxy = self.proxy.clone();
        let lang = self.lang.clone();
        let mut chrome_builder = WebViewBuilder::new_with_web_context(&mut self.web_context);
        chrome_builder = with_ram_tuned_args(chrome_builder, &lang);
        #[cfg(windows)]
        {
            // Otherwise WebView2 swallows Ctrl+L/T/... and they never reach chrome UI JS.
            chrome_builder = chrome_builder.with_browser_accelerator_keys(false);
        }
        match chrome_builder
            .with_bounds(Self::rect(0, 0, self.size.0, CHROME_H))
            /* Transparent: when a popup panel opens the chrome viewport
               grows over the page area — only the top strip (#bg) and the
               panel itself paint; the page shows through everywhere else. */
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

        // Initial tabs: explicit CLI URL > restored session > home.
        let initial = self.initial_url.take();
        if let Some(url) = initial {
            self.create_tab(Some(url));
        } else if !self.initial_tabs.is_empty() {
            // Restore all tabs as lazy (engine = None), mount only the active one —
            // the rest load on first switch to them (RAM saving).
            let saved_active = self.initial_active;
            for e in std::mem::take(&mut self.initial_tabs) {
                let id = self.next_id.fetch_add(1, Ordering::Relaxed);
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
                    zoom: if e.zoom > 0.0 { e.zoom } else { 1.0 },
                    last_bounds: None,
                    last_used: Instant::now(),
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
                    let sz_changed = (ls.width, ls.height) != self.size;
                    self.size = (ls.width, ls.height);
                    let m = w.is_maximized();
                    if m != self.maximized {
                        self.maximized = m;
                        max_changed = true;
                    }
                    // Rounding depends only on size/maximized state — skip the
                    // DWM/region work on duplicate Resized events.
                    if sz_changed || max_changed {
                        apply_rounded_corners(w.as_ref(), self.theme.radius);
                    }
                }
                self.apply_layout();
                if max_changed {
                    self.push_state();
                }
            }
            WindowEvent::CloseRequested => {
                self.flush_saves_now();
                event_loop.exit();
            }
            _ => {}
        }
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: AppEvent) {
        match event {
            AppEvent::Ipc(body) => self.handle_ipc(&body),
            AppEvent::PageIpc(id, body) => self.handle_page_ipc(id, &body),
            AppEvent::Navigated(id, url) => {
                // NTP loads as data:text/html... — keep the NTP marker so the
                // omnibox stays empty and the tab isn't saved to the session.
                // about:blank is a popup's initial navigation (the opener
                // redirects it right after) — don't clobber the tab URL.
                if url.starts_with("data:") || url == "about:blank" {
                    return;
                }
                let is_active = self.active_id == Some(id);
                let mut tab_title = String::new();
                if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) {
                    tab.last_used = Instant::now();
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
                if !url.is_empty()
                    && let Some(h) = self.history.iter_mut().find(|e| e.url == url) {
                        h.title = title;
                    }
                self.push_state();
            }
            AppEvent::PageLoad(id, started) => {
                if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) {
                    tab.loading = started;
                }
                if !started {
                    // A finished load may make a background tab discardable.
                    self.enforce_live_limit();
                }
                self.push_state();
            }
            AppEvent::FlushState => {
                self.state_pending = false;
                self.push_state_now();
            }
            AppEvent::FlushSaves => {
                self.flush_saves_now();
            }
            AppEvent::Exit => {
                self.flush_saves_now();
                event_loop.exit();
            }
            AppEvent::NewWindow(url) => {
                // Fallback path (macOS / popup build failure). Never open
                // a tab for about:* — a blank popup target is meaningless
                // on its own; the redirect that follows needs the real
                // popup WebView (Create path), not a fresh tab.
                if !url.starts_with("about:") {
                    self.create_tab(Some(normalize_url(&url)));
                }
            }
            AppEvent::PopupOpened(id, url) => {
                // Placeholder tab for a popup whose WebView is being built
                // right now in the new-window handler. Not mounted and not
                // activated yet — PopupReady attaches the engine.
                if self.tabs.iter().all(|t| t.id != id) {
                    let title = if url.starts_with("about:") {
                        "New Tab".into()
                    } else {
                        host_of(&url)
                    };
                    self.tabs.push(Tab {
                        id,
                        title,
                        url,
                        engine: None,
                        loading: true,
                        zoom: 1.0,
                        last_bounds: None,
                        last_used: Instant::now(),
                    });
                    self.push_state();
                }
            }
            AppEvent::PopupReady(id) => {
                let view = {
                    let mut pending = self.popup_pending.borrow_mut();
                    pending
                        .iter()
                        .position(|(pid, _)| *pid == id)
                        .map(|i| pending.remove(i).1)
                };
                if let Some(view) = view {
                    let engine = WryEngine(view);
                    if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) {
                        tab.engine = Some(engine);
                        tab.loading = true;
                    }
                    self.active_id = Some(id);
                    self.apply_layout();
                    if let Some(tab) = self.tabs.iter().find(|t| t.id == id) {
                        if let Some(e) = &tab.engine {
                            e.focus();
                        }
                    }
                    self.enforce_live_limit();
                    self.save_session();
                    self.push_state();
                }
            }
            AppEvent::PopupFailed(id) => {
                // The popup WebView never materialised — drop the placeholder.
                if self.tabs.iter().any(|t| t.id == id && t.engine.is_none()) {
                    self.tabs.retain(|t| t.id != id);
                    self.push_state();
                }
            }
            AppEvent::DownloadStarted(url, path) => {
                self.downloads.push(DownloadItem {
                    url,
                    path,
                    status: "downloading".into(),
                    size: 0,
                    time: now_epoch(),
                });
                self.push_state();
            }
            AppEvent::DownloadCompleted(url, path, ok) => {
                self.handle_download_completed(&url, path, ok);
            }
            AppEvent::UpdateFound(version, url) => {
                self.update_version = Some(version);
                self.update_url = Some(url);
                self.update_state = "available".into();
                self.push_state();
            }
            AppEvent::UpdateNone => {
                self.update_state = "none".into();
                self.push_state();
            }
            AppEvent::UpdateFailed => {
                self.update_state = "error".into();
                self.push_state();
            }
            AppEvent::UpdateReady(path) => {
                // Windows: launch the setup installer silently, then exit
                // so the running exe unlocks and the installer replaces it.
                // Linux AppImage: mark executable and launch the new build
                // in place (it replaces itself at the same path next run).
                // Other assets (.tar.gz/.deb/...): leave the file in the
                // update folder and just exit — the user installs manually.
                #[cfg(windows)]
                {
                    let _ = std::process::Command::new(&path).arg("--silent").spawn();
                }
                #[cfg(target_os = "linux")]
                {
                    let is_appimage = path
                        .extension()
                        .and_then(|e| e.to_str())
                        .is_some_and(|e| e.eq_ignore_ascii_case("AppImage"));
                    if is_appimage {
                        use std::os::unix::fs::PermissionsExt;
                        let _ = std::fs::set_permissions(
                            &path,
                            std::fs::Permissions::from_mode(0o755),
                        );
                        let _ = std::process::Command::new(&path).spawn();
                    }
                }
                self.save_session();
                self.flush_saves_now();
                event_loop.exit();
            }
        }
    }

    fn about_to_wait(&mut self, _event_loop: &ActiveEventLoop) {
        // wry's GTK/WebKitGTK backend needs the GTK main loop pumped alongside
        // winit's event loop (wry docs: gtk::main_iteration_do in about_to_wait).
        // Without this WebKitGTK never dispatches timers/network/rendering.
        #[cfg(target_os = "linux")]
        while gtk::events_pending() {
            gtk::main_iteration_do(false);
        }
    }
}

// Window icon from embedded PNG (assets/icon.png). None on non-Windows.
// Rounded window corners: the frameless window is square by default.
// Windows 11: DWMWA_WINDOW_CORNER_PREFERENCE = DWMWCP_ROUND (DWM also
// un-rounds automatically when maximized). Older Windows: clip the window
// with a rounded-rectangle region, reapplied on resize, cleared maximized.
#[cfg(windows)]
unsafe extern "system" {
    fn DwmSetWindowAttribute(
        hwnd: *mut std::ffi::c_void,
        attr: u32,
        value: *const std::ffi::c_void,
        size: u32,
    ) -> i32;
    fn GetWindowRect(hwnd: *mut std::ffi::c_void, rect: *mut RECT) -> i32;
    fn CreateRoundRectRgn(
        x1: i32,
        y1: i32,
        x2: i32,
        y2: i32,
        width_ellipse: i32,
        height_ellipse: i32,
    ) -> *mut std::ffi::c_void;
    fn SetWindowRgn(
        hwnd: *mut std::ffi::c_void,
        region: *mut std::ffi::c_void,
        redraw: i32,
    ) -> i32;
    fn IsZoomed(hwnd: *mut std::ffi::c_void) -> i32;
    // Dark class background brush: paints the 8px resize frame / corners
    // in the theme surface colour instead of the default black.
    fn SetClassLongPtrW(hwnd: *mut std::ffi::c_void, index: i32, value: isize) -> isize;
    fn CreateSolidBrush(color: u32) -> *mut std::ffi::c_void;
    fn SetWindowSubclass(
        hwnd: *mut std::ffi::c_void,
        proc_: Option<unsafe extern "system" fn(*mut std::ffi::c_void, u32, usize, isize, usize, usize) -> usize>,
        id: usize,
        ref_data: usize,
    ) -> i32;
    fn DefSubclassProc(
        hwnd: *mut std::ffi::c_void,
        msg: u32,
        wparam: usize,
        lparam: isize,
    ) -> usize;
    fn GetWindowLongPtrW(hwnd: *mut std::ffi::c_void, index: i32) -> isize;
    fn SetWindowLongPtrW(hwnd: *mut std::ffi::c_void, index: i32, value: isize) -> isize;
    fn SetWindowPos(
        hwnd: *mut std::ffi::c_void,
        after: *mut std::ffi::c_void,
        x: i32,
        y: i32,
        cx: i32,
        cy: i32,
        flags: u32,
    ) -> i32;
    fn ScreenToClient(hwnd: *mut std::ffi::c_void, point: *mut POINT) -> i32;
    fn GetClientRect(hwnd: *mut std::ffi::c_void, rect: *mut RECT) -> i32;
    fn GetDpiForWindow(hwnd: *mut std::ffi::c_void) -> u32;
    fn ReleaseCapture() -> i32;
    fn SendMessageW(hwnd: *mut std::ffi::c_void, msg: u32, wparam: usize, lparam: isize) -> isize;
}

#[cfg(windows)]
#[allow(clippy::upper_case_acronyms)] // mirrors Win32 POINT
#[repr(C)]
struct POINT {
    x: i32,
    y: i32,
}

#[cfg(windows)]
#[allow(clippy::upper_case_acronyms)] // mirrors Win32 RECT
#[repr(C)]
struct RECT {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

fn apply_rounded_corners(window: &Window, radius: u32) {
    #[cfg(windows)]
    unsafe {
        use std::ffi::c_void;
        use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
        let Ok(handle) = window.window_handle() else {
            return;
        };
        let RawWindowHandle::Win32(win32) = handle.as_raw() else {
            return;
        };
        let hwnd = win32.hwnd.get() as *mut c_void;
        fn set_pref(hwnd: *mut c_void, p: u32) -> i32 {
            // SAFETY: caller passes a valid HWND from HasWindowHandle.
            unsafe {
                DwmSetWindowAttribute(
                    hwnd,
                    33, // DWMWA_WINDOW_CORNER_PREFERENCE
                    &p as *const u32 as *const c_void,
                    4,
                )
            }
        }
        if IsZoomed(hwnd) != 0 {
            // Maximized: square corners, no region clipping.
            let _ = set_pref(hwnd, 1); // DWMWCP_DONOTROUND
            SetWindowRgn(hwnd, std::ptr::null_mut(), 1);
            return;
        }
        // Radius 0: square corners, no clipping.
        if radius == 0 {
            let _ = set_pref(hwnd, 1); // DWMWCP_DONOTROUND
            SetWindowRgn(hwnd, std::ptr::null_mut(), 1);
            return;
        }
        // Radius > 0: prefer DWM system rounding (Win11). DWM composes the
        // corner with anti-aliasing and keeps the drop shadow, unlike a GDI
        // window region whose edge is a hard staircase — that was the
        // "pixelated frames" artifact at the default radius. The DWM radius
        // is system-fixed (~8px), so the Customize slider no longer changes
        // native corners above that (CSS panel/tab radii unaffected).
        if set_pref(hwnd, 2) == 0 {
            // DWMWCP_ROUND accepted (Windows 11+): clear any stale region
            // left over from an older build/session and let DWM do it.
            SetWindowRgn(hwnd, std::ptr::null_mut(), 1);
            return;
        }
        // Pre-Win11 fallback only (DWM corner preference unsupported):
        // explicit GDI region. Aliased, but better than square corners there.
        let _ = set_pref(hwnd, 1); // region does the work; DWM must not also round
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        if GetWindowRect(hwnd, &mut rect) != 0 {
            let d = (radius * 2).max(2) as i32;
            let region = CreateRoundRectRgn(
                0,
                0,
                rect.right - rect.left + 1,
                rect.bottom - rect.top + 1,
                d,
                d,
            );
            if !region.is_null() {
                SetWindowRgn(hwnd, std::ptr::null_mut(), 1);
                SetWindowRgn(hwnd, region, 1); // window owns the region now
            }
        }
    }
    #[cfg(not(windows))]
    let _ = window;
}

// Frameless-window resize: WebView children cover the window edges, so we
// subclass the top-level window and answer WM_NCHITTEST with HT* sizing
// codes within the 8px perimeter frame (WebViews are inset by FRAME_INSET,
// leaving that strip to the window itself). DefSubclassProc runs the
// standard modal sizing loop. While maximized everything is HTCLIENT.
#[cfg(windows)]
unsafe extern "system" fn resize_subclass_proc(
    hwnd: *mut std::ffi::c_void,
    msg: u32,
    wparam: usize,
    lparam: isize,
    _uid: usize,
    _ref_data: usize,
) -> usize {
    unsafe {
        const WM_NCHITTEST: u32 = 0x0084;
        if msg != WM_NCHITTEST {
            return DefSubclassProc(hwnd, msg, wparam, lparam);
        }
        if IsZoomed(hwnd) != 0 {
            return 1; // HTCLIENT
        }
        let dpi = GetDpiForWindow(hwnd).max(96) as i32;
        let border = (FRAME_INSET as i32 * dpi / 96).max(8);
        // lparam packs signed screen coords in low/high words.
        let mut pt = POINT {
            x: lparam as i16 as i32,
            y: (lparam >> 16) as i16 as i32,
        };
        if ScreenToClient(hwnd, &mut pt) == 0 {
            return 1;
        }
        let mut rect = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        if GetClientRect(hwnd, &mut rect) == 0 {
            return 1;
        }
    let left = pt.x < border;
    let right = pt.x >= rect.right - border;
    let top = pt.y < border;
    let bottom = pt.y >= rect.bottom - border;
    #[allow(clippy::match_like_matches_macro)]
    match (left, right, top, bottom) {
        (true, _, true, _) => 13,   // HTTOPLEFT
        (_, true, true, _) => 14,   // HTTOPRIGHT
        (true, _, _, true) => 16,   // HTBOTTOMLEFT
        (_, true, _, true) => 17,   // HTBOTTOMRIGHT
        (true, _, _, _) => 10,      // HTLEFT
        (_, true, _, _) => 11,      // HTRIGHT
        (_, _, true, _) => 12,      // HTTOP
        (_, _, _, true) => 15,      // HTBOTTOM
        _ => 1,                     // HTCLIENT
        }
    }
}

// Whole-window acrylic blur + native resize for the frameless window.
// Acrylic comes from the *documented* DWM system backdrop
// (DWMWA_SYSTEMBACKDROP_TYPE = DWMSBT_MAINWINDOW), which works on an
// opaque window — unlike the old undocumented SetWindowCompositionAttribute
// hack paired with a transparent window, which silently failed and showed
// BLACK corners/frame. The class background brush is painted the theme
// surface colour so the 8px perimeter frame can never show black either.
/// Repaint the perimeter frame strip in the theme surface colour so it can
/// never show black. Parses `#rrggbb` → COLORREF (0x00BBGGRR); the brush is
/// intentionally leaked for the process lifetime (old ones leak on re-theme,
/// negligible). Called at creation and whenever the surface colour changes.
fn apply_frame_brush(window: &Window, surface_hex: &str) {
    #[cfg(windows)]
    unsafe {
        use std::ffi::c_void;
        use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
        let Ok(handle) = window.window_handle() else {
            return;
        };
        let RawWindowHandle::Win32(win32) = handle.as_raw() else {
            return;
        };
        let hwnd = win32.hwnd.get() as *mut c_void;
        let parse = |s: &str| -> Option<u32> {
            let h = s.strip_prefix('#')?;
            if h.len() != 6 {
                return None;
            }
            let r = u32::from_str_radix(h.get(0..2)?, 16).ok()?;
            let g = u32::from_str_radix(h.get(2..4)?, 16).ok()?;
            let b = u32::from_str_radix(h.get(4..6)?, 16).ok()?;
            Some(r | (g << 8) | (b << 16))
        };
        let colorref = parse(surface_hex).unwrap_or(0x0014_1313);
        // Dark class background brush (GCLP_HBRBACKGROUND = -10).
        let brush = CreateSolidBrush(colorref);
        if !brush.is_null() {
            SetClassLongPtrW(hwnd, -10, brush as isize);
        }
    }
    #[cfg(not(windows))]
    let _ = (window, surface_hex);
}

fn apply_window_acrylic(window: &Window, surface_hex: &str) {
    #[cfg(windows)]
    unsafe {
        use std::ffi::c_void;
        use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
        let Ok(handle) = window.window_handle() else {
            return;
        };
        let RawWindowHandle::Win32(win32) = handle.as_raw() else {
            return;
        };
        let hwnd = win32.hwnd.get() as *mut c_void;
        // Make the window resizable at the OS level despite no frame.
        const GWL_STYLE: i32 = -16;
        const WS_THICKFRAME: isize = 0x0004_0000;
        const WS_MAXIMIZEBOX: isize = 0x0001_0000;
        let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
        SetWindowLongPtrW(hwnd, GWL_STYLE, style | WS_THICKFRAME | WS_MAXIMIZEBOX);
        // SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER
        SetWindowPos(hwnd, std::ptr::null_mut(), 0, 0, 0, 0, 0x0020 | 0x0002 | 0x0001 | 0x0004);
        SetWindowSubclass(hwnd, Some(resize_subclass_proc), 1, 0);
        // Frame strip brush in the theme surface colour (see apply_frame_brush).
        apply_frame_brush(window, surface_hex);
        // Documented DWM system backdrop: DWMSBT_MAINWINDOW (2) = acrylic
        // blur behind the window. Fails harmlessly pre-Win11 (then the dark
        // brush/opaque chrome simply show — never black).
        let backdrop: u32 = 2;
        let _ = DwmSetWindowAttribute(
            hwnd,
            38, // DWMWA_SYSTEMBACKDROP_TYPE
            &backdrop as *const u32 as *const c_void,
            4,
        );
    }
    #[cfg(not(windows))]
    let _ = window;
}

// Start native modal resize from a chrome edge handle (Win32 classic:
// ReleaseCapture + WM_SYSCOMMAND/SC_SIZE|HTxxx). winit 0.30 has no
// start_resize_drag, so chrome fallback handles go through here.
fn start_native_resize(window: &Window, dir: &str) {
    #[cfg(windows)]
    unsafe {
        use std::ffi::c_void;
        use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
        let ht: usize = match dir {
            "North" => 12,
            "South" => 15,
            "West" => 10,
            "East" => 11,
            "NorthWest" => 13,
            "NorthEast" => 14,
            "SouthWest" => 16,
            "SouthEast" => 17,
            _ => 12,
        };
        if let Ok(handle) = window.window_handle()
            && let RawWindowHandle::Win32(win32) = handle.as_raw() {
                let hwnd = win32.hwnd.get() as *mut c_void;
                ReleaseCapture();
                // WM_SYSCOMMAND=0x0112, SC_SIZE=0xF000
                SendMessageW(hwnd, 0x0112, 0xF000 | ht, 0);
            }
    }
    #[cfg(not(windows))]
    let _ = (window, dir);
}

fn window_icon() -> Option<winit::window::Icon> {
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

fn main() {
    // Linux: wry's webviews are GTK widgets embedded through X11, so GTK must
    // be initialised before any WebContext/WebView is created (WebContext::new
    // touches the WebKit data manager) and GDK must use the X11 backend.
    #[cfg(target_os = "linux")]
    {
        // SAFETY: called at the very start of main, before any other thread.
        unsafe { std::env::set_var("GDK_BACKEND", "x11") };
        if gtk::init().is_err() {
            eprintln!(
                "Kikya Browser: could not initialise GTK/WebKitGTK — is an X11 display (or XWayland) available? DISPLAY={:?}",
                std::env::var("DISPLAY").unwrap_or_default()
            );
            std::process::exit(1);
        }
    }
    let initial_url = std::env::args().nth(1).map(|s| normalize_url(&s));
    let profile = profile_dir();
    let _ = std::fs::create_dir_all(&profile);
    let _ = std::fs::create_dir_all(profile.join(WEB_DATA_SUBDIR));
    let bookmarks: Vec<Entry> = load_json(&profile.join("bookmarks.json"));
    let history: Vec<Entry> = load_json(&profile.join("history.json"));
    // Previous session: tabs restore lazily (only the active one mounts immediately).
    let session: Option<Session> = load_json(&profile.join("session.json"));
    let mut settings: Settings = load_json(&profile.join("settings.json"));
    settings.theme.sanitize_theme();
    let lang = sanitize_lang(&settings.lang);
    let (initial_tabs, initial_active) = match session {
        Some(s) if !s.tabs.is_empty() => (s.tabs, s.active),
        _ => (Vec::new(), 0),
    };

    let mut event_loop_builder = EventLoop::<AppEvent>::with_user_event();
    // wry needs an X11 raw window handle on Linux; pin winit to X11 (works on
    // X11 sessions and through XWayland on Wayland desktops).
    #[cfg(target_os = "linux")]
    event_loop_builder.with_x11();
    let event_loop = event_loop_builder.build().expect("create event loop");
    let proxy = event_loop.create_proxy();

    let mut app = App {
        proxy,
        window: None,
        chrome: None,
        // Shared context = shared cookies/storage/cache for all tabs,
        // disk directory = persistence between runs.
        web_context: WebContext::new(Some(profile.join(WEB_DATA_SUBDIR))),
        tabs: Vec::new(),
        active_id: None,
        next_id: Arc::new(AtomicU64::new(1)),
        popup_pending: Rc::new(RefCell::new(Vec::new())),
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
        closed_tabs: Vec::new(),
        find_open: false,
        update_version: None,
        update_url: None,
        // Startup check is spawned below, so the menu shows "Checking…".
        update_state: "checking".into(),
        lang: lang.clone(),
        startup_lang: lang,
        theme: settings.theme,
        last_chrome_rect: None,
        state_pending: false,
        saves_pending: false,
        dirty_bookmarks: false,
        dirty_history: false,
        dirty_settings: false,
        dirty_session: false,
    };
    spawn_update_check(app.proxy.clone());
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
        let u = normalize_url("rust browser");
        assert!(u.starts_with("https://www.google.com/search?q="), "{u}");
    }

    #[test]
    fn normalize_empty_is_home_page() {
        assert_eq!(normalize_url(""), HOME_URL);
        assert_eq!(normalize_url("   "), HOME_URL);
    }

    #[test]
    fn version_cmp_numeric() {
        use std::cmp::Ordering;
        assert_eq!(version_cmp("0.2.0", "0.2.0"), Ordering::Equal);
        assert_eq!(version_cmp("v0.2.1", "0.2.0"), Ordering::Greater);
        assert_eq!(version_cmp("0.10.0", "0.9.9"), Ordering::Greater);
        assert_eq!(version_cmp("0.2", "0.2.0"), Ordering::Equal);
        assert_eq!(version_cmp("0.1.9", "0.2.0"), Ordering::Less);
    }

    #[test]
    fn download_name_sanitized_and_unique() {
        let dir = std::env::temp_dir().join("chromium-rust-test-dl");
        let _ = std::fs::create_dir_all(&dir);
        let p = unique_download_path(&dir, "https://x.test/a/rep ort.zip?dl=1");
        assert_eq!(p.file_name().unwrap().to_string_lossy(), "rep ort.zip");
        // Extensionless URL: no ".bin" is appended any more.
        let p = unique_download_path(&dir, "https://x.test/get?id=42");
        assert_eq!(p.file_name().unwrap().to_string_lossy(), "get");
        // Percent-encoded names are decoded.
        let p = unique_download_path(&dir, "https://x.test/a/my%20file%20(1).pdf");
        assert_eq!(p.file_name().unwrap().to_string_lossy(), "my file (1).pdf");
    }
}
