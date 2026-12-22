//! Popup (window.open) support.

use std::{
    cell::RefCell,
    path::PathBuf,
    rc::Rc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};
use winit::{event_loop::EventLoopProxy, window::Window};
#[cfg(windows)]
use wry::{WebViewBuilderExtWindows, WebViewExtWindows};
#[cfg(target_os = "linux")]
use wry::WebViewBuilderExtUnix;
use wry::{
    dpi::{LogicalPosition, LogicalSize},
    http::Request,
    NewWindowResponse, PageLoadEvent, Rect, WebView, WebViewBuilder,
};

use crate::config::Config;
use crate::engine::set_reputation_checking;
use crate::security::{self, SecurityState};
use crate::util::unique_download_path;
use crate::{AppEvent, FRAME_INSET, with_user_agent_opt, with_webview_options};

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
pub(crate) struct PopupFactory {
    pub(crate) proxy: EventLoopProxy<AppEvent>,
    pub(crate) wid: u64,
    pub(crate) window: Arc<Window>,
    pub(crate) pending: Rc<RefCell<Vec<(u64, WebView)>>>,
    pub(crate) next_id: Arc<AtomicU64>,
    pub(crate) init_script: String,
    pub(crate) lang: String,
    pub(crate) down_dir: PathBuf,
    pub(crate) cfg: Config,
    /// Custom User-Agent override; `None` keeps the engine's native UA.
    pub(crate) user_agent: Option<String>,
    pub(crate) smartscreen: bool,
    pub(crate) security: Arc<Mutex<SecurityState>>,
    pub(crate) chrome_h: u32,
}

impl PopupFactory {
    pub(crate) fn handle_new_window(
        &self,
        url: String,
        features: wry::NewWindowFeatures,
    ) -> NewWindowResponse {
        // Windows (WebView2) and Linux (WebKitGTK) can adopt a WebView we
        // build here. macOS expects a raw WKWebView and wry only exposes
        // its own subclass, so there we keep the old deny + new-tab path.
        #[cfg(any(windows, target_os = "linux"))]
        {
            // Check the initial popup URL before creating any WebView. Blocked
            // popups fall back to a normal tab (which shows the warning page).
            let initial_blocked = {
                let st = self.security.lock().unwrap_or_else(|e| e.into_inner());
                security::check_url(&st, &url)
            };
            if initial_blocked.is_some() {
                let _ = self.proxy.send_event(AppEvent::NewWindow(self.wid, url));
                return NewWindowResponse::Deny;
            }
            let id = self.next_id.fetch_add(1, Ordering::Relaxed);
            // Register the placeholder tab BEFORE building: nav/title
            // events from the popup can fire during build, and queued
            // events keep send order, so they will find their tab.
            let _ = self
                .proxy
                .send_event(AppEvent::PopupOpened(self.wid, id, url.clone()));

            let mut builder = WebViewBuilder::new();
            #[cfg(windows)]
            {
                // The created WebView must share the opener's environment
                // (same WebView2 profile/cookies/storage/extensions).
                builder = builder.with_environment(features.opener.environment.clone());
            }
            #[cfg(target_os = "linux")]
            {
                // The created WebView must be related to the opener
                // (shared WebKit process/data store).
                builder = builder.with_related_view(features.opener.webview.clone());
            }
            builder = with_webview_options(builder, &self.cfg, &self.lang, None);
            builder = with_user_agent_opt(builder, self.user_agent.as_deref());
            #[cfg(windows)]
            {
                builder = builder.with_browser_accelerator_keys(false);
            }

            // Approximate bounds; `apply_layout` corrects them on PopupReady.
            let scale = self.window.scale_factor();
            let sz = self.window.inner_size().to_logical::<u32>(scale);
            let inset: u32 = if cfg!(windows) { FRAME_INSET } else { 0 };
            let chrome_h = self.chrome_h;
            let w = sz.width.saturating_sub(inset * 2).max(10);
            let h = sz
                .height
                .saturating_sub(inset + chrome_h + inset)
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
            let security = self.security.clone();
            let p_threat = self.proxy.clone();
            builder = builder
                .with_bounds(Rect {
                    position: LogicalPosition::new(inset as i32, (inset + chrome_h) as i32)
                        .into(),
                    size: LogicalSize::new(w, h).into(),
                })
                .with_initialization_script(self.init_script.clone())
                .with_ipc_handler(move |req: Request<String>| {
                    if let Some(body) = crate::page_message(req.uri().scheme_str(), req.uri().host(), req.body()) {
                    let _ = p_ipc.send_event(AppEvent::PageIpc(id, body));
                }
                })
                .with_navigation_handler(move |u: String| {
                    let blocked = {
                        let st = security.lock().unwrap_or_else(|e| e.into_inner());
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
                .with_new_window_req_handler(move |u: String, f| factory.handle_new_window(u, f))
                .with_download_started_handler(move |url: String, path: &mut PathBuf| {
                    // Keep the filename WebView2 derived from Content-Disposition
                    // (with its real extension), not just the URL path.
                    *path = unique_download_path(&down_dir, &url, Some(path.as_path()));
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
                );
            // WebView2 navigates the adopted view itself (`SetNewWindow`), which
            // must not have been navigated before: our own load would request
            // the popup URL twice.
            #[cfg(target_os = "linux")]
            {
                builder = builder.with_url(url.clone());
            }
            match builder.build_as_child(self.window.as_ref()) {
                Ok(view) => {
                    let _ = set_reputation_checking(&view, self.smartscreen);
                    #[cfg(windows)]
                    let core = view.webview();
                    #[cfg(target_os = "linux")]
                    let core = wry::WebViewExtUnix::webview(&view);
                    // Keep the wry WebView alive in `pending` (and later in
                    // the tab): dropping it might tear down the controller
                    // the engine just adopted.
                    self.pending.borrow_mut().push((id, view));
                    let _ = self
                        .proxy
                        .send_event(AppEvent::PopupReady(self.wid, id));
                    return NewWindowResponse::Create { webview: core };
                }
                Err(e) => {
                    eprintln!("popup webview build failed: {e}");
                    let _ = self
                        .proxy
                        .send_event(AppEvent::PopupFailed(self.wid, id));
                }
            }
        }
        // Fallback (unsupported platform or build failure): open a plain
        // tab — but never for about:* URLs, a blank popup target has no
        // meaningful tab to show.
        if !url.starts_with("about:") {
            let _ = self.proxy.send_event(AppEvent::NewWindow(self.wid, url));
        }
        NewWindowResponse::Deny
    }
}
