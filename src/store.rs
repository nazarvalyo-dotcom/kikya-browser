//! Chrome Web Store: download a CRX3 package from Google's update server,
//! check its signature against the extension id, unpack it for WebView2, and
//! keep it up to date.

use crate::app::{esc, ipc_attr};
use crate::{App, AppEvent};
use ring::signature::{
    ECDSA_P256_SHA256_ASN1, RSA_PKCS1_2048_8192_SHA256, UnparsedPublicKey, VerificationAlgorithm,
};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub(crate) const HOME: &str = "https://chromewebstore.google.com/";
const UPDATE: &str = "https://clients2.google.com/service/update2/crx";
const MAX_CRX: u64 = 100 * 1024 * 1024;
const MAX_UNPACKED: u64 = 400 * 1024 * 1024;

/// An extension downloaded and verified, waiting for the user's consent.
#[derive(Debug, Clone)]
pub(crate) struct Prepared {
    pub(crate) id: String,
    name: String,
    version: String,
    permissions: BTreeSet<String>,
    has_button: bool,
}

#[derive(Debug)]
pub(crate) enum Reply {
    Prepared(Result<Prepared, String>),
    Updates(Vec<String>),
}

#[derive(Default)]
pub(crate) struct Store {
    pending: Option<Prepared>,
    busy: bool,
    status: String,
    /// Window that asked for the pending extension.
    window: u64,
}

pub(crate) fn is_id(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| (b'a'..=b'p').contains(&b))
}

/// The extension id when `url` is a store page of one extension.
pub(crate) fn id_from_url(url: &str) -> Option<String> {
    let rest = url
        .strip_prefix(HOME)
        .or_else(|| url.strip_prefix("https://chrome.google.com/webstore/"))?;
    let path = rest.split(['?', '#']).next()?;
    let mut parts = path.split('/');
    parts.find(|p| *p == "detail")?;
    parts.find(|p| is_id(p)).map(str::to_string)
}

fn base64(data: &[u8]) -> String {
    const ABC: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let mut b = [0u8; 3];
        b[..chunk.len()].copy_from_slice(chunk);
        let n = u32::from_be_bytes([0, b[0], b[1], b[2]]);
        for i in 0..4 {
            out.push(if i <= chunk.len() {
                ABC[(n >> (18 - 6 * i)) as usize & 63] as char
            } else {
                '='
            });
        }
    }
    out
}

// ---------- CRX3 ----------

fn varint(data: &mut &[u8]) -> Option<u64> {
    let mut n = 0;
    for shift in (0..64).step_by(7) {
        let (first, rest) = data.split_first()?;
        *data = rest;
        n |= u64::from(first & 0x7f) << shift;
        if first & 0x80 == 0 {
            return Some(n);
        }
    }
    None
}

/// Length-delimited fields of a protobuf message; the only kind CRX3 uses.
fn fields(mut data: &[u8]) -> Option<Vec<(u64, &[u8])>> {
    let mut out = Vec::new();
    while !data.is_empty() {
        let tag = varint(&mut data)?;
        if tag & 7 != 2 {
            return None;
        }
        let len = usize::try_from(varint(&mut data)?).ok()?;
        let (value, rest) = data.split_at_checked(len)?;
        out.push((tag >> 3, value));
        data = rest;
    }
    Some(out)
}

/// Content of the DER element with `tag` at the start of `data`, and the rest.
fn der(data: &[u8], tag: u8) -> Option<(&[u8], &[u8])> {
    let (&first, rest) = data.split_first()?;
    let (&len, mut rest) = rest.split_first()?;
    let mut size = usize::from(len);
    if len & 0x80 != 0 {
        let (bytes, tail) = rest.split_at_checked(usize::from(len & 0x7f))?;
        if bytes.len() > 4 {
            return None;
        }
        size = bytes.iter().fold(0, |n, b| (n << 8) | usize::from(*b));
        rest = tail;
    }
    (first == tag).then_some(())?;
    rest.split_at_checked(size)
}

/// `ring` wants the key inside a SubjectPublicKeyInfo, not the wrapper.
fn raw_key(spki: &[u8]) -> Option<&[u8]> {
    let (body, _) = der(spki, 0x30)?;
    let (_algorithm, rest) = der(body, 0x30)?;
    let (bits, _) = der(rest, 0x03)?;
    bits.strip_prefix(&[0])
}

