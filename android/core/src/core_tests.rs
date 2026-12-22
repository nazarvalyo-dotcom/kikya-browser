use super::*;

fn core(name: &str) -> Core {
    let dir = std::env::temp_dir().join(format!("kikya-core-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("config.txt"), "phishing_feed = false\nmax_live_tabs = 2\n").unwrap();
    let mut c = Core::new(dir);
    send(&mut c, json!({"ev": "start"}));
    c
}

fn send(c: &mut Core, v: Value) -> Vec<Value> {
    serde_json::from_str(&c.handle(&v.to_string())).unwrap()
}

fn ui_msg(c: &mut Core, msg: Value) -> Vec<Value> {
    send(c, json!({"ev": "ui", "body": msg.to_string()}))
}

fn has(out: &[Value], cmd: &str) -> bool {
    out.iter().any(|v| v["cmd"] == cmd)
}

#[test]
fn tabs_unload_beyond_the_limit_and_session_restores_lazily() {
    let mut c = core("tabs");
    ui_msg(&mut c, json!({"type": "navigate", "url": "example.com"}));
    ui_msg(&mut c, json!({"type": "new_tab", "url": "https://example.org/"}));
    let out = ui_msg(&mut c, json!({"type": "new_tab", "url": "https://example.net/"}));
    assert!(has(&out, "destroy"));
    let mut again = Core::new(c.dir.clone());
    let out = send(&mut again, json!({"ev": "start"}));
    assert_eq!(again.tabs.len(), 3);
    assert_eq!(out.iter().filter(|v| v["cmd"] == "create").count(), 1);
}

#[test]
fn a_recreated_activity_does_not_duplicate_tabs() {
    let mut c = core("recreate");
    ui_msg(&mut c, json!({"type": "new_tab", "url": "https://example.org/"}));
    let out = send(&mut c, json!({"ev": "start"}));
    assert_eq!(c.tabs.len(), 2);
    assert!(has(&out, "chrome_html") && has(&out, "create"));
}

#[test]
fn pages_cannot_drive_the_browser() {
    let mut c = core("ipc");
    ui_msg(&mut c, json!({"type": "navigate", "url": "https://example.com/"}));
    let id = c.active;
    for msg in [
        json!({"type": "ntp_navigate", "url": "https://evil.test/"}),
        json!({"type": "security_continue", "token": "x"}),
        json!({"type": "new_tab"}),
    ] {
        let out = send(&mut c, json!({"ev": "page", "id": id, "body": msg.to_string()}));
        assert!(!has(&out, "load") && !has(&out, "create"));
    }
}

#[test]
fn lookalike_domain_is_blocked_until_confirmed_with_the_token() {
    let mut c = core("block");
    let out = ui_msg(&mut c, json!({"type": "navigate", "url": "https://paypal-login.example/"}));
    assert!(has(&out, "load_html") && !has(&out, "load"));
    let id = c.active;
    let token = c.tabs[0].threat.clone().unwrap().0;
    let msg = json!({"type": "security_continue", "token": token}).to_string();
    let out = send(&mut c, json!({"ev": "page", "id": id, "body": msg}));
    assert!(has(&out, "load"));
}

#[test]
fn app_links_leave_the_browser_only_after_a_tap() {
    let mut c = core("external");
    let id = c.active;
    for (url, gesture, external) in [
        ("tel:+380000000000", true, true),
        ("tel:+380000000000", false, false),
        ("file:///data/x", true, false),
    ] {
        let out = send(&mut c, json!({"ev": "should_load", "id": id, "url": url, "gesture": gesture}));
        assert!(has(&out, "block"));
        assert_eq!(has(&out, "external"), external, "{url}");
    }
    assert!(send(&mut c, json!({"ev": "should_load", "id": id, "url": "about:blank"})).is_empty());
}

#[test]
fn popup_keeps_its_opener_and_returns_to_it() {
    let mut c = core("popup");
    let opener = c.active;
    ui_msg(&mut c, json!({"type": "new_tab"}));
    ui_msg(&mut c, json!({"type": "activate_tab", "id": opener}));
    let out = send(&mut c, json!({"ev": "popup", "id": opener}));
    assert!(has(&out, "create") && !has(&out, "load"));
    assert!(!out.iter().any(|v| v["cmd"] == "destroy" && v["id"] == opener));
    send(&mut c, json!({"ev": "sys_back"}));
    assert_eq!(c.active, opener);
}

#[test]
fn ui_is_sent_only_when_it_changes_and_back_closes_the_sheet_first() {
    let mut c = core("diff");
    let id = c.active;
    assert!(!has(&send(&mut c, json!({"ev": "progress", "id": 999, "value": 5})), "chrome_js"));
    let out = ui_msg(&mut c, json!({"type": "panel", "open": true, "kind": "menu"}));
    assert!(out.iter().any(|v| v["cmd"] == "chrome" && v["full"] == true));
    let out = send(&mut c, json!({"ev": "sys_back", "id": id}));
    assert!(!has(&out, "exit") && out.iter().any(|v| v["cmd"] == "chrome" && v["full"] == false));
    assert!(has(&send(&mut c, json!({"ev": "sys_back"})), "exit"));
}

#[test]
fn chrome_reuses_the_desktop_theme_editor() {
    let html = ui::chrome_html();
    for needed in ["function onThemeEdit", "function syncCustomize", ".cz-preset{", "data:image/png;base64,iVBOR"] {
        assert!(html.contains(needed), "{needed}");
    }
    assert!(!html.contains("__SHARED") && !html.contains("__ICON__") && !html.contains("function onPanelClick"));
}
