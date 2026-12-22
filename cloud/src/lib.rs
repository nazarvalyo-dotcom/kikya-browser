//! Kikya Account protocol and client, shared by the browser and the server.
//!
//! Everything synced is a record `(kind, key) -> value`. The client remembers
//! what the server last confirmed (the "shadow"); the difference between the
//! shadow and the local data is the outgoing queue. It survives restarts and
//! network loss without hooking every place that edits data.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const BOOKMARK: &str = "bookmark";
pub const HISTORY: &str = "history";
pub const SETTING: &str = "setting";
/// Open tabs, one record per device (key = device id).
pub const TABS: &str = "tabs";
/// The browser keeps this many history entries; see [`State::pending`].
pub const HISTORY_CAP: usize = 500;
const BATCH: usize = 1000;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Record {
    pub kind: String,
    pub key: String,
    #[serde(default)]
    pub value: Value,
    /// Milliseconds since the Unix epoch; the newer write wins.
    pub modified: u64,
    #[serde(default)]
    pub deleted: bool,
}

#[derive(Serialize, Deserialize, Default)]
pub struct SyncRequest {
    pub cursor: u64,
    pub changes: Vec<Record>,
}

#[derive(Serialize, Deserialize)]
pub struct SyncResponse {
    pub cursor: u64,
    pub records: Vec<Record>,
    /// More records are waiting after `cursor`.
    pub more: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub last_seen: u64,
    pub current: bool,
}

#[derive(Serialize, Deserialize)]
pub struct Session {
    pub token: String,
    pub device_id: String,
}

/// Local data: record id (see [`id`]) to value.
pub type Data = BTreeMap<String, Value>;

pub fn id(kind: &str, key: &str) -> String {
    format!("{kind}\n{key}")
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// Passwords and tokens only travel over TLS; plain HTTP is for this machine.
pub fn check_server(url: &str) -> Result<String, String> {
    let url = url.trim().trim_end_matches('/');
    if let Some(rest) = url.strip_prefix("https://") {
        if !rest.is_empty() && !rest.contains('@') {
            return Ok(url.to_string());
        }
    } else if let Some(rest) = url.strip_prefix("http://") {
        let authority = rest.split('/').next().unwrap_or("");
        let host = authority.rsplit_once(':').map_or(authority, |(h, _)| h);
        if matches!(host, "127.0.0.1" | "localhost" | "[::1]") {
            return Ok(url.to_string());
        }
    }
    Err("The server address must start with https://".into())
}

fn call(server: &str, path: &str, token: Option<&str>, body: &Value) -> Result<Value, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(30)))
        // A redirect could carry the token somewhere else.
        .max_redirects(0)
        .http_status_as_error(false)
        .build()
        .into();
    let mut request = agent
        .post(format!("{}{path}", check_server(server)?))
        .header("Content-Type", "application/json");
    if let Some(token) = token {
        request = request.header("Authorization", format!("Bearer {token}"));
    }
    let mut response = request
        .send(body.to_string())
        .map_err(|e| format!("Cannot reach the server: {e}"))?;
    let status = response.status().as_u16();
    let text = response
        .body_mut()
        .with_config()
        .limit(32 * 1024 * 1024)
        .read_to_string()
        .map_err(|e| format!("Bad server response: {e}"))?;
    let value: Value =
        serde_json::from_str(&text).map_err(|_| format!("Bad server response (HTTP {status})"))?;
    if status == 200 {
        return Ok(value);
    }
    let message = value["error"].as_str().unwrap_or("request failed");
    Err(if status == 401 && token.is_some() {
        SIGNED_OUT.to_string()
    } else {
        message.to_string()
    })
}

/// The error returned once the server no longer accepts this device's token.
pub const SIGNED_OUT: &str = "Signed out: sign in again";

fn parse<T: serde::de::DeserializeOwned>(value: Value) -> Result<T, String> {
    serde_json::from_value(value).map_err(|e| format!("Bad server response: {e}"))
}

pub fn sign_in(
    server: &str,
    register: bool,
    email: &str,
    password: &str,
    device: &str,
) -> Result<Session, String> {
    let path = if register { "/v1/register" } else { "/v1/login" };
    let body = json!({"email": email, "password": password, "device": device});
    parse(call(server, path, None, &body)?)
}

pub fn sign_out(server: &str, token: &str) -> Result<(), String> {
    call(server, "/v1/logout", Some(token), &json!({})).map(drop)
}

pub fn devices(server: &str, token: &str) -> Result<Vec<Device>, String> {
    parse(call(server, "/v1/devices", Some(token), &json!({}))?)
}

pub fn revoke_device(server: &str, token: &str, device_id: &str) -> Result<(), String> {
    call(server, "/v1/devices/revoke", Some(token), &json!({"id": device_id})).map(drop)
}

pub fn change_password(server: &str, token: &str, old: &str, new: &str) -> Result<(), String> {
    let body = json!({"old": old, "new": new});
    call(server, "/v1/password", Some(token), &body).map(drop)
}

