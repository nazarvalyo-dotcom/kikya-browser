//! Kikya Browser — a desktop browser written in Rust on top of the OS web
//! engine (WebView2 on Windows, WebKitGTK on Linux, WKWebView on macOS).
//!
//! Shell features: tabs, tear-off windows, profiles, extensions, folder sync,
//! SmartScreen + anti-phishing, a local start page, memory-tuned WebView2,
//! zoom persistence, config.txt and built-in updates.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![recursion_limit = "256"]

use serde_json::{json, Value};
use std::{
    cell::RefCell,
    collections::BTreeMap,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use winit::{
    application::ApplicationHandler,
    event::WindowEvent,
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy},
    window::{Window, WindowAttributes, WindowId},
};
#[cfg(windows)]
use wry::{WebViewBuilderExtWindows, WebViewExtWindows};
#[cfg(target_os = "linux")]
use wry::WebViewExtUnix;
#[cfg(target_os = "linux")]
use winit::platform::x11::{EventLoopBuilderExtX11, WindowAttributesExtX11};
use wry::{
    dpi::{LogicalPosition, LogicalSize},
    http::Request,
    PageLoadEvent, Rect, WebContext, WebView, WebViewBuilder,
};

mod app;
mod config;
mod engine;
mod extensions;
mod platform;
mod account;
mod ai;
mod secrets;
mod snow;
mod store;
mod instance;
mod popup;
mod profiles;
mod security;
mod storage;
mod sync;
mod theme;
mod updater;
mod util;

use config::Config;
use engine::*;
use extensions::ExtensionInfo;
use platform::*;
use popup::*;
use profiles::ProfileInfo;
use security::SecurityState;
use storage::*;
use updater::*;
use util::*;

const CHROME_H: u32 = 96;
const CHROME_H_POPUP: u32 = 760; /* panel popup overlays below the 96px toolbar */
const CHROME_H_FIND: u32 = 144;
const DEFAULT_W: u32 = 1300;
const DEFAULT_H: u32 = 850;
/// Built-in home / new-tab markers.
pub(crate) const HOME_URL: &str = "kikya://home";
const NTP_URL: &str = "kikya://newtab";
/// Page zoom steps (as in Chrome).
const ZOOM_STEPS: [f32; 17] = [
    0.25, 0.33, 0.5, 0.67, 0.75, 0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0, 4.0, 5.0,
];
/// Perimeter inset (px): WebViews are shrunk by this on every side so an
/// 8px frame of the top-level window stays clickable for native resizing.
const FRAME_INSET: u32 = 8;

pub(crate) fn is_start_url(url: &str) -> bool {
    let u = url.trim().to_ascii_lowercase();
    u == HOME_URL || u == "kikya://newtab" || u == "kikya://start" || u == NTP_URL
}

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
/// Custom User-Agent from config.txt (`user_agent = ...`). For `auto` (the
/// default) this returns `None` so the engine keeps its native, internally
/// consistent UA and client hints (WebView2 `Edg/...` on Windows, WebKitGTK on
/// Linux). Overriding it with a synthetic Chrome string made `navigator.userAgent`
/// disagree with `Sec-CH-UA` and triggered extra anti-bot checks.
pub(crate) fn resolve_user_agent(override_ua: &str) -> Option<String> {
    let custom = override_ua.trim();
    if custom.is_empty() || custom.eq_ignore_ascii_case("auto") {
        None
    } else {
        Some(custom.to_string())
    }
}
/// Built-in updater: latest release of this repo on GitHub.
pub(crate) const RELEASES_LATEST_URL: &str =
    "https://api.github.com/repos/nazarvalyo-dotcom/kikya-browser/releases/latest";
pub(crate) const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

/// WebView2 arguments tuned for stability and bounded memory.
/// wry's defaults disable SmartScreen (`msSmartScreenProtection`), so the
/// whole feature list is specified here *without* it — SmartScreen stays on
/// and is additionally enforced through ICoreWebView2Settings8.
/// Deliberately avoided:
/// - `--renderer-process-limit` (forced every site through two renderers and
///   made pages crawl);
/// - `--process-per-site` (fragile with site isolation; no real memory win);
/// - `--js-flags=--max-old-space-size=384` (small V8 heap causes GC thrash and
///   input lag on heavy sites);
/// - `--disable-hang-monitor` (hides real hangs instead of recovering);
/// - `--disable-extensions` / `--disable-sync`.
#[cfg_attr(not(windows), allow(dead_code))]
fn browser_args(cfg: &Config, lang: &str) -> String {
    let mut args = String::from(
        "--disable-features=msWebOOUI,msPdfOOUI,Translate,MediaRouter,OptimizationHints,msEdgeShoppingAssistant,msEdgeCollections,msEdgeSidebarV2 \
--disable-background-networking --disable-domain-reliability --disable-component-update \
--disable-breakpad --disable-field-trial-config \
--disable-default-apps --no-first-run --no-default-browser-check \
--disk-cache-size=536870912 --media-cache-size=33554432 \
--no-pings --disable-device-discovery-notifications \
--disable-print-preview --disable-speech-api \
--autoplay-policy=no-user-gesture-required",
    );
    // A custom UA must also be an engine switch: the per-view setting misses the
    // first request of a popup. `auto` adds nothing. Quotes are stripped so a
    // config value cannot smuggle in further switches.
    if let Some(ua) = resolve_user_agent(&cfg.user_agent) {
        let ua: String = ua
            .chars()
            .filter(|c| !c.is_control() && !matches!(c, '"' | '\\'))
            .collect();
        args.push_str(&format!(" --user-agent=\"{ua}\""));
    }
    let lang = sanitize_lang(lang);
    if !lang.is_empty() {
        args.push_str(&format!(" --lang={lang}"));
    }
    args
}

