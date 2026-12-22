//! The real client against the real server over HTTP on this machine.

use kikya_cloud::{BOOKMARK, Data, SETTING, SIGNED_OUT, State, TABS, id};
use serde_json::json;

fn start(name: &str) -> String {
    let db = std::env::temp_dir().join(format!("kikya-server-{name}-{}.db", std::process::id()));
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{suffix}", db.display()));
    }
    let app = kikya_sync_server::App::open(&db, true).unwrap();
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let url = format!("http://{}", server.server_addr().to_ip().unwrap());
    std::thread::spawn(move || kikya_sync_server::serve(app, server));
    url
}

fn sign_in(url: &str, register: bool, device: &str) -> (State, String) {
    let s = kikya_cloud::sign_in(url, register, "a@example.org", "long password", device).unwrap();
    let state = State {
        server: url.into(),
        device_id: s.device_id,
        ..State::default()
    };
    (state, s.token)
}

/// What the browser does with the records it receives.
fn apply(data: &mut Data, records: Vec<kikya_cloud::Record>) {
    for r in records {
        let key = id(&r.kind, &r.key);
        if r.deleted {
            data.remove(&key);
        } else {
            data.insert(key, r.value);
        }
    }
}

fn sync(state: &mut State, token: &str, data: &mut Data) {
    let records = state.sync(token, data).unwrap();
    apply(data, records);
}

#[test]
fn two_devices_converge_and_deletions_stay_deleted() {
    let url = start("converge");
    let (mut a, token_a) = sign_in(&url, true, "PC");
    let mut pc: Data = [
        (id(BOOKMARK, "https://one.example/"), json!("One")),
        (id(SETTING, "lang"), json!("uk")),
    ]
    .into();
    sync(&mut a, &token_a, &mut pc);

    // A new device restores the account and keeps its own extra bookmark.
    let (mut b, token_b) = sign_in(&url, false, "Phone");
    let mut phone: Data = [
        (id(BOOKMARK, "https://two.example/"), json!("Two")),
        (id(SETTING, "lang"), json!("en")),
    ]
    .into();
    sync(&mut b, &token_b, &mut phone);
    assert_eq!(phone[&id(SETTING, "lang")], "uk");
    sync(&mut a, &token_a, &mut pc);
    assert_eq!(pc, phone);
    assert_eq!(pc.len(), 3);

    pc.remove(&id(BOOKMARK, "https://one.example/"));
    sync(&mut a, &token_a, &mut pc);
    sync(&mut b, &token_b, &mut phone);
    sync(&mut a, &token_a, &mut pc);
    assert_eq!(pc, phone);
    assert_eq!(pc.len(), 2);
    // Nothing left to send.
    assert!(a.pending(&pc, 0).is_empty() && b.pending(&phone, 0).is_empty());
}

#[test]
fn newer_write_wins_and_offline_changes_are_retried() {
    let url = start("conflict");
    let (mut a, token_a) = sign_in(&url, true, "PC");
    let mut pc: Data = [(id(SETTING, "lang"), json!("uk"))].into();
    sync(&mut a, &token_a, &mut pc);
    let (mut b, token_b) = sign_in(&url, false, "Phone");
    let mut phone = Data::new();
    sync(&mut b, &token_b, &mut phone);

    // Offline: the request fails, the change stays queued.
    pc.insert(id(SETTING, "lang"), json!("pl"));
    let online = std::mem::replace(&mut a.server, "http://127.0.0.1:1".into());
    assert!(a.sync(&token_a, &pc).is_err());
    assert_eq!(a.pending(&pc, 0).len(), 1);
    a.server = online;
    sync(&mut a, &token_a, &mut pc);

    phone.insert(id(SETTING, "lang"), json!("de"));
    sync(&mut b, &token_b, &mut phone);
    sync(&mut a, &token_a, &mut pc);
    assert_eq!(pc[&id(SETTING, "lang")], "de");
}

#[test]
fn devices_and_passwords_are_enforced() {
    let url = start("auth");
    let (mut a, token_a) = sign_in(&url, true, "PC");
    let (mut b, token_b) = sign_in(&url, false, "Phone");
    assert!(kikya_cloud::sign_in(&url, true, "a@example.org", "long password", "x").is_err());
    let devices = kikya_cloud::devices(&url, &token_a).unwrap();
    assert_eq!(devices.len(), 2);

    // A device cannot write another device's tabs.
    let mut forged: Data = [(id(TABS, &b.device_id), json!([]))].into();
    b.sync(&token_b, &Data::new()).unwrap();
    a.sync(&token_a, &Data::new()).unwrap();
    a.cursor = 1;
    assert!(a.sync(&token_a, &forged).is_err());
    sync(&mut b, &token_b, &mut forged);

    kikya_cloud::change_password(&url, &token_a, "long password", "another password").unwrap();
    assert_eq!(b.sync(&token_b, &Data::new()).unwrap_err(), SIGNED_OUT);

    for _ in 0..5 {
        assert!(kikya_cloud::sign_in(&url, false, "a@example.org", "wrong password", "x").is_err());
    }
    let locked = kikya_cloud::sign_in(&url, false, "a@example.org", "another password", "x");
    assert!(locked.is_err_and(|e| e.contains("Too many")));

    kikya_cloud::sign_out(&url, &token_a).unwrap();
    assert!(kikya_cloud::devices(&url, &token_a).is_err());
}
