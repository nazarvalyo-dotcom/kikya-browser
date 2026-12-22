//! Kikya Account in the browser: the sign-in token, background requests, and
//! moving synced records in and out of the browser's own data.

use crate::storage::{Entry, Settings, load_json, save_json};
use crate::theme::Theme;
use crate::util::*;
use crate::app::{esc, ipc_attr};
use crate::{App, AppEvent};
use kikya_cloud::{BOOKMARK, Data, Device, HISTORY, Record, SETTING, State, TABS, id};
use serde_json::{Value, json};
use std::path::Path;
use std::time::{Duration, Instant};

const INTERVAL: Duration = Duration::from_secs(60);

pub(crate) struct Account {
    /// Empty `device_id` means signed out; `email` then names the account the
    /// profile's data belongs to.
    state: State,
    token: Option<String>,
    /// Next automatic sync.
    pub(crate) due: Option<Instant>,
    busy: bool,
    failures: u32,
    status: String,
    devices: Vec<Device>,
}

/// Carries a sign-in token, so `Debug` must not print the contents.
impl std::fmt::Debug for Reply {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Reply")
    }
}

pub(crate) enum Reply {
    SignedIn(Result<(State, String), String>),
    Synced {
        sent: Data,
        result: Result<(State, Vec<Record>), String>,
    },
    Devices(Result<Vec<Device>, String>),
    /// Password change, sign-out or account removal.
    Done {
        signed_out: bool,
        forget: bool,
        result: Result<(), String>,
    },
}

impl Account {
    pub(crate) fn load(profile: &Path) -> Self {
        let mut state: State = load_json(&profile.join("account.json"));
        // A data file that is gone was damaged or removed by hand. Restore
        // from the server rather than report every entry as deleted.
        if !profile.join("bookmarks.json").exists() || !profile.join("history.json").exists() {
            state.cursor = 0;
            state.shadow.clear();
        }
        let token = (!state.device_id.is_empty())
            .then(|| token::load(&profile.join("account.token")))
            .flatten();
        Account {
            due: token.as_ref().map(|_| Instant::now() + Duration::from_secs(3)),
            state,
            token,
            busy: false,
            failures: 0,
            status: String::new(),
            devices: Vec::new(),
        }
    }
}