fn id_of(key: &[u8]) -> String {
    ring::digest::digest(&ring::digest::SHA256, key).as_ref()[..16]
        .iter()
        .flat_map(|b| [b >> 4, b & 15])
        .map(|n| char::from(b'a' + n))
        .collect()
}

/// Returns the zip inside `crx` and the publisher's public key, provided the
/// package is signed by the key that extension `id` is derived from.
fn verify<'a>(crx: &'a [u8], id: &str) -> Result<(&'a [u8], Vec<u8>), String> {
    let bad = || "The package is damaged or not a CRX3 file".to_string();
    let rest = crx.strip_prefix(b"Cr24\x03\0\0\0").ok_or_else(bad)?;
    let (len, rest) = rest.split_first_chunk::<4>().ok_or_else(bad)?;
    let (header, zip) = rest
        .split_at_checked(u32::from_le_bytes(*len) as usize)
        .ok_or_else(bad)?;
    let header = fields(header).ok_or_else(bad)?;
    let signed = header.iter().find(|f| f.0 == 10000).ok_or_else(bad)?.1;
    let mut message = b"CRX3 SignedData\0".to_vec();
    message.extend((signed.len() as u32).to_le_bytes());
    message.extend(signed);
    message.extend(zip);
    for (number, proof) in &header {
        let algorithm: &dyn VerificationAlgorithm = match number {
            2 => &RSA_PKCS1_2048_8192_SHA256,
            3 => &ECDSA_P256_SHA256_ASN1,
            _ => continue,
        };
        let proof = fields(proof).ok_or_else(bad)?;
        let part = |n| proof.iter().find(|f| f.0 == n).map(|f| f.1);
        let (Some(key), Some(signature)) = (part(1), part(2)) else {
            continue;
        };
        if id_of(key) != id {
            continue;
        }
        let public = UnparsedPublicKey::new(algorithm, raw_key(key).ok_or_else(bad)?);
        public
            .verify(&message, signature)
            .map_err(|_| "The package signature is invalid".to_string())?;
        return Ok((zip, key.to_vec()));
    }
    Err("The package is not signed by this extension's publisher".into())
}

// ---------- Unpacking ----------

fn manifest(dir: &Path) -> Option<Value> {
    let text = std::fs::read_to_string(dir.join("manifest.json")).ok()?;
    serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()
}

/// Resolves a `__MSG_key__` manifest string from the default locale.
pub(crate) fn localized(dir: &Path, manifest: &Value, text: &str) -> String {
    let resolve = || {
        let key = text.strip_prefix("__MSG_")?.strip_suffix("__")?;
        let locale = manifest["default_locale"].as_str()?;
        if !locale.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
            return None;
        }
        let path = dir.join("_locales").join(locale).join("messages.json");
        let file = std::fs::read_to_string(path).ok()?;
        let messages: Value = serde_json::from_str(file.trim_start_matches('\u{feff}')).ok()?;
        let (_, entry) = messages
            .as_object()?
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))?;
        entry["message"].as_str().map(str::to_string)
    };
    resolve().unwrap_or_else(|| text.to_string())
}

/// Everything the extension asks to do, including the sites it runs on.
fn permissions(manifest: &Value) -> BTreeSet<String> {
    let strings = |v: &Value| -> Vec<String> {
        v.as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect()
    };
    let mut all: BTreeSet<String> = strings(&manifest["permissions"]).into_iter().collect();
    all.extend(strings(&manifest["host_permissions"]));
    for script in manifest["content_scripts"].as_array().into_iter().flatten() {
        all.extend(strings(&script["matches"]));
    }
    all
}

