//! Kikya Browser setup stub: embeds the browser exe, installs per-user
//! to %LOCALAPPDATA%\Programs\KikyaBrowser, creates shortcuts + an
//! uninstall registry entry, and copies itself there as uninstall.exe.
//! Running as uninstall.exe (or with --uninstall) removes everything.
//! --silent suppresses dialogs (used by the in-app updater), --no-launch
//! skips starting the browser afterwards.
#![windows_subsystem = "windows"]

use std::ffi::c_void;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

const APP_EXE: &str = "kikya-browser.exe";
const UNINSTALLER: &str = "uninstall.exe";
const VERSION: &str = env!("CARGO_PKG_VERSION");
const APP_NAME: &str = "Kikya Browser";
const UNINSTALL_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\KikyaBrowser";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

// Browser binary embedded at compile time. Build the browser first:
//   cargo build --release            (project root)
//   cargo build --release --manifest-path installer/Cargo.toml
const EMBEDDED: &[u8] = include_bytes!("../../target/release/chromium-rust.exe");

fn install_dir() -> PathBuf {
    let base = std::env::var("LOCALAPPDATA").unwrap_or_else(|_| ".".into());
    PathBuf::from(base).join("Programs").join("KikyaBrowser")
}

#[link(name = "user32")]
extern "system" {
    fn MessageBoxW(hwnd: *const c_void, text: *const u16, caption: *const u16, utype: u32) -> i32;
}

fn msg(title: &str, text: &str) {
    let t: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let c: Vec<u16> = title
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        MessageBoxW(std::ptr::null(), t.as_ptr(), c.as_ptr(), 0x40);
    }
}

fn hidden(program: &str, args: &[&str]) -> Command {
    let mut cmd = Command::new(program);
    cmd.args(args).creation_flags(CREATE_NO_WINDOW);
    cmd
}

fn kill_browser() {
    let _ = hidden("taskkill", &["/IM", APP_EXE, "/F"]).status();
    // Give WebView2 time to release the profile environment lock,
    // otherwise the next launch can fail to create its webview.
    std::thread::sleep(Duration::from_millis(1500));
}

fn browser_running() -> bool {
    let out = hidden("tasklist", &["/FI", &format!("IMAGENAME eq {APP_EXE}")])
        .output();
    out.map(|o| {
        String::from_utf8_lossy(&o.stdout)
            .to_lowercase()
            .contains(APP_EXE)
    })
    .unwrap_or(false)
}

fn launch_browser(dir: &Path, target: &Path) {
    let spawn = |dir: &Path, target: &Path| {
        let _ = Command::new(target)
            .current_dir(dir)
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
    };
    spawn(dir, target);
    std::thread::sleep(Duration::from_secs(2));
    // If the first launch died instantly (e.g. profile lock race),
    // retry once now that the lock has had time to clear.
    if !browser_running() {
        spawn(dir, target);
    }
}