impl App {
    fn request(&mut self, work: impl FnOnce() -> Reply + Send + 'static) {
        self.account.busy = true;
        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
            let _ = proxy.send_event(AppEvent::Cloud(Box::new(work())));
        });
    }

    /// What this profile currently holds, in the form that is synced.
    fn cloud_data(&self) -> Data {
        let mut data = Data::new();
        for (kind, list) in [(BOOKMARK, &self.bookmarks), (HISTORY, &self.history)] {
            for e in list.iter().filter(|e| is_http_url(&e.url)) {
                data.insert(id(kind, &e.url), json!(e.title));
            }
        }
        data.insert(id(SETTING, "lang"), json!(self.lang));
        // As a string: floats must compare equal after a round trip.
        if let Ok(theme) = serde_json::to_string(&self.theme) {
            data.insert(id(SETTING, "theme"), json!(theme));
        }
        for (host, zoom) in &self.zoom_levels {
            let zoom = (f64::from(*zoom) * 100.0).round() / 100.0;
            data.insert(id(SETTING, &format!("zoom:{host}")), json!(zoom));
        }
        let tabs: Vec<Value> = self
            .current_session()
            .map(|s| s.tabs)
            .unwrap_or_default()
            .iter()
            .take(100)
            .map(|t| json!({"url": t.url, "title": t.title}))
            .collect();
        data.insert(id(TABS, &self.account.state.device_id), json!(tabs));
        data
    }

    pub(crate) fn cloud_sync(&mut self) {
        self.account.due = None;
        let Some(token) = self.account.token.clone() else {
            return;
        };
        if self.account.busy {
            self.account.due = Some(Instant::now() + Duration::from_secs(5));
            return;
        }
        let sent = self.cloud_data();
        let mut state = self.account.state.clone();
        self.request(move || {
            let result = state.sync(&token, &sent).map(|records| (state, records));
            Reply::Synced { sent, result }
        });
    }

    /// Applies what other devices changed, except where the user has edited
    /// the same entry while the request was running.
    fn apply_records(&mut self, sent: &Data, records: Vec<Record>) {
        let now = self.cloud_data();
        let mut settings = Settings {
            lang: self.lang.clone(),
            theme: self.theme.clone(),
            zoom_levels: self.zoom_levels.clone(),
        };
        let (mut entries_changed, mut settings_changed) = (false, false);
        for r in records {
            let key = id(&r.kind, &r.key);
            let value = (!r.deleted).then_some(&r.value);
            if now.get(&key) != sent.get(&key) || now.get(&key) == value {
                continue;
            }
            let text = r.value.as_str().unwrap_or("");
            match r.kind.as_str() {
                BOOKMARK | HISTORY => {
                    let list = if r.kind == BOOKMARK {
                        &mut self.bookmarks
                    } else {
                        &mut self.history
                    };
                    if r.deleted {
                        list.retain(|e| e.url != r.key);
                    } else if !is_http_url(&r.key) {
                        continue;
                    } else if let Some(e) = list.iter_mut().find(|e| e.url == r.key) {
                        e.title = text.to_string();
                    } else {
                        list.insert(
                            0,
                            Entry {
                                url: r.key,
                                title: text.to_string(),
                                zoom: 0.0,
                            },
                        );
                    }
                    entries_changed = true;
                }
                SETTING => {
                    if r.key == "lang" && !r.deleted {
                        settings.lang = text.to_string();
                    } else if r.key == "theme"
                        && let Ok(theme) = serde_json::from_str::<Theme>(text)
                    {
                        settings.theme = theme;
                    } else if let Some(host) = r.key.strip_prefix("zoom:") {
                        match r.value.as_f64() {
                            Some(z) if !r.deleted => settings
                                .zoom_levels
                                .insert(host.to_string(), (z as f32).clamp(0.25, 5.0)),
                            _ => settings.zoom_levels.remove(host),
                        };
                    }
                    settings_changed = true;
                }
                _ => {}
            }
        }
        self.history.truncate(kikya_cloud::HISTORY_CAP);
        if settings_changed {
            self.apply_synced_settings(settings);
        }
        // Data before state: see `cloud_reply`.
        save_json(&self.profile.join("bookmarks.json"), &self.bookmarks);
        save_json(&self.profile.join("history.json"), &self.history);
        if entries_changed || settings_changed {
            self.refresh_start_tabs();
            for w in &mut self.windows {
                w.last_state_json = None;
            }
        }
    }

    fn save_account(&self) {
        save_json(&self.profile.join("account.json"), &self.account.state);
    }

    fn drop_session(&mut self) {
        let _ = std::fs::remove_file(self.profile.join("account.token"));
        let email = std::mem::take(&mut self.account.state.email);
        let server = std::mem::take(&mut self.account.state.server);
        self.account.state = State {
            email,
            server,
            ..State::default()
        };
        self.account.token = None;
        self.account.due = None;
        self.account.devices.clear();
        self.save_account();
    }

    pub(crate) fn cloud_reply(&mut self, reply: Reply) {
        self.account.busy = false;
        match reply {
            Reply::SignedIn(Ok((state, token))) => {
                if let Err(e) = token::save(&self.profile.join("account.token"), &token) {
                    self.account.status = format!("Could not store the sign-in: {e}");
                } else {
                    self.account.state = state;
                    self.account.token = Some(token);
                    self.account.status = "Signed in".into();
                    self.save_account();
                    self.account.due = Some(Instant::now());
                }
            }
            Reply::Synced {
                sent,
                result: Ok((state, records)),
            } => {
                // A reply that arrives after signing out is of no interest.
                if self.account.token.is_some() {
                    self.apply_records(&sent, records);
                    // Saved after the data: the other way round, a crash in
                    // between would look like the user deleted everything new.
                    self.account.state = state;
                    self.save_account();
                    self.account.failures = 0;
                    self.account.status = "Synced".into();
                    self.account.due = Some(Instant::now() + INTERVAL);
                }
            }
            Reply::Synced { result: Err(e), .. } => {
                if e == kikya_cloud::SIGNED_OUT {
                    self.drop_session();
                } else if self.account.token.is_some() {
                    // 30 s, 1 min, 2 min ... up to 16 min.
                    let wait = 30 << self.account.failures.min(5);
                    self.account.failures += 1;
                    self.account.due = Some(Instant::now() + Duration::from_secs(wait));
                }
                self.account.status = e;
            }
            Reply::SignedIn(Err(e)) | Reply::Devices(Err(e)) => self.account.status = e,
            Reply::Devices(Ok(devices)) => self.account.devices = devices,
            Reply::Done {
                signed_out,
                forget,
                result,
            } => {
                self.account.status = match &result {
                    Ok(()) => "Done".into(),
                    Err(e) => e.clone(),
                };
                // Signing out works offline too; the rest needs the server.
                if signed_out && (result.is_ok() || !forget) {
                    self.drop_session();
                    if forget {
                        self.account.state = State::default();
                        self.save_account();
                    }
                }
            }
        }
        self.push_state_all();
    }

    /// Buttons of the account panel.
    pub(crate) fn account_action(&mut self, v: &Value) {
        let kind = v["type"].as_str().unwrap_or("");
        let field = |name: &str| v["values"][name].as_str().unwrap_or("").to_string();
        if self.account.busy {
            self.account.status = "Please wait…".into();
            self.push_state_all();
            return;
        }
        let server = self.account.state.server.clone();
        let token = self.account.token.clone();
        match (kind, token) {
            ("account_login" | "account_register", None) => {
                let register = kind == "account_register";
                let (server, password) = (field("server"), field("password"));
                let email = field("email").trim().to_lowercase();
                let owner = &self.account.state.email;
                if !owner.is_empty() && *owner != email {
                    self.account.status = format!(
                        "This profile holds the data of {owner}. Use a new profile for another account."
                    );
                } else {
                    self.account.status = "Connecting…".into();
                    let device = format!("Kikya on {}", std::env::consts::OS);
                    self.request(move || {
                        Reply::SignedIn(
                            kikya_cloud::check_server(&server).and_then(|server| {
                                let session = kikya_cloud::sign_in(
                                    &server, register, &email, &password, &device,
                                )?;
                                let state = State {
                                    server,
                                    email,
                                    device_id: session.device_id,
                                    ..State::default()
                                };
                                Ok((state, session.token))
                            }),
                        )
                    });
                }
            }
            ("account_sync", Some(_)) => {
                self.account.status = "Syncing…".into();
                self.cloud_sync();
            }
            ("account_devices", Some(token)) => {
                self.request(move || Reply::Devices(kikya_cloud::devices(&server, &token)));
            }
            ("account_revoke", Some(token)) => {
                let device = v["id"].as_str().unwrap_or("").to_string();
                self.request(move || {
                    Reply::Devices(
                        kikya_cloud::revoke_device(&server, &token, &device)
                            .and_then(|()| kikya_cloud::devices(&server, &token)),
                    )
                });
            }
            ("account_logout", Some(token)) => self.request(move || Reply::Done {
                signed_out: true,
                forget: false,
                result: kikya_cloud::sign_out(&server, &token),
            }),
            ("account_password", Some(token)) => {
                let (old, new) = (field("old"), field("new"));
                self.request(move || Reply::Done {
                    signed_out: false,
                    forget: false,
                    result: kikya_cloud::change_password(&server, &token, &old, &new),
                });
            }
            ("account_delete", Some(token)) => {
                let password = field("password");
                self.request(move || Reply::Done {
                    signed_out: true,
                    forget: true,
                    result: kikya_cloud::delete_account(&server, &token, &password),
                });
            }
            _ => {}
        }
        self.push_state_all();
    }

    pub(crate) fn render_account(&self) -> String {
        let a = &self.account;
        let input = |name: &str, kind: &str, value: &str, hint: &str| {
            format!(
                "<div class=\"tz-row\"><input class=\"tz-inp\" type=\"{kind}\" data-field=\"{name}\" value=\"{}\" placeholder=\"{hint}\" spellcheck=\"false\"></div>",
                esc(value)
            )
        };
        let send = |action: &str, label: &str| {
            format!("<button class=\"tz-btn\" data-action=\"send\" data-send=\"{action}\">{label}</button>")
        };
        let button = |action: &str, label: &str| {
            format!(
                "<button class=\"tz-btn\" data-ipc=\"{}\">{label}</button>",
                ipc_attr(json!({"type": action}))
            )
        };
        let mut h = String::from("<div class=\"label\">Kikya Account</div>");
        if !a.status.is_empty() {
            h.push_str(&format!("<div class=\"tz-hint\">{}</div>", esc(&a.status)));
        }
        if a.token.is_none() {
            h.push_str(&format!(
                "<div class=\"tz-form\">{}{}{}<div class=\"tz-row\">{}{}</div></div>\
                 <div class=\"tz-hint\">Needs your own Kikya sync server. Data in this profile is merged into the account. The server can read synced data: it is not end-to-end encrypted.</div>",
                input("server", "text", &a.state.server, "https://sync.example.org"),
                input("email", "email", &a.state.email, "Email"),
                input("password", "password", "", "Password (10+ characters)"),
                send("account_login", "Sign in"),
                send("account_register", "Create account"),
            ));
        } else {
            h.push_str(&format!(
                "<div class=\"tz-row\"><span class=\"tz-lab\">{}</span>{}{}</div>",
                esc(&a.state.email),
                button("account_sync", "Sync now"),
                button("account_logout", "Sign out"),
            ));
            h.push_str(&format!(
                "<div class=\"tz-row\"><span class=\"tz-lab\">Devices</span>{}</div>",
                button("account_devices", "Show")
            ));
            for d in &a.devices {
                let action = if d.current {
                    "<span class=\"pill\">this one</span>".to_string()
                } else {
                    format!(
                        "<button class=\"tz-btn\" data-ipc=\"{}\">Remove</button>",
                        ipc_attr(json!({"type": "account_revoke", "id": d.id}))
                    )
                };
                h.push_str(&format!(
                    "<div class=\"tz-row\"><span class=\"tz-lab\">{}</span>{action}</div>",
                    esc(&d.name)
                ));
            }
            let own = id(TABS, &a.state.device_id);
            let others = a
                .state
                .shadow
                .iter()
                .filter(|(key, _)| key.starts_with(TABS) && **key != own)
                .filter_map(|(_, known)| known.value.as_array())
                .flatten()
                .filter_map(|t| Some((t["url"].as_str()?, t["title"].as_str()?)))
                .filter(|(url, _)| is_http_url(url))
                .take(50);
            for (i, (url, title)) in others.enumerate() {
                if i == 0 {
                    h.push_str("<div class=\"label\">Tabs on other devices</div>");
                }
                h.push_str(&format!(
                    "<div class=\"item\" data-ipc=\"{}\"><span class=\"ti\">{}</span></div>",
                    ipc_attr(json!({"type": "open_url", "url": url})),
                    esc(if title.is_empty() { url } else { title })
                ));
            }
            h.push_str(&format!(
                "<div class=\"tz-form\">{}{}<div class=\"tz-row\">{}</div></div>\
                 <div class=\"tz-form\">{}<div class=\"tz-row\">{}</div></div>",
                input("old", "password", "", "Current password"),
                input("new", "password", "", "New password"),
                send("account_password", "Change password"),
                input("password", "password", "", "Password, to delete the account"),
                send("account_delete", "Delete account and server data"),
            ));
        }
        h.push_str("<div class=\"sep\"></div><div class=\"label\">Sync folder</div>");
        h
    }
}