fn unpack(zip: &[u8], key: &[u8], into: &Path) -> Result<(), String> {
    let fail = |e: &dyn std::fmt::Display| format!("Cannot unpack the extension: {e}");
    let mut archive = zip::ZipArchive::new(Cursor::new(zip)).map_err(|e| fail(&e))?;
    if archive.len() > 20_000 {
        return Err("The extension has too many files".into());
    }
    let _ = std::fs::remove_dir_all(into);
    std::fs::create_dir_all(into).map_err(|e| fail(&e))?;
    let mut left = MAX_UNPACKED;
    for i in 0..archive.len() {
        let file = archive.by_index(i).map_err(|e| fail(&e))?;
        let name = file
            .enclosed_name()
            .ok_or_else(|| "The package contains an unsafe path".to_string())?;
        // Store bookkeeping that the engine refuses in unpacked extensions.
        if name.starts_with("_metadata") {
            continue;
        }
        let path = into.join(name);
        if file.is_dir() {
            std::fs::create_dir_all(&path).map_err(|e| fail(&e))?;
            continue;
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| fail(&e))?;
        }
        let mut out = std::fs::File::create(&path).map_err(|e| fail(&e))?;
        let written = std::io::copy(&mut file.take(left + 1), &mut out).map_err(|e| fail(&e))?;
        left = left
            .checked_sub(written)
            .ok_or_else(|| "The extension is too large".to_string())?;
    }
    // With the publisher's key the engine gives it the same id as in Chrome.
    let mut m = manifest(into).ok_or("The package has no readable manifest.json")?;
    m["key"] = json!(base64(key));
    std::fs::write(into.join("manifest.json"), m.to_string()).map_err(|e| fail(&e))
}

// ---------- Network ----------

fn get(url: &str) -> Result<Vec<u8>, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(120)))
        .https_only(true)
        .build()
        .into();
    let mut response = agent
        .get(url)
        .call()
        .map_err(|e| format!("Cannot download from the store: {e}"))?;
    response
        .body_mut()
        .with_config()
        .limit(MAX_CRX)
        .read_to_vec()
        .map_err(|e| format!("Cannot download from the store: {e}"))
}

fn engine_version() -> String {
    wry::webview_version().unwrap_or_else(|_| "140.0.0.0".into())
}

/// Downloads and verifies `id` and unpacks it into `folder/id`.
pub(crate) fn prepare(id: &str, folder: &Path) -> Result<Prepared, String> {
    if !is_id(id) {
        return Err("Not an extension id".into());
    }
    let url = format!(
        "{UPDATE}?response=redirect&prodversion={}&acceptformat=crx3&x=id%3D{id}%26uc",
        engine_version()
    );
    let crx = get(&url)?;
    if crx.is_empty() {
        return Err("The store has no package of this extension for this engine".into());
    }
    let (zip, key) = verify(&crx, id)?;
    let dir = folder.join(id);
    unpack(zip, &key, &dir)?;
    let m = manifest(&dir).ok_or("The package has no readable manifest.json")?;
    let name = localized(&dir, &m, m["name"].as_str().unwrap_or(id));
    Ok(Prepared {
        id: id.to_string(),
        name,
        version: m["version"].as_str().unwrap_or("").to_string(),
        permissions: permissions(&m),
        has_button: m["action"].is_object() || m["browser_action"].is_object(),
    })
}

fn newer(a: &str, b: &str) -> bool {
    let parts = |v: &str| -> Vec<u64> { v.split('.').map(|p| p.parse().unwrap_or(0)).collect() };
    parts(a) > parts(b)
}

fn latest_version(id: &str, current: &str) -> Option<String> {
    let url = format!(
        "{UPDATE}?response=updatecheck&prodversion={}&acceptformat=crx3&x=id%3D{id}%26v%3D{current}%26uc",
        engine_version()
    );
    let xml = String::from_utf8(get(&url).ok()?).ok()?;
    let check = xml.split("<updatecheck").nth(1)?.split('>').next()?;
    let version = check.split(" version=\"").nth(1)?.split('"').next()?;
    Some(version.to_string())
}

/// Store extensions of the profile: folder named by id, manifest with a key.
fn installed(profile: &Path) -> Vec<(PathBuf, String)> {
    ["extensions", "extensions-disabled"]
        .iter()
        .flat_map(|sub| std::fs::read_dir(profile.join(sub)).into_iter().flatten())
        .flatten()
        .filter_map(|e| {
            let id = e.file_name().into_string().ok()?;
            (is_id(&id) && manifest(&e.path())?["key"].is_string()).then_some((e.path(), id))
        })
        .collect()
}

