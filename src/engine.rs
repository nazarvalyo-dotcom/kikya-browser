//! BrowserEngine abstraction + wry implementation.

use wry::{Rect, WebView};
#[cfg(windows)]
use windows::core::Interface;
#[cfg(windows)]
use wry::{MemoryUsageLevel, WebViewExtWindows};

/// Minimal API the shell requires from the page engine.
/// Currently implemented on wry/WebView2; a future Servo backend fits here.
pub(crate) trait BrowserEngine {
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
    /// Lowers WebView2 memory usage while the tab is in the background.
    fn set_memory_low(&self, low: bool);
    /// Runs a script and passes its JSON result to `done`.
    fn eval_with(&self, script: &str, done: impl Fn(String) + Send + 'static) -> bool
    where
        Self: Sized;
    /// Whether the page is producing sound right now (a muted page counts).
    fn is_playing_audio(&self) -> bool;
    /// Whether this platform backend can actually suspend a hidden view.
    fn can_suspend(&self) -> bool;
    /// Suspends a hidden WebView2 (frees renderer memory; state is kept).
    fn suspend(&self);
    /// Resumes a suspended WebView2 and makes it visible again.
    fn resume(&self);
    /// Moves the native WebView into another top-level window (tab tear-off).
    /// Returns false when the platform cannot reparent live views.
    #[cfg_attr(not(windows), allow(dead_code))]
    fn reparent(&self, parent_hwnd: isize) -> bool;
}

pub(crate) struct WryEngine(pub(crate) WebView);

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
    fn set_memory_low(&self, low: bool) {
        #[cfg(windows)]
        {
            let _ = self.0.set_memory_usage_level(if low {
                MemoryUsageLevel::Low
            } else {
                MemoryUsageLevel::Normal
            });
        }
        #[cfg(not(windows))]
        let _ = low;
    }
    fn eval_with(&self, script: &str, done: impl Fn(String) + Send + 'static) -> bool {
        self.0.evaluate_script_with_callback(script, done).is_ok()
    }
    fn is_playing_audio(&self) -> bool {
        #[cfg(windows)]
        {
            use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2_8;
            if let Ok(wv) = self.0.webview().cast::<ICoreWebView2_8>() {
                let mut playing = windows::core::BOOL::default();
                return unsafe { wv.IsDocumentPlayingAudio(&mut playing) }.is_ok()
                    && playing.as_bool();
            }
            false
        }
        #[cfg(not(windows))]
        false
    }
    fn can_suspend(&self) -> bool {
        cfg!(windows)
    }
    fn suspend(&self) {
        #[cfg(windows)]
        {
            // TrySuspend only succeeds for hidden webviews; hiding also stops
            // rendering work. Resume() restores the exact page state.
            let _ = self.0.set_visible(false);
            if let Ok(wv) = self.0.webview().cast::<webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2_3>() {
                let handler = webview2_com::TrySuspendCompletedHandler::create(Box::new(|_, _| Ok(())));
                unsafe {
                    let _ = wv.TrySuspend(&handler);
                }
            }
        }
    }
    fn resume(&self) {
        #[cfg(windows)]
        {
            if let Ok(wv) = self.0.webview().cast::<webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2_3>() {
                unsafe {
                    let _ = wv.Resume();
                }
            }
            let _ = self.0.set_visible(true);
        }
    }
    fn reparent(&self, parent_hwnd: isize) -> bool {
        #[cfg(windows)]
        {
            self.0.reparent(parent_hwnd).is_ok()
        }
        #[cfg(not(windows))]
        {
            let _ = parent_hwnd;
            false
        }
    }
}

/// Enables/disables Microsoft SmartScreen reputation checking on a WebView2
/// view. Returns true when the runtime supports the setting and accepted it.
#[cfg(windows)]
pub(crate) fn set_reputation_checking(view: &WebView, enabled: bool) -> bool {
    if let Ok(settings) = unsafe { view.webview().Settings() }
        && let Ok(s8) = settings.cast::<webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Settings8>() {
            return unsafe { s8.SetIsReputationCheckingRequired(enabled).is_ok() };
        }
    false
}

#[cfg(not(windows))]
#[allow(dead_code)]
pub(crate) fn set_reputation_checking(_view: &WebView, _enabled: bool) -> bool {
    false
}
