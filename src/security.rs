//! Browsing protection: anti-phishing heuristics/blocklist/OpenPhish feed and
//! the local warning page. WebView2's own SmartScreen reputation checking is
//! enabled separately through the WebView2 settings API (see app.rs).

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use crate::storage::Theme;
use crate::util::html_escape;

#[derive(Clone, Debug)]
pub(crate) struct Threat {
    pub(crate) reason: String,
}

#[derive(Default)]
pub(crate) struct SecurityState {
    pub(crate) antiphishing: bool,
    pub(crate) feed_enabled: bool,
    pub(crate) feed_urls: HashSet<String>,
    pub(crate) blocklist_urls: HashSet<String>,
    pub(crate) blocklist_hosts: HashSet<String>,
    pub(crate) allowed: HashSet<String>,
    pub(crate) feed_count: usize,
    pub(crate) feed_updated: u64,
    pub(crate) feed_status: String,
}

impl SecurityState {
    pub(crate) fn allow_once(&mut self, url: &str) {
        self.allowed.insert(normalize_url_key(url));
    }
    pub(crate) fn summary(&self) -> String {
        if !self.antiphishing {
            "Anti-phishing is off".into()
        } else if self.feed_count > 0 {
            format!("Anti-phishing active ({} feed entries)", self.feed_count)
        } else if self.feed_status.is_empty() {
            "Anti-phishing active".into()
        } else {
            format!("Anti-phishing active · {}", self.feed_status)
        }
    }
}

fn normalize_url_key(url: &str) -> String {
    let s = url.trim();
    let Some(idx) = s.find("://") else {
        return s.trim_end_matches('/').to_ascii_lowercase();
    };
    let (scheme, rest) = s.split_at(idx);
    let rest = &rest[3..];
    let (auth, tail) = match rest.find(['/', '?', '#']) {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, ""),
    };
    let auth = auth.to_ascii_lowercase();
    let mut out = format!("{}://{}{}", scheme.to_ascii_lowercase(), auth, tail);
    while out.ends_with('/') {
        out.pop();
    }
    out
}

/// Host portion of a URL authority without credentials or port. Bracketed
/// IPv6 literals keep their brackets (`[::1]:8080` -> `[::1]`).
fn authority_hostname(authority: &str) -> &str {
    let host = authority.rsplit('@').next().unwrap_or(authority);
    let host = if host.starts_with('[') {
        match host.find(']') {
            Some(end) => &host[..=end],
            None => host,
        }
    } else {
        host.split(':').next().unwrap_or(host)
    };
    host.trim_end_matches('.')
}

fn host_and_path(url: &str) -> Option<(String, String, String)> {
    let s = url.trim();
    let lower = s.to_ascii_lowercase();
    let rest = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"))?;
    let (auth_full, tail) = match rest.find(['/', '?', '#']) {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, ""),
    };
    let host = authority_hostname(auth_full);
    if host.is_empty() {
        return None;
    }
    let userinfo = if auth_full.contains('@') {
        auth_full.to_string()
    } else {
        String::new()
    };
    Some((host.to_string(), tail.to_string(), userinfo))
}

fn host_matches(host: &str, root: &str) -> bool {
    host == root || host.ends_with(&format!(".{root}"))
}

