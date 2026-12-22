//! Snow over the browser window. On Windows it is a separate layered window
//! owned by the browser: clicks pass through it and no page is modified.

use crate::app::{esc, ipc_attr};
use crate::storage::{load_json, save_json};
use crate::{App, is_start_url};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
#[cfg(windows)]
use std::collections::hash_map::Entry;
use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, Instant};

const FRAME: Duration = Duration::from_millis(33);
const IDLE: Duration = Duration::from_millis(400);

#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
pub(crate) struct SnowConfig {
    on: bool,
    /// 0 low, 1 medium, 2 high.
    intensity: u8,
    size: u8,
    speed: u8,
    opacity: u8,
    /// -2 (left) to 2 (right).
    wind: i8,
    /// Otherwise only over the start page.
    everywhere: bool,
}

impl Default for SnowConfig {
    fn default() -> Self {
        SnowConfig { on: false, intensity: 1, size: 1, speed: 1, opacity: 2, wind: 0, everywhere: true }
    }
}

struct Flake {
    x: f32,
    y: f32,
    /// 0..1: nearer flakes are bigger and faster.
    depth: f32,
    phase: f32,
}

struct Field {
    flakes: Vec<Flake>,
    seed: u32,
}

impl Field {
    fn random(&mut self) -> f32 {
        self.seed ^= self.seed << 13;
        self.seed ^= self.seed >> 17;
        self.seed ^= self.seed << 5;
        (self.seed >> 8) as f32 / (1u32 << 24) as f32
    }

    fn step(&mut self, c: &SnowConfig, width: f32, height: f32, dt: f32) {
        let per_screen = [60.0, 130.0, 260.0][usize::from(c.intensity.min(2))];
        let want = ((per_screen * width * height / (1920.0 * 1080.0)) as usize).clamp(12, 350);
        while self.flakes.len() < want {
            let flake = Flake {
                x: self.random() * width,
                y: self.random() * height,
                depth: self.random(),
                phase: self.random() * 6.3,
            };
            self.flakes.push(flake);
        }
        self.flakes.truncate(want);
        let fall = [28.0, 55.0, 100.0][usize::from(c.speed.min(2))];
        for i in 0..self.flakes.len() {
            let f = &mut self.flakes[i];
            let near = 0.5 + f.depth;
            f.phase += dt * (0.8 + f.depth);
            f.y += fall * near * dt;
            f.x += (f32::from(c.wind) * 30.0 * near + f.phase.sin() * 14.0) * dt;
            if f.y > height + 8.0 {
                let x = self.random() * width;
                let f = &mut self.flakes[i];
                (f.x, f.y) = (x, -8.0);
            }
            let f = &mut self.flakes[i];
            f.x = f.x.rem_euclid(width.max(1.0));
        }
    }
}

struct Layer {
    field: Field,
    #[cfg(windows)]
    surface: platform::Surface,
    /// 0..1, ramps when the effect appears or goes away.
    fade: f32,
}

pub(crate) struct Snow {
    config: SnowConfig,
    layers: HashMap<u64, Layer>,
    pub(crate) due: Option<Instant>,
    last: Instant,
}

impl Snow {
    pub(crate) fn load(profile: &Path) -> Self {
        let config: SnowConfig = load_json(&profile.join("snow.json"));
        Snow {
            due: config.on.then(Instant::now),
            config,
            layers: HashMap::new(),
            last: Instant::now(),
        }
    }

    pub(crate) fn forget_window(&mut self, wid: u64) {
        self.layers.remove(&wid);
    }
}

impl App {
    pub(crate) fn snow_tick(&mut self) {
        let now = Instant::now();
        let dt = now.duration_since(self.snow.last).as_secs_f32().min(0.1);
        self.snow.last = now;
        let config = self.snow.config.clone();
        let mut animating = false;
        for w in &self.windows {
            let url = w.tabs.iter().find(|t| Some(t.id) == w.active_id).map(|t| t.url.as_str());
            let here = config.everywhere
                || url.is_some_and(|u| u.is_empty() || u.starts_with("data:") || is_start_url(u));
            let wanted = config.on && here && !w.window.is_minimized().unwrap_or(false);
            if !wanted && !self.snow.layers.contains_key(&w.id) {
                continue;
            }
            #[cfg(windows)]
            {
                let layer = match self.snow.layers.entry(w.id) {
                    Entry::Occupied(found) => found.into_mut(),
                    Entry::Vacant(empty) => {
                        let Some(surface) = platform::Surface::new(&w.window) else { continue };
                        let field = Field { flakes: Vec::new(), seed: 0x9e37_79b9 ^ w.id as u32 };
                        empty.insert(Layer { field, surface, fade: 0.0 })
                    }
                };
                layer.fade = (layer.fade + if wanted { dt } else { -dt * 2.0 }).clamp(0.0, 1.0);
                if !wanted && layer.fade == 0.0 {
                    self.snow.layers.remove(&w.id);
                    continue;
                }
                animating = true;
                let size = w.window.inner_size();
                let scale = w.window.scale_factor() as f32;
                layer.field.step(&config, size.width as f32, size.height as f32, dt);
                let radius = [1.4, 2.2, 3.4][usize::from(config.size.min(2))] * scale;
                let alpha = [0.35, 0.6, 0.9][usize::from(config.opacity.min(2))];
                let dots = layer.field.flakes.iter().map(|f| {
                    (f.x, f.y, radius * (0.5 + f.depth), alpha * (0.55 + 0.45 * f.depth))
                });
                layer.surface.draw(&w.window, (size.width, size.height), dots, layer.fade);
            }
        }
        // Switched off and faded out: the animation stops completely.
        self.snow.due = if animating {
            Some(now + FRAME)
        } else {
            config.on.then(|| now + IDLE)
        };
    }

