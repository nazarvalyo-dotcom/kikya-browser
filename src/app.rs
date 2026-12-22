//! Application state machine: multi-window browser shell, tabs, chrome IPC,
//! security, config, sync, profiles, extensions and WebView2 resource tuning.

use super::*;

pub(crate) fn rect(x: u32, y: u32, w: u32, h: u32) -> Rect {
    Rect {
        position: LogicalPosition::new(x as i32, y as i32).into(),
        size: LogicalSize::new(w, h).into(),
    }
}

/// Starts the downloaded Linux update and returns true when a relaunch was
/// spawned. AppImages run in place; portable `.tar.gz` archives are unpacked
/// after this process exits and installed via their `install.sh` (or copied
/// over the current executable when running portably).
#[cfg(target_os = "linux")]
fn spawn_linux_update(path: &std::path::Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    use std::process::{Command, Stdio};

    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("");
    if ext.eq_ignore_ascii_case("AppImage") {
        if std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).is_err() {
            return false;
        }
        return Command::new(path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .is_ok();
    }
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    if !name.to_ascii_lowercase().ends_with(".tar.gz") {
        return false;
    }
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    // Validate/unpack the archive before exiting the browser so a corrupt or
    // incompatible download surfaces an error instead of closing the app.
    let stage = PathBuf::from(format!("{}.stage", path.to_string_lossy()));
    let _ = std::fs::remove_dir_all(&stage);
    if std::fs::create_dir_all(&stage).is_err() {
        return false;
    }
    let unpacked = Command::new("tar")
        .arg("-xzf")
        .arg(path)
        .arg("-C")
        .arg(&stage)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    let has_binary = unpacked
        && std::fs::read_dir(&stage)
            .map(|entries| {
                entries.flatten().any(|e| {
                    let p = e.path();
                    p.is_dir() && p.join("kikya-browser").is_file()
                })
            })
            .unwrap_or(false);
    if !has_binary {
        let _ = std::fs::remove_dir_all(&stage);
        return false;
    }
    let script = r#"
sleep 1
TAR="$1"
EXE="$2"
STAGE="${TAR}.stage"
DIR=$(find "$STAGE" -mindepth 1 -maxdepth 1 -type d | head -n 1)
if [ -z "$DIR" ] || [ ! -f "$DIR/kikya-browser" ]; then
  echo "update: staged archive is missing kikya-browser" >&2
  rm -rf "$STAGE"
  exit 1
fi
DATA_HOME="${XDG_DATA_HOME:-$HOME/.local/share}"
BIN_HOME="${XDG_BIN_HOME:-$HOME/.local/bin}"
TARGET="$BIN_HOME/kikya-browser"
REAL=$(readlink -f "$EXE" 2>/dev/null || printf '%s' "$EXE")
case "$REAL" in
  "$DATA_HOME"/*) INSTALLED=1 ;;
  *) INSTALLED=0 ;;
esac
replace_exe() {
  cp -f "$DIR/kikya-browser" "$REAL.new" 2>/dev/null \
    && chmod +x "$REAL.new" 2>/dev/null \
    && mv -f "$REAL.new" "$REAL" 2>/dev/null
}
if [ "$INSTALLED" = 1 ]; then
  if [ -f "$DIR/install.sh" ]; then "$DIR/install.sh" >/dev/null 2>&1 || true; fi
  if [ -x "$TARGET" ]; then
    rm -rf "$STAGE"; rm -f "$TAR"
    exec "$TARGET"
  fi
  if replace_exe; then
    rm -rf "$STAGE"; rm -f "$TAR"
    exec "$REAL"
  fi
else
  if replace_exe; then
    rm -rf "$STAGE"; rm -f "$TAR"
    exec "$REAL"
  fi
  if [ -f "$DIR/install.sh" ]; then "$DIR/install.sh" >/dev/null 2>&1 || true; fi
  if [ -x "$TARGET" ]; then
    rm -rf "$STAGE"; rm -f "$TAR"
    exec "$TARGET"
  fi
fi
echo "update: could not install or relaunch Kikya Browser" >&2
rm -rf "$STAGE"
exit 1
"#;
    let log = std::fs::File::create(path.with_extension("update.log")).ok();
    let mut cmd = Command::new("sh");
    cmd.arg("-c")
        .arg(script)
        .arg("kikya-update")
        .arg(path)
        .arg(&exe)
        .stdin(Stdio::null())
        .stdout(Stdio::null());
    if let Some(f) = log {
        cmd.stderr(Stdio::from(f));
    } else {
        cmd.stderr(Stdio::null());
    }
    match cmd.spawn() {
        Ok(_) => true,
        Err(_) => {
            let _ = std::fs::remove_dir_all(&stage);
            false
        }
    }
}

/// Site language choices (rendered into the menu by Rust).
pub(crate) const LANGS: &[(&str, &str)] = &[
    ("", "System default"),
    ("en", "English"),
    ("uk", "Українська"),
    ("ru", "Русский"),
    ("de", "Deutsch"),
    ("es", "Español"),
    ("fr", "Français"),
    ("pl", "Polski"),
    ("zh-CN", "中文"),
    ("ja", "日本語"),
];

const ICON_X: &str = r#"<svg viewBox="0 0 24 24"><path d="M19 6.41 17.59 5 12 10.59 6.41 5 5 6.41 10.59 12 5 17.59 6.41 19 12 13.41 17.59 19 19 17.59 13.41 12z"/></svg>"#;
const ICON_EXT: &str = r#"<svg viewBox="0 0 24 24"><path d="M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6"/><path d="M15 3h6v6"/><path d="M10 14 21 3"/></svg>"#;

/// Stamps the tab if its page is producing sound right now.
fn note_audio(tab: &mut Tab, now: Instant) {
    if tab.engine.as_ref().is_some_and(|e| e.is_playing_audio()) {
        tab.last_audio = Some(now);
    }
}

/// A playing tab, or one that was playing moments ago (track change, buffering,
/// short pause), is never put into low memory, suspended or discarded.
fn audio_protected(last_audio: Option<Instant>, now: Instant) -> bool {
    last_audio.is_some_and(|t| now.saturating_duration_since(t) < AUDIO_GRACE)
}

const AUDIO_GRACE: Duration = Duration::from_secs(10 * 60);

#[inline]
pub(crate) fn esc(s: &str) -> String {
    html_escape(s)
}

#[inline]
pub(crate) fn ipc_attr(v: Value) -> String {
    esc(&v.to_string())
}

fn menu_ipc(label: &str, sub: &str, msg: Value, keep: bool, checked: bool) -> String {
    let mut s = format!(
        "<div class=\"item{}{}\" data-ipc=\"{}\"{}>",
        if checked { " sel" } else { "" },
        "",
        ipc_attr(msg),
        if keep { "" } else { " data-close=\"1\"" },
    );
    if checked {
        s.push_str("<span class=\"check\">✓</span>");
    }
    s.push_str(&format!("<span class=\"ti\">{}</span>", esc(label)));
    if !sub.is_empty() {
        s.push_str(&format!("<span class=\"ur\">{}</span>", esc(sub)));
    }
    s.push_str("</div>");
    s
}

fn menu_static(label: &str, sub: &str, checked: bool) -> String {
    let mut s = format!(
        "<div class=\"item static{}\">",
        if checked { " sel" } else { "" }
    );
    if checked {
        s.push_str("<span class=\"check\">✓</span>");
    }
    s.push_str(&format!("<span class=\"ti\">{}</span>", esc(label)));
    if !sub.is_empty() {
        s.push_str(&format!("<span class=\"ur\">{}</span>", esc(sub)));
    }
    s.push_str("</div>");
    s
}

fn menu_panel(label: &str, kind: &str) -> String {
    format!(
        "<div class=\"item\" data-panel=\"{}\"><span class=\"ti\">{}</span></div>",
        esc(kind),
        esc(label)
    )
}

fn render_link_list<'a>(items: impl Iterator<Item = &'a Entry>) -> String {
    let mut out = String::new();
    let mut any = false;
    for it in items {
        any = true;
        let title = if it.title.trim().is_empty() { &it.url } else { &it.title };
        out.push_str(&format!(
            "<div class=\"item\" data-ipc=\"{}\" data-close=\"1\" title=\"{}\"><span class=\"ti\">{}</span><span class=\"ur\">{}</span></div>",
            ipc_attr(json!({"type": "open_url", "url": it.url})),
            esc(&it.url),
            esc(title),
            esc(&it.url),
        ));
    }
    if !any {
        out.push_str("<div class=\"empty\">Nothing here yet</div>");
    }
    out
}

fn panel_title(kind: &str) -> &'static str {
    match kind {
        "bookmarks" => "Bookmarks",
        "history" => "History",
        "downloads" => "Downloads",
        "menu" => "Menu",
        "customize" => "Customize appearance",
        "extensions" => "Extensions",
        "sync" => "Sync",
        "profiles" => "Profiles",
        "config" => "Config",
        "security" => "Privacy & security",
        _ => "",
    }
}

pub(crate) fn panel_kind_valid(kind: &str) -> bool {
    matches!(
        kind,
        "menu"
            | "bookmarks"
            | "history"
            | "downloads"
            | "customize"
            | "extensions"
            | "sync"
            | "profiles"
            | "config"
            | "security"
    )
}

impl App {
    // ===================== Small helpers =====================

    fn win_idx(&self, wid: u64) -> Option<usize> {
        self.windows.iter().position(|w| w.id == wid)
    }

    fn window_for_tab(&self, tab_id: u64) -> Option<u64> {
        self.windows
            .iter()
            .find(|w| w.tabs.iter().any(|t| t.id == tab_id))
            .map(|w| w.id)
    }

    fn find_tab_mut(&mut self, tab_id: u64) -> Option<(u64, &mut Tab)> {
        for w in self.windows.iter_mut() {
            let wid = w.id;
            if let Some(t) = w.tabs.iter_mut().find(|t| t.id == tab_id) {
                return Some((wid, t));
            }
        }
        None
    }

    /// Temporarily removes a window from the list so methods can access both
    /// the window state and the app-wide state without borrow conflicts.
    pub(crate) fn with_win<R>(
        &mut self,
        wid: u64,
        f: impl FnOnce(&mut App, &mut WinCtx) -> R,
    ) -> Option<R> {
        let idx = self.win_idx(wid)?;
        let mut w = self.windows.remove(idx);
        let r = f(self, &mut w);
        self.windows.insert(idx, w);
        Some(r)
    }

    fn base_chrome_height(&self) -> u32 {
        self.theme.chrome_height()
    }

    fn chrome_base_height(&self, w: &WinCtx) -> u32 {
        let base = self.base_chrome_height();
        if w.find_open {
            CHROME_H_FIND
                .saturating_sub(CHROME_H - base)
                .min(w.size.1.saturating_sub(120).max(base))
        } else {
            base
        }
    }

    fn chrome_height(&self, w: &WinCtx) -> u32 {
        let base = self.base_chrome_height();
        if w.popup_open {
            CHROME_H_POPUP.min(w.size.1.saturating_sub(120).max(base))
        } else {
            self.chrome_base_height(w)
        }
    }

    fn content_height(&self, w: &WinCtx) -> u32 {
        w.size.1.saturating_sub(self.chrome_base_height(w)).max(10)
    }

    fn frame_inset(w: &WinCtx) -> u32 {
        if w.maximized || !cfg!(windows) {
            0
        } else {
            FRAME_INSET
        }
    }

    // ===================== Layout =====================

    pub(crate) fn apply_layout(&self, w: &mut WinCtx) {
        let (width, height) = w.size;
        let inset = Self::frame_inset(w);
        let inner_w = width.saturating_sub(inset * 2).max(10);
        // The KanatAI panel takes the right side of the page area.
        let side = self.ai.width(w.id, w.window.scale_factor(), inner_w);
        let page_w = inner_w - side;
        let chrome_h = self.chrome_height(w);
        let chrome_rect = (inset, inset, inner_w, chrome_h);
        let chrome_rect_changed = w.last_chrome_rect != Some(chrome_rect);
        if chrome_rect_changed {
            w.last_chrome_rect = Some(chrome_rect);
            if let Some(chrome) = &w.chrome {
                let _ = chrome.set_bounds(rect(
                    chrome_rect.0,
                    chrome_rect.1,
                    chrome_rect.2,
                    chrome_rect.3,
                ));
            }
            #[cfg(target_os = "linux")]
            if let Some(chrome) = &w.chrome {
                use gtk::prelude::WidgetExt;
                if let Some(top) = chrome.webview().toplevel() {
                    let sf = w.window.scale_factor().max(0.1);
                    let lx = (chrome_rect.0 as f64 / sf).round() as i32;
                    let ly = (chrome_rect.1 as f64 / sf).round() as i32;
                    let lw = ((chrome_rect.2 as f64 / sf).round() as i32).max(1);
                    let lh = ((chrome_rect.3 as f64 / sf).round() as i32).max(1);
                    if let Some(gw) = top.window() {
                        gw.move_(lx, ly);
                        gw.resize(lw, lh);
                    }
                    top.size_allocate(&gtk::Allocation::new(0, 0, lw, lh));
                }
            }
        }
        let base_h = self.chrome_base_height(w);
        let content_y = inset + base_h;
        let content_h = height.saturating_sub(content_y + inset).max(10);
        self.ai.set_bounds(w.id, inset + page_w, content_y, side, content_h);
        if !w.popup_open {
            w.chrome_raised = false;
        }
        let new_mounted = w
            .tabs
            .iter()
            .any(|t| t.engine.is_some() && t.last_bounds.is_none());
        let needs_raise = w.popup_open && (!w.chrome_raised || chrome_rect_changed || new_mounted);
        #[cfg(not(any(windows, target_os = "linux")))]
        let _ = needs_raise;
        #[cfg(windows)]
        if needs_raise
            && let Some(chrome) = &w.chrome {
                let hwnd = chrome.hwnd();
                unsafe {
                    let _ = SetWindowPos(
                        hwnd.0,
                        std::ptr::null_mut(),
                        0,
                        0,
                        0,
                        0,
                        0x0001 | 0x0002,
                    );
                }
                w.chrome_raised = true;
            }
        #[cfg(target_os = "linux")]
        if needs_raise {
            if let Some(chrome) = &w.chrome {
                use gtk::prelude::WidgetExt;
                if let Some(top) = chrome.webview().toplevel() {
                    if let Some(win) = top.window() {
                        win.raise();
                        w.chrome_raised = true;
                    }
                }
            }
        }
        let active_id = w.active_id;
        for tab in &mut w.tabs {
            if tab.suspended {
                continue;
            }
            let Some(engine) = &tab.engine else { continue };
            let visible = Some(tab.id) == active_id;
            let want = (visible, inset as i32, content_y as i32, page_w, content_h);
            if tab.last_bounds == Some(want) {
                continue;
            }
            engine.set_visible(visible);
            engine.set_bounds(rect(inset, content_y, page_w, content_h));
            tab.last_bounds = Some(want);
        }
    }

    // ===================== State push (debounced, timer-driven) =====================

    fn schedule_state_flush(&mut self, delay: Duration) {
        let due = Instant::now() + delay;
        if self.state_due.is_none_or(|t| due < t) {
            self.state_due = Some(due);
        }
    }

    /// Queues a chrome-state update for one window. Use this for local
    /// changes (active tab, navigation, zoom, find, maximize…). Global
    /// changes use `push_state_all` instead.
    fn push_state(&mut self, wid: u64) {
        if self.win_idx(wid).is_none() {
            return;
        }
        if !self.pending_state.contains(&wid) {
            self.pending_state.push(wid);
        }
        self.schedule_state_flush(Duration::from_millis(16));
    }

    pub(crate) fn push_state_all(&mut self) {
        self.pending_state.clear();
        self.pending_state.extend(self.windows.iter().map(|w| w.id));
        self.schedule_state_flush(Duration::from_millis(16));
    }

    fn active_tab<'a>(&self, w: &'a WinCtx) -> Option<&'a Tab> {
        let id = w.active_id?;
        w.tabs.iter().find(|t| t.id == id)
    }

    fn active_bookmarked(&self, w: &WinCtx) -> bool {
        self.active_tab(w)
            .map(|t| self.bookmarks.iter().any(|b| b.url == t.url))
            .unwrap_or(false)
    }

    /// Runs `f` with the cached theme payload, rebuilding it (theme JSON key +
    /// full derived CSS + preset info) only when the theme actually changed.
    fn with_theme_payload<R>(&self, f: impl FnOnce(&Value) -> R) -> R {
        {
            let cache = self.theme_payload_cache.borrow();
            if let Some((theme, payload)) = cache.as_ref()
                && *theme == self.theme {
                    return f(payload);
                }
        }
        let (name, preset_id) = crate::theme::preset_info(&self.theme);
        let payload = json!({
            "theme": &self.theme,
            "themeKey": serde_json::to_string(&self.theme).unwrap_or_default(),
            "themeCss": crate::theme::theme_css(&self.theme),
            "themeName": name,
            "themePresetId": preset_id,
        });
        let mut cache = self.theme_payload_cache.borrow_mut();
        *cache = Some((self.theme.clone(), payload));
        f(&cache.as_ref().expect("cache filled").1)
    }

    /// Lightweight theme update: only the theme payload is sent to the chrome
    /// UIs (no full state, no history/bookmarks serialization). Used while the
    /// user drags sliders in the Customize panel.
    fn send_theme_all(&mut self) {
        let (p, key) = self.with_theme_payload(|tp| {
            (
                tp.to_string(),
                tp["themeKey"].as_str().unwrap_or("").to_string(),
            )
        });
        let script = format!("window.__rustTheme({p});");
        for w in &mut self.windows {
            if let Some(chrome) = &w.chrome
                && chrome.evaluate_script(&script).is_ok()
            {
                w.last_theme_key = key.clone();
            }
        }
    }

    fn commit_theme(&mut self, theme: Theme) {
        let radius_changed = theme.radius != self.theme.radius;
        let surface_changed = theme.surface != self.theme.surface;
        let density_changed = theme.density != self.theme.density;
        self.theme = theme;
        self.save_settings();
        for w in &self.windows {
            if surface_changed {
                apply_frame_brush(w.window.as_ref(), &self.theme.surface);
            }
            if radius_changed {
                apply_rounded_corners(w.window.as_ref(), self.theme.radius);
            }
        }
        if density_changed {
            // Density changes the chrome height, so chrome/content WebView
            // bounds must be recomputed even if Rust layout constants match.
            let ids: Vec<u64> = self.windows.iter().map(|w| w.id).collect();
            for id in ids {
                self.with_win(id, |app, w| app.apply_layout(w));
            }
        }
        if self.windows.iter().any(|w| w.popup_open) {
            // Keep the start page behind the Customize panel stable while the
            // user drags sliders; refresh it once the panel closes.
            self.ntp_dirty = true;
        } else {
            self.refresh_start_tabs();
        }
    }

    fn push_state_win(&self, w: &mut WinCtx) {
        let Some(chrome) = &w.chrome else { return };
        let active = self.active_tab(w);
        let bookmarked = self.active_bookmarked(w);
        let address = active
            .map(|t| {
                if is_start_url(&t.url) || t.url.starts_with("data:") {
                    String::new()
                } else {
                    t.url.clone()
                }
            })
            .unwrap_or_default();
        let (panel_kind, panel_title, panel_html) = match &w.panel_kind {
            Some(kind) => (
                Some(kind.clone()),
                panel_title(kind).to_string(),
                self.render_panel(w, kind),
            ),
            None => (None, String::new(), String::new()),
        };
        // Tab display data (favicon host/letter) is derived once in Rust so
        // the UI script does no URL parsing or monogram computation.
        let tabs: Vec<Value> = w
            .tabs
            .iter()
            .map(|t| {
                let host = web_host(&t.url);
                let letter = monogram(&t.title, &t.url);
                let frozen = t.engine.is_none() || Some(t.id) != w.active_id;
                let icon_key = if t.loading {
                    "spin".to_string()
                } else if host.is_empty() {
                    format!("l:{letter}")
                } else {
                    format!("h:{host}")
                };
                let favicon = if host.is_empty() {
                    String::new()
                } else {
                    format!(
                        "https://www.google.com/s2/favicons?domain={}&sz=32",
                        percent_encode(&host)
                    )
                };
                json!({
                    "id": t.id, "title": t.title, "url": t.url,
                    "loading": t.loading, "frozen": frozen,
                    "host": host, "letter": letter,
                    "iconKey": icon_key, "favicon": favicon,
                })
            })
            .collect();
        let dl_active = self
            .downloads
            .iter()
            .filter(|d| d.status == "downloading")
            .count();
        let loading = active.map(|t| t.loading).unwrap_or(false);
        let can_back = active.and_then(|t| t.engine.as_ref()).map(|e| e.can_back()).unwrap_or(false);
        let can_forward = active.and_then(|t| t.engine.as_ref()).map(|e| e.can_forward()).unwrap_or(false);
        let js = self.with_theme_payload(|theme_payload| {
            let key = theme_payload["themeKey"].as_str().unwrap_or("");
            // Only send the (large) derived CSS when this window has not seen
            // this theme yet; lightweight patches arrive via __rustTheme.
            let send_css = key != w.last_theme_key;
            let state = json!({
                "tabs": tabs,
                "activeId": w.active_id,
                "maximized": w.maximized,
                "nativeDecor": !cfg!(windows),
                "address": address,
                "addrDisplay": display_address(&address),
                "loading": loading,
                "canBack": can_back,
                "canForward": can_forward,
                "bookmarked": bookmarked,
                "kiko": self.ai.kiko_state(),
                "findOpen": w.find_open,
                "dlActive": dl_active,
                "notice": self.notice,
                "theme": &theme_payload["theme"],
                "themeKey": &theme_payload["themeKey"],
                "themeCss": if send_css { &theme_payload["themeCss"] } else { &Value::Null },
                "themeName": &theme_payload["themeName"],
                "themePresetId": &theme_payload["themePresetId"],
                "panelKind": panel_kind,
                "panelTitle": panel_title,
                "panelHtml": panel_html,
                "version": APP_VERSION,
            });
            serde_json::to_string(&state).ok()
        });
        if let Some(js) = js {
            if w.last_state_json.as_deref() == Some(js.as_str()) {
                return;
            }
            let script = format!("window.__rustSetState({js});");
            if chrome.evaluate_script(&script).is_ok() {
                w.last_state_json = Some(js);
                // Chrome.html applies themeCss inside __rustSetState, so the
                // window has now seen this theme key.
                let key = self.with_theme_payload(|tp| {
                    tp["themeKey"].as_str().unwrap_or("").to_string()
                });
                w.last_theme_key = key;
            }
        }
    }

    // ===================== Panels (rendered to HTML in Rust) =====================

    fn render_panel(&self, w: &WinCtx, kind: &str) -> String {
        match kind {
            "menu" => self.render_menu(w),
            "bookmarks" => render_link_list(self.bookmarks.iter()),
            "history" => render_link_list(self.history.iter().take(80)),
            "downloads" => self.render_downloads(),
            "customize" => crate::theme::customize_panel_html(&self.theme) + &self.render_snow(),
            "extensions" => self.render_store() + &self.render_extensions(),
            "sync" => self.render_account() + &self.render_sync(),
            "profiles" => self.render_profiles(),
            "config" => self.render_config(),
            "security" => self.render_security(),
            _ => String::new(),
        }
    }

    fn render_menu(&self, w: &WinCtx) -> String {
        let mut h = String::with_capacity(7000);
        h.push_str(&menu_ipc("New tab", "Ctrl+T", json!({"type": "new_tab"}), false, false));
        h.push_str(&menu_ipc(
            "Reopen closed tab",
            "Ctrl+Shift+T",
            json!({"type": "reopen_closed"}),
            false,
            false,
        ));
        h.push_str(&menu_ipc("Find in page", "Ctrl+F", json!({"type": "find_open"}), false, false));
        h.push_str(&menu_ipc("Home page", "Ctrl+H", json!({"type": "home"}), false, false));
        if let Some(id) = w.active_id {
            h.push_str(&menu_ipc(
                "Open tab in new window",
                "",
                json!({"type": "detach_tab", "id": id}),
                false,
                false,
            ));
        }
        h.push_str(&menu_ipc(
            if self.active_bookmarked(w) { "Remove bookmark" } else { "Add bookmark" },
            "Ctrl+D",
            json!({"type": "toggle_bookmark"}),
            false,
            false,
        ));
        h.push_str("<div class=\"sep\"></div>");
        let pct = format!(
            "{}%",
            self.active_tab(w)
                .map(|t| (t.zoom * 100.0).round() as i32)
                .unwrap_or(100)
        );
        h.push_str(&menu_ipc("Zoom out", &pct, json!({"type": "zoom_out"}), true, false));
        h.push_str(&menu_ipc("Reset zoom", &pct, json!({"type": "zoom_reset"}), true, false));
        h.push_str(&menu_ipc("Zoom in", &pct, json!({"type": "zoom_in"}), true, false));
        h.push_str("<div class=\"sep\"></div>");
        for (label, kind) in [
            ("Bookmarks", "bookmarks"),
            ("History", "history"),
            ("Downloads", "downloads"),
            ("Extensions", "extensions"),
            ("Sync", "sync"),
            ("Profiles", "profiles"),
            ("Customize appearance", "customize"),
            ("Config file", "config"),
            ("Privacy & security", "security"),
        ] {
            h.push_str(&menu_panel(label, kind));
        }
        h.push_str("<div class=\"sep\"></div>");
        let cur_lang = &self.lang;
        let cur_name = LANGS
            .iter()
            .find(|(code, _)| code == cur_lang)
            .map(|(_, name)| *name)
            .unwrap_or(if cur_lang.is_empty() { "System default" } else { cur_lang.as_str() });
        h.push_str(&menu_static("Site language", cur_name, false));
        for (code, label) in LANGS {
            h.push_str(&menu_ipc(
                label,
                code,
                json!({"type": "set_language", "lang": code}),
                true,
                code == cur_lang,
            ));
        }
        if self.lang != self.startup_lang {
            h.push_str(&menu_static("Restart browser to fully apply", "", false));
        }
        h.push_str("<div class=\"sep\"></div>");
        if self.update_state == "available" {
            if let Some(v) = &self.update_version {
                h.push_str(&menu_ipc(
                    &format!("Update to v{v}"),
                    "Restart to install",
                    json!({"type": "install_update"}),
                    false,
                    false,
                ));
            } else {
                h.push_str(&menu_ipc(
                    "Check for updates",
                    "",
                    json!({"type": "check_update"}),
                    false,
                    false,
                ));
            }
        } else {
            match self.update_state.as_str() {
                "checking" => h.push_str(&menu_static("Checking for updates…", "", false)),
                "downloading" => h.push_str(&menu_static("Downloading update…", "", false)),
                "none" => h.push_str(&menu_ipc(
                    "You're up to date",
                    "",
                    json!({"type": "check_update"}),
                    false,
                    false,
                )),
                "error" => h.push_str(&menu_ipc(
                    "Update check failed",
                    "Retry",
                    json!({"type": "check_update"}),
                    false,
                    false,
                )),
                _ => h.push_str(&menu_ipc(
                    "Check for updates",
                    "",
                    json!({"type": "check_update"}),
                    false,
                    false,
                )),
            }
        }
        h
    }

    fn render_downloads(&self) -> String {
        let mut h = String::with_capacity(3000);
        h.push_str(&format!(
            "<div class=\"dl-head\"><span class=\"dl-title\">Recent downloads</span><button class=\"dl-close\" data-action=\"close_panel\" title=\"Close\">{ICON_X}</button></div>"
        ));
        let items: Vec<&DownloadItem> = self.downloads.iter().rev().take(60).collect();
        if items.is_empty() {
            h.push_str("<div class=\"empty\">Nothing here yet</div>");
            return h;
        }
        let now = now_epoch();
        for it in items {
            let name = download_name(&it.path, &it.url);
            let sub = download_sub(&it.status, it.size, it.time, now);
            let icon = download_icon(&name);
            let title_attr = if !it.path.is_empty() { &it.path } else { &it.url };
            let click = if it.status == "failed" {
                format!(" data-ipc=\"{}\"", ipc_attr(json!({"type": "open_url", "url": it.url})))
            } else if it.path.is_empty() {
                String::new()
            } else {
                format!(" data-ipc=\"{}\"", ipc_attr(json!({"type": "open_file", "path": it.path})))
            };
            h.push_str(&format!(
                "<div class=\"item dl\"{click} title=\"{}\"><span class=\"dl-ico\">{icon}</span><span class=\"dl-main\"><span class=\"dl-name\">{}</span><span class=\"dl-sub\">{}</span></span></div>",
                esc(title_attr),
                esc(&name),
                esc(&sub),
            ));
        }
        h.push_str(&format!(
            "<div class=\"tz-hint\">Click a failed download to try again.</div><div class=\"tz-row\"><button class=\"tz-btn\" data-ipc=\"{}\">Clear list</button></div>",
            ipc_attr(json!({"type": "clear_downloads"}))
        ));
        h.push_str(&format!(
            "<div class=\"dl-sep\"></div><div class=\"dl-foot\" data-ipc=\"{}\" title=\"Open downloads folder\"><span>All downloads</span><span class=\"ext\">{ICON_EXT}</span></div>",
            ipc_attr(json!({"type": "open_downloads_folder"}))
        ));
        h
    }

    fn render_extensions(&self) -> String {
        if !cfg!(windows) {
            return "<div class=\"tz-hint\">Extensions are only supported on Windows (WebView2). WebKitGTK on Linux does not load unpacked Chromium extensions.</div>".into();
        }
        let mut h = String::with_capacity(2000);
        h.push_str(&format!(
            "<div class=\"tz-row\"><span class=\"tz-lab\">Extensions folder</span><button class=\"tz-btn\" data-ipc=\"{}\">Open</button><button class=\"tz-btn\" data-ipc=\"{}\">Rescan</button></div>",
            ipc_attr(json!({"type": "open_extensions_folder"})),
            ipc_attr(json!({"type": "extensions_reload"})),
        ));
        h.push_str(&format!(
            "<div class=\"tz-hint\">Unpacked extensions live in this folder (each in its own subfolder with manifest.json). {}</div>",
            if self.config.extensions {
                "Extensions are enabled in config.txt."
            } else {
                "Extensions are disabled in config.txt — set extensions = true and restart."
            }
        ));
        if self.extensions.is_empty() {
            h.push_str("<div class=\"empty\">No extensions installed</div>");
        } else {
            for ex in &self.extensions {
                let name = if ex.name.is_empty() { &ex.id } else { &ex.name };
                let name = if name.is_empty() { "Extension" } else { name.as_str() };
                let ver = if ex.version.is_empty() { "?" } else { ex.version.as_str() };
                h.push_str(&format!(
                    "<div class=\"item static\"><span class=\"ti\">{}</span><span class=\"pill\">v{}{}</span></div>",
                    esc(name),
                    esc(ver),
                    if ex.enabled { "" } else { " · off" }
                ));
                if !ex.permissions.is_empty() {
                    h.push_str(&format!("<div class=\"tz-hint\">Permissions: {}</div>", esc(&ex.permissions)));
                }
                if ex.enabled && !ex.page.is_empty() && crate::store::is_id(&ex.id) {
                    h.push_str(&format!(
                        "<div class=\"tz-row\"><button class=\"tz-btn\" data-ipc=\"{}\">Open</button></div>",
                        ipc_attr(json!({"type": "extension_open", "id": ex.id}))
                    ));
                }
                h.push_str(&format!(
                    "<div class=\"tz-row\"><button class=\"tz-btn\" data-ipc=\"{}\">{}</button><button class=\"tz-btn\" data-ipc=\"{}\">Remove</button></div>",
                    ipc_attr(json!({"type": "extension_toggle", "id": ex.id})),
                    if ex.enabled { "Disable" } else { "Enable" },
                    ipc_attr(json!({"type": "extension_remove", "id": ex.id})),
                ));
                if !ex.description.is_empty() {
                    h.push_str(&format!(
                        "<div class=\"tz-hint\">{}</div>",
                        esc(&ex.description)
                    ));
                }
            }
        }
        h.push_str(
            "<div class=\"tz-row\"><input class=\"tz-inp\" data-field=\"extPath\" placeholder=\"Path to unpacked extension folder\" spellcheck=\"false\"><button class=\"tz-btn primary\" data-action=\"install_ext\">Install</button></div>",
        );
        h.push_str("<div class=\"tz-hint\">Restart the browser after installing or removing an extension.</div>");
        h
    }

    fn render_sync(&self) -> String {
        let status = if self.sync_status.is_empty() {
            "Not synced yet"
        } else {
            self.sync_status.as_str()
        };
        let dir = sync::resolve_dir(&self.profile, &self.config)
            .to_string_lossy()
            .into_owned();
        format!(
            "<div class=\"tz-row\"><span class=\"tz-lab\">Status</span><span>{}</span><button class=\"tz-btn primary\" data-ipc=\"{}\">Sync now</button></div>\
             <div class=\"tz-row\"><span class=\"tz-lab\">Sync folder</span><span class=\"ur\">{}</span></div>\
             <button class=\"tz-btn\" style=\"margin:4px 12px\" data-ipc=\"{}\">Open sync folder</button>\
             <div class=\"tz-hint\">Bookmarks, history and preferences are merged through kikya-sync.json in this folder. Use a OneDrive, Dropbox or Nextcloud folder to sync across computers.</div>\
             <div class=\"tz-row\"><input class=\"tz-inp\" data-field=\"syncDir\" value=\"{}\" placeholder=\"Sync folder path (empty = inside profile)\" spellcheck=\"false\"><button class=\"tz-btn\" data-action=\"send\" data-send=\"sync_folder\">Save</button></div>\
             <div class=\"tz-row\"><span class=\"tz-lab\">Automatic sync</span><button class=\"tz-btn\" data-ipc=\"{}\">{}</button></div>",
            esc(status),
            ipc_attr(json!({"type": "sync_now"})),
            esc(&dir),
            ipc_attr(json!({"type": "open_sync_folder"})),
            esc(&self.config.sync_dir),
            ipc_attr(json!({"type": "sync_auto"})),
            if self.config.sync_on_start { "On" } else { "Off" },
        )
    }

    fn render_profiles(&self) -> String {
        let mut h = String::with_capacity(2500);
        for p in &self.profiles {
            let is_cur = p.id == self.profile_id;
            let name = if p.name.is_empty() { &p.id } else { &p.name };
            let ipc = if is_cur {
                String::new()
            } else {
                format!(" data-ipc=\"{}\"", ipc_attr(json!({"type": "switch_profile", "id": p.id})))
            };
            let row = if is_cur {
                format!(
                    "<div class=\"item sel\"><span class=\"check\">✓</span><span class=\"ti\">{}</span><span class=\"ur\">Current</span></div>",
                    esc(name)
                )
            } else {
                format!(
                    "<div class=\"item\"{ipc}><span class=\"ti\">{}</span><span class=\"ur\">{}</span></div>",
                    esc(name),
                    esc(&p.id)
                )
            };
            h.push_str(&row);
        }
        h.push_str("<div class=\"sep\"></div>");
        for p in &self.profiles {
            let delete = if p.id == "default" || p.id == self.profile_id {
                String::new()
            } else {
                format!(
                    "<button class=\"tz-btn\" data-ipc=\"{}\">{}</button>",
                    ipc_attr(json!({"type": "profile_delete", "id": p.id})),
                    if self.confirm_delete == p.id { "Delete all data?" } else { "Delete" },
                )
            };
            h.push_str(&format!(
                "<div class=\"tz-row\"><input class=\"tz-inp\" data-field=\"rename\" value=\"{}\" spellcheck=\"false\"><button class=\"tz-btn\" data-action=\"send\" data-send=\"profile_rename\" data-id=\"{}\">Rename</button>{delete}</div>",
                esc(&p.name),
                esc(&p.id),
            ));
        }
        h.push_str(
            "<div class=\"tz-row\"><input class=\"tz-inp\" data-field=\"profileName\" placeholder=\"New profile name\" spellcheck=\"false\"><button class=\"tz-btn primary\" data-action=\"create_profile\">Create</button></div>",
        );
        h.push_str(&format!(
            "<div class=\"tz-row\"><button class=\"tz-btn\" data-ipc=\"{}\">Open profile folder</button><button class=\"tz-btn\" data-ipc=\"{}\">Open all profiles</button></div>",
            ipc_attr(json!({"type": "open_profile_folder"})),
            ipc_attr(json!({"type": "open_base_profile_folder"})),
        ));
        h.push_str("<div class=\"tz-hint\">Each profile has its own tabs, bookmarks, extensions, config.txt and cookies. Switching profiles restarts the browser in the selected profile.</div>");
        h
    }

    fn render_config(&self) -> String {
        format!(
            "<div class=\"tz-row\"><button class=\"tz-btn primary\" data-ipc=\"{}\">Open config.txt</button><button class=\"tz-btn\" data-ipc=\"{}\" data-close=\"1\">Reload</button></div>\
             <div class=\"tz-hint\">{}</div>\
             <div class=\"tz-hint\">Plain text with key = value lines. Home page, search engine, User-Agent, extensions, SmartScreen, anti-phishing, memory saver, sync folder and language can all be edited there.</div>",
            ipc_attr(json!({"type": "open_config"})),
            ipc_attr(json!({"type": "reload_config"})),
            esc(&self.config_path.to_string_lossy()),
        )
    }

    fn render_security(&self) -> String {
        let status = self
            .security
            .lock()
            .map(|s| s.summary())
            .unwrap_or_else(|_| "Anti-phishing active".into());
        let row = |label: &str, on: bool, sub: &str| {
            let off = if on { "" } else { " off" };
            let onoff = if on { "On" } else { "Off" };
            format!(
                "<div class=\"item static\" title=\"{}\"><span class=\"ti\">{}</span><span class=\"pill{off}\">{onoff}</span></div>",
                esc(sub),
                esc(label)
            )
        };
        let mut h = String::with_capacity(1200);
        h.push_str(&row(
            "SmartScreen reputation checking",
            self.config.smartscreen,
            if self.smartscreen_ok {
                "Supported by the WebView2 runtime"
            } else {
                "Not supported by this runtime"
            },
        ));
        h.push_str(&row("Anti-phishing protection", self.config.antiphishing, &status));
        h.push_str(&format!(
            "<div class=\"tz-hint\">Feed &amp; blocklist: {}</div>",
            esc(if status.is_empty() { "—" } else { &status })
        ));
        h.push_str("<div class=\"tz-hint\">Configure these options in config.txt (smartscreen, antiphishing, phishing_feed). A custom blocklist can be placed at blocklist.txt in the profile folder.</div>");
        h
    }

    /// Flushes only the windows marked dirty. With several windows open a
    /// tab switch in one no longer re-renders panels/state for all others.
    fn push_pending_now(&mut self) {
        let pending = std::mem::take(&mut self.pending_state);
        for wid in pending {
            let Some(i) = self.win_idx(wid) else { continue };
            let mut w = self.windows.remove(i);
            self.push_state_win(&mut w);
            self.windows.insert(i, w);
        }
    }

    // ===================== Persistence =====================

    fn schedule_saves(&mut self) {
        self.saves_pending = true;
        if self.saves_due.is_none() {
            self.saves_due = Some(Instant::now() + Duration::from_millis(250));
        }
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

    fn save_session(&mut self) {
        self.dirty_session = true;
        self.schedule_saves();
    }

    fn flush_saves_now(&mut self) {
        self.saves_pending = false;
        self.saves_due = None;
        let mut data_changed = false;
        if self.dirty_bookmarks {
            self.dirty_bookmarks = false;
            data_changed = true;
            save_json(&self.profile.join("bookmarks.json"), &self.bookmarks);
        }
        if self.dirty_history {
            self.dirty_history = false;
            data_changed = true;
            save_json(&self.profile.join("history.json"), &self.history);
        }
        if self.dirty_settings {
            self.dirty_settings = false;
            data_changed = true;
            save_json(
                &self.profile.join("settings.json"),
                &Settings {
                    lang: self.lang.clone(),
                    theme: self.theme.clone(),
                    zoom_levels: self.zoom_levels.clone(),
                },
            );
        }
        if self.dirty_session {
            self.dirty_session = false;
            self.write_session();
        }
        // Keep the sync folder updated after bookmark/history/settings changes
        // (debounced together with the normal saves). Session-only saves are
        // not synced. Empty sync_dir resolves to `<profile>/sync`.
        if data_changed && self.config.sync_on_start && self.sync_due.is_none() {
            self.sync_due = Some(Instant::now() + Duration::from_secs(60));
        }
    }

    fn save_downloads(&self) {
        let skip = self.downloads.len().saturating_sub(200);
        save_json(&self.profile.join("downloads.json"), &self.downloads[skip..].to_vec());
    }

    /// Merges local data with the sync folder. Debounced: it reads and writes
    /// the whole bundle on the UI thread.
    fn sync_pending(&mut self) {
        if self.sync_due.take().is_some() {
            let cfg = self.config.clone();
            let mut settings = Settings {
                lang: self.lang.clone(),
                theme: self.theme.clone(),
                zoom_levels: self.zoom_levels.clone(),
            };
            match sync::sync_now(
                &self.profile,
                &cfg,
                &mut self.bookmarks,
                &mut self.history,
                &mut settings,
            ) {
                Ok(s) => {
                    self.sync_status = "Synced".into();
                    let pulled = s.pulled_settings;
                    let mut theme_changed = false;
                    if s.pulled_settings {
                        settings.theme.sanitize_theme();
                        if settings.theme != self.theme {
                            self.theme = settings.theme.clone();
                            theme_changed = true;
                        }
                        if !settings.lang.is_empty() && settings.lang != self.lang {
                            self.apply_language_runtime(&settings.lang);
                        }
                        self.zoom_levels = settings.zoom_levels.clone();
                        save_json(&self.profile.join("settings.json"), &settings);
                    }
                    let content_changed = s.added_bookmarks > 0 || s.added_history > 0;
                    if content_changed {
                        save_json(&self.profile.join("bookmarks.json"), &self.bookmarks);
                        save_json(&self.profile.join("history.json"), &self.history);
                    }
                    if theme_changed {
                        for w in &self.windows {
                            apply_frame_brush(w.window.as_ref(), &self.theme.surface);
                            apply_rounded_corners(w.window.as_ref(), self.theme.radius);
                        }
                    }
                    if theme_changed || content_changed {
                        self.refresh_start_tabs();
                    }
                    // Background sync can add entries or pull preferences;
                    // every window then needs a fresh state payload.
                    if pulled || s.added_bookmarks > 0 || s.added_history > 0 {
                        self.push_state_all();
                    }
                }
                Err(e) => self.sync_status = format!("Sync error: {e}"),
            }
        }
    }

    /// Session snapshot for the current windows (active tab falls back to the
    /// first saved tab of the first window that has restorable tabs).
    pub(crate) fn current_session(&self) -> Option<Session> {
        let mut entries: Vec<Entry> = Vec::new();
        let mut active: Option<usize> = None;
        for w in &self.windows {
            let active_pos = w
                .active_id
                .and_then(|id| w.tabs.iter().position(|t| t.id == id));
            let Some(part) = session_from_tabs(
                w.tabs
                    .iter()
                    .map(|t| (t.url.clone(), t.title.clone(), t.zoom)),
                active_pos,
            ) else {
                continue;
            };
            let base = entries.len();
            if active.is_none() {
                active = Some(base + part.active);
            }
            entries.extend(part.tabs);
        }
        if entries.is_empty() {
            return None;
        }
        let active = active.unwrap_or(0).min(entries.len().saturating_sub(1));
        Some(Session {
            tabs: entries,
            active,
        })
    }

    /// Snapshot of a single window, used before it is removed on close so the
    /// final session can be written even though `self.windows` is then empty.
    fn window_session(w: &WinCtx) -> Option<Session> {
        let active_pos = w
            .active_id
            .and_then(|id| w.tabs.iter().position(|t| t.id == id));
        session_from_tabs(
            w.tabs
                .iter()
                .map(|t| (t.url.clone(), t.title.clone(), t.zoom)),
            active_pos,
        )
    }

    fn write_session(&self) {
        write_session_file(&self.profile, self.current_session().as_ref());
    }

    /// Persists the final session snapshot and clears the pending-session flag
    /// so the exit flush cannot rewrite `session.json` from the empty window
    /// list.
    fn commit_final_session(&mut self, snapshot: Option<Session>) {
        write_session_file(&self.profile, snapshot.as_ref());
        self.dirty_session = false;
    }

    fn destroy_window(mut w: WinCtx) {
        for tab in &mut w.tabs {
            tab.engine = None;
        }
        w.chrome = None;
        drop(w);
    }

    // ===================== Window creation =====================

    fn build_chrome_webview(
        &mut self,
        window: &Arc<Window>,
        wid: u64,
        size: (u32, u32),
    ) -> Option<WebView> {
        let proxy = self.proxy.clone();
        // WebView2 shares one environment/user-data dir across all views, so
        // browser args/extensions/language must stay identical for the whole
        // process. Use the frozen startup values rather than the live config.
        let cfg = self.startup_config.clone();
        let lang = self.startup_lang.clone();
        let ext_path = if cfg.extensions && !self.extensions_loaded {
            Some(self.ext_dir.clone())
        } else {
            None
        };
        let chrome_h = self.base_chrome_height();
        let html = CHROME_HTML.replace("/*__KIKO__*/", crate::ai::KIKO_JS).replace(
            "__KIKYA_NATIVE_DECOR__",
            if cfg!(windows) { "false" } else { "true" },
        );
        let builder = WebViewBuilder::new_with_web_context(&mut self.web_context);
        let chrome_builder = with_webview_options(builder, &cfg, &lang, ext_path.as_deref());
        #[cfg(windows)]
        let chrome_builder = chrome_builder.with_browser_accelerator_keys(false);
        let chrome_builder = chrome_builder
            .with_bounds(rect(0, 0, size.0, chrome_h))
            .with_transparent(true)
            .with_html(html)
            .with_ipc_handler(move |req: Request<String>| {
                let _ = proxy.send_event(AppEvent::Ipc(wid, req.body().clone()));
            });
        #[cfg(target_os = "linux")]
        let chrome_result = build_chrome_rgba_x11(chrome_builder, window.as_ref(), size, chrome_h);
        #[cfg(not(target_os = "linux"))]
        let chrome_result = chrome_builder.build_as_child(window.as_ref());
        match chrome_result {
            Ok(chrome) => {
                if ext_path.is_some() {
                    self.extensions_loaded = true;
                }
                Some(chrome)
            }
            Err(e) => {
                eprintln!("create chrome webview failed: {e}");
                None
            }
        }
    }

    fn create_window(&mut self, event_loop: &ActiveEventLoop) -> Option<u64> {
        let attrs = WindowAttributes::default()
            .with_title("Kikya Browser")
            .with_inner_size(LogicalSize::new(DEFAULT_W, DEFAULT_H))
            .with_window_icon(window_icon())
            // Windows uses a frameless window with our own caption buttons in
            // the chrome (minimize / maximize-restore / close) and a native
            // WM_NCHITTEST resize border; no Windows title bar or system menu.
            // Linux/macOS keep native decorations, and chrome.html hides its
            // caption buttons there.
            .with_decorations(!cfg!(windows))
            .with_resizable(true)
            .with_min_inner_size(LogicalSize::new(480, 360))
            .with_transparent(false);
        #[cfg(target_os = "linux")]
        let attrs = attrs.with_name("kikya-browser", "kikya-browser");
        let window = Arc::new(event_loop.create_window(attrs).ok()?);
        let size = {
            let s = window.inner_size().to_logical::<u32>(window.scale_factor());
            (s.width, s.height)
        };
        apply_rounded_corners(window.as_ref(), self.theme.radius);
        apply_window_acrylic(window.as_ref(), &self.theme.surface);
        let wid = self.next_win_id;
        self.next_win_id += 1;
        let chrome = self.build_chrome_webview(&window, wid, size);
        let mut ctx = WinCtx {
            id: wid,
            window,
            chrome,
            tabs: Vec::new(),
            active_id: None,
            size,
            popup_open: false,
            chrome_focus: false,
            panel_kind: None,
            maximized: false,
            find_open: false,
            last_chrome_rect: None,
            last_state_json: None,
            last_theme_key: String::new(),
            chrome_raised: false,
            closed_tabs: Vec::new(),
        };
        self.apply_layout(&mut ctx);
        self.windows.push(ctx);
        Some(wid)
    }

    // ===================== Tabs =====================

    fn mount_tab(&mut self, wid: u64, id: u64) {
        let Some(idx) = self.win_idx(wid) else { return };
        let mut w = self.windows.remove(idx);
        self.mount_tab_in(&mut w, id);
        self.windows.insert(idx, w);
    }

    fn mount_tab_in(&mut self, w: &mut WinCtx, id: u64) {
        let Some(tab_idx) = w.tabs.iter().position(|t| t.id == id) else {
            return;
        };
        if w.tabs[tab_idx].engine.is_some() {
            return;
        }
        let tab_url = w.tabs[tab_idx].url.clone();
        let zoom = w.tabs[tab_idx].zoom;
        let initial_threat = if is_http_url(&tab_url) {
            let blocked = {
                let st = self.security.lock().unwrap_or_else(|e| e.into_inner());
                security::check_url(&st, &tab_url)
            };
            blocked.map(|t| {
                let token = security::new_token();
                (tab_url.clone(), t.reason, token)
            })
        } else {
            None
        };
        let mut initial_threat_state: Option<(String, String)> = None;
        let url = if tab_url.is_empty() || is_start_url(&tab_url) {
            let html = ntp_html(&self.bookmarks, &self.history, &self.theme, &self.config);
            format!("data:text/html;charset=utf-8,{}", percent_encode_data(&html))
        } else if let Some((blocked_url, reason, token)) = &initial_threat {
            initial_threat_state = Some((blocked_url.clone(), token.clone()));
            let html = security::warning_html(blocked_url, reason, &self.theme, token);
            format!("data:text/html;charset=utf-8,{}", percent_encode_data(&html))
        } else {
            tab_url.clone()
        };
        let chrome_h = self.chrome_base_height(w);
        let width = w.size.0;
        let content_h = self.content_height(w);
        let is_active = w.active_id == Some(id);
        let inset = Self::frame_inset(w);
        let window = w.window.clone();
        let wid = w.id;

        let proxy = self.proxy.clone();
        let down_dir = self.down_dir.clone();
        // The shared WebView2 environment options are frozen at startup.
        let env_cfg = self.startup_config.clone();
        let env_lang = self.startup_lang.clone();
        let ext_path = if env_cfg.extensions && !self.extensions_loaded {
            Some(self.ext_dir.clone())
        } else {
            None
        };
        // Page-level language override follows the live language setting.
        let lang = self.lang.clone();
        let user_agent = self.user_agent.clone();
        let cfg = self.config.clone();
        let smartscreen = cfg.smartscreen;
        let security_shared = self.security.clone();
        let init_script = {
            let extra = lang_init_script(&lang);
            if extra.is_empty() {
                SHORTCUT_SCRIPT.to_string()
            } else {
                format!("{SHORTCUT_SCRIPT}\n{extra}")
            }
        };
        let popup_factory = PopupFactory {
            proxy: proxy.clone(),
            wid,
            window: window.clone(),
            pending: self.popup_pending.clone(),
            next_id: self.next_id.clone(),
            init_script: init_script.clone(),
            lang: env_lang.clone(),
            down_dir: down_dir.clone(),
            cfg: env_cfg.clone(),
            user_agent: user_agent.clone(),
            smartscreen,
            security: security_shared.clone(),
            chrome_h,
        };
        let (p_nav, p_title, p_load, p_ipc, p_threat) = (
            proxy.clone(),
            proxy.clone(),
            proxy.clone(),
            proxy.clone(),
            proxy.clone(),
        );
        let (p_dl_start, p_dl_done) = (proxy.clone(), proxy.clone());
        let builder = WebViewBuilder::new_with_web_context(&mut self.web_context);
        let builder = with_user_agent_opt(builder, user_agent.as_deref());
        let builder = with_webview_options(builder, &env_cfg, &env_lang, ext_path.as_deref());
        #[cfg(windows)]
        let builder = builder.with_browser_accelerator_keys(false);
        let builder = builder
            .with_bounds(rect(
                inset,
                inset + chrome_h,
                width.saturating_sub(inset * 2)
                    - self.ai.width(wid, window.scale_factor(), width.saturating_sub(inset * 2)),
                content_h,
            ))
            .with_initialization_script(init_script)
            .with_ipc_handler(move |req: Request<String>| {
                if let Some(body) = crate::page_message(req.uri().scheme_str(), req.uri().host(), req.body()) {
                    let _ = p_ipc.send_event(AppEvent::PageIpc(id, body));
                }
            })
            .with_navigation_handler(move |u: String| {
                let blocked = {
                    let st = security_shared
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    security::check_url(&st, &u)
                };
                if let Some(threat) = blocked {
                    let _ = p_threat.send_event(AppEvent::ThreatBlocked(
                        id,
                        u,
                        threat.reason,
                    ));
                    return false;
                }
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
                // Prefer WebView2's default save path (it carries the server's
                // Content-Disposition filename with correct extension), fall back
                // to extracting the filename from the URL otherwise.
                *path = unique_download_path(&down_dir, &url, Some(path.as_path()));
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
        match builder.build_as_child(window.as_ref()) {
            Ok(view) => {
                if ext_path.is_some() {
                    self.extensions_loaded = true;
                }
                if set_reputation_checking(&view, smartscreen) {
                    self.smartscreen_ok = true;
                }
                let engine = WryEngine(view);
                // Apply the saved zoom right away; WebView2 may reset it
                // during navigation, so it is re-applied on load events too.
                engine.set_zoom(zoom);
                engine.set_visible(is_active);
                engine.set_bounds(rect(
                    inset,
                    inset + chrome_h,
                    width.saturating_sub(inset * 2).max(10),
                    content_h,
                ));
                if let Some(tab) = w.tabs.iter_mut().find(|t| t.id == id) {
                    tab.engine = Some(engine);
                    tab.loading = initial_threat_state.is_none();
                    tab.suspended = false;
                    tab.memory_low = false;
                    tab.last_bounds = None;
                    if let Some(state) = initial_threat_state {
                        tab.threat = Some(state);
                        tab.title = "Security warning".into();
                    }
                }
            }
            Err(e) => {
                eprintln!("mount tab webview failed: {e}");
                if let Some(tab) = w.tabs.iter_mut().find(|t| t.id == id) {
                    tab.loading = false;
                    tab.title = "Error".into();
                }
            }
        }
    }

    fn touch_tab(&mut self, id: u64) {
        if let Some((_, t)) = self.find_tab_mut(id) {
            t.last_used = Instant::now();
        }
    }

    fn enforce_live_limit(&self, w: &mut WinCtx) {
        let now = Instant::now();
        for t in &mut w.tabs {
            note_audio(t, now);
        }
        let limit = self.config.max_live_tabs.max(1);
        loop {
            let live = w.tabs.iter().filter(|t| t.engine.is_some()).count();
            if live <= limit {
                return;
            }
            let victim = w
                .tabs
                .iter()
                .filter(|t| {
                    t.engine.is_some()
                        && Some(t.id) != w.active_id
                        && !t.loading
                        && !audio_protected(t.last_audio, now)
                })
                .min_by_key(|t| t.last_used)
                .map(|t| t.id);
            let Some(victim) = victim else { return };
            if let Some(t) = w.tabs.iter_mut().find(|t| t.id == victim) {
                t.engine = None;
                t.last_bounds = None;
                t.suspended = false;
                t.memory_low = false;
            }
        }
    }

    fn activate_tab(&mut self, wid: u64, id: u64) {
        let Some(idx) = self.win_idx(wid) else { return };
        if self.windows[idx].tabs.iter().all(|t| t.id != id) {
            return;
        }
        let was_active = self.windows[idx].active_id == Some(id);
        if !was_active {
            self.windows[idx].active_id = Some(id);
        }
        self.mount_tab(wid, id);
        let mem = self.config.memory_saver;
        self.with_win(wid, |app, w| {
            // Resume a suspended tab and restore normal memory priority.
            if let Some(t) = w.tabs.iter_mut().find(|t| t.id == id) {
                if t.suspended {
                    if let Some(e) = &t.engine {
                        e.resume();
                    }
                    t.suspended = false;
                    t.last_bounds = None;
                }
                if t.memory_low {
                    if let Some(e) = &t.engine {
                        e.set_memory_low(false);
                    }
                    t.memory_low = false;
                }
            }
            if !was_active && w.find_open {
                w.find_open = false;
                if let Some(c) = &w.chrome {
                    let _ = c.evaluate_script("window.__rustHideFind && window.__rustHideFind();");
                }
            }
            if mem {
                let active = w.active_id;
                let now = Instant::now();
                for t in &mut w.tabs {
                    note_audio(t, now);
                    if Some(t.id) != active
                        && t.engine.is_some()
                        && !t.memory_low
                        && !audio_protected(t.last_audio, now)
                    {
                        if let Some(e) = &t.engine {
                            e.set_memory_low(true);
                        }
                        t.memory_low = true;
                    }
                }
            }
            app.apply_layout(w);
            if let Some(t) = w.tabs.iter().find(|t| Some(t.id) == w.active_id)
                && let Some(e) = &t.engine {
                    e.focus();
                }
            if let Some(t) = w.tabs.iter_mut().find(|t| t.id == id) {
                t.last_used = Instant::now();
            }
            app.enforce_live_limit(w);
        });
        self.save_session();
        self.push_state(wid);
    }

    pub(crate) fn create_tab(&mut self, wid: u64, url: Option<String>) -> u64 {
        let Some(idx) = self.win_idx(wid) else { return 0 };
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let raw = url.unwrap_or_else(|| self.config.new_tab_target());
        let url = if is_start_url(&raw) {
            raw
        } else {
            normalize_url_with(&raw, &self.config, None)
        };
        let title = if is_start_url(&url) {
            "New Tab".to_string()
        } else {
            host_of(&url)
        };
        self.windows[idx].tabs.push(Tab {
            id,
            title,
            url,
            engine: None,
            loading: true,
            zoom: 1.0,
            last_bounds: None,
            last_used: Instant::now(),
            suspended: false,
            last_audio: None,
            memory_low: false,
            threat: None,
        });
        self.windows[idx].active_id = Some(id);
        self.mount_tab(wid, id);
        self.with_win(wid, |app, w| {
            app.apply_layout(w);
            app.enforce_live_limit(w);
        });
        self.save_session();
        self.push_state(wid);
        id
    }

    fn close_tab(&mut self, wid: u64, id: u64) {
        let Some(idx) = self.win_idx(wid) else { return };
        if self.windows[idx].tabs.iter().all(|t| t.id != id) {
            return;
        }
        let was_active = self.windows[idx].active_id == Some(id);
        let pos = self.windows[idx]
            .tabs
            .iter()
            .position(|t| t.id == id)
            .unwrap();
        // Snapshot before removing the last tab of the last window: closing it
        // exits the app, and the empty window list must not delete the session.
        let final_snapshot = if self.windows.len() == 1 && self.windows[idx].tabs.len() == 1 {
            Self::window_session(&self.windows[idx])
        } else {
            None
        };
        {
            let w = &mut self.windows[idx];
            if let Some(t) = w.tabs.get(pos)
                && !t.url.is_empty() && t.url.starts_with("http") {
                    w.closed_tabs.push(Entry {
                        url: t.url.clone(),
                        title: t.title.clone(),
                        zoom: t.zoom,
                    });
                    if w.closed_tabs.len() > 25 {
                        w.closed_tabs.remove(0);
                    }
                }
        }
        // Dropped at the end, after its neighbour is on screen: no blank flash.
        let closed = self.windows[idx].tabs.remove(pos);
        if self.windows[idx].tabs.is_empty() {
            drop(closed);
            // Closing the last tab closes the window; the app exits when the
            // last window is gone (as in Chrome).
            let w = self.windows.remove(idx);
            self.ai.forget_window(w.id);
            self.snow.forget_window(w.id);
            Self::destroy_window(w);
            if self.windows.is_empty() {
                self.commit_final_session(final_snapshot);
                self.flush_saves_now();
                let _ = self.proxy.send_event(AppEvent::Exit);
            } else {
                self.save_session();
                let next_wid = self.windows[0].id;
                self.push_state(next_wid);
            }
            return;
        }
        if was_active {
            let next = {
                let w = &mut self.windows[idx];
                // The right neighbour, unless only the left one is still
                // loaded: switching to that one is instant.
                let right = w.tabs.get(pos);
                let left = pos.checked_sub(1).and_then(|i| w.tabs.get(i));
                let next = right
                    .filter(|t| t.engine.is_some())
                    .or_else(|| left.filter(|t| t.engine.is_some()))
                    .or(right)
                    .or(left)
                    .map(|t| t.id)
                    .unwrap();
                w.active_id = Some(next);
                next
            };
            self.mount_tab(wid, next);
            self.touch_tab(next);
        }
        self.with_win(wid, |app, w| {
            app.apply_layout(w);
            app.enforce_live_limit(w);
        });
        drop(closed);
        self.save_session();
        self.push_state(wid);
    }

    fn close_window(&mut self, wid: u64) -> bool {
        let Some(idx) = self.win_idx(wid) else { return false };
        // Capture the closing window's tabs before removing it: if it was the
        // last window, the exit flush would otherwise see zero windows and
        // delete session.json.
        let snapshot = Self::window_session(&self.windows[idx]);
        let w = self.windows.remove(idx);
        Self::destroy_window(w);
        if self.windows.is_empty() {
            self.commit_final_session(snapshot);
            self.flush_saves_now();
            true
        } else {
            self.save_session();
            let next_wid = self.windows[0].id;
            self.push_state(next_wid);
            false
        }
    }

    fn navigate_active(&mut self, wid: u64, raw: &str) {
        let url = normalize_url_with(raw, &self.config, None);
        let Some(idx) = self.win_idx(wid) else { return };
        let Some(id) = self.windows[idx].active_id else { return };
        self.mount_tab(wid, id);
        let load_url = if is_start_url(&url) {
            let html = ntp_html(&self.bookmarks, &self.history, &self.theme, &self.config);
            format!("data:text/html;charset=utf-8,{}", percent_encode_data(&html))
        } else {
            url.clone()
        };
        if let Some(tab) = self.windows[idx].tabs.iter_mut().find(|t| t.id == id) {
            tab.last_used = Instant::now();
            tab.loading = true;
            tab.threat = None;
            if tab.url == NTP_URL || tab.title.is_empty() || is_start_url(&tab.url) {
                tab.title = if is_start_url(&url) {
                    "New Tab".into()
                } else {
                    host_of(&url)
                };
            }
            tab.url = url.clone();
            if let Some(engine) = &tab.engine {
                engine.load(&load_url);
            }
        }
        self.save_session();
        self.push_state(wid);
    }

    fn record_history(&mut self, url: &str, title: &str) {
        if !is_http_url(url) {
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
        self.history.insert(
            0,
            Entry {
                url: url.into(),
                title,
                zoom: 0.0,
            },
        );
        self.history.truncate(500);
        self.save_history();
    }

    fn toggle_bookmark_active(&mut self, wid: u64) {
        let Some(idx) = self.win_idx(wid) else { return };
        let Some(t) = self.windows[idx]
            .tabs
            .iter()
            .find(|t| Some(t.id) == self.windows[idx].active_id)
        else {
            return;
        };
        let url = t.url.clone();
        let title = t.title.clone();
        if url.starts_with("http") {
            if let Some(pos) = self.bookmarks.iter().position(|b| b.url == url) {
                self.bookmarks.remove(pos);
            } else {
                self.bookmarks.insert(
                    0,
                    Entry {
                        url,
                        title,
                        zoom: 0.0,
                    },
                );
            }
            self.save_bookmarks();
            self.push_state(wid);
        }
    }

    // ===================== Zoom (persistent) =====================

    fn set_active_zoom(&mut self, wid: u64, zoom: f32) {
        let zoom = zoom.clamp(0.25, 5.0);
        let Some(idx) = self.win_idx(wid) else { return };
        let mut url = String::new();
        {
            let w = &mut self.windows[idx];
            if let Some(t) = w.tabs.iter_mut().find(|t| Some(t.id) == w.active_id) {
                t.zoom = zoom;
                url = t.url.clone();
                if let Some(e) = &t.engine {
                    e.set_zoom(zoom);
                }
            }
        }
        if url.starts_with("http") {
            let host = host_of(&url);
            if !host.is_empty() {
                if (zoom - 1.0).abs() < 0.001 {
                    self.zoom_levels.remove(&host);
                } else {
                    self.zoom_levels.insert(host, zoom);
                }
            }
        }
        self.save_settings();
        self.save_session();
        self.push_state(wid);
    }

    fn zoom_active(&mut self, wid: u64, dir: f32) {
        let cur = {
            let Some(idx) = self.win_idx(wid) else { return };
            let w = &self.windows[idx];
            w.tabs
                .iter()
                .find(|t| Some(t.id) == w.active_id)
                .map(|t| t.zoom)
                .unwrap_or(1.0)
        };
        let steps = &ZOOM_STEPS;
        let next = if dir > 0.0 {
            steps
                .iter()
                .find(|&&v| v > cur + 0.001)
                .copied()
                .unwrap_or(5.0)
        } else {
            steps
                .iter()
                .rev()
                .find(|&&v| v < cur - 0.001)
                .copied()
                .unwrap_or(0.25)
        };
        self.set_active_zoom(wid, next.min(5.0));
    }

    // ===================== Find bar =====================

    fn open_find(&mut self, wid: u64) {
        self.with_win(wid, |app, w| {
            w.find_open = true;
            app.apply_layout(w);
            if let Some(c) = &w.chrome {
                let _ = c.evaluate_script("window.__rustShowFind && window.__rustShowFind();");
            }
        });
        self.push_state(wid);
    }

    fn close_find(&mut self, wid: u64) {
        self.with_win(wid, |app, w| {
            w.find_open = false;
            if let Some(t) = w.tabs.iter().find(|t| Some(t.id) == w.active_id)
                && let Some(e) = &t.engine {
                    let _ = e.0.evaluate_script("window.__kikyaFind && window.__kikyaFind('',1);");
                }
            app.apply_layout(w);
            if let Some(c) = &w.chrome {
                let _ = c.evaluate_script("window.__rustHideFind && window.__rustHideFind();");
            }
        });
        self.push_state(wid);
    }

    fn run_find(&mut self, wid: u64, q: &str, dir: i32) {
        let Some(idx) = self.win_idx(wid) else { return };
        let w = &self.windows[idx];
        if let Some(t) = w.tabs.iter().find(|t| Some(t.id) == w.active_id)
            && let Some(e) = &t.engine
                && let Ok(qj) = serde_json::to_string(q) {
                    let _ = e.0.evaluate_script(&format!(
                        "window.__kikyaFind && window.__kikyaFind({qj},{dir});"
                    ));
                }
    }

    fn reopen_closed(&mut self, wid: u64) {
        let entry = {
            let Some(idx) = self.win_idx(wid) else { return };
            self.windows[idx].closed_tabs.pop()
        };
        if let Some(e) = entry {
            let id = self.create_tab(wid, Some(e.url.clone()));
            if e.zoom > 0.0 && (e.zoom - 1.0).abs() > 0.001 {
                if let Some(idx) = self.win_idx(wid)
                    && let Some(t) = self.windows[idx].tabs.iter_mut().find(|t| t.id == id) {
                        t.zoom = e.zoom;
                        if let Some(en) = &t.engine {
                            en.set_zoom(e.zoom);
                        }
                    }
                self.save_session();
                self.push_state(wid);
            }
        }
    }

    fn move_tab(&mut self, wid: u64, id: u64, index: usize) {
        let Some(idx) = self.win_idx(wid) else { return };
        let w = &mut self.windows[idx];
        let Some(from) = w.tabs.iter().position(|t| t.id == id) else {
            return;
        };
        let to = index.min(w.tabs.len().saturating_sub(1));
        if from == to {
            return;
        }
        let tab = w.tabs.remove(from);
        w.tabs.insert(to, tab);
        self.save_session();
        self.push_state(wid);
    }

    // ===================== Detach tab into its own window =====================

    fn detach_tab(&mut self, event_loop: &ActiveEventLoop, src_wid: u64, tab_id: u64) {
        let Some(src_idx) = self.win_idx(src_wid) else { return };
        let Some(ti) = self.windows[src_idx]
            .tabs
            .iter()
            .position(|t| t.id == tab_id)
        else {
            return;
        };
        #[cfg(not(windows))]
        let _ = ti;
        #[cfg(windows)]
        {
            let Some(new_wid) = self.create_window(event_loop) else {
                self.detach_fallback(event_loop, src_wid, tab_id);
                return;
            };
            let Some(new_idx) = self.win_idx(new_wid) else {
                self.detach_fallback(event_loop, src_wid, tab_id);
                return;
            };
            let new_hwnd = {
                use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
                match self.windows[new_idx]
                    .window
                    .window_handle()
                    .map(|h| h.as_raw())
                {
                    Ok(RawWindowHandle::Win32(h)) => h.hwnd.get(),
                    _ => 0,
                }
            };
            let mut tab = self.windows[src_idx].tabs.remove(ti);
            let moved = match &tab.engine {
                Some(e) => e.reparent(new_hwnd),
                None => true,
            };
            if moved {
                tab.last_bounds = None;
                tab.suspended = false;
                tab.memory_low = false;
                if let Some(e) = &tab.engine {
                    e.set_visible(true);
                    e.set_memory_low(false);
                }
                {
                    let nw = &mut self.windows[new_idx];
                    nw.active_id = Some(tab.id);
                    nw.tabs.push(tab);
                }
                // Lazy (never mounted) tabs get their WebView built directly
                // inside the new window.
                self.mount_tab(new_wid, tab_id);

                let src_empty = self.windows[src_idx].tabs.is_empty();
                if src_empty {
                    let w = self.windows.remove(src_idx);
                    Self::destroy_window(w);
                } else {
                    let was_active = self.windows[src_idx].active_id == Some(tab_id);
                    if was_active {
                        let next = {
                            let w = &mut self.windows[src_idx];
                            let next = w
                                .tabs
                                .get(ti)
                                .or_else(|| w.tabs.last())
                                .map(|t| t.id);
                            w.active_id = next;
                            next
                        };
                        if let Some(next) = next {
                            self.mount_tab(src_wid, next);
                        }
                    }
                }
                if let Some(idx) = self.win_idx(new_wid) {
                    self.windows[idx].window.focus_window();
                }
                self.with_win(new_wid, |app, w| {
                    app.apply_layout(w);
                    app.enforce_live_limit(w);
                    if let Some(t) = w.tabs.iter().find(|t| t.id == tab_id)
                        && let Some(e) = &t.engine {
                            e.focus();
                        }
                });
                if self.win_idx(src_wid).is_some() {
                    self.with_win(src_wid, |app, w| {
                        app.apply_layout(w);
                        app.enforce_live_limit(w);
                    });
                    self.push_state(src_wid);
                }
                self.save_session();
                self.push_state(new_wid);
                return;
            } else {
                // Reparent failed: restore the tab in the source window and
                // destroy the empty window we just created.
                self.windows[src_idx].tabs.insert(ti, tab);
                let w = self.windows.remove(new_idx);
                Self::destroy_window(w);
            }
        }
        self.detach_fallback(event_loop, src_wid, tab_id);
    }

    /// Fallback when live reparenting is unavailable: reload the tab URL in
    /// a new window and close the tab here.
    fn detach_fallback(&mut self, event_loop: &ActiveEventLoop, src_wid: u64, tab_id: u64) {
        let Some(idx) = self.win_idx(src_wid) else { return };
        let url = match self.windows[idx].tabs.iter().find(|t| t.id == tab_id) {
            Some(t) => {
                if t.url.is_empty() || is_start_url(&t.url) {
                    self.config.home_target()
                } else {
                    t.url.clone()
                }
            }
            None => return,
        };
        // In this process: a second process on the same profile would only
        // hand the URL back to us.
        let Some(new_wid) = self.create_window(event_loop) else {
            self.notice = "Could not open the tab in a new window.".into();
            self.push_state_all();
            return;
        };
        self.create_tab(new_wid, Some(url));
        let only = self.win_idx(src_wid).is_some_and(|i| self.windows[i].tabs.len() <= 1);
        if only {
            self.create_tab(src_wid, None);
        }
        self.close_tab(src_wid, tab_id);
    }

    // ===================== Theme / language =====================

    /// Applies a site-language change to running pages (navigator.language
    /// override + reload of the active page of each window). Returns whether
    /// the language actually changed.
    fn apply_language_runtime(&mut self, raw: &str) -> bool {
        let lang = sanitize_lang(raw);
        if lang == self.lang {
            return false;
        }
        self.lang = lang.clone();
        let script = lang_init_script(&lang);
        if !script.is_empty() {
            for w in &self.windows {
                for tab in &w.tabs {
                    if let Some(engine) = &tab.engine {
                        let _ = engine.0.evaluate_script(&script);
                    }
                }
            }
        }
        for w in &self.windows {
            let active = w.active_id;
            if let Some(t) = w.tabs.iter().find(|t| Some(t.id) == active)
                && let Some(e) = &t.engine
            {
                e.reload();
            }
        }
        true
    }

    fn set_language(&mut self, _wid: u64, raw: &str) {
        if self.apply_language_runtime(raw) {
            self.save_settings();
            self.push_state_all();
        }
    }

    fn set_theme(&mut self, raw: &str) {
        let Ok(mut theme) = serde_json::from_str::<Theme>(raw) else {
            return;
        };
        theme.sanitize_theme();
        if theme == self.theme {
            return;
        }
        self.commit_theme(theme);
        self.send_theme_all();
        self.push_state_all();
    }

    fn patch_theme(&mut self, key: &str, value: &Value) {
        let mut theme = self.theme.clone();
        if theme.apply_patch(key, value) {
            self.commit_theme(theme);
            self.send_theme_all();
            self.push_state_all();
        }
    }

    fn apply_theme_preset(&mut self, id: &str, keep_css: bool) {
        let Some(mut theme) = crate::theme::preset_by_id(id) else {
            return;
        };
        if keep_css {
            theme.custom_css = self.theme.custom_css.clone();
            theme.sanitize_theme();
        }
        if theme != self.theme {
            self.commit_theme(theme);
            self.send_theme_all();
            self.push_state_all();
        }
    }

    fn reset_theme(&mut self) {
        let theme = Theme::default();
        if theme != self.theme {
            self.commit_theme(theme);
            self.send_theme_all();
            self.push_state_all();
        }
    }

    pub(crate) fn refresh_start_tabs(&mut self) {
        let html = ntp_html(&self.bookmarks, &self.history, &self.theme, &self.config);
        let data_url = format!("data:text/html;charset=utf-8,{}", percent_encode_data(&html));
        for w in &mut self.windows {
            for t in &mut w.tabs {
                if is_start_url(&t.url) && !t.suspended
                    && let Some(e) = &t.engine {
                        e.load(&data_url);
                    }
            }
        }
    }

    // ===================== Config / sync / profiles / extensions =====================

    fn reload_config(&mut self, _wid: u64) {
        let old_ext = self.config.extensions;
        let old_cfg_lang = sanitize_lang(&self.config.language);
        let old_smartscreen = self.config.smartscreen;
        self.config = Config::load_or_create(&self.config_path);
        // Security settings apply immediately.
        {
            let mut st = self.security.lock().unwrap_or_else(|e| e.into_inner());
            st.antiphishing = self.config.antiphishing;
            st.feed_enabled = self.config.antiphishing && self.config.phishing_feed;
            st.blocklist_urls.clear();
            st.blocklist_hosts.clear();
            st.feed_urls.clear();
            st.feed_count = 0;
            st.feed_status.clear();
            security::load_blocklist(&self.profile, &mut st);
            if st.feed_enabled {
                security::load_cached_feed(&self.profile, &mut st);
            }
        }
        if self.config.antiphishing && self.config.phishing_feed {
            security::spawn_feed_refresh(self.profile.clone(), self.security.clone());
        }
        if self.config.suspend_inactive_seconds > 0 {
            self.tick_due = Some(Instant::now() + Duration::from_secs(5));
        } else {
            self.tick_due = None;
        }
        let new_ua = resolve_user_agent(&self.config.user_agent);
        // The UA is part of the frozen WebView2 environment: applies on restart.
        let ua_restart = new_ua != self.user_agent;
        let ext_restart = self.config.extensions != old_ext;
        let new_cfg_lang = sanitize_lang(&self.config.language);
        let lang_applied = if new_cfg_lang != old_cfg_lang
            && (self.lang == old_cfg_lang || self.lang.is_empty())
        {
            self.apply_language_runtime(&new_cfg_lang)
        } else {
            false
        };
        // SmartScreen is a per-WebView setting, so apply it to mounted tabs.
        if self.config.smartscreen != old_smartscreen {
            let mut any_ok = false;
            for w in &self.windows {
                for t in &w.tabs {
                    if let Some(e) = &t.engine
                        && set_reputation_checking(&e.0, self.config.smartscreen)
                    {
                        any_ok = true;
                    }
                }
            }
            if any_ok {
                self.smartscreen_ok = true;
            }
        }
        let mut restart_parts: Vec<&str> = Vec::new();
        if ua_restart {
            restart_parts.push("User-Agent");
        }
        if ext_restart {
            restart_parts.push("extensions");
        }
        if lang_applied && self.lang != self.startup_lang {
            restart_parts.push("language");
        }
        self.notice = if restart_parts.is_empty() {
            "Config reloaded.".into()
        } else {
            format!(
                "Config reloaded. Restart the browser to fully apply {} changes.",
                restart_parts.join(" / ")
            )
        };
        for w in &mut self.windows {
            w.last_state_json = None;
        }
        self.push_state_all();
    }

    /// Puts settings that came from another device into effect and saves
    /// them. Returns whether the theme changed.
    pub(crate) fn apply_synced_settings(&mut self, mut settings: Settings) -> bool {
        let mut theme_changed = false;
        settings.theme.sanitize_theme();
        if settings.theme != self.theme {
            self.theme = settings.theme.clone();
            theme_changed = true;
            for w in &self.windows {
                apply_frame_brush(w.window.as_ref(), &self.theme.surface);
                apply_rounded_corners(w.window.as_ref(), self.theme.radius);
            }
        }
        if !settings.lang.is_empty() && settings.lang != self.lang {
            self.apply_language_runtime(&settings.lang);
        }
        self.zoom_levels = settings.zoom_levels.clone();
        save_json(&self.profile.join("settings.json"), &settings);
        self.dirty_settings = false;
        theme_changed
    }

    fn sync_now(&mut self, _wid: u64) {
        let mut settings = Settings {
            lang: self.lang.clone(),
            theme: self.theme.clone(),
            zoom_levels: self.zoom_levels.clone(),
        };
        let res = sync::sync_now(
            &self.profile,
            &self.config,
            &mut self.bookmarks,
            &mut self.history,
            &mut settings,
        );
        match res {
            Ok(s) => {
                self.sync_status = if s.added_bookmarks > 0 || s.added_history > 0 {
                    format!(
                        "Synced · +{} bookmarks, +{} history",
                        s.added_bookmarks, s.added_history
                    )
                } else {
                    "Synced".into()
                };
                let theme_changed = s.pulled_settings && self.apply_synced_settings(settings);
                save_json(&self.profile.join("bookmarks.json"), &self.bookmarks);
                save_json(&self.profile.join("history.json"), &self.history);
                if theme_changed || s.added_bookmarks > 0 || s.added_history > 0 {
                    self.refresh_start_tabs();
                }
                self.dirty_bookmarks = false;
                self.dirty_history = false;
                self.notice = format!("Sync complete → {}", s.dir);
                for w in &mut self.windows {
                    w.last_state_json = None;
                }
                self.push_state_all();
            }
            Err(e) => {
                self.sync_status = format!("Sync error: {e}");
                self.notice = self.sync_status.clone();
                self.push_state_all();
            }
        }
    }

    fn create_profile(&mut self, _wid: u64, name: &str) {
        match profiles::create_profile(&self.base_profile, name) {
            Ok(p) => {
                self.profiles = profiles::load_profiles(&self.base_profile);
                self.notice = format!("Profile \"{}\" created. Select it to open.", p.name);
            }
            Err(e) => self.notice = e,
        }
        self.push_state_all();
    }

    fn switch_profile(&mut self, wid: u64, id: &str) {
        let id = id.trim();
        if id.is_empty() || id == self.profile_id {
            return;
        }
        let _ = wid;
        self.flush_saves_now();
        let Ok(exe) = std::env::current_exe() else {
            self.notice = "Could not restart the browser for the new profile.".into();
            self.push_state_all();
            return;
        };
        match std::process::Command::new(exe)
            .arg("--profile")
            .arg(id)
            .spawn()
        {
            Ok(_) => {
                profiles::remember_profile(&self.base_profile, id);
                let _ = self.proxy.send_event(AppEvent::Exit);
            }
            Err(e) => {
                self.notice = format!("Could not open profile: {e}");
                self.push_state_all();
            }
        }
    }

    fn change_extension(&mut self, v: &Value) {
        let id = v["id"].as_str().unwrap_or("");
        let result = if v["type"] == "extension_remove" {
            extensions::remove(&self.profile, id)
        } else {
            let enable = self.extensions.iter().any(|x| x.id == id && !x.enabled);
            extensions::set_enabled(&self.profile, id, enable)
        };
        self.notice = match result {
            Ok(()) => "Restart the browser to apply the change.".into(),
            Err(e) => format!("Extension: {e}"),
        };
        self.extensions = extensions::scan(&self.profile);
        self.push_state_all();
    }

    fn change_profile(&mut self, v: &Value) {
        let id = v["id"].as_str().unwrap_or("").to_string();
        let result = if v["type"] == "profile_rename" {
            profiles::rename_profile(&self.base_profile, &id, v["value"].as_str().unwrap_or(""))
        } else if self.confirm_delete != id {
            self.confirm_delete = id;
            Ok(())
        } else {
            self.confirm_delete.clear();
            profiles::delete_profile(&self.base_profile, &id, &self.profile_id)
        };
        if let Err(e) = result {
            self.notice = e;
        }
        self.profiles = profiles::load_profiles(&self.base_profile);
        self.push_state_all();
    }

    fn change_sync(&mut self, v: &Value) {
        if v["type"] == "sync_auto" {
            self.config.sync_on_start = !self.config.sync_on_start;
        } else {
            self.config.sync_dir = v["value"].as_str().unwrap_or("").replace(['\r', '\n'], "");
        }
        self.notice = match self.config.write_default(&self.config_path) {
            Ok(()) => "Sync settings saved.".into(),
            Err(e) => format!("Could not save settings: {e}"),
        };
        self.push_state_all();
    }

    /// Opens an extension's popup or options page in a tab, as there is no
    /// toolbar button for it.
    fn open_extension(&mut self, wid: u64, id: &str) {
        let url = self
            .extensions
            .iter()
            .find(|x| x.id == id && x.enabled && !x.page.is_empty())
            .map(|x| format!("chrome-extension://{}/{}", x.id, x.page));
        if let Some(url) = url {
            self.create_tab(wid, Some(url));
        }
    }

    fn install_extension(&mut self, _wid: u64, path: &str) {
        if !cfg!(windows) {
            self.notice = "Extensions are only supported on Windows (WebView2).".into();
            self.push_state_all();
            return;
        }
        match extensions::install_from_folder(&self.profile, path) {
            Ok(ext) => {
                self.extensions = extensions::scan(&self.profile);
                self.notice = format!(
                    "Extension \"{}\" installed. Restart the browser to load it.",
                    ext.name
                );
            }
            Err(e) => self.notice = format!("Extension install failed: {e}"),
        }
        self.push_state_all();
    }

    fn reload_extensions(&mut self, _wid: u64) {
        if !cfg!(windows) {
            self.notice = "Extensions are only supported on Windows (WebView2).".into();
            self.push_state_all();
            return;
        }
        self.extensions = extensions::scan(&self.profile);
        self.notice = format!("{} extension(s) found.", self.extensions.len());
        self.push_state_all();
    }

    // ===================== Page IPC / shortcuts =====================

    fn handle_page_ipc(&mut self, id: u64, body: &str) {
        let Ok(v) = serde_json::from_str::<Value>(body) else {
            return;
        };
        let wid = self.window_for_tab(id);
        match v.get("type").and_then(Value::as_str) {
            Some("store_install") => {
                if let Some(wid) = wid {
                    self.store_install(wid, id);
                }
            }
            Some("shortcut") => {
                if let Some(wid) = wid {
                    self.handle_shortcut(wid, &v);
                }
            }
            Some("zoom_in") => {
                if let Some(wid) = wid {
                    self.zoom_active(wid, 1.0);
                }
            }
            Some("zoom_out") => {
                if let Some(wid) = wid {
                    self.zoom_active(wid, -1.0);
                }
            }
            Some("zoom_reset") => {
                if let Some(wid) = wid {
                    self.set_active_zoom(wid, 1.0);
                }
            }
            Some("set_zoom") => {
                if let (Some(wid), Some(z)) =
                    (wid, v.get("zoom").and_then(Value::as_f64))
                {
                    self.set_active_zoom(wid, z as f32);
                }
            }
            Some("reopen_closed") => {
                if let Some(wid) = wid {
                    self.reopen_closed(wid);
                }
            }
            Some("find_open") => {
                if let Some(wid) = wid {
                    self.open_find(wid);
                }
            }
            Some("find_close") => {
                if let Some(wid) = wid {
                    self.close_find(wid);
                }
            }
            Some("find_query") => {
                if let Some(wid) = wid {
                    let q = v.get("q").and_then(Value::as_str).unwrap_or("");
                    let dir = v.get("dir").and_then(Value::as_i64).unwrap_or(1);
                    self.run_find(wid, q, if dir < 0 { -1 } else { 1 });
                }
            }
            Some("find_result") => {
                let count = v.get("count").and_then(Value::as_u64).unwrap_or(0);
                if let Some(wid) = wid
                    && let Some(idx) = self.win_idx(wid)
                        && let Some(c) = &self.windows[idx].chrome {
                            let _ = c.evaluate_script(&format!(
                                "window.__rustFindResult && window.__rustFindResult({count});"
                            ));
                        }
            }
            Some("ntp_navigate") => {
                if let Some(u) = v.get("url").and_then(Value::as_str)
                    && let Some(wid) = wid {
                        let active = self
                            .win_idx(wid)
                            .and_then(|i| self.windows[i].active_id);
                        if active != Some(id) {
                            self.activate_tab(wid, id);
                        }
                        self.navigate_active(wid, u);
                    }
            }
            Some("security_continue") => {
                let Some(wid) = wid else { return };
                let (Some(u), Some(tok)) = (
                    v.get("url").and_then(Value::as_str),
                    v.get("token").and_then(Value::as_str),
                ) else {
                    return;
                };
                let Some(idx) = self.win_idx(wid) else { return };
                // Only the tab currently showing this exact warning may
                // continue, so a content page cannot spoof this IPC message.
                let allowed = self.windows[idx]
                    .tabs
                    .iter()
                    .find(|t| t.id == id)
                    .and_then(|t| t.threat.as_ref())
                    .map(|(blocked, expected)| blocked == u && expected == tok)
                    .unwrap_or(false);
                if !allowed {
                    return;
                }
                {
                    let mut st = self.security.lock().unwrap_or_else(|e| e.into_inner());
                    st.allow_once(u);
                }
                if let Some(t) = self.windows[idx].tabs.iter_mut().find(|t| t.id == id) {
                    t.threat = None;
                    t.url = u.to_string();
                    t.title = host_of(u);
                    t.loading = true;
                    if let Some(e) = &t.engine {
                        e.load(u);
                    }
                }
                self.save_session();
                self.push_state(wid);
            }
            Some("security_back") => {
                if let Some(wid) = wid {
                    if let Some(idx) = self.win_idx(wid)
                        && let Some(t) = self.windows[idx].tabs.iter_mut().find(|t| t.id == id)
                    {
                        t.threat = None;
                    }
                    let go_back = self
                        .win_idx(wid)
                        .and_then(|i| self.windows[i].tabs.iter().find(|t| t.id == id))
                        .and_then(|t| t.engine.as_ref())
                        .map(|e| e.can_back())
                        .unwrap_or(false);
                    if go_back {
                        if let Some(idx) = self.win_idx(wid)
                            && let Some(t) = self.windows[idx].tabs.iter().find(|t| t.id == id)
                                && let Some(e) = &t.engine {
                                    e.back();
                                }
                        self.push_state(wid);
                    } else {
                        let active = self.win_idx(wid).and_then(|i| self.windows[i].active_id);
                        if active == Some(id) {
                            let home = self.config.home_target();
                            self.navigate_active(wid, &home);
                        } else {
                            self.activate_tab(wid, id);
                            let home = self.config.home_target();
                            self.navigate_active(wid, &home);
                        }
                    }
                }
            }
            _ => {}
        }
    }

    fn handle_shortcut(&mut self, wid: u64, v: &Value) {
        match v.get("action").and_then(Value::as_str) {
            Some("focus_addr") => {
                if let Some(idx) = self.win_idx(wid)
                    && let Some(c) = &self.windows[idx].chrome {
                        let _ = c.focus();
                        let _ = c.evaluate_script(
                            "(()=>{const a=document.getElementById('addr'); if(a){a.focus(); a.select();}})();",
                        );
                    }
            }
            Some("new_tab") => {
                self.create_tab(wid, None);
            }
            Some("reload") => {
                self.with_win(wid, |_app, w| {
                    if let Some(t) = w.tabs.iter().find(|t| Some(t.id) == w.active_id)
                        && let Some(e) = &t.engine {
                            e.reload();
                        }
                });
            }
            Some("close_active") => {
                let active = self.win_idx(wid).and_then(|i| self.windows[i].active_id);
                if let Some(id) = active {
                    self.close_tab(wid, id);
                }
            }
            Some("next_tab") | Some("prev_tab") => {
                let forward = v.get("action").and_then(Value::as_str) == Some("next_tab");
                let next = self.win_idx(wid).and_then(|i| {
                    let w = &self.windows[i];
                    if w.tabs.is_empty() {
                        return None;
                    }
                    let cur = w
                        .tabs
                        .iter()
                        .position(|t| Some(t.id) == w.active_id)
                        .unwrap_or(0);
                    let n = w.tabs.len();
                    let idx = if forward { (cur + 1) % n } else { (cur + n - 1) % n };
                    Some(w.tabs[idx].id)
                });
                if let Some(id) = next {
                    self.activate_tab(wid, id);
                }
            }
            Some("activate_index") => {
                let digit = v.get("digit").and_then(Value::as_u64).unwrap_or(1) as usize;
                let next = self.win_idx(wid).and_then(|i| {
                    let w = &self.windows[i];
                    if w.tabs.is_empty() {
                        return None;
                    }
                    let n = w.tabs.len();
                    let idx = if digit >= 9 {
                        n - 1
                    } else {
                        digit.saturating_sub(1).min(n - 1)
                    };
                    Some(w.tabs[idx].id)
                });
                if let Some(id) = next {
                    self.activate_tab(wid, id);
                }
            }
            Some("back") => {
                self.with_win(wid, |_app, w| {
                    if let Some(t) = w.tabs.iter().find(|t| Some(t.id) == w.active_id)
                        && let Some(e) = &t.engine {
                            e.back();
                        }
                });
            }
            Some("forward") => {
                self.with_win(wid, |_app, w| {
                    if let Some(t) = w.tabs.iter().find(|t| Some(t.id) == w.active_id)
                        && let Some(e) = &t.engine {
                            e.forward();
                        }
                });
            }
            Some("home") => {
                let home = self.config.home_target();
                self.navigate_active(wid, &home);
            }
            Some("zoom_in") => self.zoom_active(wid, 1.0),
            Some("zoom_out") => self.zoom_active(wid, -1.0),
            Some("zoom_reset") => self.set_active_zoom(wid, 1.0),
            Some("find") => self.open_find(wid),
            Some("reopen_closed") => self.reopen_closed(wid),
            Some("toggle_bookmark") => self.toggle_bookmark_active(wid),
            _ => {}
        }
    }

    // ===================== Chrome IPC =====================

    fn handle_ipc(&mut self, wid: u64, body: &str) {
        let Ok(v) = serde_json::from_str::<Value>(body) else {
            return;
        };
        if self.win_idx(wid).is_none() {
            return;
        }
        match v.get("type").and_then(Value::as_str) {
            Some("ready") => {
                self.with_win(wid, |app, w| {
                    w.last_state_json = None;
                    app.apply_layout(w);
                });
                self.push_state(wid);
            }
            Some("panel") => {
                let open = v.get("open").and_then(Value::as_bool).unwrap_or(false);
                let kind = v.get("kind").and_then(Value::as_str).unwrap_or("");
                let is_open = open && panel_kind_valid(kind);
                self.with_win(wid, |app, w| {
                    if is_open {
                        w.panel_kind = Some(kind.to_string());
                        w.popup_open = true;
                    } else {
                        w.panel_kind = None;
                        w.popup_open = false;
                    }
                    // Force a state push so a quick close/reopen always
                    // re-delivers the panel payload (dedup would skip it).
                    w.last_state_json = None;
                    app.apply_layout(w);
                });
                if !is_open && self.ntp_dirty {
                    self.ntp_dirty = false;
                    self.refresh_start_tabs();
                }
                self.push_state(wid);
            }
            Some("navigate") | Some("open_url") => {
                if let Some(u) = v.get("url").and_then(Value::as_str) {
                    self.navigate_active(wid, u);
                    // Typing continues on the page, not in the address bar.
                    if let Some(idx) = self.win_idx(wid) {
                        let w = &self.windows[idx];
                        if let Some(e) = w.tabs.iter().find(|t| Some(t.id) == w.active_id).and_then(|t| t.engine.as_ref()) {
                            e.focus();
                        }
                    }
                }
            }
            Some("chrome_focus") => {
                let on = v.get("on").and_then(Value::as_bool).unwrap_or(false);
                self.with_win(wid, |_app, w| w.chrome_focus = on);
            }
            Some("extension_toggle") | Some("extension_remove") => self.change_extension(&v),
            Some("profile_rename") | Some("profile_delete") => self.change_profile(&v),
            Some("sync_folder") | Some("sync_auto") => self.change_sync(&v),
            Some(t) if t.starts_with("account_") => self.account_action(&v),
            Some(t) if t.starts_with("store_") => self.store_action(&v),
            Some("snow_set") => self.snow_action(&v),
            Some("ai_toggle") => self.ai_toggle(wid, v.get("tab").and_then(Value::as_str)),
            Some("extension_open") => self.open_extension(wid, v["id"].as_str().unwrap_or("")),
            Some("clear_downloads") => {
                self.downloads.retain(|d| d.status == "downloading");
                self.save_downloads();
                self.push_state_all();
            }
            Some("home") => {
                let home = self.config.home_target();
                self.navigate_active(wid, &home);
            }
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
                self.with_win(wid, |_app, w| {
                    if let Some(t) = w.tabs.iter().find(|t| Some(t.id) == w.active_id)
                        && let Some(e) = &t.engine {
                            e.back();
                        }
                });
            }
            Some("forward") => {
                self.with_win(wid, |_app, w| {
                    if let Some(t) = w.tabs.iter().find(|t| Some(t.id) == w.active_id)
                        && let Some(e) = &t.engine {
                            e.forward();
                        }
                });
            }
            Some("reload") => {
                self.with_win(wid, |_app, w| {
                    if let Some(t) = w.tabs.iter().find(|t| Some(t.id) == w.active_id)
                        && let Some(e) = &t.engine {
                            e.reload();
                        }
                });
            }
            Some("stop") => {
                self.with_win(wid, |_app, w| {
                    if let Some(t) = w.tabs.iter_mut().find(|t| Some(t.id) == w.active_id) {
                        if let Some(e) = &t.engine {
                            e.stop();
                        }
                        t.loading = false;
                    }
                });
                self.push_state(wid);
            }
            Some("new_tab") => {
                let url = v
                    .get("url")
                    .and_then(Value::as_str)
                    .map(|u| normalize_url_with(u, &self.config, None));
                self.create_tab(wid, url);
            }
            Some("close_tab") => {
                if let Some(id) = v.get("id").and_then(Value::as_u64) {
                    self.close_tab(wid, id);
                }
            }
            Some("activate_tab") => {
                if let Some(id) = v.get("id").and_then(Value::as_u64) {
                    self.activate_tab(wid, id);
                }
            }
            Some("move_tab") => {
                let id = v.get("id").and_then(Value::as_u64);
                let index = v.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
                if let Some(id) = id {
                    self.move_tab(wid, id, index);
                }
            }
            Some("detach_tab") => {
                if let Some(id) = v.get("id").and_then(Value::as_u64) {
                    let _ = self.proxy.send_event(AppEvent::DetachTab(wid, id));
                }
            }
            Some("set_language") => {
                let lang = v.get("lang").and_then(Value::as_str).unwrap_or("");
                self.set_language(wid, lang);
            }
            Some("set_theme") => {
                if let Some(t) = v.get("theme") {
                    self.set_theme(&t.to_string());
                }
            }
            Some("theme_patch") => {
                if let (Some(key), Some(val)) = (
                    v.get("key").and_then(Value::as_str),
                    v.get("value"),
                ) {
                    self.patch_theme(key, val);
                }
            }
            Some("theme_preset") => {
                let id = v.get("id").and_then(Value::as_str).unwrap_or("");
                let keep_css = v.get("keepCss").and_then(Value::as_bool).unwrap_or(true);
                self.apply_theme_preset(id, keep_css);
            }
            Some("theme_reset") => self.reset_theme(),
            Some("resize_window") => {
                let dir = v.get("dir").and_then(Value::as_str).unwrap_or("North");
                if let Some(idx) = self.win_idx(wid) {
                    start_native_resize(self.windows[idx].window.as_ref(), dir);
                }
            }
            Some("toggle_bookmark") => self.toggle_bookmark_active(wid),
            Some("shortcut") => self.handle_shortcut(wid, &v),
            Some("drag_window") => {
                if let Some(idx) = self.win_idx(wid) {
                    let _ = self.windows[idx].window.drag_window();
                }
            }
            Some("minimize") => {
                if let Some(idx) = self.win_idx(wid) {
                    self.windows[idx].window.set_minimized(true);
                }
            }
            Some("toggle_maximize") => {
                if let Some(idx) = self.win_idx(wid) {
                    let current = self.windows[idx].window.is_maximized();
                    let new_state = !current;
                    self.windows[idx].window.set_maximized(new_state);
                    self.windows[idx].maximized = new_state;
                    self.push_state(wid);
                }
            }
            Some("close_window") => {
                let _ = self.proxy.send_event(AppEvent::CloseWindow(wid));
            }
            Some("check_update") => self.check_for_updates(),
            Some("install_update") => self.install_update(),
            // --- new features ---
            Some("reload_config") => self.reload_config(wid),
            Some("open_config") => {
                let p = self.config_path.to_string_lossy().into_owned();
                open_path_in_file_manager(&p, false);
            }
            Some("open_sync_folder") => {
                let dir = sync::resolve_dir(&self.profile, &self.config);
                let _ = std::fs::create_dir_all(&dir);
                let p = dir.to_string_lossy().into_owned();
                open_path_in_file_manager(&p, false);
            }
            Some("open_profile_folder") => {
                let p = self.profile.to_string_lossy().into_owned();
                open_path_in_file_manager(&p, false);
            }
            Some("open_base_profile_folder") => {
                let p = self.base_profile.to_string_lossy().into_owned();
                open_path_in_file_manager(&p, false);
            }
            Some("open_extensions_folder") => {
                let dir = extensions::ensure_dir(&self.profile);
                let p = dir.to_string_lossy().into_owned();
                open_path_in_file_manager(&p, false);
            }
            Some("extensions_reload") => self.reload_extensions(wid),
            Some("install_extension") => {
                if let Some(p) = v.get("path").and_then(Value::as_str) {
                    self.install_extension(wid, p);
                }
            }
            Some("sync_now") => self.sync_now(wid),
            Some("create_profile") => {
                let name = v.get("name").and_then(Value::as_str).unwrap_or("");
                self.create_profile(wid, name);
            }
            Some("switch_profile") => {
                let id = v.get("id").and_then(Value::as_str).unwrap_or("");
                self.switch_profile(wid, id);
            }
            Some("clear_notice") => {
                self.notice.clear();
                self.push_state_all();
            }
            _ => {}
        }
    }

    // ===================== Updates / downloads =====================

    fn check_for_updates(&mut self) {
        if self.update_state == "checking" || self.update_state == "downloading" {
            return;
        }
        self.update_state = "checking".into();
        self.push_state_all();
        spawn_update_check(self.proxy.clone());
    }

    fn install_update(&mut self) {
        let Some(url) = self.update_url.clone() else { return };
        if self.update_state == "downloading" {
            return;
        }
        self.update_state = "downloading".into();
        self.push_state_all();
        let url_path = url.split(['?', '#']).next().unwrap_or("");
        let url_name = percent_decode(url_path.rsplit('/').next().unwrap_or(""));
        let url_name = sanitize_file_name(&url_name);
        let fallback = {
            #[cfg(windows)]
            {
                "KikyaBrowser-Setup.exe"
            }
            #[cfg(target_os = "linux")]
            {
                "KikyaBrowser-update.tar.gz"
            }
            #[cfg(not(any(windows, target_os = "linux")))]
            {
                "KikyaBrowser-update"
            }
        };
        let file_name = if url_name.is_empty() || url_name == "download" {
            fallback.to_string()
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
        // The name was reserved with an empty file; do not leave it behind.
        if !ok {
            let reserved = idx.map(|i| self.downloads[i].path.clone()).unwrap_or(final_path.clone());
            if std::fs::metadata(&reserved).is_ok_and(|m| m.is_file() && m.len() == 0) {
                let _ = std::fs::remove_file(&reserved);
            }
        }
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
        self.kiko_mood(if ok { "happy" } else { "confused" });
        self.save_downloads();
        self.push_state_all();
    }

    // ===================== Background tab suspension =====================

    fn tick_background_tabs(&mut self) {
        let secs = self.config.suspend_inactive_seconds;
        let mem = self.config.memory_saver;
        let now = Instant::now();
        // While music plays, the other background tabs sleep at once.
        let playing = mem
            && self
                .windows
                .iter()
                .flat_map(|w| &w.tabs)
                .any(|t| t.engine.as_ref().is_some_and(|e| e.is_playing_audio()));
        for w in &mut self.windows {
            let active = w.active_id;
            for t in &mut w.tabs {
                note_audio(t, now);
                if Some(t.id) == active || t.loading {
                    continue;
                }
                let Some(e) = &t.engine else { continue };
                if audio_protected(t.last_audio, now) {
                    if t.memory_low {
                        e.set_memory_low(false);
                        t.memory_low = false;
                    }
                    // The idle countdown starts once the protection ends.
                    t.last_used = now;
                    continue;
                }
                if mem && !t.memory_low {
                    e.set_memory_low(true);
                    t.memory_low = true;
                }
                if !t.suspended
                    && e.can_suspend()
                    && (playing || (secs > 0 && now.duration_since(t.last_used).as_secs() >= secs))
                {
                    e.suspend();
                    t.suspended = true;
                }
            }
        }
    }

    // ===================== Events from content views =====================

    fn handle_navigated(&mut self, id: u64, url: String) {
        if url.starts_with("data:") || url == "about:blank" {
            return;
        }
        let url_host = if url.starts_with("http") {
            host_of(&url)
        } else {
            String::new()
        };
        let mapped = if url_host.is_empty() {
            None
        } else {
            self.zoom_levels.get(&url_host).copied()
        };
        let mut tab_title = String::new();
        let mut wid_out = None;
        let mut url_changed = false;
        if let Some((wid, tab)) = self.find_tab_mut(id) {
            let old_host = if tab.url.starts_with("http") {
                host_of(&tab.url)
            } else {
                String::new()
            };
            url_changed = tab.url != url;
            tab.last_used = Instant::now();
            tab.url = url.clone();
            tab.threat = None;
            tab.loading = true;
            if !old_host.is_empty()
                && !url_host.is_empty()
                && old_host != url_host
            {
                tab.title = host_of(&url);
            }
            if tab.title.is_empty()
                || tab.title == "New Tab"
                || tab.title == "Security warning"
                || is_start_url(&tab.url)
            {
                tab.title = if is_start_url(&tab.url) {
                    "New Tab".into()
                } else {
                    host_of(&url)
                };
            }
            let new_zoom = if let Some(z) = mapped {
                z
            } else if old_host == url_host || url_host.is_empty() {
                tab.zoom
            } else {
                1.0
            };
            tab.zoom = new_zoom;
            tab_title = tab.title.clone();
            wid_out = Some(wid);
        }
        let Some(wid) = wid_out else { return };
        if url_changed {
            self.save_session();
        }
        if let Some(idx) = self.win_idx(wid) {
            let is_active = self.windows[idx].active_id == Some(id);
            if let Some(t) = self.windows[idx].tabs.iter().find(|t| t.id == id)
                && let Some(e) = &t.engine {
                    e.set_zoom(t.zoom);
                }
            if is_active {
                self.record_history(&url, &tab_title);
                self.push_state(wid);
            }
        }
    }

    fn handle_title_changed(&mut self, id: u64, title: String) {
        let mut url = String::new();
        let mut changed = false;
        let mut wid_out = None;
        if let Some((wid, tab)) = self.find_tab_mut(id) {
            changed = tab.title != title;
            if changed {
                tab.title = title.clone();
            }
            url = tab.url.clone();
            wid_out = Some(wid);
        }
        if changed {
            self.save_session();
            let mut history_changed = false;
            if !url.is_empty()
                && let Some(h) = self.history.iter_mut().find(|e| e.url == url)
                    && h.title != title
            {
                h.title = title;
                history_changed = true;
            }
            if history_changed {
                self.save_history();
            }
            if let Some(wid) = wid_out {
                self.push_state(wid);
            }
        }
    }

    fn handle_page_load(&mut self, id: u64, started: bool) {
        let mut changed = false;
        let mut wid_out = None;
        let mut zoom = 1.0;
        if let Some((wid, tab)) = self.find_tab_mut(id) {
            changed = tab.loading != started;
            tab.loading = started;
            zoom = tab.zoom;
            wid_out = Some(wid);
        }
        let Some(wid) = wid_out else { return };
        if let Some(idx) = self.win_idx(wid) {
            if let Some(t) = self.windows[idx].tabs.iter().find(|t| t.id == id)
                && !t.suspended
                    && let Some(e) = &t.engine {
                        // WebView2 can reset the zoom factor during navigation;
                        // re-apply the tab's remembered zoom once the document
                        // is ready so it survives reloads and restarts.
                        e.set_zoom(zoom);
                    }
            if !started {
                self.with_win(wid, |app, w| app.enforce_live_limit(w));
            }
        }
        if changed {
            self.push_state(wid);
        }
    }

    fn handle_threat_blocked(&mut self, id: u64, url: String, reason: String) {
        let Some(wid) = self.window_for_tab(id) else { return };
        let token = security::new_token();
        let html = security::warning_html(&url, &reason, &self.theme, &token);
        let data_url = format!("data:text/html;charset=utf-8,{}", percent_encode_data(&html));
        if let Some(idx) = self.win_idx(wid)
            && let Some(t) = self.windows[idx].tabs.iter_mut().find(|t| t.id == id) {
                t.loading = false;
                t.title = "Security warning".into();
                t.threat = Some((url, token));
                if let Some(e) = &t.engine {
                    e.load(&data_url);
                }
            }
        self.push_state(wid);
    }
}

// ===================== winit ApplicationHandler =====================

impl ApplicationHandler<AppEvent> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.started {
            return;
        }
        self.started = true;
        self.check_extension_updates();
        let Some(wid) = self.create_window(event_loop) else {
            return;
        };
        let initial = self
            .initial_url
            .take()
            .map(|url| normalize_url_with(&url, &self.config, None));
        if !self.initial_tabs.is_empty() {
            let saved_active = self.initial_active;
            let tabs = std::mem::take(&mut self.initial_tabs);
            let mut active_id = None;
            if let Some(idx) = self.win_idx(wid) {
                let w = &mut self.windows[idx];
                for e in tabs {
                    let id = self.next_id.fetch_add(1, Ordering::Relaxed);
                    let title = if e.title.is_empty() {
                        host_of(&e.url)
                    } else {
                        e.title
                    };
                    let mut zoom = if e.zoom > 0.0 { e.zoom } else { 1.0 };
                    if e.zoom <= 0.0 && e.url.starts_with("http") {
                        let host = host_of(&e.url);
                        if let Some(z) = self.zoom_levels.get(&host) {
                            zoom = *z;
                        }
                    }
                    w.tabs.push(Tab {
                        id,
                        title,
                        url: e.url,
                        engine: None,
                        loading: false,
                        zoom,
                        last_bounds: None,
                        last_used: Instant::now(),
                        suspended: false,
                        last_audio: None,
                        memory_low: false,
                        threat: None,
                    });
                }
                let active_idx = saved_active.min(w.tabs.len().saturating_sub(1));
                if let Some(t) = w.tabs.get(active_idx) {
                    active_id = Some(t.id);
                    w.active_id = active_id;
                }
            }
            if let Some(active_id) = active_id {
                self.mount_tab(wid, active_id);
            }
            self.with_win(wid, |app, w| {
                app.apply_layout(w);
                app.enforce_live_limit(w);
            });
            // A URL passed on the command line opens in a new tab alongside
            // the restored session instead of replacing it.
            if let Some(url) = initial {
                self.create_tab(wid, Some(url));
            }
        } else {
            self.create_tab(wid, initial);
        }
        self.push_state(wid);
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        window_id: WindowId,
        event: WindowEvent,
    ) {
        let Some(widx) = self
            .windows
            .iter()
            .position(|w| w.window.id() == window_id)
        else {
            return;
        };
        let wid = self.windows[widx].id;
        match event {
            WindowEvent::Resized(size) => {
                let mut max_changed = false;
                {
                    let w = &mut self.windows[widx];
                    let ls = size.to_logical::<u32>(w.window.scale_factor());
                    let sz_changed = (ls.width, ls.height) != w.size;
                    w.size = (ls.width, ls.height);
                    let m = w.window.is_maximized();
                    if m != w.maximized {
                        w.maximized = m;
                        max_changed = true;
                    }
                    if sz_changed || max_changed {
                        apply_rounded_corners(w.window.as_ref(), self.theme.radius);
                    }
                }
                self.with_win(wid, |app, w| app.apply_layout(w));
                if max_changed {
                    self.push_state(wid);
                }
            }
            WindowEvent::Focused(true) => {
                // Keys would otherwise go to the bare window after Alt+Tab.
                let w = &self.windows[widx];
                if !w.chrome_focus
                    && !w.popup_open
                    && let Some(e) = w.tabs.iter().find(|t| Some(t.id) == w.active_id).and_then(|t| t.engine.as_ref())
                {
                    e.focus();
                }
            }
            WindowEvent::CloseRequested => {
                let empty = self.close_window(wid);
                if empty {
                    self.flush_saves_now();
                    event_loop.exit();
                }
            }
            _ => {}
        }
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: AppEvent) {
        match event {
            AppEvent::Ipc(wid, body) => self.handle_ipc(wid, &body),
            AppEvent::PageIpc(id, body) => self.handle_page_ipc(id, &body),
            AppEvent::Cloud(reply) => self.cloud_reply(*reply),
            AppEvent::Store(reply) => self.store_reply(*reply),
            AppEvent::Ai(event) => self.ai_event(*event),
            AppEvent::Open(url) => {
                if let Some(wid) = self.windows.first().map(|w| w.id) {
                    let window = self.windows[0].window.clone();
                    window.set_minimized(false);
                    window.focus_window();
                    if let Some(url) = url {
                        let url = normalize_url_with(&url, &self.config, None);
                        self.create_tab(wid, Some(url));
                    }
                }
            }
            AppEvent::Navigated(id, url) => self.handle_navigated(id, url),
            AppEvent::TitleChanged(id, title) => self.handle_title_changed(id, title),
            AppEvent::PageLoad(id, started) => self.handle_page_load(id, started),
            AppEvent::ThreatBlocked(id, url, reason) => {
                self.handle_threat_blocked(id, url, reason)
            }
            AppEvent::DetachTab(wid, tab_id) => self.detach_tab(event_loop, wid, tab_id),
            AppEvent::CloseWindow(wid) => {
                let empty = self.close_window(wid);
                if empty {
                    self.flush_saves_now();
                    event_loop.exit();
                }
            }
            AppEvent::Exit => {
                self.flush_saves_now();
                event_loop.exit();
            }
            AppEvent::NewWindow(wid, url) => {
                if !url.starts_with("about:") {
                    let url = normalize_url_with(&url, &self.config, None);
                    if self.win_idx(wid).is_some() {
                        self.create_tab(wid, Some(url));
                    }
                }
            }
            AppEvent::PopupOpened(wid, id, url) => {
                if let Some(idx) = self.win_idx(wid)
                    && self.windows[idx].tabs.iter().all(|t| t.id != id) {
                        let title = if url.starts_with("about:") {
                            "New Tab".into()
                        } else {
                            host_of(&url)
                        };
                        self.windows[idx].tabs.push(Tab {
                            id,
                            title,
                            url,
                            engine: None,
                            loading: true,
                            zoom: 1.0,
                            last_bounds: None,
                            last_used: Instant::now(),
                            suspended: false,
                            last_audio: None,
                            memory_low: false,
                            threat: None,
                        });
                        self.push_state(wid);
                    }
            }
            AppEvent::PopupReady(wid, id) => {
                let view = {
                    let mut pending = self.popup_pending.borrow_mut();
                    pending
                        .iter()
                        .position(|(pid, _)| *pid == id)
                        .map(|i| pending.remove(i).1)
                };
                if let Some(view) = view {
                    let engine = WryEngine(view);
                    let mut blocked: Option<(String, String)> = None;
                    if let Some(idx) = self.win_idx(wid) {
                        let popup_url = self.windows[idx]
                            .tabs
                            .iter()
                            .find(|t| t.id == id)
                            .map(|t| t.url.clone())
                            .unwrap_or_default();
                        if is_http_url(&popup_url) {
                            let st = self.security.lock().unwrap_or_else(|e| e.into_inner());
                            if let Some(threat) = security::check_url(&st, &popup_url) {
                                blocked = Some((popup_url, threat.reason));
                            }
                        }
                        if let Some(tab) = self.windows[idx].tabs.iter_mut().find(|t| t.id == id) {
                            tab.engine = Some(engine);
                            // Preserve whatever PageLoad events already queued
                            // before the WebView was attached; do not reset.
                            tab.suspended = false;
                            tab.memory_low = false;
                            tab.last_bounds = None;
                        }
                        self.windows[idx].active_id = Some(id);
                        self.with_win(wid, |app, w| {
                            app.apply_layout(w);
                            app.enforce_live_limit(w);
                            if let Some(t) = w.tabs.iter().find(|t| t.id == id)
                                && let Some(e) = &t.engine {
                                    e.focus();
                                }
                        });
                        self.save_session();
                        if let Some((url, reason)) = blocked {
                            self.handle_threat_blocked(id, url, reason);
                        } else {
                            self.push_state(wid);
                        }
                    }
                }
            }
            AppEvent::PopupFailed(wid, id) => {
                if let Some(idx) = self.win_idx(wid) {
                    let had = self.windows[idx]
                        .tabs
                        .iter()
                        .any(|t| t.id == id && t.engine.is_none());
                    if had {
                        self.windows[idx].tabs.retain(|t| t.id != id);
                        self.push_state(wid);
                    }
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
                self.save_downloads();
                self.push_state_all();
            }
            AppEvent::DownloadCompleted(url, path, ok) => {
                self.handle_download_completed(&url, path, ok);
            }
            AppEvent::UpdateFound(version, url) => {
                self.update_version = Some(version);
                self.update_url = Some(url);
                self.update_state = "available".into();
                self.push_state_all();
            }
            AppEvent::UpdateNone => {
                self.update_state = "none".into();
                self.push_state_all();
            }
            AppEvent::UpdateFailed => {
                self.update_state = "error".into();
                self.push_state_all();
            }
            AppEvent::UpdateReady(path) => {
                #[cfg(windows)]
                let started = std::process::Command::new(&path)
                    .arg("--silent")
                    .spawn()
                    .is_ok();
                #[cfg(target_os = "linux")]
                let started = spawn_linux_update(&path);
                #[cfg(not(any(windows, target_os = "linux")))]
                let started = false;
                if started {
                    self.save_session();
                    self.flush_saves_now();
                    event_loop.exit();
                } else {
                    self.update_state = "error".into();
                    self.notice = format!("Could not install update: {}", path.display());
                    self.push_state_all();
                }
            }
        }
    }

    fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
        self.flush_saves_now();
        self.sync_pending();
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        #[cfg(target_os = "linux")]
        while gtk::events_pending() {
            gtk::main_iteration_do(false);
        }
        let now = Instant::now();
        if self.state_due.map(|t| now >= t).unwrap_or(false) {
            self.state_due = None;
            self.push_pending_now();
        }
        if self.snow.due.is_some_and(|t| now >= t) {
            self.snow_tick();
        }
        if self.account.due.is_some_and(|t| now >= t) {
            self.cloud_sync();
        }
        if self.sync_due.is_some_and(|t| now >= t) {
            self.sync_pending();
        }
        if self.saves_due.map(|t| now >= t).unwrap_or(false) {
            self.saves_due = None;
            self.flush_saves_now();
        }
        if self.tick_due.map(|t| now >= t).unwrap_or(false) {
            self.tick_due = None;
            self.tick_background_tabs();
            if self.config.suspend_inactive_seconds > 0 {
                self.tick_due = Some(Instant::now() + Duration::from_secs(5));
            }
        }
        let mut next: Option<Instant> = None;
        for t in [self.state_due, self.saves_due, self.tick_due, self.sync_due, self.account.due, self.snow.due]
            .into_iter()
            .flatten()
        {
            next = Some(match next {
                Some(n) => n.min(t),
                None => t,
            });
        }
        // On Linux, WebKitGTK/GTK needs its main context pumped regularly;
        // wake up at ~60 Hz while any window exists (WaitUntil still sleeps
        // between wakeups, so CPU stays low).
        #[cfg(target_os = "linux")]
        if !self.windows.is_empty() {
            let pump = now + Duration::from_millis(16);
            next = Some(match next {
                Some(n) => n.min(pump),
                None => pump,
            });
        }
        #[cfg(not(target_os = "linux"))]
        let _ = now;
        if let Some(t) = next {
            event_loop.set_control_flow(ControlFlow::WaitUntil(t));
        } else {
            event_loop.set_control_flow(ControlFlow::Wait);
        }
    }
}

#[cfg(test)]
mod audio_tests {
    use super::*;

    #[test]
    fn audio_protection_lasts_for_the_grace_period_only() {
        let start = Instant::now();
        assert!(!audio_protected(None, start));
        assert!(audio_protected(Some(start), start));
        assert!(audio_protected(Some(start), start + AUDIO_GRACE - Duration::from_secs(1)));
        assert!(!audio_protected(Some(start), start + AUDIO_GRACE));
    }
}