fn is_official(host: &str, brand: &str) -> bool {
    // Common legitimate domains for the brands we protect. Country TLDs for
    // Google/Microsoft/Amazon are covered with a pattern too.
    const ROOTS: &[(&str, &[&str])] = &[
        (
            "google",
            &[
                "google.com", "google.co.uk", "google.de", "google.fr", "google.pl", "google.ca",
                "google.com.ua", "google.com.au", "google.co.jp", "google.co.in", "google.es",
                "google.it", "google.nl", "google.se", "google.no", "google.dk", "google.fi",
                "google.cz", "google.sk", "google.at", "google.ch", "google.be", "google.pt",
                "google.ro", "google.bg", "google.gr", "google.hu", "google.ie", "google.co.nz",
                "google.co.za", "google.com.br", "google.com.mx", "google.com.tr", "google.ru",
                "google.co.kr", "google.com.sg", "google.com.hk", "google.com.tw",
                "google.com.ar", "google.com.co", "google.com.pe", "google.com.vn",
                "google.co.th", "google.co.id", "google.co.il", "google.com.my",
                "google.com.ph", "google.com.pk", "google.com.eg", "google.com.sa",
                "google.co.ae", "google.com.ng", "google.co.ke",
                "googleapis.com", "gstatic.com", "youtube.com", "youtu.be", "googleusercontent.com",
                "ggpht.com", "gmail.com",
            ],
        ),
        ("paypal", &["paypal.com", "paypal.me", "paypalobjects.com", "paypal.co.uk"]),
        (
            "microsoft",
            &[
                "microsoft.com", "live.com", "office.com", "office365.com", "outlook.com",
                "microsoftonline.com", "msn.com", "bing.com", "xbox.com", "azure.com",
                "microsoftstore.com", "sharepoint.com", "onedrive.com", "skype.com",
                "visualstudio.com", "windows.com", "windowsupdate.com",
            ],
        ),
        ("apple", &["apple.com", "icloud.com", "itunes.com"]),
        (
            "facebook",
            &["facebook.com", "fb.com", "messenger.com", "instagram.com", "whatsapp.com", "meta.com"],
        ),
        (
            "amazon",
            &[
                "amazon.com", "amazon.co.uk", "amazon.de", "amazon.fr", "amazon.pl", "amazon.es",
                "amazon.it", "amazon.ca", "amazon.com.au", "amazon.co.jp", "amazon.in",
                "amazon.com.br", "amazon.com.mx", "amazon.nl", "amazon.se", "amazon.com.tr",
                "amazonaws.com", "aws.amazon.com", "amazon.ua", "audible.com", "twitch.tv",
            ],
        ),
        ("netflix", &["netflix.com"]),
        ("steam", &["steampowered.com", "steamcommunity.com", "steamstatic.com", "valvesoftware.com"]),
        ("github", &["github.com", "githubusercontent.com", "github.io"]),
        ("telegram", &["telegram.org", "t.me", "telegram.me", "telegra.ph"]),
        ("discord", &["discord.com", "discord.gg", "discordapp.com"]),
        ("binance", &["binance.com", "binance.cloud", "binance.info"]),
        ("coinbase", &["coinbase.com"]),
        ("dropbox", &["dropbox.com", "dropboxusercontent.com"]),
        ("docusign", &["docusign.com", "docusign.net"]),
        ("linkedin", &["linkedin.com", "licdn.com"]),
        ("roblox", &["roblox.com", "rbxcdn.com"]),
        ("spotify", &["spotify.com", "scdn.co"]),
        ("tiktok", &["tiktok.com", "tiktokv.com"]),
    ];
    for (b, roots) in ROOTS {
        if *b == brand && roots.iter().any(|r| host_matches(host, r)) {
            return true;
        }
    }
    false
}

fn is_ip_literal(host: &str) -> bool {
    if host.starts_with('[') && host.ends_with(']') {
        return true;
    }
    let parts: Vec<&str> = host.split('.').collect();
    parts.len() == 4 && parts.iter().all(|p| !p.is_empty() && p.parse::<u8>().is_ok())
}

fn looks_like_login(tail: &str) -> bool {
    let t = tail.to_ascii_lowercase();
    [
        "login", "signin", "sign-in", "verify", "account", "secure", "password", "wallet",
        "banking", "auth", "recover", "unlock", "billing", "payment", "invoice",
    ]
    .iter()
    .any(|k| t.contains(k))
}