    pub(crate) fn snow_action(&mut self, v: &Value) {
        let Some(key) = v["key"].as_str() else { return };
        let mut c = serde_json::to_value(&self.snow.config).unwrap_or_default();
        c[key] = v["value"].clone();
        if let Ok(config) = serde_json::from_value::<SnowConfig>(c) {
            self.snow.config = config;
            save_json(&self.profile.join("snow.json"), &self.snow.config);
            self.snow.last = Instant::now();
            self.snow.due = Some(Instant::now());
            for w in &mut self.windows {
                w.last_state_json = None;
            }
            self.push_state_all();
        }
    }

    pub(crate) fn render_snow(&self) -> String {
        let c = &self.snow.config;
        let row = |label: &str, key: &str, current: Value, options: &[(&str, Value)]| {
            let buttons: String = options
                .iter()
                .map(|(name, value)| {
                    format!(
                        "<button class=\"tz-btn{}\" data-ipc=\"{}\">{}</button>",
                        if *value == current { " primary" } else { "" },
                        ipc_attr(json!({"type": "snow_set", "key": key, "value": value})),
                        esc(name)
                    )
                })
                .collect();
            format!("<div class=\"tz-row\"><span class=\"tz-lab\">{label}</span>{buttons}</div>")
        };
        let mut h = String::from("<div id=\"snowBox\"><div class=\"label\">Snow Effect</div>");
        if !cfg!(windows) {
            h.push_str("<div class=\"tz-hint\">Snow is available on Windows.</div></div>");
            return h;
        }
        h.push_str(&row("Snow", "on", json!(c.on), &[("Off", json!(false)), ("On", json!(true))]));
        h.push_str(&row("Intensity", "intensity", json!(c.intensity), &[("Low", json!(0)), ("Medium", json!(1)), ("High", json!(2))]));
        h.push_str(&row("Flakes", "size", json!(c.size), &[("Small", json!(0)), ("Medium", json!(1)), ("Big", json!(2))]));
        h.push_str(&row("Fall", "speed", json!(c.speed), &[("Slow", json!(0)), ("Normal", json!(1)), ("Fast", json!(2))]));
        h.push_str(&row("Opacity", "opacity", json!(c.opacity), &[("Light", json!(0)), ("Medium", json!(1)), ("Bright", json!(2))]));
        h.push_str(&row("Wind", "wind", json!(c.wind), &[("«", json!(-2)), ("‹", json!(-1)), ("None", json!(0)), ("›", json!(1)), ("»", json!(2))]));
        h.push_str(&row("Show on", "everywhere", json!(c.everywhere), &[("Start page", json!(false)), ("All browser", json!(true))]));
        h.push_str("</div>");
        h
    }
}