pub fn delete_account(server: &str, token: &str, password: &str) -> Result<(), String> {
    call(server, "/v1/account/delete", Some(token), &json!({"password": password})).map(drop)
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Known {
    pub value: Value,
    pub modified: u64,
}

/// Persisted next to the profile. Holds no secrets: the token is kept apart.
#[derive(Serialize, Deserialize, Default, Clone)]
pub struct State {
    #[serde(default)]
    pub server: String,
    #[serde(default)]
    pub email: String,
    #[serde(default)]
    pub device_id: String,
    #[serde(default)]
    pub cursor: u64,
    #[serde(default)]
    pub shadow: BTreeMap<String, Known>,
    #[serde(default)]
    pub last_sync: u64,
}

impl State {
    /// Local edits the server has not seen.
    pub fn pending(&self, local: &Data, now: u64) -> Vec<Record> {
        let record = |id: &str, value: Value, deleted| {
            let (kind, key) = id.split_once('\n')?;
            Some(Record {
                kind: kind.into(),
                key: key.into(),
                value,
                modified: now,
                deleted,
            })
        };
        let changed = local
            .iter()
            .filter(|(id, value)| self.shadow.get(*id).map(|k| &k.value) != Some(*value))
            .filter_map(|(id, value)| record(id, value.clone(), false));
        // At the cap, old history falls off by itself; that is not a deletion.
        let history = id(HISTORY, "");
        let full = local.keys().filter(|k| k.starts_with(&history)).count() >= HISTORY_CAP;
        let tabs = id(TABS, "");
        let removed = self
            .shadow
            .keys()
            .filter(|id| !local.contains_key(*id) && !id.starts_with(&tabs))
            .filter(|id| !(full && id.starts_with(&history)))
            .filter_map(|id| record(id, Value::Null, true));
        changed.chain(removed).collect()
    }

    fn accept(&mut self, record: &Record) {
        let id = id(&record.kind, &record.key);
        if record.deleted {
            self.shadow.remove(&id);
        } else {
            let known = Known {
                value: record.value.clone(),
                modified: record.modified,
            };
            self.shadow.insert(id, known);
        }
    }

    fn exchange(
        &mut self,
        token: &str,
        changes: Vec<Record>,
        received: &mut Vec<Record>,
    ) -> Result<(), String> {
        let mut chunks = changes.chunks(BATCH);
        let mut chunk = chunks.next().unwrap_or(&[]);
        loop {
            let request = SyncRequest {
                cursor: self.cursor,
                changes: chunk.to_vec(),
            };
            let body = serde_json::to_value(&request).map_err(|e| e.to_string())?;
            let response: SyncResponse =
                parse(call(&self.server, "/v1/sync", Some(token), &body)?)?;
            // Confirmed: what was sent, then whatever the server says is current.
            for record in chunk.iter().chain(&response.records) {
                self.accept(record);
            }
            received.extend(response.records);
            self.cursor = response.cursor;
            match chunks.next() {
                Some(next) => chunk = next,
                None if response.more => chunk = &[],
                None => return Ok(()),
            }
        }
    }

    /// Sends local edits and returns what changed elsewhere, oldest first. On
    /// failure `self` is left untouched: the caller never saw the records, so
    /// remembering them would later read as deletions. Sending the same changes
    /// again is harmless, records are unique by `(kind, key)`.
    pub fn sync(&mut self, token: &str, local: &Data) -> Result<Vec<Record>, String> {
        let mut next = self.clone();
        let received = next.sync_in_place(token, local)?;
        *self = next;
        Ok(received)
    }

    fn sync_in_place(&mut self, token: &str, local: &Data) -> Result<Vec<Record>, String> {
        let mut received = Vec::new();
        if self.cursor == 0 {
            // A new device takes the account's data first, so that its default
            // settings do not overwrite the ones already stored.
            self.exchange(token, Vec::new(), &mut received)?;
            let tombstoned: std::collections::HashSet<String> = received
                .iter()
                .filter(|r| r.deleted)
                .map(|r| id(&r.kind, &r.key))
                .collect();
            let new: Vec<Record> = self
                .pending(local, now_ms())
                .into_iter()
                .filter(|r| {
                    let id = id(&r.kind, &r.key);
                    !r.deleted && !self.shadow.contains_key(&id) && !tombstoned.contains(&id)
                })
                .collect();
            self.exchange(token, new, &mut received)?;
        } else {
            let changes = self.pending(local, now_ms());
            self.exchange(token, changes, &mut received)?;
        }
        self.last_sync = now_ms();
        Ok(received)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_tls_or_loopback_servers_are_accepted() {
        assert!(check_server("https://sync.example.org/").is_ok());
        assert!(check_server("http://127.0.0.1:8787").is_ok());
        for bad in [
            "http://example.org",
            "http://localhost.example.org",
            "http://127.0.0.1@example.org",
            "https://",
            "ftp://x",
        ] {
            assert!(check_server(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_full_history_does_not_delete_evicted_entries_elsewhere() {
        let mut state = State::default();
        state.shadow.insert(
            id(HISTORY, "old"),
            Known { value: json!("t"), modified: 1 },
        );
        let mut local: Data = (0..HISTORY_CAP)
            .map(|i| (id(HISTORY, &i.to_string()), json!("t")))
            .collect();
        assert!(!state.pending(&local, 2).iter().any(|r| r.deleted));
        local.clear();
        assert!(state.pending(&local, 2)[0].deleted);
    }
}