fn write_with_retries(path: &Path, bytes: &[u8]) -> bool {
    for _ in 0..20 {
        if std::fs::write(path, bytes).is_ok() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    false
}

fn ps_single_quote(s: &str) -> String {
    s.replace('\'', "''")
}

/// Desktop + Start Menu shortcuts via WScript.Shell (hidden PowerShell).
fn create_shortcuts(dir: &Path, target: &Path) {
    let dir_s = ps_single_quote(&dir.to_string_lossy());
    let target_s = ps_single_quote(&target.to_string_lossy());
    let script = format!(
        "$ErrorActionPreference='SilentlyContinue'; \
         $s=New-Object -ComObject WScript.Shell; \
         $folders=@([Environment]::GetFolderPath('Desktop'), \
                    (Join-Path ([Environment]::GetFolderPath('Programs')) 'Kikya Browser.lnk')); \
         $paths=@((Join-Path $folders[0] 'Kikya Browser.lnk'), $folders[1]); \
         foreach($p in $paths){{ \
           $l=$s.CreateShortcut($p); \
           $l.TargetPath='{target}'; \
           $l.WorkingDirectory='{dir}'; \
           $l.IconLocation='{target},0'; \
           $l.Save() \
         }}",
        target = target_s,
        dir = dir_s
    );
    let _ = hidden(
        "powershell",
        &[
            "-NoProfile",
            "-WindowStyle",
            "Hidden",
            "-NonInteractive",
            "-Command",
            &script,
        ],
    )
    .status();
}

fn remove_shortcuts() {
    let desktop = std::env::var("USERPROFILE")
        .map(|u| PathBuf::from(u).join("Desktop").join("Kikya Browser.lnk"));
    let start_menu = std::env::var("APPDATA").map(|a| {
        PathBuf::from(a)
            .join(r"Microsoft\Windows\Start Menu\Programs")
            .join("Kikya Browser.lnk")
    });
    if let Ok(p) = desktop {
        let _ = std::fs::remove_file(p);
    }
    if let Ok(p) = start_menu {
        let _ = std::fs::remove_file(p);
    }
}

fn reg_add(value: &str, kind: &str, data: &str) {
    let _ = hidden(
        "reg",
        &[
            "add",
            UNINSTALL_KEY,
            "/v",
            value,
            "/t",
            kind,
            "/d",
            data,
            "/f",
        ],
    )
    .status();
}

fn register_uninstall(dir: &Path, target: &Path) {
    let uninstaller = dir.join(UNINSTALLER);
    reg_add("DisplayName", "REG_SZ", APP_NAME);
    reg_add("DisplayVersion", "REG_SZ", VERSION);
    reg_add("Publisher", "REG_SZ", APP_NAME);
    reg_add("DisplayIcon", "REG_SZ", &target.to_string_lossy());
    reg_add(
        "UninstallString",
        "REG_SZ",
        &format!("\"{}\"", uninstaller.to_string_lossy()),
    );
    reg_add("NoModify", "REG_DWORD", "1");
    reg_add("NoRepair", "REG_DWORD", "1");
}

fn unregister() {
    let _ = hidden("reg", &["delete", UNINSTALL_KEY, "/f"]).status();
}

fn do_uninstall(dir: &Path, silent: bool) {
    kill_browser();
    remove_shortcuts();
    unregister();
    // Give the killed browser a moment to release its file locks.
    std::thread::sleep(Duration::from_millis(800));
    let _ = std::fs::remove_file(dir.join(APP_EXE));
    // Delete everything except ourselves; the --cleanup helper below
    // removes the folder once this process has exited.
    if let Ok(entries) = std::fs::read_dir(dir) {
        let me = std::env::current_exe().ok();
        for entry in entries.flatten() {
            let p = entry.path();
            if Some(&p) != me.as_ref() {
                let _ = std::fs::remove_file(&p);
            }
        }
    }
    // Delayed cleanup: spawn a temp copy of ourselves (--cleanup mode)
    // that removes the install folder after this process has exited.
    if let Ok(me) = std::env::current_exe() {
        let helper = std::env::temp_dir().join("kikya-cleanup.exe");
        if std::fs::copy(&me, &helper).is_ok() {
            let _ = hidden(
                helper.to_string_lossy().as_ref(),
                &["--cleanup", &dir.to_string_lossy()],
            )
            .spawn();
        }
    }
    if !silent {
        msg(APP_NAME, "Kikya Browser has been uninstalled.");
    }
}

fn do_install(dir: &Path, silent: bool, no_launch: bool) -> bool {
    kill_browser();
    if std::fs::create_dir_all(dir).is_err() {
        return false;
    }
    let target = dir.join(APP_EXE);
    if !write_with_retries(&target, EMBEDDED) {
        return false;
    }
    // Copy this stub next to the app as uninstall.exe (skip when the
    // stub already runs from the install dir).
    let uninstaller = dir.join(UNINSTALLER);
    if let Ok(me) = std::env::current_exe() {
        if me != uninstaller {
            if let Ok(bytes) = std::fs::read(&me) {
                let _ = write_with_retries(&uninstaller, &bytes);
            }
        }
    }
    create_shortcuts(dir, &target);
    register_uninstall(dir, &target);
    if !silent {
        msg(
            APP_NAME,
            &format!("{APP_NAME} {VERSION} has been installed."),
        );
    }
    if !no_launch {
        launch_browser(dir, &target);
    }
    true
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    // Delayed-cleanup helper spawned by do_uninstall(): wait for the
    // uninstaller process to exit, remove the install folder, then
    // delete this temp copy of ourselves.
    if args.get(1).map(|s| s.as_str()) == Some("--cleanup") {
        std::thread::sleep(Duration::from_secs(2));
        if let Some(target) = args.get(2) {
            let _ = std::fs::remove_dir_all(target);
        }
        if let Ok(me) = std::env::current_exe() {
            // A running exe cannot be deleted directly: rename it out
            // of the way, and let a detached PowerShell sleeper remove
            // it once this process has exited.
            let renamed = me.with_extension("del");
            let _ = std::fs::rename(&me, &renamed);
            let victim = if renamed.exists() { &renamed } else { &me };
            let script = format!(
                "Start-Sleep -Seconds 2; Remove-Item -Force -LiteralPath '{}' -ErrorAction SilentlyContinue",
                ps_single_quote(&victim.to_string_lossy())
            );
            let _ = hidden(
                "powershell",
                &[
                    "-NoProfile",
                    "-WindowStyle",
                    "Hidden",
                    "-NonInteractive",
                    "-Command",
                    &script,
                ],
            )
            .spawn();
            let _ = std::fs::remove_file(victim);
        }
        return;
    }
    let has = |flag: &str| args.iter().any(|a| a == flag);
    let silent = has("--silent");
    let no_launch = has("--no-launch");
    let exe_name = std::env::current_exe()
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_lowercase()))
        .unwrap_or_default();
    let uninstall_mode = has("--uninstall") || exe_name.contains("uninstall");

    let dir = install_dir();
    if uninstall_mode {
        do_uninstall(&dir, silent);
        return;
    }
    if !do_install(&dir, silent, no_launch) && !silent {
        msg(APP_NAME, "Installation failed. Please try again.");
    }
}