#[cfg(windows)]
mod platform {
    use std::ffi::c_void;
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use winit::window::Window;
    use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM};
    use windows::Win32::Graphics::Gdi::{
        AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION,
        ClientToScreen, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC,
        DeleteObject, HBITMAP, HDC, HGDIOBJ, SelectObject,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassW, SW_SHOWNOACTIVATE,
        ShowWindow, ULW_ALPHA, UpdateLayeredWindow, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
        WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT, WS_POPUP,
    };
    use windows::core::w;

    unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
    }

    pub(super) struct Surface {
        hwnd: HWND,
        dc: HDC,
        bitmap: Option<(HBITMAP, HGDIOBJ, *mut u32, u32, u32)>,
    }

    fn owner(window: &Window) -> Option<HWND> {
        match window.window_handle().ok()?.as_raw() {
            RawWindowHandle::Win32(h) => Some(HWND(h.hwnd.get() as *mut c_void)),
            _ => None,
        }
    }

    impl Surface {
        pub(super) fn new(window: &Window) -> Option<Self> {
            let parent = owner(window)?;
            // SAFETY: plain window creation on the UI thread; the class is
            // registered once (later registrations fail harmlessly).
            unsafe {
                let instance = GetModuleHandleW(None).ok()?;
                let class = WNDCLASSW {
                    lpfnWndProc: Some(procedure),
                    hInstance: instance.into(),
                    lpszClassName: w!("KikyaSnow"),
                    ..Default::default()
                };
                RegisterClassW(&class);
                let hwnd = CreateWindowExW(
                    WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                    w!("KikyaSnow"),
                    w!(""),
                    WS_POPUP,
                    0,
                    0,
                    1,
                    1,
                    Some(parent),
                    None,
                    Some(instance.into()),
                    None,
                )
                .ok()?;
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                Some(Surface { hwnd, dc: CreateCompatibleDC(None), bitmap: None })
            }
        }

        fn release(&mut self) {
            if let Some((bitmap, previous, ..)) = self.bitmap.take() {
                // SAFETY: both handles belong to `self.dc` and are freed once.
                unsafe {
                    SelectObject(self.dc, previous);
                    let _ = DeleteObject(bitmap.into());
                }
            }
        }

        fn resize(&mut self, width: u32, height: u32) -> Option<()> {
            if self.bitmap.is_some_and(|b| (b.3, b.4) == (width, height)) {
                return Some(());
            }
            self.release();
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width as i32,
                    biHeight: -(height as i32),
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut c_void = std::ptr::null_mut();
            // SAFETY: `bits` receives width*height 32-bit pixels that live as
            // long as the bitmap, which `release` frees.
            unsafe {
                let bitmap =
                    CreateDIBSection(Some(self.dc), &info, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
                let previous = SelectObject(self.dc, bitmap.into());
                self.bitmap = Some((bitmap, previous, bits.cast(), width, height));
            }
            Some(())
        }

        pub(super) fn draw(
            &mut self,
            window: &Window,
            (width, height): (u32, u32),
            dots: impl Iterator<Item = (f32, f32, f32, f32)>,
            fade: f32,
        ) {
            let Some(parent) = owner(window) else { return };
            if width == 0 || height == 0 || self.resize(width, height).is_none() {
                return;
            }
            let Some((_, _, bits, ..)) = self.bitmap else { return };
            // SAFETY: the slice covers exactly the DIB created for this size.
            let pixels = unsafe {
                std::slice::from_raw_parts_mut(bits, width as usize * height as usize)
            };
            pixels.fill(0);
            for (x, y, r, alpha) in dots {
                let (x0, x1) = ((x - r - 1.0).max(0.0) as u32, ((x + r + 1.0).max(0.0) as u32).min(width - 1));
                let (y0, y1) = ((y - r - 1.0).max(0.0) as u32, ((y + r + 1.0).max(0.0) as u32).min(height - 1));
                for py in y0..=y1 {
                    for px in x0..=x1 {
                        let distance = ((px as f32 - x).powi(2) + (py as f32 - y).powi(2)).sqrt();
                        let a = alpha * (1.0 - (distance - r * 0.4) / (r * 0.6 + 0.8)).clamp(0.0, 1.0);
                        if a <= 0.01 {
                            continue;
                        }
                        // Premultiplied lavender white.
                        let c = |v: f32| (v * a) as u32;
                        let value = c(255.0) << 24 | c(238.0) << 16 | c(232.0) << 8 | c(255.0);
                        let pixel = &mut pixels[(py * width + px) as usize];
                        if value >> 24 > *pixel >> 24 {
                            *pixel = value;
                        }
                    }
                }
            }
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: (fade * 255.0) as u8,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            let mut origin = POINT::default();
            let size = SIZE { cx: width as i32, cy: height as i32 };
            let source = POINT::default();
            // SAFETY: all pointers refer to locals that outlive the call.
            unsafe {
                let _ = ClientToScreen(parent, &mut origin);
                let _ = UpdateLayeredWindow(
                    self.hwnd,
                    None,
                    Some(&origin),
                    Some(&size),
                    Some(self.dc),
                    Some(&source),
                    COLORREF(0),
                    Some(&blend),
                    ULW_ALPHA,
                );
            }
        }
    }

    impl Drop for Surface {
        fn drop(&mut self) {
            self.release();
            // SAFETY: the window and DC were created by `new`. If the owner was
            // destroyed first the window is already gone and this just fails.
            unsafe {
                let _ = DestroyWindow(self.hwnd);
                let _ = DeleteDC(self.dc);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flake_count_is_bounded_and_flakes_stay_on_screen() {
        let mut field = Field { flakes: Vec::new(), seed: 7 };
        let config = SnowConfig { intensity: 2, wind: 2, ..Default::default() };
        for _ in 0..500 {
            field.step(&config, 8000.0, 4000.0, 0.1);
        }
        assert_eq!(field.flakes.len(), 350);
        assert!(field.flakes.iter().all(|f| (0.0..8000.0).contains(&f.x) && f.y <= 4008.0));
    }
}
