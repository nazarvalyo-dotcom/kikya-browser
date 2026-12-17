//! Human-editable configuration (`config.txt` inside the active profile).
//!
//! The file is plain text (`key = value`, `#` starts a comment) so it can be
//! edited in Notepad. On first run a fully commented copy with the defaults
//! is written next to `bookmarks.json` / `settings.json`.

use std::path::Path;

#[derive(Clone, Debug)]
pub(crate) struct Config {
    /// Home button target. `kikya://home` means the built-in start page.
    pub(crate) home_page: String,
    /// New-tab target. Empty means "same as home_page".
    pub(crate) new_tab_page: String,
    /// `google`, `duckduckgo`, `bing`, `brave`, `startpage`, `wikipedia`,
    /// `yandex` or a custom URL template containing `{query}`.
    pub(crate) search_engine: String,
    /// `auto` (detected from the installed WebView2 runtime) or a custom UA.
    pub(crate) user_agent: String,
    /// Default site language for fresh profiles ("" = keep settings.json).
    pub(crate) language: String,
    /// How many live renderers stay in memory before LRU discarding kicks in.
    pub(crate) max_live_tabs: usize,
    /// Lower WebView2 memory usage for background tabs.
    pub(crate) memory_saver: bool,
    /// Suspend a background tab after this many seconds of inactivity
    /// (0 = never suspend; suspended pages resume exactly where they were).
    pub(crate) suspend_inactive_seconds: u64,
    /// Load unpacked extensions from `<profile>/extensions`.
    pub(crate) extensions: bool,
    /// WebView2 SmartScreen reputation checking.
    pub(crate) smartscreen: bool,
    /// Built-in anti-phishing heuristics + blocklist + OpenPhish feed.
    pub(crate) antiphishing: bool,
    /// Download the public OpenPhish feed in the background (cached on disk).
    pub(crate) phishing_feed: bool,
    /// Shared folder for bookmarks/history/preferences sync.
    /// Empty = `<profile>/sync`; point it at OneDrive/Dropbox/Nextcloud to sync
    /// across machines. Environment variables like %USERPROFILE% are expanded.
    pub(crate) sync_dir: String,
    /// Merge the sync folder on startup and keep it updated after changes.
    pub(crate) sync_on_start: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            home_page: "kikya://home".into(),
            new_tab_page: String::new(),
            search_engine: "google".into(),
            user_agent: "auto".into(),
            language: String::new(),
            max_live_tabs: 4,
            memory_saver: true,
            suspend_inactive_seconds: 120,
            extensions: true,
            smartscreen: true,
            antiphishing: true,
            phishing_feed: true,
            sync_dir: String::new(),
            sync_on_start: true,
        }
    }
}

fn parse_bool(s: &str, fallback: bool) -> bool {
    match s.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" | "enabled" | "увімк" | "так" => true,
        "0" | "false" | "no" | "off" | "disabled" | "вимк" | "ні" => false,
        _ => fallback,
    }
}