/// Checks a URL against anti-phishing data. Returns a reason when the caller
/// should show the warning interstitial instead of loading the page.
pub(crate) fn check_url(state: &SecurityState, raw_url: &str) -> Option<Threat> {
    if !state.antiphishing {
        return None;
    }
    let url = raw_url.trim();
    let lower = url.to_ascii_lowercase();
    if !(lower.starts_with("http://") || lower.starts_with("https://")) {
        return None;
    }
    let key = normalize_url_key(url);
    if state.allowed.contains(&key) {
        return None;
    }
    let (host, tail, userinfo) = host_and_path(url)?;
    if !userinfo.is_empty() && userinfo.contains('@') {
        return Some(Threat {
            reason: "The address contains a username before the site name. Everything before the @ sign is not the real website.".into(),
        });
    }
    if state.blocklist_urls.contains(&key)
        || state.feed_urls.contains(&key)
        || state
            .blocklist_hosts
            .iter()
            .any(|h| host_matches(&host, h.trim_start_matches("*.")))
    {
        return Some(Threat {
            reason: "This address is listed in a phishing/malware blocklist.".into(),
        });
    }
    if host.contains("xn--") || !host.is_ascii() {
        return Some(Threat {
            reason: "The domain name uses internationalized characters that can imitate another website (homograph attack).".into(),
        });
    }
    if is_ip_literal(&host) && looks_like_login(&tail) {
        return Some(Threat {
            reason: "A sign-in or payment page is hosted on a raw IP address instead of a real domain name.".into(),
        });
    }
    const BRANDS: &[&str] = &[
        "google", "paypal", "microsoft", "apple", "facebook", "instagram", "whatsapp", "amazon",
        "netflix", "steam", "github", "telegram", "discord", "binance", "coinbase", "dropbox",
        "docusign", "linkedin", "roblox", "spotify", "tiktok",
    ];
    for brand in BRANDS {
        if host.contains(brand) && !is_official(&host, brand) {
            return Some(Threat {
                reason: format!(
                    "The website name contains \"{brand}\" but is not an official {brand} domain. It may be trying to impersonate it."
                ),
            });
        }
    }
    // Excessive subdomains are a common trick to bury the real domain.
    if host.matches('.').count() >= 5 {
        let labels: Vec<&str> = host.split('.').collect();
        let brandish = labels.iter().any(|l| {
            ["login", "secure", "verify", "account", "update", "support", "signin"].contains(l)
        });
        if brandish {
            return Some(Threat {
                reason: "The address has an unusually deep subdomain chain with a sign-in keyword, a common phishing pattern.".into(),
            });
        }
    }
    None
}

pub(crate) fn load_blocklist(profile: &Path, state: &mut SecurityState) {
    let path = profile.join("blocklist.txt");
    let Ok(text) = std::fs::read_to_string(path) else {
        return;
    };
    for raw in text.lines() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if line.contains("://") {
            // Exact URL lines only block that URL, not the whole host.
            state.blocklist_urls.insert(normalize_url_key(line));
        } else {
            let host = line.trim_end_matches('.').to_ascii_lowercase();
            if !host.is_empty() {
                state.blocklist_hosts.insert(host);
            }
        }
    }
}

fn parse_feed_into(text: &str, state: &mut SecurityState) -> usize {
    let mut set = HashSet::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.to_ascii_lowercase().starts_with("http") {
            set.insert(normalize_url_key(line));
        }
    }
    let count = set.len();
    state.feed_urls = set;
    state.feed_count = count;
    count
}

pub(crate) fn load_cached_feed(profile: &Path, state: &mut SecurityState) {
    if let Ok(text) = std::fs::read_to_string(profile.join("phishing_feed.txt")) {
        let n = parse_feed_into(&text, state);
        if n > 0 {
            state.feed_status = format!("feed cached ({n})");
        }
    }
}

