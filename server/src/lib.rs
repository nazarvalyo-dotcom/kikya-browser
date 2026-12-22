//! Kikya Account and sync server: accounts, devices and versioned records in
//! SQLite. It speaks plain HTTP and must sit behind a TLS reverse proxy.

use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::Argon2;
use kikya_cloud::{Device, Record, Session, SyncRequest, SyncResponse, TABS, now_ms};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::Read;
use std::path::Path;
use std::sync::{Arc, Mutex};

const MAX_BODY: u64 = 8 * 1024 * 1024;
const MAX_RECORDS: i64 = 50_000;
const PAGE: usize = 1000;
/// A device unused for this long has to sign in again.
const TOKEN_IDLE_MS: u64 = 180 * 24 * 3600 * 1000;
const LOCK_MS: u64 = 15 * 60 * 1000;

const SCHEMA: &str = "
PRAGMA journal_mode=WAL;
PRAGMA foreign_keys=ON;
CREATE TABLE IF NOT EXISTS users(
  id INTEGER PRIMARY KEY, email TEXT UNIQUE NOT NULL, password TEXT NOT NULL,
  seq INTEGER NOT NULL DEFAULT 0);
CREATE TABLE IF NOT EXISTS devices(
  id TEXT PRIMARY KEY, user INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  name TEXT NOT NULL, token BLOB NOT NULL UNIQUE, last_seen INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS records(
  user INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  kind TEXT NOT NULL, key TEXT NOT NULL, value TEXT NOT NULL,
  modified INTEGER NOT NULL, deleted INTEGER NOT NULL, seq INTEGER NOT NULL,
  PRIMARY KEY(user, kind, key));
CREATE INDEX IF NOT EXISTS records_seq ON records(user, seq);
";

/// An HTTP status and a message safe to show to the user.
type Failure = (u16, &'static str);

fn internal(e: impl std::fmt::Display) -> Failure {
    eprintln!("error: {e}");
    (500, "Server error")
}

pub struct App {
    db: Mutex<Connection>,
    /// Failed sign-ins per address: count and the time of the last one.
    failures: Mutex<HashMap<String, (u32, u64)>>,
    registration: bool,
}

struct Caller {
    user: i64,
    device: String,
}

fn random_hex() -> Result<String, Failure> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(internal)?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

fn hash_password(password: &str) -> Result<String, Failure> {
    if password.chars().count() < 10 || password.len() > 256 {
        return Err((400, "The password needs at least 10 characters"));
    }
    let mut salt = [0u8; 16];
    getrandom::fill(&mut salt).map_err(internal)?;
    let salt = SaltString::encode_b64(&salt).map_err(internal)?;
    let hash = Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map_err(internal)?;
    Ok(hash.to_string())
}

fn verify(password: &str, hash: &str) -> bool {
    PasswordHash::new(hash)
        .is_ok_and(|h| Argon2::default().verify_password(password.as_bytes(), &h).is_ok())
}

impl App {
    pub fn open(path: &Path, registration: bool) -> rusqlite::Result<Self> {
        let db = Connection::open(path)?;
        db.execute_batch(SCHEMA)?;
        Ok(App {
            db: Mutex::new(db),
            failures: Mutex::default(),
            registration,
        })
    }

    fn db(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.db.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn locked(&self, email: &str) -> Result<(), Failure> {
        let failures = self.failures.lock().unwrap_or_else(|e| e.into_inner());
        match failures.get(email) {
            Some((n, at)) if *n >= 5 && now_ms() < at + LOCK_MS => {
                Err((429, "Too many attempts, try again in 15 minutes"))
            }
            _ => Ok(()),
        }
    }

    fn check_password(&self, email: &str, password: &str) -> Result<i64, Failure> {
        self.locked(email)?;
        let found: Option<(i64, String)> = self
            .db()
            .query_row(
                "SELECT id, password FROM users WHERE email=?1",
                [email],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(internal)?;
        match found {
            Some((user, hash)) if verify(password, &hash) => {
                self.failures.lock().unwrap_or_else(|e| e.into_inner()).remove(email);
                Ok(user)
            }
            _ => {
                let mut failures = self.failures.lock().unwrap_or_else(|e| e.into_inner());
                if failures.len() > 10_000 {
                    failures.retain(|_, (_, at)| now_ms() < *at + LOCK_MS);
                }
                let entry = failures.entry(email.to_string()).or_default();
                if now_ms() >= entry.1 + LOCK_MS {
                    entry.0 = 0;
                }
                *entry = (entry.0 + 1, now_ms());
                Err((403, "Wrong email or password"))
            }
        }
    }

    fn new_device(&self, user: i64, name: &str) -> Result<Value, Failure> {
        let session = Session {
            token: random_hex()?,
            device_id: random_hex()?[..16].to_string(),
        };
        let name: String = name.chars().take(60).collect();
        self.db()
            .execute(
                "INSERT INTO devices(id,user,name,token,last_seen) VALUES(?1,?2,?3,?4,?5)",
                params![
                    session.device_id,
                    user,
                    name,
                    Sha256::digest(&session.token).to_vec(),
                    now_ms() as i64
                ],
            )
            .map_err(internal)?;
        serde_json::to_value(session).map_err(internal)
    }

    fn register(&self, email: &str, password: &str, device: &str) -> Result<Value, Failure> {
        if !self.registration {
            return Err((403, "Registration is closed on this server"));
        }
        if email.len() > 254 || !email.contains('@') {
            return Err((400, "Enter an email address"));
        }
        let hash = hash_password(password)?;
        let user = {
            let db = self.db();
            let added = db
                .execute(
                    "INSERT OR IGNORE INTO users(email,password) VALUES(?1,?2)",
                    [email, &hash],
                )
                .map_err(internal)?;
            if added == 0 {
                return Err((409, "This email already has an account"));
            }
            db.last_insert_rowid()
        };
        self.new_device(user, device)
    }

    /// Only the hash of a token is stored, so a stolen database grants nothing.
    fn authenticate(&self, token: &str) -> Result<Caller, Failure> {
        let db = self.db();
        let hash = Sha256::digest(token).to_vec();
        let found: Option<(String, i64, i64)> = db
            .query_row(
                "SELECT id, user, last_seen FROM devices WHERE token=?1",
                [&hash],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(internal)?;
        match found {
            Some((device, user, seen)) if now_ms() < seen as u64 + TOKEN_IDLE_MS => {
                db.execute(
                    "UPDATE devices SET last_seen=?1 WHERE id=?2",
                    params![now_ms() as i64, device],
                )
                .map_err(internal)?;
                Ok(Caller { user, device })
            }
            _ => Err((401, "Sign in again")),
        }
    }

    fn sync(&self, caller: &Caller, request: SyncRequest) -> Result<Value, Failure> {
        if request.changes.len() > PAGE {
            return Err((413, "Too many changes at once"));
        }
        let mut db = self.db();
        let tx = db.transaction().map_err(internal)?;
        let latest_allowed = now_ms() + 5 * 60 * 1000;
        // Keys whose stored version is newer than what this client sent.
        let mut rejected = Vec::new();
        for change in &request.changes {
            let valid = ["bookmark", "history", "setting", TABS].contains(&change.kind.as_str())
                && change.key.len() <= 8192
                && (change.kind != TABS || change.key == caller.device);
            if !valid {
                return Err((400, "Invalid record"));
            }
            // A device with a fast clock must not win forever.
            let modified = change.modified.min(latest_allowed) as i64;
            let stored: Option<(i64, i64)> = tx
                .query_row(
                    "SELECT modified, seq FROM records WHERE user=?1 AND kind=?2 AND key=?3",
                    params![caller.user, change.kind, change.key],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .map_err(internal)?;
            if stored.is_some_and(|(at, _)| at > modified) {
                rejected.push((change.kind.clone(), change.key.clone()));
                continue;
            }
            tx.execute("UPDATE users SET seq=seq+1 WHERE id=?1", [caller.user])
                .map_err(internal)?;
            let value = if change.deleted { &Value::Null } else { &change.value };
            tx.execute(
                "INSERT INTO records(user,kind,key,value,modified,deleted,seq)
                 VALUES(?1,?2,?3,?4,?5,?6,(SELECT seq FROM users WHERE id=?1))
                 ON CONFLICT(user,kind,key) DO UPDATE SET value=excluded.value,
                   modified=excluded.modified, deleted=excluded.deleted, seq=excluded.seq",
                params![
                    caller.user,
                    change.kind,
                    change.key,
                    value.to_string(),
                    modified,
                    change.deleted
                ],
            )
            .map_err(internal)?;
        }
        let count: i64 = tx
            .query_row(
                "SELECT COUNT(*) FROM records WHERE user=?1",
                [caller.user],
                |r| r.get(0),
            )
            .map_err(internal)?;
        if count > MAX_RECORDS {
            return Err((413, "The account is full"));
        }

        let read = |r: &rusqlite::Row<'_>| {
            let value: String = r.get(2)?;
            let record = Record {
                kind: r.get(0)?,
                key: r.get(1)?,
                value: serde_json::from_str(&value).unwrap_or(Value::Null),
                modified: r.get::<_, i64>(3)? as u64,
                deleted: r.get(4)?,
            };
            Ok((record, r.get::<_, i64>(5)? as u64))
        };
        let columns = "SELECT kind,key,value,modified,deleted,seq FROM records WHERE user=?1";
        let mut records = Vec::new();
        let mut cursor = request.cursor;
        let mut more = false;
        {
            let mut statement = tx
                .prepare(&format!("{columns} AND seq>?2 ORDER BY seq LIMIT ?3"))
                .map_err(internal)?;
            let rows = statement
                .query_map(
                    params![caller.user, request.cursor as i64, PAGE as i64 + 1],
                    read,
                )
                .map_err(internal)?;
            for row in rows {
                let (record, seq) = row.map_err(internal)?;
                if records.len() == PAGE {
                    more = true;
                    break;
                }
                cursor = seq;
                records.push(record);
            }
            let mut one = tx
                .prepare(&format!("{columns} AND kind=?2 AND key=?3"))
                .map_err(internal)?;
            for (kind, key) in rejected {
                let (record, _) = one
                    .query_row(params![caller.user, kind, key], read)
                    .map_err(internal)?;
                records.push(record);
            }
        }
        tx.commit().map_err(internal)?;
        serde_json::to_value(SyncResponse {
            cursor,
            records,
            more,
        })
        .map_err(internal)
    }

    fn devices(&self, caller: &Caller) -> Result<Value, Failure> {
        let db = self.db();
        let mut statement = db
            .prepare("SELECT id,name,last_seen FROM devices WHERE user=?1 ORDER BY last_seen DESC")
            .map_err(internal)?;
        let list = statement
            .query_map([caller.user], |r| {
                let id: String = r.get(0)?;
                Ok(Device {
                    current: id == caller.device,
                    id,
                    name: r.get(1)?,
                    last_seen: r.get::<_, i64>(2)? as u64,
                })
            })
            .and_then(Iterator::collect::<rusqlite::Result<Vec<_>>>)
            .map_err(internal)?;
        serde_json::to_value(list).map_err(internal)
    }

    /// Signs a device out and tells the others that its tabs are gone.
    fn revoke(&self, user: i64, device: &str) -> Result<Value, Failure> {
        let db = self.db();
        let removed = db
            .execute(
                "DELETE FROM devices WHERE user=?1 AND id=?2",
                params![user, device],
            )
            .map_err(internal)?;
        if removed > 0 {
            db.execute("UPDATE users SET seq=seq+1 WHERE id=?1", [user])
                .map_err(internal)?;
            db.execute(
                "UPDATE records SET value='null', deleted=1, modified=?3,
                   seq=(SELECT seq FROM users WHERE id=?1)
                 WHERE user=?1 AND kind='tabs' AND key=?2",
                params![user, device, now_ms() as i64],
            )
            .map_err(internal)?;
        }
        Ok(json!({}))
    }

    pub fn handle(&self, path: &str, token: &str, body: &[u8]) -> Result<Value, Failure> {
        let v: Value = serde_json::from_slice(body).map_err(|_| (400, "Bad request"))?;
        let text = |k: &str| v[k].as_str().unwrap_or("");
        let email = text("email").trim().to_lowercase();
        match path {
            "/v1/register" => self.register(&email, text("password"), text("device")),
            "/v1/login" => {
                let user = self.check_password(&email, text("password"))?;
                self.new_device(user, text("device"))
            }
            _ => {
                let caller = self.authenticate(token)?;
                match path {
                    "/v1/sync" => {
                        let request = serde_json::from_value(v).map_err(|_| (400, "Bad request"))?;
                        self.sync(&caller, request)
                    }
                    "/v1/devices" => self.devices(&caller),
                    "/v1/devices/revoke" => self.revoke(caller.user, text("id")),
                    "/v1/logout" => self.revoke(caller.user, &caller.device),
                    "/v1/password" | "/v1/account/delete" => {
                        let email: String = self
                            .db()
                            .query_row("SELECT email FROM users WHERE id=?1", [caller.user], |r| {
                                r.get(0)
                            })
                            .map_err(internal)?;
                        if path == "/v1/password" {
                            self.check_password(&email, text("old"))?;
                            let hash = hash_password(text("new"))?;
                            let db = self.db();
                            db.execute(
                                "UPDATE users SET password=?1 WHERE id=?2",
                                params![hash, caller.user],
                            )
                            .map_err(internal)?;
                            // Whoever knew the old password is signed out.
                            db.execute(
                                "DELETE FROM devices WHERE user=?1 AND id<>?2",
                                params![caller.user, caller.device],
                            )
                            .map_err(internal)?;
                        } else {
                            self.check_password(&email, text("password"))?;
                            self.db()
                                .execute("DELETE FROM users WHERE id=?1", [caller.user])
                                .map_err(internal)?;
                        }
                        Ok(json!({}))
                    }
                    _ => Err((404, "Not found")),
                }
            }
        }
    }
}

fn respond(app: &App, mut request: tiny_http::Request) {
    let token = request
        .headers()
        .iter()
        .find(|h| h.field.equiv("Authorization"))
        .and_then(|h| h.value.as_str().strip_prefix("Bearer "))
        .unwrap_or("")
        .to_string();
    let mut body = Vec::new();
    let read = request
        .as_reader()
        .take(MAX_BODY + 1)
        .read_to_end(&mut body);
    let result = if read.is_err() || body.len() as u64 > MAX_BODY {
        Err((413, "Request too large"))
    } else if *request.method() != tiny_http::Method::Post {
        Err((405, "Use POST"))
    } else {
        app.handle(request.url(), &token, &body)
    };
    let (status, value) = match result {
        Ok(value) => (200, value),
        Err((status, message)) => (status, json!({"error": message})),
    };
    let mut response = tiny_http::Response::from_string(value.to_string()).with_status_code(status);
    if let Ok(h) = tiny_http::Header::from_bytes("Content-Type", "application/json") {
        response.add_header(h);
    }
    let _ = request.respond(response);
}

/// Serves until the process ends.
pub fn serve(app: App, server: tiny_http::Server) {
    let (app, server) = (Arc::new(app), Arc::new(server));
    let workers: Vec<_> = (0..8)
        .map(|_| {
            let (app, server) = (app.clone(), server.clone());
            std::thread::spawn(move || {
                for request in server.incoming_requests() {
                    respond(&app, request);
                }
            })
        })
        .collect();
    for worker in workers {
        let _ = worker.join();
    }
}