/// The token is encrypted for the current Windows user (DPAPI). Elsewhere it
/// is a file only the owner can read.
mod token {
    use std::path::Path;

    pub(super) fn save(path: &Path, token: &str) -> std::io::Result<()> {
        let data = protect(token.as_bytes(), true)?;
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        std::io::Write::write_all(&mut options.open(path)?, &data)
    }

    pub(super) fn load(path: &Path) -> Option<String> {
        let data = std::fs::read(path).ok()?;
        String::from_utf8(protect(&data, false).ok()?).ok()
    }

    #[cfg(windows)]
    fn protect(data: &[u8], encrypt: bool) -> std::io::Result<Vec<u8>> {
        use windows::Win32::Foundation::{HLOCAL, LocalFree};
        use windows::Win32::Security::Cryptography::{
            CRYPT_INTEGER_BLOB, CryptProtectData, CryptUnprotectData,
        };
        let input = CRYPT_INTEGER_BLOB {
            cbData: data.len() as u32,
            pbData: data.as_ptr().cast_mut(),
        };
        let mut output = CRYPT_INTEGER_BLOB::default();
        // SAFETY: `input` outlives the call and is only read; `output` is
        // allocated by the system, copied once and freed once.
        unsafe {
            if encrypt {
                CryptProtectData(&input, None, None, None, None, 0, &mut output)?;
            } else {
                CryptUnprotectData(&input, None, None, None, None, 0, &mut output)?;
            }
            let out = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
            LocalFree(Some(HLOCAL(output.pbData.cast())));
            Ok(out)
        }
    }

    #[cfg(not(windows))]
    fn protect(data: &[u8], _encrypt: bool) -> std::io::Result<Vec<u8>> {
        Ok(data.to_vec())
    }

    #[cfg(test)]
    mod tests {
        #[test]
        fn the_token_round_trips_and_is_not_stored_in_clear_on_windows() {
            let path = std::env::temp_dir().join(format!("kikya-token-{}", std::process::id()));
            super::save(&path, "secret-token").unwrap();
            assert_eq!(super::load(&path).as_deref(), Some("secret-token"));
            if cfg!(windows) {
                let raw = std::fs::read(&path).unwrap();
                assert!(!raw.windows(6).any(|w| w == b"secret"));
            }
            let _ = std::fs::remove_file(path);
        }
    }
}