/// Refreshes the public OpenPhish feed in the background (max once every
/// 6 hours). Network failure keeps the cached copy; heuristics stay active.
pub(crate) fn spawn_feed_refresh(profile: PathBuf, shared: Arc<Mutex<SecurityState>>) {
    std::thread::spawn(move || {
        let cache = profile.join("phishing_feed.txt");
        let fresh = std::fs::metadata(&cache)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| SystemTime::now().duration_since(t).ok())
            .map(|d| d < Duration::from_secs(6 * 3600))
            .unwrap_or(false);
        if fresh {
            return;
        }
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(12)))
            .build()
            .new_agent();
        let text = agent
            .get("https://openphish.com/feed.txt")
            .header("User-Agent", "KikyaBrowser")
            .call()
            .ok()
            .and_then(|mut r| r.body_mut().read_to_string().ok());
        if let Some(text) = text {
            let n_lines = text.lines().filter(|l| l.trim().starts_with("http")).count();
            if n_lines > 0 {
                let mut st = shared.lock().unwrap_or_else(|e| e.into_inner());
                // The user may have disabled the feed while the request was
                // in flight; do not apply or cache it in that case.
                if !st.feed_enabled || !st.antiphishing {
                    return;
                }
                let _ = std::fs::write(&cache, &text);
                let n = parse_feed_into(&text, &mut st);
                st.feed_status = format!("OpenPhish blocklist · {n} entries");
                st.feed_updated = crate::util::now_epoch();
            }
        } else {
            let mut st = shared.lock().unwrap_or_else(|e| e.into_inner());
            if st.antiphishing && st.feed_enabled && st.feed_count == 0 {
                st.feed_status = "offline heuristics".into();
            }
        }
    });
}

/// Opaque per-block token embedded in the warning page. `security_continue`
/// is only accepted for the tab that is currently showing this exact warning.
pub(crate) fn new_token() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(1);
    format!(
        "{:x}{:x}",
        crate::util::now_millis(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    )
}