/// Applies the shared WebView2 environment options to every WebView in the
/// process (chrome, tabs, popups). All of them must use identical options
/// because they share one user-data directory.
pub(crate) fn with_webview_options<'a>(
    builder: WebViewBuilder<'a>,
    cfg: &Config,
    lang: &str,
    ext_path: Option<&Path>,
) -> WebViewBuilder<'a> {
    #[cfg(windows)]
    {
        let mut b = builder
            .with_additional_browser_args(browser_args(cfg, lang))
            .with_browser_extensions_enabled(cfg.extensions);
        if cfg.extensions
            && let Some(p) = ext_path {
                b = b.with_extensions_path(p.to_path_buf());
            }
        b
    }
    #[cfg(not(windows))]
    {
        let _ = (cfg, lang, ext_path);
        builder
    }
}

/// Applies a custom User-Agent only when explicitly configured. With `None`
/// the engine's native UA (and matching client hints) is kept untouched.
pub(crate) fn with_user_agent_opt<'a>(
    builder: WebViewBuilder<'a>,
    user_agent: Option<&str>,
) -> WebViewBuilder<'a> {
    match user_agent {
        Some(ua) if !ua.is_empty() => builder.with_user_agent(ua),
        _ => builder,
    }
}

/// Script for content tabs: intercepts browser hotkeys in capture phase
/// and forwards them to the host via IPC.
const SHORTCUT_SCRIPT: &str = r##"(() => {
  const send = (action, extra) => {
    try {
      window.ipc.postMessage(JSON.stringify(Object.assign({type:'shortcut', action}, extra || {})));
    } catch (e) {}
  };
  // "Add to Chrome" cannot work here: put our own button in its place.
  if (location.hostname === 'chromewebstore.google.com' && navigator.platform.startsWith('Win')) {
    const ours = () => {
      const b = document.createElement('button');
      b.id = 'kikya-install';
      b.type = 'button';
      b.textContent = 'Install in Kikya';
      b.style.cssText = 'border:0;border-radius:999px;padding:12px 28px;cursor:pointer;white-space:nowrap;'
        + 'font:600 14px/20px "Segoe UI",system-ui,sans-serif;color:#fff;'
        + 'background:linear-gradient(135deg,#8b5cf6,#6d28d9);box-shadow:0 4px 14px rgba(109,40,217,.4);'
        + 'transition:transform .12s,filter .12s';
      b.onmouseenter = () => { b.style.filter = 'brightness(1.12)'; };
      b.onmouseleave = () => { b.style.filter = ''; b.style.transform = ''; };
      b.onmousedown = () => { b.style.transform = 'scale(.96)'; };
      b.onmouseup = () => { b.style.transform = ''; };
      b.onclick = (e) => {
        if (!e.isTrusted || b.disabled) return;
        window.ipc.postMessage(JSON.stringify({type:'store_install'}));
        b.disabled = true;
        b.textContent = 'Downloading…';
        setTimeout(() => { b.disabled = false; b.textContent = 'Install in Kikya'; }, 8000);
      };
      return b;
    };
    // The page is a single-page app that re-renders, so look again often. The
    // guard keeps our own change from counting as a new one.
    setInterval(() => {
      const detail = location.pathname.includes('/detail/');
      let placed = false;
      document.querySelectorAll('button:not(#kikya-install)').forEach((b) => {
        if (!/chrome/i.test(b.textContent)) return;
        if (b.style.display !== 'none') b.style.setProperty('display', 'none', 'important');
        // The extension's own button sits in the page header section.
        if (detail && !placed && b.closest('section')) {
          placed = true;
          const next = b.nextElementSibling;
          if (!next || next.id !== 'kikya-install') b.after(ours());
        }
      });
    }, 300);
  }
  document.addEventListener('keydown', (e) => {
    if (!e.isTrusted) return;
    const ctrl = e.ctrlKey || e.metaKey;
    let action = null, extra = null;
    if (ctrl && !e.altKey) {
      let k = (e.key || '').toLowerCase();
      // Cyrillic and other non-Latin layouts: fall back to the physical key.
      if (k.length === 1 && !/[a-z0-9=+-]/.test(k) && /^Key[A-Z]$/.test(e.code || '')) k = e.code[3].toLowerCase();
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
  window.__kikyaFind = function(q, dir) {
    if (!q) {
      try { window.getSelection().removeAllRanges(); } catch (e) {}
      try { window.ipc.postMessage(JSON.stringify({type:'find_result', count:0})); } catch (e) {}
      return false;
    }
    var ok = window.find(q, false, dir < 0, true, false, false, false);
    var count = 0;
    try {
      var t = document.body ? document.body.innerText : '';
      var hay = t ? t.toLowerCase() : '';
      var needle = q ? q.toLowerCase() : '';
      if (hay && needle) {
        var at = 0;
        while ((at = hay.indexOf(needle, at)) !== -1) {
          count++;
          at += needle.length;
        }
      }
    } catch (e) {}
    try { window.ipc.postMessage(JSON.stringify({type:'find_result', count: count})); } catch (e) {}
    return ok;
  };
  document.addEventListener('wheel', (e) => {
    if (e.ctrlKey || e.metaKey) {
      e.preventDefault();
      send(e.deltaY < 0 ? 'zoom_in' : 'zoom_out');
    }
  }, { passive: false, capture: true });
})();"##;

// ===================== Events between WebView and main loop =====================

#[derive(Debug)]
enum AppEvent {
    /// Message from a window's chrome UI (address bar, buttons, panels).
    Ipc(u64, String),
    /// Message from page JS of a specific tab.
    PageIpc(u64, String),
    /// The browser was launched again: show the window and open the URL.
    Open(Option<String>),
    /// A request to the Kikya Account server finished.
    Cloud(Box<account::Reply>),
    /// A Chrome Web Store download or update check finished.
    Store(Box<store::Reply>),
    /// KanatAI panel messages and model replies.
    Ai(Box<ai::Event>),
    Navigated(u64, String),
    TitleChanged(u64, String),
    PageLoad(u64, bool),
    /// Anti-phishing blocked a navigation: tab id, url, reason.
    ThreatBlocked(u64, String, String),
    Exit,
    NewWindow(u64, String),
    PopupOpened(u64, u64, String), // window id, tab id, url
    PopupReady(u64, u64),
    PopupFailed(u64, u64),
    /// Tear a tab off into a new window (needs the ActiveEventLoop).
    DetachTab(u64, u64),
    /// Close a single browser window; the app exits when the last one closes.
    CloseWindow(u64),
    DownloadStarted(String, String),
    DownloadCompleted(String, Option<String>, bool),
    UpdateFound(String, String),
    UpdateNone,
    UpdateFailed,
    UpdateReady(PathBuf),
}

// ===================== Data model =====================

pub(crate) struct Tab {
    pub(crate) id: u64,
    pub(crate) title: String,
    pub(crate) url: String,
    pub(crate) engine: Option<WryEngine>,
    pub(crate) loading: bool,
    pub(crate) zoom: f32,
    pub(crate) last_bounds: Option<(bool, i32, i32, u32, u32)>,
    pub(crate) last_used: Instant,
    pub(crate) suspended: bool,
    pub(crate) memory_low: bool,
    /// Last moment this tab was seen playing sound.
    pub(crate) last_audio: Option<Instant>,
    /// Active anti-phishing interstitial for this tab: (blocked URL, token).
    /// `security_continue` is accepted only when both match.
    pub(crate) threat: Option<(String, String)>,
}

pub(crate) struct WinCtx {
    pub(crate) id: u64,
    pub(crate) window: Arc<Window>,
    pub(crate) chrome: Option<WebView>,
    pub(crate) tabs: Vec<Tab>,
    pub(crate) active_id: Option<u64>,
    pub(crate) size: (u32, u32),
    pub(crate) popup_open: bool,
    /// A text field of the browser UI has the keyboard.
    pub(crate) chrome_focus: bool,
    /// Which chrome panel is currently open (rendered to HTML in Rust).
    pub(crate) panel_kind: Option<String>,
    pub(crate) maximized: bool,
    pub(crate) find_open: bool,
    pub(crate) last_chrome_rect: Option<(u32, u32, u32, u32)>,
    pub(crate) last_state_json: Option<String>,
    /// Theme key whose CSS has already been delivered to this window; full CSS
    /// is omitted from later state pushes to keep them tiny.
    pub(crate) last_theme_key: String,
    pub(crate) chrome_raised: bool,
    pub(crate) closed_tabs: Vec<Entry>,
}

// ===================== Chrome UI (src/chrome.html) =====================

const CHROME_HTML: &str = include_str!("chrome.html");

// ===================== Application =====================

struct App {
    proxy: EventLoopProxy<AppEvent>,
    web_context: WebContext,
    windows: Vec<WinCtx>,
    next_win_id: u64,
    next_id: Arc<AtomicU64>,
    popup_pending: Rc<RefCell<Vec<(u64, WebView)>>>,
    profile: PathBuf,
    base_profile: PathBuf,
    profile_id: String,
    profiles: Vec<ProfileInfo>,
    config: Config,
    /// Frozen copy of the startup config (and startup language) used for the
    /// shared WebView2 environment options; every WebView in this process must
    /// use identical options, so config reloads do not change them mid-run.
    startup_config: Config,
    config_path: PathBuf,
    /// Custom User-Agent override; `None` keeps the engine's native UA.
    user_agent: Option<String>,
    security: Arc<Mutex<SecurityState>>,
    smartscreen_ok: bool,
    ext_dir: PathBuf,
    extensions: Vec<ExtensionInfo>,
    /// Extensions are registered with the WebView2 profile by the first
    /// WebView that receives the extensions path.
    extensions_loaded: bool,
    bookmarks: Vec<Entry>,
    history: Vec<Entry>,
    downloads: Vec<DownloadItem>,
    /// Profile waiting for the second "Delete" click.
    confirm_delete: String,
    account: account::Account,
    store: store::Store,
    ai: ai::Ai,
    snow: snow::Snow,
    /// Local data changed and has not reached the sync folder yet.
    sync_due: Option<Instant>,
    down_dir: PathBuf,
    zoom_levels: BTreeMap<String, f32>,
    initial_url: Option<String>,
    initial_tabs: Vec<Entry>,
    initial_active: usize,
    update_version: Option<String>,
    update_url: Option<String>,
    update_state: String,
    lang: String,
    startup_lang: String,
    theme: Theme,
    /// Cached theme payload (theme JSON, derived CSS, preset name) keyed by
    /// the theme value so state pushes and tab switches never rebuild CSS.
    theme_payload_cache: RefCell<Option<(Theme, Value)>>,
    ntp_dirty: bool,
    saves_pending: bool,
    state_due: Option<Instant>,
    /// Windows whose chrome state actually changed since the last flush.
    /// Local actions (tab switch, title, find, maximize…) only wake that
    /// window's UI instead of rebuilding every open window.
    pending_state: Vec<u64>,
    saves_due: Option<Instant>,
    tick_due: Option<Instant>,
    dirty_bookmarks: bool,
    dirty_history: bool,
    dirty_settings: bool,
    dirty_session: bool,
    sync_status: String,
    notice: String,
    started: bool,
}

/// Optional URL argument (skips `--profile <id>` and other flags).
fn url_arg(args: &[String]) -> Option<String> {
    let mut i = 1;
    while i < args.len() {
        if args[i] == "--profile" {
            i += 2;
            continue;
        }
        if !args[i].starts_with('-') {
            return Some(args[i].clone());
        }
        i += 1;
    }
    None
}

/// Message from a web page. Only our own `data:` pages may steer the browser
/// with `ntp_navigate`; a website asking for it is dropped.
pub(crate) fn page_message(
    scheme: Option<&str>,
    host: Option<&str>,
    body: &str,
) -> Option<String> {
    let web = matches!(scheme, Some("http" | "https"));
    let kind = serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|v| v["type"].as_str().map(str::to_string));
    let allowed = match kind.as_deref() {
        Some("ntp_navigate") => !web,
        Some("store_install") => {
            scheme == Some("https") && host == Some("chromewebstore.google.com")
        }
        _ => true,
    };
    allowed.then(|| body.to_string())
}