/// Downloads newer versions into `extensions-updates`. One that asks for more
/// than before is not taken without the user.
fn fetch_updates(profile: &Path) -> Vec<String> {
    let mut notes = Vec::new();
    for (dir, id) in installed(profile) {
        let Some(old) = manifest(&dir) else { continue };
        let current = old["version"].as_str().unwrap_or("0");
        if !latest_version(&id, current).is_some_and(|v| newer(&v, current)) {
            continue;
        }
        let staging = profile.join("extensions-updates");
        match prepare(&id, &staging) {
            Ok(p) if p.permissions.is_subset(&permissions(&old)) => {
                notes.push(format!("{} {} will be applied on restart.", p.name, p.version));
            }
            Ok(p) => {
                let _ = std::fs::remove_dir_all(staging.join(&id));
                notes.push(format!(
                    "{} {} asks for new permissions: reinstall it from the store to accept.",
                    p.name, p.version
                ));
            }
            Err(e) => notes.push(format!("Update of {id} failed: {e}")),
        }
    }
    notes
}

/// Swaps folders: the old version stays if the new one cannot take its place.
fn replace(new: &Path, target: &Path) -> std::io::Result<()> {
    let old = new.with_extension("old");
    if target.exists() {
        std::fs::rename(target, &old)?;
    }
    if let Err(e) = std::fs::rename(new, target) {
        let _ = std::fs::rename(&old, target);
        return Err(e);
    }
    let _ = std::fs::remove_dir_all(old);
    Ok(())
}

/// Must run before the engine loads the extensions.
pub(crate) fn apply_updates(profile: &Path) {
    for (dir, id) in installed(profile) {
        let new = profile.join("extensions-updates").join(&id);
        if new.exists() {
            let _ = replace(&new, &dir);
        }
    }
    let _ = std::fs::remove_dir_all(profile.join("extensions-pending"));
}

// ---------- Browser side ----------

