//! Platform window dressing + (Linux) RGBA chrome container — extracted
//! from main.rs in 0.7.0.

use winit::window::Window;

#[cfg(windows)]
use crate::FRAME_INSET;
#[cfg(target_os = "linux")]
use wry::{WebView, WebViewBuilder, WebViewBuilderExtUnix, WebViewExtUnix};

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
    fn DeleteObject(h: *mut std::ffi::c_void) -> i32;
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
    pub(crate) fn SetWindowPos(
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

/// Linux/X11 only: build the chrome WebView into our own depth-32 RGBA X11
/// container (the role wry's `build_as_child` plays with a depth-24
/// `XCreateSimpleWindow`). With an alpha visual the expanded popup area of
/// the chrome viewport composites transparently over the page — same result
/// as WebView2 transparency on Windows — instead of an opaque black slab.
/// Falls back to `build_as_child` when X11/RGBA visuals are unavailable.
#[cfg(target_os = "linux")]
pub(crate) fn build_chrome_rgba_x11(
    builder: WebViewBuilder<'_>,
    window: &Window,
    size: (u32, u32),
    chrome_h: u32,
) -> Result<WebView, wry::Error> {
    use gtk::glib::translate::FromGlibPtrFull;
    use gtk::gdk::prelude::*;
    use gtk::prelude::*;
    use std::os::raw::{c_int, c_ulong, c_void};
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};

    type XWindow = c_ulong;

    #[repr(C)]
    struct XSetWindowAttributes {
        background_pixmap: c_ulong,
        background_pixel: c_ulong,
        border_pixmap: c_ulong,
        border_pixel: c_ulong,
        bit_gravity: c_int,
        win_gravity: c_int,
        backing_store: c_int,
        backing_planes: c_ulong,
        backing_pixel: c_ulong,
        override_redirect: i32,
        save_under: i32,
        event_mask: i64,
        do_not_propagate_mask: i64,
        colormap: c_ulong,
        cursor: c_ulong,
    }

    #[link(name = "X11")]
    unsafe extern "C" {
        fn XDefaultRootWindow(display: *mut c_void) -> XWindow;
        fn XDestroyWindow(display: *mut c_void, window: XWindow) -> c_int;
        fn XFreeColormap(display: *mut c_void, colormap: c_ulong) -> c_int;
        fn XCreateColormap(
            display: *mut c_void,
            root: XWindow,
            visual: *mut c_void,
            alloc: c_int,
        ) -> c_ulong;
        fn XCreateWindow(
            display: *mut c_void,
            parent: XWindow,
            x: c_int,
            y: c_int,
            width: c_ulong,
            height: c_ulong,
            border_width: c_ulong,
            depth: c_int,
            class: c_ulong,
            visual: *mut c_void,
            valuemask: c_ulong,
            attributes: *const XSetWindowAttributes,
        ) -> XWindow;
        fn XMapWindow(display: *mut c_void, window: XWindow) -> c_int;
    }
    unsafe extern "C" {
        fn gdk_x11_display_get_xdisplay(display: *mut c_void) -> *mut c_void;
        fn gdk_x11_visual_get_xvisual(visual: *mut c_void) -> *mut c_void;
        fn gdk_x11_window_foreign_new_for_display(
            display: *mut c_void,
            window: XWindow,
        ) -> *mut c_void;
    }

    let fallback = |b: WebViewBuilder<'_>| b.build_as_child(window);

    let parent = match window.window_handle().map(|h| h.as_raw()) {
        Ok(RawWindowHandle::Xlib(h)) => h.window,
        _ => return fallback(builder),
    };
    let Some(display) = gtk::gdk::Display::default() else {
        return fallback(builder);
    };
    let screen = display.default_screen();
    let Some(rgba) = screen.rgba_visual() else {
        return fallback(builder);
    };
    let xdisplay = unsafe { gdk_x11_display_get_xdisplay(display.as_ptr() as *mut c_void) };
    let xvisual = unsafe { gdk_x11_visual_get_xvisual(rgba.as_ptr() as *mut c_void) };
    if xdisplay.is_null() || xvisual.is_null() {
        return fallback(builder);
    }
    let sf = window.scale_factor().max(0.1);
    let phys_w = (size.0 as f64 * sf).round().max(1.0) as c_ulong;
    let phys_h = (chrome_h as f64 * sf).round().max(1.0) as c_ulong;

    let (xwindow, colormap, raw_display) = unsafe {
        let root = XDefaultRootWindow(xdisplay);
        let colormap = XCreateColormap(xdisplay, root, xvisual, 0 /* AllocNone */);
        if colormap == 0 {
            return fallback(builder);
        }
        let mut attrs: XSetWindowAttributes = std::mem::zeroed();
        attrs.colormap = colormap;
        attrs.background_pixel = 0;
        let win = XCreateWindow(
            xdisplay,
            parent,
            0,
            0,
            phys_w,
            phys_h,
            0,
            32,
            1, /* InputOutput */
            xvisual,
            // A depth differing from the parent's also needs a border pixel,
            // otherwise the server answers BadMatch.
            0x200A, /* CWBackPixel | CWBorderPixel | CWColormap */
            &attrs,
        );
        if win == 0 {
            XFreeColormap(xdisplay, colormap);
            return fallback(builder);
        }
        (win, colormap, display.as_ptr())
    };
    unsafe {
        XMapWindow(xdisplay, xwindow);
    }

    // Wrap the X window in a pseudo GtkWindow + Box exactly like wry's
    // `create_gtk_window` does for its own container.
    let foreign = unsafe {
        gdk_x11_window_foreign_new_for_display(raw_display as *mut c_void, xwindow)
    };
    if foreign.is_null() {
        unsafe {
            XDestroyWindow(xdisplay, xwindow);
            XFreeColormap(xdisplay, colormap);
        }
        return fallback(builder);
    }
    let gdk_window = unsafe {
        gtk::gdk::Window::from_glib_full(foreign as *mut gtk::gdk::ffi::GdkWindow)
    };
    let gtk_window = gtk::Window::new(gtk::WindowType::Toplevel);
    let vbox = gtk::Box::new(gtk::Orientation::Vertical, 0);
    gtk_window.add(&vbox);
    // The toplevel itself must never paint an opaque theme background into
    // the container surface (would block the page show-through).
    gtk_window.set_app_paintable(true);
    let gw_clone = gdk_window.clone();
    gtk_window.connect_realize(move |w| {
        w.set_window(gw_clone.clone());
        w.set_has_window(true);
    });
    gtk_window.realize();

    // RGBA visual for the box subtree so the WebKit widget's own window is
    // depth-32 too (children inherit the parent visual at realize time).
    vbox.set_visual(Some(&rgba));

    let webview = match builder.build_gtk(&vbox) {
        Ok(w) => w,
        Err(e) => {
            unsafe {
                XDestroyWindow(xdisplay, xwindow);
                XFreeColormap(xdisplay, colormap);
            }
            return Err(e);
        }
    };
    // build_gtk returns the webview unrealized; force the RGBA visual on the
    // widget itself as well before first realize.
    {
        use wry::WebViewExtUnix;
        webview.webview().set_visual(Some(&rgba));
        webview.webview().set_hexpand(true);
        webview.webview().set_vexpand(true);
    }

    // Initial geometry (apply_layout keeps it in sync afterwards).
    let (lw, lh) = ((size.0 as f64).max(1.0) as i32, chrome_h as i32);
    if let Some(gw) = gtk_window.window() {
        gw.resize(lw, lh);
    }
    gtk_window.size_allocate(&gtk::Allocation::new(0, 0, lw, lh));
    gtk_window.show_all();

    let container_depth = gtk_window
        .window()
        .map(|w| w.visual().depth())
        .unwrap_or(-1);
    let webview_depth = webview
        .webview()
        .window()
        .map(|w| w.visual().depth())
        .unwrap_or(-1);
    eprintln!(
        "[kikya] chrome RGBA container: depth={container_depth} webview={webview_depth}"
    );

    Ok(webview)
}