impl Config {
    pub(crate) fn load_or_create(path: &Path) -> Self {
        match std::fs::read_to_string(path) {
            Ok(text) => Self::parse(&text),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let cfg = Config::default();
                let _ = cfg.write_default(path);
                cfg
            }
            Err(e) => {
                // Never overwrite a config we merely failed to read (permissions,
                // sharing violation, I/O error); use defaults in memory instead.
                eprintln!(
                    "Kikya Browser: could not read {}: {e}; using defaults",
                    path.display()
                );
                Config::default()
            }
        }
    }

    pub(crate) fn parse(text: &str) -> Self {
        let mut cfg = Config::default();
        for raw in text.lines() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') || line.starts_with(';') || line.starts_with('[') {
                continue;
            }
            let Some((k, v)) = line.split_once('=') else { continue };
            let key = k.trim().to_ascii_lowercase().replace('-', "_");
            let val = v.trim().trim_matches('"').to_string();
            match key.as_str() {
                "home_page" | "homepage" | "home" => {
                    if !val.is_empty() {
                        cfg.home_page = val;
                    }
                }
                "new_tab_page" | "newtab" | "new_tab" => cfg.new_tab_page = val,
                "search_engine" | "search" => {
                    if !val.is_empty() {
                        cfg.search_engine = val;
                    }
                }
                "user_agent" | "useragent" | "ua" => {
                    cfg.user_agent = if val.is_empty() { "auto".into() } else { val };
                }
                "language" | "lang" => cfg.language = val,
                "max_live_tabs" | "live_tabs" => {
                    if let Ok(n) = val.parse::<usize>() {
                        cfg.max_live_tabs = n.clamp(1, 32);
                    }
                }
                "memory_saver" | "low_memory" => cfg.memory_saver = parse_bool(&val, cfg.memory_saver),
                "suspend_inactive_seconds" | "suspend_after" => {
                    if let Ok(n) = val.parse::<u64>() {
                        cfg.suspend_inactive_seconds = n.min(86_400);
                    }
                }
                "extensions" | "extensions_enabled" => cfg.extensions = parse_bool(&val, cfg.extensions),
                "smartscreen" | "smart_screen" => cfg.smartscreen = parse_bool(&val, cfg.smartscreen),
                "antiphishing" | "anti_phishing" => {
                    cfg.antiphishing = parse_bool(&val, cfg.antiphishing)
                }
                "phishing_feed" => cfg.phishing_feed = parse_bool(&val, cfg.phishing_feed),
                "sync_dir" | "sync_folder" => cfg.sync_dir = val,
                "sync_on_start" | "sync_on_startup" | "sync_auto" => {
                    cfg.sync_on_start = parse_bool(&val, cfg.sync_on_start)
                }
                _ => {}
            }
        }
        cfg
    }

    pub(crate) fn write_default(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let text = format!(
            "# Kikya Browser configuration\n\
# Plain text: key = value. Lines starting with # are comments.\n\
# Most changes apply immediately after \"Reload config\" in the menu;\n\
# user_agent and extensions need a browser restart.\n\
\n\
# --- Start page ---\n\
# kikya://home = built-in start page. You can also use any https:// URL.\n\
home_page = {home_page}\n\
# Empty = same as home_page.\n\
new_tab_page = {new_tab_page}\n\
# google | duckduckgo | bing | brave | startpage | wikipedia | yandex\n\
# or a URL template containing {{query}}, e.g.\n\
# search_engine = https://example.com/search?q={{query}}\n\
search_engine = {search_engine}\n\
\n\
# --- Identity ---\n\
# auto = detected from the installed WebView2 runtime, or paste a custom UA.\n\
user_agent = {user_agent}\n\
# Site language for new profiles, e.g. en, uk, de. Empty = system.\n\
language = {language}\n\
\n\
# --- Performance / WebView2 resources ---\n\
# Maximum live tab renderers before old background tabs are discarded (1-32).\n\
max_live_tabs = {max_live_tabs}\n\
# Lower WebView2 memory usage for inactive tabs.\n\
memory_saver = {memory_saver}\n\
# Suspend a background tab after N seconds idle (0 = never). Pages resume\n\
# with their full state when you switch back.\n\
suspend_inactive_seconds = {suspend_inactive_seconds}\n\
\n\
# --- Features ---\n\
# Load unpacked extensions from the profile's extensions folder.\n\
extensions = {extensions}\n\
# Microsoft SmartScreen reputation checking (WebView2).\n\
smartscreen = {smartscreen}\n\
# Anti-phishing checks: blocklist, brand impersonation, OpenPhish feed.\n\
antiphishing = {antiphishing}\n\
phishing_feed = {phishing_feed}\n\
\n\
# --- Sync ---\n\
# Shared folder (OneDrive/Dropbox/Nextcloud/network drive) used to sync\n\
# bookmarks, history and preferences. Empty = <profile>/sync.\n\
# Environment variables like %USERPROFILE% are expanded.\n\
sync_dir = {sync_dir}\n\
sync_on_start = {sync_on_start}\n",
            home_page = self.home_page,
            new_tab_page = self.new_tab_page,
            search_engine = self.search_engine,
            user_agent = self.user_agent,
            language = self.language,
            max_live_tabs = self.max_live_tabs,
            memory_saver = self.memory_saver,
            suspend_inactive_seconds = self.suspend_inactive_seconds,
            extensions = self.extensions,
            smartscreen = self.smartscreen,
            antiphishing = self.antiphishing,
            phishing_feed = self.phishing_feed,
            sync_dir = self.sync_dir,
            sync_on_start = self.sync_on_start,
        );
        std::fs::write(path, text)
    }

    /// Target of the Home button (empty/internal maps to the start page).
    pub(crate) fn home_target(&self) -> String {
        if self.home_page.trim().is_empty() {
            "kikya://home".into()
        } else {
            self.home_page.trim().to_string()
        }
    }

    /// Target of a new tab (falls back to home).
    pub(crate) fn new_tab_target(&self) -> String {
        if self.new_tab_page.trim().is_empty() {
            self.home_target()
        } else {
            self.new_tab_page.trim().to_string()
        }
    }
}