impl App {
    fn store_work(&mut self, work: impl FnOnce() -> Reply + Send + 'static) {
        self.store.busy = true;
        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
            let _ = proxy.send_event(AppEvent::Store(Box::new(work())));
        });
    }

    pub(crate) fn check_extension_updates(&mut self) {
        if !cfg!(windows) || self.store.busy || installed(&self.profile).is_empty() {
            return;
        }
        let profile = self.profile.clone();
        self.store_work(move || Reply::Updates(fetch_updates(&profile)));
    }

    /// The "Install in Kikya" button of the store page in `tab`.
    pub(crate) fn store_install(&mut self, wid: u64, tab: u64) {
        let url = self.windows.iter().find(|w| w.id == wid).and_then(|w| {
            w.tabs.iter().find(|t| t.id == tab).map(|t| t.url.clone())
        });
        let Some(id) = url.as_deref().and_then(id_from_url) else {
            return;
        };
        if self.store.busy {
            return;
        }
        let pending = self.profile.join("extensions-pending");
        self.store.window = wid;
        self.store.status = "Downloading and checking the signature…".into();
        self.notice = self.store.status.clone();
        self.store_work(move || Reply::Prepared(prepare(&id, &pending)));
        self.push_state_all();
    }

    pub(crate) fn store_action(&mut self, v: &Value) {
        match v["type"].as_str().unwrap_or("") {
            "store_confirm" => {
                if let Some(p) = self.store.pending.take() {
                    let new = self.profile.join("extensions-pending").join(&p.id);
                    let root = crate::extensions::ensure_dir(&self.profile);
                    let _ = std::fs::remove_dir_all(
                        self.profile.join("extensions-disabled").join(&p.id),
                    );
                    self.store.status = match replace(&new, &root.join(&p.id)) {
                        Ok(()) => format!("{} added. Restart the browser to start it.", p.name),
                        Err(e) => format!("Could not add the extension: {e}"),
                    };
                    self.extensions = crate::extensions::scan(&self.profile);
                }
            }
            "store_cancel" => {
                self.store.pending = None;
                self.store.status.clear();
                let _ = std::fs::remove_dir_all(self.profile.join("extensions-pending"));
            }
            "store_updates" => {
                self.store.status = "Checking for updates…".into();
                self.check_extension_updates();
            }
            _ => {}
        }
        self.push_state_all();
    }

    pub(crate) fn store_reply(&mut self, reply: Reply) {
        self.store.busy = false;
        match reply {
            Reply::Prepared(Ok(p)) => {
                self.store.status.clear();
                self.notice = format!("{}: confirm to add it.", p.name);
                self.store.pending = Some(p);
                // Show the permissions right where the user asked.
                let wid = self.store.window;
                self.with_win(wid, |app, w| {
                    w.panel_kind = Some("extensions".into());
                    w.popup_open = true;
                    w.last_state_json = None;
                    app.apply_layout(w);
                });
            }
            Reply::Prepared(Err(e)) => {
                self.notice = e.clone();
                self.store.status = e;
            }
            Reply::Updates(notes) => {
                self.store.status = if notes.is_empty() {
                    "Extensions are up to date.".into()
                } else {
                    notes.join(" ")
                };
            }
        }
        self.push_state_all();
    }

    pub(crate) fn render_store(&self) -> String {
        let button = |action: &str, label: &str| {
            format!(
                "<button class=\"tz-btn\" data-ipc=\"{}\">{label}</button>",
                ipc_attr(json!({"type": action}))
            )
        };
        let mut h = String::new();
        if !self.store.status.is_empty() {
            h.push_str(&format!("<div class=\"tz-hint\">{}</div>", esc(&self.store.status)));
        }
        if let Some(p) = &self.store.pending {
            let permissions = p.permissions.iter().cloned().collect::<Vec<_>>().join(", ");
            h.push_str(&format!(
                "<div class=\"label\">Add {} {}?</div><div class=\"tz-hint\">It asks for: {}</div>",
                esc(&p.name),
                esc(&p.version),
                esc(if permissions.is_empty() { "nothing" } else { &permissions }),
            ));
            if p.has_button {
                h.push_str("<div class=\"tz-hint\">Its toolbar button is not shown here; use Open in this list. Some Chrome features may not work.</div>");
            }
            h.push_str(&format!(
                "<div class=\"tz-row\">{}{}</div><div class=\"sep\"></div>",
                button("store_confirm", "Add extension"),
                button("store_cancel", "Cancel"),
            ));
        }
        h.push_str(&format!(
            "<div class=\"tz-row\"><button class=\"tz-btn primary\" data-ipc=\"{}\">Chrome Web Store</button>{}</div>",
            ipc_attr(json!({"type": "open_url", "url": HOME})),
            button("store_updates", "Check updates"),
        ));
        h
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const UBLOCK_LITE: &str = "ddkjiahejlhfcafbddmgiahcphecmpfh";

    #[test]
    fn only_store_detail_pages_offer_installation() {
        let url = format!("{HOME}detail/ublock-origin-lite/{UBLOCK_LITE}?hl=uk");
        assert_eq!(id_from_url(&url).as_deref(), Some(UBLOCK_LITE));
        assert_eq!(id_from_url(HOME), None);
        assert_eq!(id_from_url(&format!("https://evil.example/detail/x/{UBLOCK_LITE}")), None);
    }

    #[test]
    fn unsigned_or_truncated_packages_are_rejected() {
        for bad in [&b""[..], b"PK\x03\x04", b"Cr24\x03\0\0\0\xff\xff\xff\xff", b"Cr24\x03\0\0\0\0\0\0\0"] {
            assert!(verify(bad, UBLOCK_LITE).is_err());
        }
    }

    /// Needs the network: `cargo test store -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn real_store_packages_verify_and_unpack() {
        let dir = std::env::var_os("KIKYA_STORE_TEST_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| std::env::temp_dir().join("kikya-store-test"));
        for id in [UBLOCK_LITE, "eimadpbcbfnmbkopoojfekhnkhdbieeh"] {
            let p = prepare(id, &dir).unwrap();
            println!("{} {} {:?}", p.name, p.version, p.permissions);
            assert!(latest_version(id, "0.0").is_some_and(|v| v == p.version));
        }
        // A package is only accepted under its own id.
        let crx = get(&format!(
            "{UPDATE}?response=redirect&prodversion={}&acceptformat=crx3&x=id%3D{UBLOCK_LITE}%26uc",
            engine_version()
        ))
        .unwrap();
        assert!(verify(&crx, "eimadpbcbfnmbkopoojfekhnkhdbieeh").is_err());
        let mut tampered = crx.clone();
        *tampered.last_mut().unwrap() ^= 1;
        assert!(verify(&tampered, UBLOCK_LITE).is_err());
    }
}