fn main() {
    #[cfg(target_os = "linux")]
    {
        // The chrome container uses X11/XWayland (GDK X11 backend + winit X11).
        // Respect an explicitly configured GDK_BACKEND, otherwise force x11.
        if std::env::var_os("GDK_BACKEND").is_none() {
            unsafe { std::env::set_var("GDK_BACKEND", "x11") };
        }
        if gtk::init().is_err() {
            eprintln!(
                "Kikya Browser: could not initialise GTK/WebKitGTK — is an X11 display (or XWayland) available? DISPLAY={:?}",
                std::env::var("DISPLAY").unwrap_or_default()
            );
            std::process::exit(1);
        }
    }

    let args: Vec<String> = std::env::args().collect();
    let base = profiles::base_profile_dir();
    let profile_id = profiles::selected_profile_id(&base, &args);
    let profile = profiles::profile_dir_for(&base, &profile_id);
    profiles::remember_profile(&base, &profile_id);
    let _ = std::fs::create_dir_all(&profile);
    let _ = std::fs::create_dir_all(profile.join(WEB_DATA_SUBDIR));
    // Before anything reads or writes the profile.
    let mut guard = match instance::claim(&profile, url_arg(&args).as_deref()) {
        instance::Claim::Forwarded => return,
        instance::Claim::Owner(guard) => Some(guard),
        instance::Claim::Unguarded => None,
    };
    store::apply_updates(&profile);
    let ext_dir = extensions::ensure_dir(&profile);
    let mut downloads: Vec<DownloadItem> = load_json(&profile.join("downloads.json"));
    // Whatever was still running when the browser stopped did not finish.
    for d in downloads.iter_mut().filter(|d| d.status == "downloading") {
        d.status = "failed".into();
    }

    let config_path = profile.join("config.txt");
    let config = Config::load_or_create(&config_path);

    let mut settings: Settings = load_json(&profile.join("settings.json"));
    settings.theme.sanitize_theme();
    let mut bookmarks: Vec<Entry> = load_json(&profile.join("bookmarks.json"));
    let mut history: Vec<Entry> = load_json(&profile.join("history.json"));

    let mut sync_status = if config.sync_on_start {
        "Not synced yet".to_string()
    } else {
        "Sync on startup off".to_string()
    };
    if config.sync_on_start {
        match sync::sync_now(&profile, &config, &mut bookmarks, &mut history, &mut settings) {
            Ok(s) => {
                if s.pulled_settings {
                    settings.theme.sanitize_theme();
                    save_json(&profile.join("settings.json"), &settings);
                }
                if s.added_bookmarks > 0 || s.added_history > 0 {
                    save_json(&profile.join("bookmarks.json"), &bookmarks);
                    save_json(&profile.join("history.json"), &history);
                    sync_status = format!(
                        "Synced · +{} bookmarks, +{} history",
                        s.added_bookmarks, s.added_history
                    );
                } else {
                    sync_status = "Synced".to_string();
                }
            }
            Err(e) => sync_status = format!("Sync error: {e}"),
        }
    }

    let session: Option<Session> = load_json(&profile.join("session.json"));
    let (initial_tabs, initial_active) = match session {
        Some(s) if !s.tabs.is_empty() => (s.tabs, s.active),
        _ => (Vec::new(), 0),
    };

    let initial_url = url_arg(&args);

    let lang = if !settings.lang.is_empty() {
        sanitize_lang(&settings.lang)
    } else {
        sanitize_lang(&config.language)
    };

    // Security state: blocklist + cached feed immediately, network refresh async.
    let mut sec = SecurityState {
        antiphishing: config.antiphishing,
        feed_enabled: config.antiphishing && config.phishing_feed,
        ..Default::default()
    };
    security::load_blocklist(&profile, &mut sec);
    if config.antiphishing && config.phishing_feed {
        security::load_cached_feed(&profile, &mut sec);
    }
    let security = Arc::new(Mutex::new(sec));
    if config.antiphishing && config.phishing_feed {
        security::spawn_feed_refresh(profile.clone(), security.clone());
    }

    let user_agent = resolve_user_agent(&config.user_agent);
    let profiles_list = profiles::load_profiles(&base);
    let extensions_list = extensions::scan(&profile);
    let zoom_levels = settings.zoom_levels.clone();

    let mut event_loop_builder = EventLoop::<AppEvent>::with_user_event();
    #[cfg(target_os = "linux")]
    event_loop_builder.with_x11();
    let event_loop = event_loop_builder.build().expect("create event loop");
    let proxy = event_loop.create_proxy();
    let account = account::Account::load(&profile);
    let ai = ai::Ai::load(&profile);
    let snow = snow::Snow::load(&profile);
    if let Some(guard) = &mut guard {
        let opened = proxy.clone();
        guard.serve(move |url| {
            let _ = opened.send_event(AppEvent::Open(url));
        });
    }

    let tick_due = if config.suspend_inactive_seconds > 0 {
        Some(Instant::now() + Duration::from_secs(5))
    } else {
        None
    };

    let mut app = App {
        proxy,
        web_context: WebContext::new(Some(profile.join(WEB_DATA_SUBDIR))),
        windows: Vec::new(),
        next_win_id: 1,
        next_id: Arc::new(AtomicU64::new(1)),
        popup_pending: Rc::new(RefCell::new(Vec::new())),
        profile,
        base_profile: base,
        profile_id,
        profiles: profiles_list,
        startup_config: config.clone(),
        config,
        config_path,
        user_agent,
        security,
        smartscreen_ok: false,
        ext_dir,
        extensions: extensions_list,
        extensions_loaded: false,
        bookmarks,
        history,
        downloads,
        confirm_delete: String::new(),
        account,
        store: Default::default(),
        ai,
        snow,
        sync_due: None,
        down_dir: downloads_dir(),
        zoom_levels,
        initial_url,
        initial_tabs,
        initial_active,
        update_version: None,
        update_url: None,
        update_state: "checking".into(),
        lang: lang.clone(),
        startup_lang: lang,
        theme: settings.theme,
        theme_payload_cache: RefCell::new(None),
        ntp_dirty: false,
        saves_pending: false,
        state_due: None,
        pending_state: Vec::new(),
        saves_due: None,
        tick_due,
        dirty_bookmarks: false,
        dirty_history: false,
        dirty_settings: false,
        dirty_session: false,
        sync_status,
        notice: String::new(),
        started: false,
    };
    spawn_update_check(app.proxy.clone());
    event_loop.run_app(&mut app).expect("run event loop");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_pages_use_delegated_rust_driven_scripts() {
        let cfg = Config::default();
        let theme = Theme::default();
        let bookmarks = vec![Entry {
            title: "Example".into(),
            url: "https://example.com/".into(),
            zoom: 0.0,
        }];
        let ntp = ntp_html(&bookmarks, &[], &theme, &cfg);
        // One delegated listener handles every tile/row; no per-row handlers.
        assert!(ntp.contains("[data-url]"), "{ntp}");
        assert!(ntp.contains("ntp_navigate"), "{ntp}");
        assert!(!ntp.contains("querySelectorAll('[data-url]')"), "{ntp}");

        let warn = security::warning_html(
            "https://evil.example/login?a=1&b=2",
            "Lookalike domain",
            &theme,
            "test-token",
        );
        // Buttons carry their IPC payload; one tiny forwarding listener only.
        assert!(warn.contains("data-ipc="), "{warn}");
        assert!(warn.contains("security_continue"), "{warn}");
        assert!(warn.contains("evil.example"), "{warn}");
        assert!(!warn.contains("getElementById('cont')"), "{warn}");
    }

    #[test]
    fn normalize_plain_host_uses_https() {
        let cfg = Config::default();
        assert_eq!(normalize_url_with("example.com", &cfg, None), "https://example.com");
        assert_eq!(normalize_url_with("  github.com/foo ", &cfg, None), "https://github.com/foo");
    }

    #[test]
    fn normalize_keeps_scheme_and_localhost() {
        let cfg = Config::default();
        assert_eq!(
            normalize_url_with("http://192.168.1.1:8080/a", &cfg, None),
            "http://192.168.1.1:8080/a"
        );
        assert_eq!(
            normalize_url_with("localhost:3000/dev", &cfg, None),
            "http://localhost:3000/dev"
        );
        assert_eq!(
            normalize_url_with("127.0.0.1:8080", &cfg, None),
            "http://127.0.0.1:8080"
        );
        assert_eq!(
            normalize_url_with("[::1]:8080/x", &cfg, None),
            "http://[::1]:8080/x"
        );
        // Lookalikes must not be treated as localhost.
        assert_eq!(
            normalize_url_with("localhost.evil.com", &cfg, None),
            "https://localhost.evil.com"
        );
        assert_eq!(
            normalize_url_with("127.evil.com", &cfg, None),
            "https://127.evil.com"
        );
        assert_eq!(
            normalize_url_with("127.0.0.1.evil.com", &cfg, None),
            "https://127.0.0.1.evil.com"
        );
    }

    #[test]
    fn normalize_phrase_becomes_search() {
        let cfg = Config::default();
        let u = normalize_url_with("rust browser", &cfg, None);
        assert!(u.starts_with("https://www.google.com/search?q="), "{u}");
        let u = normalize_url_with("rust browser", &cfg, Some("duckduckgo"));
        assert!(u.starts_with("https://duckduckgo.com/?q="), "{u}");
    }

    #[test]
    fn normalize_empty_is_home_page() {
        let cfg = Config::default();
        assert_eq!(normalize_url_with("", &cfg, None), HOME_URL);
        assert_eq!(normalize_url_with("   ", &cfg, None), HOME_URL);
    }

    #[test]
    fn config_parse_bools_and_numbers() {
        let cfg = Config::parse(
            "home_page = https://example.org\nmax_live_tabs = 99\nmemory_saver = off\nextensions = no\nuser_agent = MyUA/1.0\n",
        );
        assert_eq!(cfg.home_page, "https://example.org");
        assert_eq!(cfg.max_live_tabs, 32);
        assert!(!cfg.memory_saver);
        assert!(!cfg.extensions);
        assert_eq!(cfg.user_agent, "MyUA/1.0");
    }

    #[test]
    fn security_blocks_lookalike_domains() {
        let mut st = SecurityState {
            antiphishing: true,
            ..Default::default()
        };
        assert!(security::check_url(&st, "https://google.com/").is_none());
        assert!(security::check_url(&st, "https://mail.google.com/").is_none());
        assert!(security::check_url(&st, "https://google.co.uk/").is_none());
        assert!(security::check_url(&st, "https://google.evil.com/").is_some());
        assert!(security::check_url(&st, "https://google.co.de/").is_some());
        assert!(security::check_url(&st, "https://apple-support.com/").is_some());
        assert!(security::check_url(&st, "https://google-login.example/").is_some());
        assert!(security::check_url(&st, "https://user@evil.example/").is_some());
        assert!(security::check_url(&st, "https://xn--80ak6aa92e.com/").is_some());
        assert!(security::check_url(&st, "http://[::1]/login").is_some());
        assert!(security::check_url(&st, "http://[::1]/").is_none());
        st.allow_once("https://google-login.example/");
        assert!(security::check_url(&st, "https://google-login.example/").is_none());
    }

    #[test]
    fn host_helpers_handle_credentials_ports_and_ipv6() {
        assert_eq!(host_of("https://user@example.com:8443/path?q=1"), "example.com:8443");
        assert_eq!(host_of("https://[::1]:8443/path"), "[::1]:8443");
        assert_eq!(web_host("https://user@example.com:8443/path"), "example.com");
        assert_eq!(web_host("https://[::1]:8443/path"), "[::1]");
        assert_eq!(web_host("kikya://newtab"), "");
    }

    #[test]
    fn ntp_recent_dedupes_history() {
        let cfg = Config::default();
        let theme = Theme::default();
        let bookmarks = vec![Entry {
            title: "Bookmark".into(),
            url: "https://bookmark.example/".into(),
            zoom: 0.0,
        }];
        let entry = |url: &str| Entry {
            title: url.into(),
            url: url.into(),
            zoom: 0.0,
        };
        let history = vec![
            entry("https://a.example/"),
            entry("https://b.example/"),
            entry("https://a.example/"),
        ];
        let ntp = ntp_html(&bookmarks, &history, &theme, &cfg);
        assert_eq!(ntp.matches("class=\"recent-row\"").count(), 2);
    }

    #[test]
    fn deleted_bookmarks_stay_deleted_after_the_next_sync() {
        let profile = std::env::temp_dir().join(format!("kikya-sync-del-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&profile);
        std::fs::create_dir_all(&profile).unwrap();
        let cfg = Config::default();
        let mut bookmarks: Vec<Entry> = vec![serde_json::from_value(
            json!({"url": "https://a.example/", "title": "A", "zoom": 0.0}),
        )
        .unwrap()];
        let (mut history, mut settings) = (Vec::new(), Settings::default());
        sync::sync_now(&profile, &cfg, &mut bookmarks, &mut history, &mut settings).unwrap();
        bookmarks.clear();
        sync::sync_now(&profile, &cfg, &mut bookmarks, &mut history, &mut settings).unwrap();
        assert!(bookmarks.is_empty());
        let _ = std::fs::remove_dir_all(&profile);
    }

    #[test]
    fn websites_cannot_steer_the_browser() {
        let steer = r#"{"type":"ntp_navigate","url":"https://x.example/"}"#;
        assert!(page_message(Some("https"), None, steer).is_none());
        assert!(page_message(Some("data"), None, steer).is_some());
        assert!(page_message(Some("https"), None, r#"{"type":"shortcut"}"#).is_some());
        let install = r#"{"type":"store_install"}"#;
        let store = Some("chromewebstore.google.com");
        assert!(page_message(Some("https"), store, install).is_some());
        assert!(page_message(Some("https"), Some("evil.example"), install).is_none());
    }

    #[test]
    fn sync_merges_remote_without_wiping_local_language() {
        let profile = std::env::temp_dir().join(format!(
            "kikya-sync-test-{}-{}",
            std::process::id(),
            now_millis()
        ));
        let _ = std::fs::remove_dir_all(&profile);
        std::fs::create_dir_all(&profile).unwrap();
        let cfg = Config::default();
        let mut bookmarks: Vec<Entry> = Vec::new();
        let mut history: Vec<Entry> = Vec::new();
        let mut settings = Settings {
            lang: "uk".into(),
            theme: Theme::default(),
            zoom_levels: Default::default(),
        };
        let first = sync::sync_now(&profile, &cfg, &mut bookmarks, &mut history, &mut settings);
        assert!(first.is_ok());

        let bundle_path = profile.join("sync").join("kikya-sync.json");
        let mut bundle: Value =
            serde_json::from_str(&std::fs::read_to_string(&bundle_path).unwrap()).unwrap();
        bundle["exported_at"] = json!(now_millis() + 5000);
        bundle["settings"]["lang"] = json!("");
        bundle["settings"]["theme"]["accent"] = json!("#112233");
        bundle["bookmarks"] = json!([
            {"url": "https://remote.example/", "title": "", "zoom": 0.0}
        ]);
        std::fs::write(&bundle_path, serde_json::to_string(&bundle).unwrap()).unwrap();

        let pulled = sync::sync_now(&profile, &cfg, &mut bookmarks, &mut history, &mut settings);
        assert!(pulled.is_ok());
        let summary = pulled.unwrap();
        assert!(summary.pulled_settings);
        assert_eq!(summary.added_bookmarks, 1);
        assert_eq!(settings.lang, "uk");
        assert_eq!(settings.theme.accent, "#112233");
        assert_eq!(bookmarks[0].url, "https://remote.example/");
        assert_eq!(bookmarks[0].title, "https://remote.example/");
        let _ = std::fs::remove_dir_all(&profile);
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
        let dir = std::env::temp_dir().join(format!(
            "chromium-rust-test-dl-{}-{}",
            std::process::id(),
            now_millis()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&dir);
        let p = unique_download_path(&dir, "https://x.test/a/rep ort.zip?dl=1", None);
        assert_eq!(p.file_name().unwrap().to_string_lossy(), "rep ort.zip");
        let p2 = unique_download_path(&dir, "https://x.test/a/rep ort.zip?dl=1", None);
        assert_eq!(p2.file_name().unwrap().to_string_lossy(), "rep ort (1).zip");
        let p = unique_download_path(&dir, "https://x.test/get?id=42", None);
        assert_eq!(p.file_name().unwrap().to_string_lossy(), "get");
        let p = unique_download_path(&dir, "https://x.test/a/my%20file%20(1).pdf", None);
        assert_eq!(p.file_name().unwrap().to_string_lossy(), "my file (1).pdf");
        assert_eq!(sanitize_file_name("CON.txt"), "CON_.txt");
        assert_eq!(sanitize_file_name("lpt1"), "lpt1_");
        assert_eq!(sanitize_file_name("a\u{0007}b.txt"), "a_b.txt");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn download_keeps_engine_suggested_name_and_extension() {
        let dir = std::env::temp_dir().join(format!(
            "chromium-rust-test-dl-suggested-{}-{}",
            std::process::id(),
            now_millis()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&dir);

        // WebView2 passes the Content-Disposition filename (often with a real
        // media extension) as the suggested path; it must not be replaced by
        // an extension-less URL segment such as `/stream/42`.
        let p = unique_download_path(
            &dir,
            "https://cdn.test/stream/42",
            Some(&Path::new("Downloads").join("holiday clip.mp4")),
        );
        assert_eq!(p.file_name().unwrap().to_string_lossy(), "holiday clip.mp4");

        // A suggested name without an extension borrows the URL extension.
        let p = unique_download_path(
            &dir,
            "https://cdn.test/media/movie.mp4",
            Some(&Path::new("Downloads").join("video")),
        );
        assert_eq!(p.file_name().unwrap().to_string_lossy(), "video.mp4");

        // Unsafe characters and duplicate names are still handled.
        let p = unique_download_path(
            &dir,
            "https://cdn.test/x",
            Some(&Path::new("Downloads").join("bad<name>.mp4")),
        );
        assert_eq!(p.file_name().unwrap().to_string_lossy(), "bad_name_.mp4");
        let p = unique_download_path(
            &dir,
            "https://cdn.test/x",
            Some(&Path::new("Downloads").join("bad<name>.mp4")),
        );
        assert_eq!(
            p.file_name().unwrap().to_string_lossy(),
            "bad_name_ (1).mp4"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn user_agent_auto_keeps_native_engine_ua() {
        assert_eq!(resolve_user_agent("auto"), None);
        assert_eq!(resolve_user_agent("  AUTO "), None);
        assert_eq!(resolve_user_agent(""), None);
        assert_eq!(
            resolve_user_agent("CustomUA/1.0"),
            Some("CustomUA/1.0".to_string())
        );
    }

    #[test]
    fn browser_args_carry_only_a_custom_user_agent() {
        let mut cfg = Config::default();
        assert!(!browser_args(&cfg, "en").contains("--user-agent"));
        cfg.user_agent = "My UA/1.0 (x) \" --no-sandbox".into();
        let args = browser_args(&cfg, "en");
        assert!(args.contains("--user-agent=\"My UA/1.0 (x)  --no-sandbox\""));
        assert_eq!(args.matches('"').count(), 2);
    }

    #[test]
    fn browser_args_avoid_known_lag_flags() {
        let cfg = Config::default();
        let args = browser_args(&cfg, "en");
        assert!(!args.contains("--process-per-site"));
        assert!(!args.contains("--js-flags"));
        assert!(!args.contains("--disable-hang-monitor"));
        assert!(!args.contains("msSmartScreenProtection"));
        assert!(!args.contains("--renderer-process-limit"));
        assert!(args.contains("--lang=en"));
        assert!(browser_args(&cfg, "uk").contains("--lang=uk"));
    }

    #[test]
    fn session_snapshot_keeps_tabs_on_last_window_close() {
        let tabs = vec![
            ("kikya://newtab".to_string(), "New Tab".to_string(), 1.0),
            ("https://a.example/".to_string(), "A".to_string(), 1.0),
            ("https://b.example/".to_string(), "B".to_string(), 1.25),
        ];
        // Active tab is https://b.example/ (position 2); the start page and
        // any data: URL are skipped, so the active index is remapped.
        let mut with_data = tabs.clone();
        with_data.insert(
            1,
            ("data:text/html,hi".to_string(), "data".to_string(), 1.0),
        );
        let session = session_from_tabs(with_data, Some(3)).expect("session");
        assert_eq!(session.tabs.len(), 2);
        assert_eq!(session.tabs[0].url, "https://a.example/");
        assert_eq!(session.tabs[1].url, "https://b.example/");
        assert_eq!(session.tabs[1].zoom, 1.25);
        assert_eq!(session.active, 1);

        // If the active tab is a start page, the first saved tab is active.
        let session = session_from_tabs(tabs, Some(0)).expect("session");
        assert_eq!(session.active, 0);
        // Nothing restorable -> no session.
        assert!(
            session_from_tabs(
                vec![("kikya://newtab".to_string(), "New Tab".to_string(), 1.0)],
                Some(0)
            )
            .is_none()
        );

        // Final snapshot written before the last window is removed must stay
        // intact after the exit flush (which runs with no windows left and
        // therefore must not call write_session_file(None)).
        let dir = std::env::temp_dir().join(format!(
            "chromium-rust-test-session-close-{}-{}",
            std::process::id(),
            now_millis()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&dir);
        write_session_file(&dir, Some(&session));
        let saved: Session = serde_json::from_str(
            &std::fs::read_to_string(dir.join("session.json")).expect("session.json"),
        )
        .expect("valid session json");
        assert_eq!(saved.tabs.len(), 2);
        assert_eq!(saved.tabs[0].url, "https://a.example/");
        // A genuinely empty window set removes the file.
        write_session_file(&dir, None);
        assert!(!dir.join("session.json").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
