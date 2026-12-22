//! Talking to model providers: request formats, streamed replies, error
//! classification and fallback. No browser types here, so it is tested against
//! a local server.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Kind {
    Anthropic,
    /// OpenAI, OpenRouter, DeepSeek and every compatible server.
    OpenAi,
    Gemini,
}

/// Name, request format and address of the known providers.
pub(crate) const PRESETS: &[(&str, Kind, &str)] = &[
    ("Anthropic", Kind::Anthropic, "https://api.anthropic.com/v1"),
    ("OpenAI", Kind::OpenAi, "https://api.openai.com/v1"),
    ("OpenRouter", Kind::OpenAi, "https://openrouter.ai/api/v1"),
    ("DeepSeek", Kind::OpenAi, "https://api.deepseek.com/v1"),
    ("Google Gemini", Kind::Gemini, "https://generativelanguage.googleapis.com/v1beta"),
    ("Custom (OpenAI compatible)", Kind::OpenAi, ""),
];

#[derive(Serialize, Deserialize, Clone, Debug)]
pub(crate) struct Provider {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) kind: Kind,
    pub(crate) base: String,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub(crate) struct Message {
    /// "user" or "assistant".
    pub(crate) role: String,
    pub(crate) text: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(crate) model: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(crate) enum Status {
    #[default]
    Unknown,
    Available,
    LowLimit,
    RateLimited,
    QuotaExhausted,
    Unavailable,
}

impl Status {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Status::Unknown => "Unknown",
            Status::Available => "Available",
            Status::LowLimit => "Low limit",
            Status::RateLimited => "Rate limited",
            Status::QuotaExhausted => "Quota exhausted",
            Status::Unavailable => "Unavailable",
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Failure {
    pub(crate) status: Status,
    pub(crate) reason: String,
    /// Another model may be tried. False when a repeat could be billed twice
    /// or the request itself is at fault.
    pub(crate) fallback: bool,
    /// How long to leave this model alone.
    pub(crate) cooldown: Duration,
}

/// One model ready to be called.
pub(crate) struct Candidate {
    pub(crate) provider: Provider,
    pub(crate) model: String,
    pub(crate) key: String,
}

impl Candidate {
    pub(crate) fn id(&self) -> String {
        model_id(&self.provider.id, &self.model)
    }
}

pub(crate) fn model_id(provider: &str, model: &str) -> String {
    format!("{provider}/{model}")
}

pub(crate) struct Reply {
    pub(crate) index: usize,
    pub(crate) text: String,
    /// Why the answer stopped early, shown under it.
    pub(crate) note: Option<String>,
    pub(crate) status: Status,
    /// Remaining quota as the provider reported it, or empty.
    pub(crate) quota: String,
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_recv_response(Some(Duration::from_secs(120)))
        .timeout_recv_body(Some(Duration::from_secs(600)))
        // A redirect could carry the key somewhere else.
        .max_redirects(0)
        .http_status_as_error(false)
        .build()
        .into()
}

fn headers<T>(
    mut request: ureq::RequestBuilder<T>,
    provider: &Provider,
    key: &str,
) -> ureq::RequestBuilder<T> {
    match provider.kind {
        Kind::Anthropic => {
            request = request
                .header("x-api-key", key)
                .header("anthropic-version", "2026-10-21");
        }
        Kind::Gemini => request = request.header("x-goog-api-key", key),
        // Local servers often need no key.
        Kind::OpenAi if !key.is_empty() => {
            request = request.header("Authorization", format!("Bearer {key}"));
        }
        Kind::OpenAi => {}
    }
    request
}

/// Keys only travel over TLS, except to this machine.
fn base(provider: &Provider) -> Result<String, Failure> {
    kikya_cloud::check_server(&provider.base).map_err(|_| Failure {
        status: Status::Unavailable,
        reason: "The API address must start with https://".into(),
        fallback: true,
        cooldown: Duration::ZERO,
    })
}

fn request_body(c: &Candidate, system: &str, messages: &[Message]) -> (String, Value) {
    match c.provider.kind {
        Kind::Anthropic => (
            "/messages".into(),
            json!({
                "model": c.model, "max_tokens": 16000, "stream": true, "system": system,
                "messages": messages.iter().map(|m| json!({"role": m.role, "content": m.text})).collect::<Vec<_>>(),
            }),
        ),
        Kind::OpenAi => {
            let mut all = vec![json!({"role": "system", "content": system})];
            all.extend(messages.iter().map(|m| json!({"role": m.role, "content": m.text})));
            (
                "/chat/completions".into(),
                json!({"model": c.model, "stream": true, "messages": all}),
            )
        }
        Kind::Gemini => (
            format!("/models/{}:streamGenerateContent?alt=sse", c.model),
            json!({
                "systemInstruction": {"parts": [{"text": system}]},
                "contents": messages.iter().map(|m| json!({
                    "role": if m.role == "assistant" { "model" } else { "user" },
                    "parts": [{"text": m.text}],
                })).collect::<Vec<_>>(),
            }),
        ),
    }
}

fn error_text(body: &str) -> (String, String) {
    let v: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let e = if v.is_array() { &v[0]["error"] } else { &v["error"] };
    let kind = ["type", "code", "status"]
        .iter()
        .filter_map(|k| e[*k].as_str())
        .collect::<Vec<_>>()
        .join(" ");
    let message = e["message"].as_str().or_else(|| e.as_str()).unwrap_or("");
    (kind, message.chars().take(300).collect())
}

/// What an HTTP error means for this model.
pub(crate) fn classify(code: u16, body: &str, retry_after: Option<u64>) -> Failure {
    let (kind, message) = error_text(body);
    let all = format!("{kind} {message}").to_lowercase();
    let out_of_money = ["insufficient_quota", "billing_error", "credit balance", "insufficient balance", "insufficient credits"]
        .iter()
        .any(|w| all.contains(w));
    let (status, fallback, cooldown, what) = if code == 402 || out_of_money {
        (Status::QuotaExhausted, true, 3600, "Quota or balance exhausted")
    } else if code == 429 {
        (Status::RateLimited, true, retry_after.unwrap_or(60).min(3600), "Rate limit reached")
    } else if code == 401 || code == 403 {
        (Status::Unavailable, true, 600, "The key was rejected or has no access")
    } else if code == 404 {
        (Status::Unavailable, true, 600, "Model or endpoint not found")
    } else if code >= 500 {
        (Status::Unavailable, true, 30, "The provider has a temporary problem")
    } else {
        // Another model would refuse the same request, or hide the mistake.
        (Status::Unknown, false, 0, "The request was not accepted")
    };
    let reason = if message.is_empty() {
        format!("{what} (HTTP {code})")
    } else {
        format!("{what} (HTTP {code}): {message}")
    };
    Failure { status, reason, fallback, cooldown: Duration::from_secs(cooldown) }
}

fn network(e: ureq::Error) -> Failure {
    // Only retry elsewhere if the request certainly never arrived.
    let not_sent = match &e {
        ureq::Error::HostNotFound | ureq::Error::ConnectionFailed => true,
        ureq::Error::Io(io) => io.kind() == std::io::ErrorKind::ConnectionRefused,
        ureq::Error::Timeout(t) => matches!(t, ureq::Timeout::Connect | ureq::Timeout::Resolve),
        _ => false,
    };
    Failure {
        status: Status::Unavailable,
        reason: format!("Network error: {e}"),
        fallback: not_sent,
        cooldown: Duration::from_secs(30),
    }
}

/// Text carried by one server-sent event, or the reason the stream stopped.
fn read_event(kind: Kind, v: &Value) -> (Option<&str>, Option<String>) {
    if let Some(message) = v["error"]["message"].as_str() {
        return (None, Some(message.to_string()));
    }
    let (text, stop) = match kind {
        Kind::Anthropic => (
            v["delta"]["text"].as_str(),
            v["delta"]["stop_reason"].as_str(),
        ),
        Kind::OpenAi => (
            v["choices"][0]["delta"]["content"].as_str(),
            v["choices"][0]["finish_reason"].as_str(),
        ),
        Kind::Gemini => (
            v["candidates"][0]["content"]["parts"][0]["text"].as_str(),
            v["candidates"][0]["finishReason"].as_str(),
        ),
    };
    let note = stop.and_then(|s| match s {
        "end_turn" | "stop" | "STOP" | "stop_sequence" => None,
        "max_tokens" | "length" | "MAX_TOKENS" => Some("The answer hit the length limit.".to_string()),
        "refusal" | "content_filter" | "SAFETY" => Some("The model declined to continue.".to_string()),
        other => Some(format!("Stopped: {other}")),
    });
    (text, note)
}

/// Remaining quota from rate limit headers. `true` when under a tenth is left.
fn quota(header: impl Fn(&str) -> Option<String>) -> (String, bool) {
    let mut parts = Vec::new();
    let mut low = false;
    for (what, remaining, limit) in [
        ("requests", "anthropic-ratelimit-requests-remaining", "anthropic-ratelimit-requests-limit"),
        ("tokens", "anthropic-ratelimit-tokens-remaining", "anthropic-ratelimit-tokens-limit"),
        ("requests", "x-ratelimit-remaining-requests", "x-ratelimit-limit-requests"),
        ("tokens", "x-ratelimit-remaining-tokens", "x-ratelimit-limit-tokens"),
    ] {
        let number = |name| header(name).and_then(|v| v.parse::<u64>().ok());
        if let (Some(left), Some(all)) = (number(remaining), number(limit)) {
            low |= all > 0 && left < all / 10;
            parts.push(format!("{left} of {all} {what} left"));
        }
    }
    (parts.join(", "), low)
}

/// Text, note under it, remaining quota, whether it is low; or the failure
/// with whatever text had arrived.
type Answer = Result<(String, Option<String>, String, bool), (Failure, String)>;

/// Anthropic's own server can hand a refused request to another of its models.
fn server_fallback(c: &Candidate) -> bool {
    c.provider.kind == Kind::Anthropic
        && c.provider.base.starts_with("https://api.anthropic.com")
        && ["claude-fable-5", "claude-opus-5", "claude-sonnet-5"]
            .iter()
            .any(|m| c.model.starts_with(m))
}

/// Calls one model, passing text to `on_text` as it arrives.
fn call(
    c: &Candidate,
    system: &str,
    messages: &[Message],
    stop: &AtomicBool,
    on_text: &mut dyn FnMut(&str),
) -> Answer {
    let none = |f| (f, String::new());
    let (path, mut body) = request_body(c, system, messages);
    let url = format!("{}{path}", base(&c.provider).map_err(none)?);
    let mut request = headers(agent().post(url), &c.provider, &c.key)
        .header("Content-Type", "application/json");
    if server_fallback(c) {
        body["fallbacks"] = json!("default");
        request = request.header("anthropic-beta", "server-side-fallback-2026-07-01");
    }
    let mut response = request.send(body.to_string()).map_err(|e| none(network(e)))?;
    let code = response.status().as_u16();
    let header = |name: &str| {
        response.headers().get(name).and_then(|v| v.to_str().ok()).map(str::to_string)
    };
    if code != 200 {
        let retry = header("retry-after").and_then(|v| v.parse().ok());
        let body = response.body_mut().read_to_string().unwrap_or_default();
        return Err(none(classify(code, &body, retry)));
    }
    let (quota, low) = quota(header);
    let mut text = String::new();
    let mut note = None;
    let reader = BufReader::new(response.body_mut().as_reader());
    for line in reader.lines() {
        if stop.load(Ordering::Relaxed) {
            note = Some("Stopped.".to_string());
            break;
        }
        let broken = |reason: String| Failure {
            status: Status::Unavailable,
            reason,
            // The request was accepted and may be billed.
            fallback: false,
            cooldown: Duration::from_secs(30),
        };
        let line = line.map_err(|e| (broken(format!("Connection lost: {e}")), text.clone()))?;
        let Some(data) = line.strip_prefix("data:") else { continue };
        let Ok(v) = serde_json::from_str::<Value>(data.trim()) else { continue };
        if v["type"] == "error" || v.get("error").is_some_and(|e| !e.is_null()) {
            let (_, message) = error_text(data.trim());
            return Err((broken(format!("The provider stopped the answer: {message}")), text));
        }
        let (delta, stopped) = read_event(c.provider.kind, &v);
        if let Some(delta) = delta {
            text.push_str(delta);
            on_text(delta);
        }
        note = stopped.or(note);
    }
    Ok((text, note, quota, low))
}

/// Tries the candidates in order, each at most once, skipping those still
/// cooling down. `on_failure` hears about every model that was passed over.
pub(crate) fn run(
    candidates: &[Candidate],
    cooling: &HashMap<String, Instant>,
    system: &str,
    messages: &[Message],
    stop: &AtomicBool,
    on_text: &mut dyn FnMut(&str),
    on_failure: &mut dyn FnMut(usize, &Failure),
) -> Result<Reply, (Failure, String)> {
    let mut last = Failure {
        status: Status::Unknown,
        reason: if candidates.is_empty() {
            "No model is configured.".into()
        } else {
            "All models are cooling down after errors. Press Retry to try now.".into()
        },
        fallback: true,
        cooldown: Duration::ZERO,
    };
    let now = Instant::now();
    for (index, c) in candidates.iter().enumerate() {
        if cooling.get(&c.id()).is_some_and(|until| *until > now) {
            continue;
        }
        match call(c, system, messages, stop, on_text) {
            Ok((text, note, quota, low)) => {
                let status = if low { Status::LowLimit } else { Status::Available };
                return Ok(Reply { index, text, note, status, quota });
            }
            Err((failure, partial)) => {
                on_failure(index, &failure);
                if !failure.fallback || !partial.is_empty() {
                    return Err((failure, partial));
                }
                last = failure;
            }
        }
    }
    Err((last, String::new()))
}

/// The models the provider reports. Costs nothing and proves the key works.
pub(crate) fn list_models(provider: &Provider, key: &str) -> Result<Vec<String>, Failure> {
    let limit = match provider.kind {
        Kind::Anthropic => "?limit=1000",
        Kind::Gemini => "?pageSize=1000",
        Kind::OpenAi => "",
    };
    let url = format!("{}/models{limit}", base(provider)?);
    let mut response = headers(agent().get(url), provider, key).call().map_err(network)?;
    let code = response.status().as_u16();
    let body = response
        .body_mut()
        .with_config()
        .limit(8 * 1024 * 1024)
        .read_to_string()
        .map_err(network)?;
    if code != 200 {
        return Err(classify(code, &body, None));
    }
    let v: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    let gemini = provider.kind == Kind::Gemini;
    let list = v[if gemini { "models" } else { "data" }].as_array();
    let Some(list) = list else {
        return Err(Failure {
            status: Status::Unknown,
            reason: "The server answered without a model list".into(),
            fallback: false,
            cooldown: Duration::ZERO,
        });
    };
    Ok(list
        .iter()
        .filter(|m| {
            !gemini
                || m["supportedGenerationMethods"]
                    .as_array()
                    .is_some_and(|a| a.iter().any(|s| s == "generateContent"))
        })
        .filter_map(|m| m[if gemini { "name" } else { "id" }].as_str())
        .map(|id| id.trim_start_matches("models/").to_string())
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    /// Answers each connection with the next canned response.
    fn server(responses: Vec<(u16, &'static str, &'static str)>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for (code, extra, body) in responses {
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = Vec::new();
                let mut buffer = [0; 4096];
                loop {
                    let n = stream.read(&mut buffer).unwrap();
                    request.extend_from_slice(&buffer[..n]);
                    let text = String::from_utf8_lossy(&request).to_lowercase();
                    if let Some((head, sent)) = text.split_once("\r\n\r\n") {
                        let length = head
                            .lines()
                            .find_map(|l| l.strip_prefix("content-length: "))
                            .and_then(|v| v.parse::<usize>().ok())
                            .unwrap_or(0);
                        if sent.len() >= length || n == 0 {
                            break;
                        }
                    }
                }
                write!(stream, "HTTP/1.1 {code} X\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            }
        });
        url
    }

    fn candidate(kind: Kind, base: &str, model: &str) -> Candidate {
        let provider = Provider { id: model.into(), name: model.into(), kind, base: base.into() };
        Candidate { provider, model: model.into(), key: "k".into() }
    }

    fn ask(candidates: &[Candidate]) -> (Result<Reply, (Failure, String)>, Vec<usize>, String) {
        let messages = [Message { role: "user".into(), text: "hi".into(), model: String::new() }];
        let (mut streamed, mut failed) = (String::new(), Vec::new());
        let result = run(
            candidates,
            &HashMap::new(),
            "s",
            &messages,
            &AtomicBool::new(false),
            &mut |t| streamed.push_str(t),
            &mut |i, _| failed.push(i),
        );
        (result, failed, streamed)
    }

    const OPENAI: &str = "data: {\"choices\":[{\"delta\":{\"content\":\"Hel\"}}]}\n\ndata: {\"choices\":[{\"delta\":{\"content\":\"lo\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";
    const ANTHROPIC: &str = "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"Hello\"}}\n\nevent: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"max_tokens\"}}\n\n";

    #[test]
    fn an_exhausted_model_hands_over_to_the_next_one() {
        let first = server(vec![(429, "", r#"{"error":{"type":"insufficient_quota","message":"no money"}}"#)]);
        let second = server(vec![(200, "anthropic-ratelimit-requests-remaining: 1\r\nanthropic-ratelimit-requests-limit: 100\r\n", ANTHROPIC)]);
        let (result, failed, streamed) = ask(&[
            candidate(Kind::OpenAi, &first, "a"),
            candidate(Kind::Anthropic, &second, "b"),
        ]);
        let reply = result.ok().unwrap();
        assert_eq!((reply.index, reply.text.as_str(), streamed.as_str()), (1, "Hello", "Hello"));
        assert_eq!(failed, [0]);
        assert_eq!(reply.status, Status::LowLimit);
        assert!(reply.note.is_some() && reply.quota.contains("1 of 100"));
    }

    #[test]
    fn a_bad_request_is_not_retried_and_all_failing_is_reported() {
        let bad = server(vec![(400, "", r#"{"error":{"message":"too long"}}"#)]);
        let (result, failed, _) = ask(&[candidate(Kind::OpenAi, &bad, "a"), candidate(Kind::OpenAi, "http://127.0.0.1:1", "b")]);
        assert!(result.is_err_and(|(f, _)| !f.fallback && f.reason.contains("too long")));
        assert_eq!(failed, [0]);
        let down = server(vec![(503, "", "{}")]);
        let (result, failed, _) = ask(&[candidate(Kind::OpenAi, "http://127.0.0.1:1", "a"), candidate(Kind::OpenAi, &down, "b")]);
        assert!(result.is_err());
        assert_eq!(failed, [0, 1]);
    }

    #[test]
    fn openai_and_gemini_streams_are_read() {
        let openai = server(vec![(200, "", OPENAI)]);
        assert_eq!(ask(&[candidate(Kind::OpenAi, &openai, "a")]).0.ok().unwrap().text, "Hello");
        let gemini = server(vec![(200, "", "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"Hi\"}]},\"finishReason\":\"STOP\"}]}\r\n\r\n")]);
        let reply = ask(&[candidate(Kind::Gemini, &gemini, "g")]).0.ok().unwrap();
        assert_eq!((reply.text.as_str(), reply.note), ("Hi", None));
    }

    #[test]
    fn errors_are_told_apart_and_keys_need_tls() {
        assert_eq!(classify(429, "{}", Some(7)).cooldown, Duration::from_secs(7));
        assert_eq!(classify(429, "{}", None).status, Status::RateLimited);
        assert_eq!(classify(402, "", None).status, Status::QuotaExhausted);
        assert_eq!(classify(400, r#"{"error":{"message":"Your credit balance is too low"}}"#, None).status, Status::QuotaExhausted);
        assert!(classify(401, "", None).fallback && classify(529, "", None).fallback);
        let (result, ..) = ask(&[candidate(Kind::OpenAi, "http://example.org", "a")]);
        assert!(result.is_err_and(|(f, _)| f.reason.contains("https")));
    }
}