/// Local interstitial shown instead of loading a suspicious URL.
pub(crate) fn warning_html(url: &str, reason: &str, theme: &Theme, token: &str) -> String {
    let dark = crate::theme::is_dark_surface(&theme.surface);
    let surface = html_escape(&theme.surface);
    let accent = html_escape(&theme.accent);
    let accent2 = html_escape(&theme.accent2);
    let font = html_escape(&theme.font_family);
    let accent_rgb = crate::theme::parse_hex(&theme.accent).unwrap_or((168, 199, 250));
    let on_primary = if crate::theme::rel_lum(accent_rgb) > 0.45 { "#0d1420" } else { "#ffffff" };
    let on = if dark { "#f3f4f6" } else { "#16181d" };
    let muted = if dark { "rgba(243,244,246,.62)" } else { "rgba(22,24,29,.62)" };
    let card = if dark { "rgba(255,255,255,.045)" } else { "rgba(0,0,0,.035)" };
    let border = if dark { "rgba(255,255,255,.12)" } else { "rgba(0,0,0,.12)" };
    let url_s = html_escape(url);
    let reason_s = html_escape(reason);
    // Buttons carry their IPC payload as data-ipc; one tiny delegated listener
    // forwards it, so no per-button script functions or JS URL literals.
    let back_ipc = html_escape(r#"{"type":"security_back"}"#);
    let cont_json = serde_json::json!({
        "type": "security_continue",
        "url": url,
        "token": token,
    })
    .to_string();
    let cont_ipc = html_escape(&cont_json);
    format!(
        r##"<!doctype html><html><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>Security warning</title><style>
:root{{color-scheme:{scheme}}}
*{{box-sizing:border-box}}
html,body{{height:100%}}
body{{margin:0;background:radial-gradient(900px 420px at 12% 0%,color-mix(in srgb,{accent2} 12%,transparent),transparent 62%),{surface};color:{on};font-family:"{font}","Segoe UI Variable Text","Segoe UI",system-ui,-apple-system,sans-serif;display:flex;align-items:center;justify-content:center;padding:32px}}
.wrap{{width:min(640px,100%)}}
.badge{{width:52px;height:52px;border-radius:14px;display:flex;align-items:center;justify-content:center;background:rgba(239,68,68,.14);color:#ef4444;margin-bottom:22px}}
.badge svg{{width:27px;height:27px;fill:none;stroke:currentColor;stroke-width:1.8;stroke-linecap:round;stroke-linejoin:round}}
h1{{font-size:26px;line-height:1.2;letter-spacing:-.02em;font-weight:650;margin:0 0 10px}}
.lead{{color:{muted};font-size:15px;line-height:1.55;margin:0 0 22px;max-width:56ch}}
.card{{background:{card};border:1px solid {border};border-radius:14px;padding:16px 18px;margin-bottom:24px}}
.lab{{font-size:11px;text-transform:uppercase;letter-spacing:.08em;color:{muted};margin-bottom:6px}}
.host{{font-size:14px;font-weight:600;word-break:break-all;margin-bottom:10px}}
.url{{font-size:12.5px;color:{muted};word-break:break-all;line-height:1.5;font-family:ui-monospace,Consolas,monospace}}
.reason{{margin-top:12px;padding-top:12px;border-top:1px solid {border};font-size:13px;line-height:1.5;color:{on}}}
.actions{{display:flex;gap:10px;flex-wrap:wrap}}
button{{font:inherit;font-size:14px;font-weight:600;border-radius:10px;padding:11px 18px;cursor:pointer;border:1px solid transparent}}
.primary{{background:{accent};color:{on_primary};border-color:transparent}}
.primary:active{{transform:translateY(1px)}}
.ghost{{background:transparent;color:{muted};border-color:{border}}}
.ghost:hover{{color:{on};border-color:{muted}}}
</style></head><body><div class="wrap">
<div class="badge"><svg viewBox="0 0 24 24"><path d="M12 3l7 3v5c0 4.6-2.9 8.4-7 9.8C7.9 19.4 5 15.6 5 11V6l7-3z"/><path d="M12 8v4.5"/><circle cx="12" cy="16" r=".8" fill="currentColor" stroke="none"/></svg></div>
<h1>This site may be unsafe</h1>
<p class="lead">Kikya Browser stopped loading this page because it matched an anti-phishing warning. Attackers use pages like this to steal passwords, payment details or accounts.</p>
<div class="card">
<div class="lab">Address</div>
<div class="host">{host}</div>
<div class="url">{url_s}</div>
<div class="reason">{reason_s}</div>
</div>
<div class="actions">
<button class="primary" id="back" data-ipc="{back_ipc}">Back to safety</button>
<button class="ghost" id="cont" data-ipc="{cont_ipc}">Continue anyway (not recommended)</button>
</div>
</div><script>
document.addEventListener('click',function(e){{
  var t=e.target&&e.target.closest?e.target.closest('[data-ipc]'):null;
  if(!t) return;
  try{{window.ipc.postMessage(t.dataset.ipc);}}catch(err){{}}
}});
</script></body></html>"##,
        scheme = if dark { "dark" } else { "light" },
        surface = surface,
        accent2 = accent2,
        font = font,
        on = on,
        muted = muted,
        card = card,
        border = border,
        accent = accent,
        on_primary = on_primary,
        host = html_escape(url_host(url).as_deref().unwrap_or(url)),
        url_s = url_s,
        reason_s = reason_s,
        back_ipc = back_ipc,
        cont_ipc = cont_ipc,
    )
}

fn url_host(url: &str) -> Option<String> {
    let lower = url.trim().to_ascii_lowercase();
    let rest = lower.strip_prefix("https://").or_else(|| lower.strip_prefix("http://"))?;
    let auth = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    let host = authority_hostname(auth);
    if host.is_empty() {
        None
    } else {
        Some(host.to_string())
    }
}