pub(crate) fn apply_rounded_corners(window: &Window, radius: u32) {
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
    let _ = (window, radius);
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
/// never show black. Parses `#rrggbb` → COLORREF (0x00BBGGRR). The previous
/// class brush is deleted when the theme changes (tracked per HWND).
pub(crate) fn apply_frame_brush(window: &Window, surface_hex: &str) {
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
            use std::collections::HashMap;
            use std::sync::{Mutex, OnceLock};
            static BRUSHES: OnceLock<Mutex<HashMap<isize, isize>>> = OnceLock::new();
            let mut map = BRUSHES
                .get_or_init(|| Mutex::new(HashMap::new()))
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let key = hwnd as isize;
            if let Some(old) = map.insert(key, brush as isize) {
                // Only delete brushes we created ourselves.
                DeleteObject(old as *mut c_void);
            }
        }
    }
    #[cfg(not(windows))]
    let _ = (window, surface_hex);
}

pub(crate) fn apply_window_acrylic(window: &Window, surface_hex: &str) {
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
    let _ = (window, surface_hex);
}

// Start native modal resize from a chrome edge handle (Win32 classic:
// ReleaseCapture + WM_SYSCOMMAND/SC_SIZE|HTxxx). winit 0.30 has no
// start_resize_drag, so chrome fallback handles go through here.
pub(crate) fn start_native_resize(window: &Window, dir: &str) {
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
            && let RawWindowHandle::Win32(win32) = handle.as_raw()
        {
            let hwnd = win32.hwnd.get() as *mut c_void;
            ReleaseCapture();
            // WM_SYSCOMMAND=0x0112, SC_SIZE=0xF000
            SendMessageW(hwnd, 0x0112, 0xF000 | ht, 0);
        }
    }
    #[cfg(not(windows))]
    let _ = (window, dir);
}

pub(crate) fn window_icon() -> Option<winit::window::Icon> {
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
