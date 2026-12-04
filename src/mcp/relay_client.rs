//! Outbound link from the app to a Rustudio MCP relay (`scripts/mcp-relay.mjs`).
//!
//! The local MCP server only listens on 127.0.0.1, so an AI client in the
//! cloud can't reach a phone. This client dials OUT over a WebSocket to a
//! relay on a public host, registers a session, and forwards every JSON-RPC
//! request the relay hands it to the local server (`POST 127.0.0.1:<port>/mcp`
//! with the local bearer token). Permissions, confirmations and tools are the
//! local server's and the editor's, unchanged.
//!
//! Frames match `src/mcp/web_transport.rs` (the browser build) and the relay:
//! `register`, `registered`, `request`, `response`, `clients`, `auth_request`,
//! `auth_decision`, `settings`, `ping`, `error`.

use std::collections::{HashMap, VecDeque};
use std::net::{IpAddr, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value as J};
use tungstenite::client::IntoClientRequest;
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Message, WebSocket};

/// The relay's WebSocket path.
pub const WS_PATH: &str = "/__mcp_ws";

const READ_TICK: Duration = Duration::from_millis(100);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(15);
const PING_EVERY: Duration = Duration::from_secs(25);
const CALL_TIMEOUT: Duration = Duration::from_secs(20 * 60);
/// Calls forwarded to the local server at the same time.
const MAX_INFLIGHT: usize = 32;
/// Largest answer taken from the local server.
const MAX_ANSWER: u64 = 64 << 20;
/// A link that lived this long starts the retry delay over.
const STABLE_AFTER: Duration = Duration::from_secs(30);

/// Wakes the UI (egui's `request_repaint`).
pub type Repaint = Arc<dyn Fn() + Send + Sync>;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum RelayState {
    #[default]
    Connecting,
    Connected,
    Reconnecting { attempt: u32, reason: String },
}

/// An OAuth client asking the person (in the app) to let it in.
#[derive(Clone, Debug)]
pub struct PendingAuth {
    pub auth_id: String,
    pub client_name: String,
    pub client_id: String,
    pub asked: Instant,
}

/// An OAuth client the relay has paired (revocable).
#[derive(Clone, Debug)]
pub struct OAuthClient {
    pub client_id: String,
    pub name: String,
}

pub struct RelayConfig {
    /// `ws(s)://host/__mcp_ws`, from [`normalize_ws_url`].
    pub ws_url: String,
    pub session_id: String,
    /// The local MCP token: owns the session on the relay and is sent to the
    /// local server.
    pub token: String,
    pub require_token: bool,
    /// The local MCP server's port on 127.0.0.1.
    pub local_port: u16,
}

#[derive(Default)]
struct Shared {
    state: RelayState,
    mcp_url: Option<String>,
    auth: VecDeque<PendingAuth>,
    clients: Vec<String>,
    oauth: Vec<OAuthClient>,
    token: String,
    require_token: bool,
}

pub struct RelayClient {
    shared: Arc<Mutex<Shared>>,
    out: Sender<J>,
    stop: Arc<AtomicBool>,
    ws_url: String,
    session_id: String,
    port: u16,
}

impl Drop for RelayClient {
    fn drop(&mut self) {
        // The thread sees this within one read tick and closes the socket.
        self.stop.store(true, Ordering::Release);
    }
}

impl RelayClient {
    pub fn start(cfg: RelayConfig, repaint: Repaint) -> RelayClient {
        let shared = Arc::new(Mutex::new(Shared {
            token: cfg.token.clone(),
            require_token: cfg.require_token,
            ..Shared::default()
        }));
        let (out, rx) = channel::<J>();
        let stop = Arc::new(AtomicBool::new(false));
        let client = RelayClient {
            shared: shared.clone(),
            out: out.clone(),
            stop: stop.clone(),
            ws_url: cfg.ws_url.clone(),
            session_id: cfg.session_id.clone(),
            port: cfg.local_port,
        };
        let spawned = std::thread::Builder::new().name("mcp-relay".into()).spawn({
            let shared = shared.clone();
            move || run(cfg, shared, rx, out, stop, repaint)
        });
        if let Err(e) = spawned {
            if let Ok(mut s) = shared.lock() {
                s.state = RelayState::Reconnecting { attempt: 0, reason: format!("could not start the relay thread: {e}") };
            }
        }
        client
    }

    /// Whether this link was made for these settings (otherwise restart it).
    pub fn matches(&self, ws_url: &str, session_id: &str, local_port: u16) -> bool {
        self.ws_url == ws_url && self.session_id == session_id && self.port == local_port
    }

    pub fn state(&self) -> RelayState {
        self.shared.lock().map(|s| s.state.clone()).unwrap_or_default()
    }

    /// The link to paste into an AI client (`https://<relay>/__mcp/<session>`),
    /// known once the relay has accepted the session.
    pub fn mcp_url(&self) -> Option<String> {
        self.shared.lock().ok().and_then(|s| s.mcp_url.clone())
    }

    pub fn client_names(&self) -> Vec<String> {
        self.shared.lock().map(|s| s.clients.clone()).unwrap_or_default()
    }

    pub fn oauth_clients(&self) -> Vec<OAuthClient> {
        self.shared.lock().map(|s| s.oauth.clone()).unwrap_or_default()
    }

    pub fn drain_auth_requests(&self) -> Vec<PendingAuth> {
        self.shared.lock().map(|mut s| s.auth.drain(..).collect()).unwrap_or_default()
    }

    pub fn send_auth_decision(&self, auth_id: &str, approved: bool) {
        let _ = self.out.send(json!({ "type": "auth_decision", "auth_id": auth_id, "approved": approved }));
    }

    pub fn revoke_client(&self, client_id: &str) {
        let _ = self.out.send(json!({ "type": "revoke_client", "client_id": client_id }));
    }

    pub fn revoke_all(&self) {
        let _ = self.out.send(json!({ "type": "revoke_all" }));
    }

    /// Tells the relay (and the forwarder) about a changed token.
    pub fn sync_settings(&self, token: &str, require_token: bool) {
        let changed = match self.shared.lock() {
            Ok(mut s) => {
                let changed = s.token != token || s.require_token != require_token;
                if changed {
                    s.token = token.to_string();
                    s.require_token = require_token;
                }
                changed
            }
            Err(_) => false,
        };
        if changed {
            let _ = self.out.send(settings_frame(token, require_token));
        }
    }
}

// ----------------------------------------------------------------------------
// Pure helpers

/// The relay's WebSocket URL from what the person typed: `https://host`,
/// `wss://host/__mcp_ws`, `host.example.com`, … Plain `http`/`ws` is only
/// accepted for local addresses, because the token travels to the relay.
pub fn normalize_ws_url(input: &str) -> Result<String, String> {
    let s = input.trim();
    if s.is_empty() {
        return Err("Relay URL is empty".into());
    }
    if s.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("Relay URL must not contain spaces".into());
    }
    if s.contains('?') || s.contains('#') {
        return Err("Relay URL must not have a query or fragment".into());
    }
    let (scheme, rest) = match s.split_once("://") {
        Some((scheme, rest)) => (scheme.to_ascii_lowercase(), rest),
        None => ("wss".to_string(), s),
    };
    let secure = match scheme.as_str() {
        "https" | "wss" => true,
        "http" | "ws" => false,
        other => return Err(format!("Unsupported scheme {other}:// (use https://)")),
    };
    let (authority, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, ""),
    };
    if authority.is_empty() || authority.contains('@') {
        return Err("Relay URL needs a host".into());
    }
    let host = host_of(authority);
    if host.is_empty() {
        return Err("Relay URL needs a host".into());
    }
    if !secure && !is_local_host(host) {
        return Err("Use https:// for a remote relay (plain http:// is only for local addresses)".into());
    }
    let path = path.trim_end_matches('/');
    let path = if path.ends_with(WS_PATH) { path.to_string() } else { format!("{path}{WS_PATH}") };
    Ok(format!("{}://{authority}{path}", if secure { "wss" } else { "ws" }))
}

fn host_of(authority: &str) -> &str {
    if let Some(inner) = authority.strip_prefix('[') {
        return inner.split(']').next().unwrap_or("");
    }
    authority.split(':').next().unwrap_or("")
}

fn is_local_host(host: &str) -> bool {
    let h = host.to_ascii_lowercase();
    if h == "localhost" || h.ends_with(".local") {
        return true;
    }
    match h.parse::<IpAddr>() {
        Ok(IpAddr::V4(ip)) => ip.is_loopback() || ip.is_private() || ip.is_link_local(),
        Ok(IpAddr::V6(ip)) => ip.is_loopback(),
        Err(_) => false,
    }
}

pub fn register_frame(session: &str, token: &str, require_token: bool) -> J {
    json!({
        "type": "register",
        "session": session,
        "token": token,
        "require_token": require_token,
        "info": {},
        "visible": true,
    })
}

pub fn settings_frame(token: &str, require_token: bool) -> J {
    json!({ "type": "settings", "token": token, "require_token": require_token, "info": {} })
}

pub fn response_frame(req_id: &str, response: Option<J>, initialized: Option<String>) -> J {
    json!({
        "type": "response",
        "id": req_id,
        "response": response,
        "initialized": initialized,
    })
}

fn rpc_error(id: &J, message: &str) -> J {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32603, "message": message } })
}

/// The answer frame for a request that failed before the local server
/// answered. A notification (no id) can't be answered.
fn failure_frame(req_id: &str, message_id: Option<&J>, text: &str) -> J {
    match message_id {
        Some(id) => response_frame(req_id, Some(rpc_error(id, text)), None),
        None => response_frame(req_id, None, None),
    }
}

fn retry_delay(attempt: u32) -> Duration {
    Duration::from_millis((500u64 << attempt.min(4)).min(8000))
}

fn describe_ws_error(e: tungstenite::Error) -> String {
    match e {
        tungstenite::Error::Http(r) => format!("the relay refused the connection (HTTP {})", r.status().as_u16()),
        other => other.to_string(),
    }
}

// ----------------------------------------------------------------------------
// Forwarding to the local server

struct Local {
    port: u16,
    token: String,
    require_token: bool,
}

/// One relay request through the local server; always yields a `response` frame.
fn forward(
    agent: &ureq::Agent,
    local: &Local,
    sessions: &Mutex<HashMap<String, String>>,
    req_id: &str,
    client: &str,
    message: &J,
) -> J {
    let message_id = message.get("id");
    let method = message.get("method").and_then(|m| m.as_str()).unwrap_or("");
    let url = format!("http://127.0.0.1:{}/mcp", local.port);
    let mut req = agent
        .post(url.as_str())
        .header("Content-Type", "application/json")
        .header("Accept", "application/json, text/event-stream");
    if local.require_token {
        let bearer = format!("Bearer {}", local.token);
        req = req.header("Authorization", bearer.as_str());
    }
    if method != "initialize" {
        let sid = sessions.lock().ok().and_then(|m| m.get(client).cloned());
        if let Some(sid) = sid {
            req = req.header("Mcp-Session-Id", sid.as_str());
        }
    }
    let body = message.to_string();
    let mut resp = match req.send(body.as_bytes()) {
        Ok(r) => r,
        Err(e) => return failure_frame(req_id, message_id, &format!("rustudio's local MCP server is unreachable: {e}")),
    };
    let status = resp.status().as_u16();
    match status {
        200 => {
            let local_session = resp.headers().get("mcp-session-id").and_then(|v| v.to_str().ok()).map(String::from);
            let text = match resp.body_mut().with_config().limit(MAX_ANSWER).read_to_string() {
                Ok(t) => t,
                Err(e) => return failure_frame(req_id, message_id, &format!("could not read rustudio's answer: {e}")),
            };
            let answer: J = match serde_json::from_str(&text) {
                Ok(v) => v,
                Err(e) => return failure_frame(req_id, message_id, &format!("rustudio's answer was not JSON: {e}")),
            };
            let initialized = (method == "initialize").then(|| {
                let params = message.get("params").cloned().unwrap_or(J::Null);
                let name = super::server::initialize_client_name(&params);
                if let (Some(sid), Ok(mut map)) = (local_session, sessions.lock()) {
                    map.insert(name.clone(), sid);
                }
                name
            });
            response_frame(req_id, Some(answer), initialized)
        }
        202 | 204 => response_frame(req_id, None, None),
        401 => failure_frame(
            req_id,
            message_id,
            "rustudio's local server rejected the relay's token (turn MCP off and on, or rotate the token)",
        ),
        other => failure_frame(req_id, message_id, &format!("rustudio's local MCP server answered HTTP {other}")),
    }
}

// ----------------------------------------------------------------------------
// The connection thread

type Socket = WebSocket<MaybeTlsStream<TcpStream>>;

struct Link {
    shared: Arc<Mutex<Shared>>,
    tx: Sender<J>,
    repaint: Repaint,
    agent: ureq::Agent,
    sessions: Arc<Mutex<HashMap<String, String>>>,
    inflight: Arc<AtomicUsize>,
    local_port: u16,
}

fn set_state(shared: &Mutex<Shared>, state: RelayState, repaint: &Repaint) {
    if let Ok(mut s) = shared.lock() {
        s.state = state;
    }
    repaint();
}

fn sleep_unless_stopped(total: Duration, stop: &AtomicBool) {
    let end = Instant::now() + total;
    while !stop.load(Ordering::Acquire) {
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return;
        }
        std::thread::sleep(left.min(Duration::from_millis(100)));
    }
}

fn run(cfg: RelayConfig, shared: Arc<Mutex<Shared>>, rx: Receiver<J>, tx: Sender<J>, stop: Arc<AtomicBool>, repaint: Repaint) {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(CALL_TIMEOUT))
        .http_status_as_error(false)
        .build()
        .into();
    let link = Link {
        shared: shared.clone(),
        tx,
        repaint: repaint.clone(),
        agent,
        sessions: Arc::new(Mutex::new(HashMap::new())),
        inflight: Arc::new(AtomicUsize::new(0)),
        local_port: cfg.local_port,
    };
    let mut attempt: u32 = 0;
    while !stop.load(Ordering::Acquire) {
        let started = Instant::now();
        let outcome = session(&cfg, &link, &rx, &stop);
        if stop.load(Ordering::Acquire) {
            break;
        }
        let reason = match outcome {
            Ok(()) => "the relay closed the connection".to_string(),
            Err(e) => e,
        };
        if started.elapsed() >= STABLE_AFTER {
            attempt = 0;
        }
        attempt = attempt.saturating_add(1);
        if let Ok(mut s) = shared.lock() {
            s.mcp_url = None;
            s.clients.clear();
            s.oauth.clear();
        }
        set_state(&shared, RelayState::Reconnecting { attempt, reason }, &repaint);
        sleep_unless_stopped(retry_delay(attempt), &stop);
    }
}

fn open_socket(ws_url: &str) -> Result<Socket, String> {
    let req = ws_url.into_client_request().map_err(|e| format!("bad relay URL: {e}"))?;
    let uri = req.uri().clone();
    let host = uri.host().ok_or("relay URL has no host")?.to_string();
    let port = uri.port_u16().unwrap_or(if uri.scheme_str() == Some("wss") { 443 } else { 80 });
    let addrs: Vec<_> = (host.as_str(), port).to_socket_addrs().map_err(|e| format!("could not resolve {host}: {e}"))?.collect();
    let mut last = format!("no address for {host}");
    for addr in addrs {
        match TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT) {
            Ok(stream) => {
                let _ = stream.set_nodelay(true);
                let _ = stream.set_read_timeout(Some(HANDSHAKE_TIMEOUT));
                let _ = stream.set_write_timeout(Some(HANDSHAKE_TIMEOUT));
                return match tungstenite::client_tls(req, stream) {
                    Ok((socket, _)) => Ok(socket),
                    Err(tungstenite::HandshakeError::Failure(e)) => Err(describe_ws_error(e)),
                    Err(e) => Err(e.to_string()),
                };
            }
            Err(e) => last = format!("{addr}: {e}"),
        }
    }
    Err(last)
}

fn set_read_timeout(socket: &mut Socket, dur: Option<Duration>) {
    match socket.get_mut() {
        MaybeTlsStream::Plain(s) => {
            let _ = s.set_read_timeout(dur);
        }
        MaybeTlsStream::Rustls(s) => {
            let _ = s.sock.set_read_timeout(dur);
        }
        _ => {}
    }
}

fn send_json(socket: &mut Socket, v: &J) -> Result<(), String> {
    socket.send(Message::Text(v.to_string().into())).map_err(|e| format!("send failed: {e}"))
}

/// One connection, from dial to close. `Ok` is a clean close.
fn session(cfg: &RelayConfig, link: &Link, rx: &Receiver<J>, stop: &AtomicBool) -> Result<(), String> {
    let mut socket = open_socket(&cfg.ws_url)?;
    set_read_timeout(&mut socket, Some(READ_TICK));
    // Answers meant for an earlier connection are void.
    while rx.try_recv().is_ok() {}
    let (token, require) = link.shared.lock().map(|s| (s.token.clone(), s.require_token)).map_err(|_| "state poisoned")?;
    send_json(&mut socket, &register_frame(&cfg.session_id, &token, require))?;
    let mut last_ping = Instant::now();
    loop {
        if stop.load(Ordering::Acquire) {
            let _ = socket.close(None);
            let _ = socket.flush();
            return Ok(());
        }
        loop {
            match rx.try_recv() {
                Ok(v) => send_json(&mut socket, &v)?,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return Ok(()),
            }
        }
        if last_ping.elapsed() >= PING_EVERY {
            last_ping = Instant::now();
            send_json(&mut socket, &json!({ "type": "ping" }))?;
        }
        match socket.read() {
            Ok(Message::Text(t)) => {
                if let Ok(msg) = serde_json::from_str::<J>(t.as_str()) {
                    handle_frame(&msg, link)?;
                }
            }
            Ok(Message::Close(_)) => return Ok(()),
            Ok(_) => {}
            Err(tungstenite::Error::Io(e)) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
            Err(tungstenite::Error::ConnectionClosed) | Err(tungstenite::Error::AlreadyClosed) => return Ok(()),
            Err(e) => return Err(e.to_string()),
        }
    }
}

fn str_of<'a>(msg: &'a J, key: &str) -> &'a str {
    msg.get(key).and_then(|v| v.as_str()).unwrap_or("")
}

fn handle_frame(msg: &J, link: &Link) -> Result<(), String> {
    match str_of(msg, "type") {
        "registered" => {
            if let Ok(mut s) = link.shared.lock() {
                s.mcp_url = msg.get("mcp_url").and_then(|v| v.as_str()).map(String::from);
            }
            set_state(&link.shared, RelayState::Connected, &link.repaint);
        }
        "clients" => {
            if let Ok(mut s) = link.shared.lock() {
                if let Some(arr) = msg.get("clients").and_then(|v| v.as_array()) {
                    s.clients = arr.iter().filter_map(|c| c.get("name")?.as_str().map(String::from)).collect();
                }
                if let Some(arr) = msg.get("oauth_clients").and_then(|v| v.as_array()) {
                    s.oauth = arr
                        .iter()
                        .filter_map(|c| {
                            Some(OAuthClient { client_id: c.get("client_id")?.as_str()?.to_string(), name: c.get("name")?.as_str()?.to_string() })
                        })
                        .collect();
                }
            }
            (link.repaint)();
        }
        "auth_request" => {
            let auth_id = str_of(msg, "auth_id");
            if !auth_id.is_empty() {
                let client_name = match str_of(msg, "client_name") {
                    "" => "AI client",
                    n => n,
                };
                if let Ok(mut s) = link.shared.lock() {
                    s.auth.push_back(PendingAuth {
                        auth_id: auth_id.to_string(),
                        client_name: client_name.to_string(),
                        client_id: str_of(msg, "client_id").to_string(),
                        asked: Instant::now(),
                    });
                }
                (link.repaint)();
            }
        }
        "request" => spawn_call(msg, link),
        "error" => {
            let text = str_of(msg, "message");
            return Err(if text.is_empty() { "relay error".to_string() } else { text.to_string() });
        }
        _ => {}
    }
    Ok(())
}

fn spawn_call(msg: &J, link: &Link) {
    let req_id = str_of(msg, "id").to_string();
    if req_id.is_empty() {
        return;
    }
    let client = match str_of(msg, "client") {
        "" => "client".to_string(),
        c => c.to_string(),
    };
    let message = msg.get("message").cloned().unwrap_or(J::Null);
    if link.inflight.fetch_add(1, Ordering::AcqRel) >= MAX_INFLIGHT {
        link.inflight.fetch_sub(1, Ordering::AcqRel);
        let _ = link.tx.send(failure_frame(&req_id, message.get("id"), "rustudio is busy (too many calls at once)"));
        return;
    }
    let (agent, sessions, inflight, tx, repaint, shared, port) =
        (link.agent.clone(), link.sessions.clone(), link.inflight.clone(), link.tx.clone(), link.repaint.clone(), link.shared.clone(), link.local_port);
    let worker = {
        let (req_id, message, client, inflight, tx) = (req_id.clone(), message.clone(), client, inflight.clone(), tx.clone());
        std::thread::Builder::new().name("mcp-relay-call".into()).spawn(move || {
            let (token, require_token) = shared.lock().map(|s| (s.token.clone(), s.require_token)).unwrap_or_default();
            let local = Local { port, token, require_token };
            let frame = forward(&agent, &local, &sessions, &req_id, &client, &message);
            inflight.fetch_sub(1, Ordering::AcqRel);
            let _ = tx.send(frame);
            repaint();
        })
    };
    if worker.is_err() {
        link.inflight.fetch_sub(1, Ordering::AcqRel);
        let _ = tx.send(failure_frame(&req_id, message.get("id"), "rustudio could not start a worker for this call"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    #[test]
    fn ws_url_forms() {
        assert_eq!(normalize_ws_url("https://relay.example.com").unwrap(), "wss://relay.example.com/__mcp_ws");
        assert_eq!(normalize_ws_url("  relay.example.com/ ").unwrap(), "wss://relay.example.com/__mcp_ws");
        assert_eq!(normalize_ws_url("wss://relay.example.com/__mcp_ws").unwrap(), "wss://relay.example.com/__mcp_ws");
        assert_eq!(normalize_ws_url("https://relay.example.com:8443/base/").unwrap(), "wss://relay.example.com:8443/base/__mcp_ws");
        assert_eq!(normalize_ws_url("http://192.168.1.20:8788").unwrap(), "ws://192.168.1.20:8788/__mcp_ws");
        assert_eq!(normalize_ws_url("ws://localhost:8788/").unwrap(), "ws://localhost:8788/__mcp_ws");
        assert_eq!(normalize_ws_url("http://[::1]:8788").unwrap(), "ws://[::1]:8788/__mcp_ws");
    }

    #[test]
    fn ws_url_rejects() {
        assert!(normalize_ws_url("").is_err());
        assert!(normalize_ws_url("http://relay.example.com").is_err());
        assert!(normalize_ws_url("ws://8.8.8.8").is_err());
        assert!(normalize_ws_url("ftp://relay.example.com").is_err());
        assert!(normalize_ws_url("https://user@relay.example.com").is_err());
        assert!(normalize_ws_url("https://relay.example.com?x=1").is_err());
        assert!(normalize_ws_url("https://relay example.com").is_err());
        assert!(normalize_ws_url("https://").is_err());
    }

    #[test]
    fn frames_match_the_relay_protocol() {
        let r = register_frame("abcd1234abcd", "tok", true);
        assert_eq!(r["type"], "register");
        assert_eq!(r["session"], "abcd1234abcd");
        assert_eq!(r["token"], "tok");
        assert_eq!(r["require_token"], true);
        let s = response_frame("r1", None, Some("Claude 1".into()));
        assert_eq!(s["type"], "response");
        assert_eq!(s["id"], "r1");
        assert!(s["response"].is_null());
        assert_eq!(s["initialized"], "Claude 1");
        let f = failure_frame("r2", Some(&json!(7)), "boom");
        assert_eq!(f["response"]["id"], 7);
        assert_eq!(f["response"]["error"]["message"], "boom");
        assert!(failure_frame("r3", None, "boom")["response"].is_null());
    }

    #[test]
    fn retry_delay_backs_off_and_caps() {
        assert_eq!(retry_delay(1), Duration::from_millis(1000));
        assert_eq!(retry_delay(4), Duration::from_millis(8000));
        assert_eq!(retry_delay(99), Duration::from_millis(8000));
    }

    /// A one-shot local HTTP server answering `status` with `body`; returns
    /// its port and the request text it saw.
    fn fake_local(status: &'static str, headers: &'static str, body: &'static str) -> (u16, std::thread::JoinHandle<String>) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let h = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            loop {
                let n = s.read(&mut chunk).unwrap();
                buf.extend_from_slice(&chunk[..n]);
                let text = String::from_utf8_lossy(&buf).to_string();
                if let Some(i) = text.find("\r\n\r\n") {
                    let len = text[..i]
                        .lines()
                        .find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap_or(0)))
                        .unwrap_or(0);
                    if buf.len() >= i + 4 + len {
                        break;
                    }
                }
            }
            let resp = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n{headers}\r\n{body}", body.len());
            s.write_all(resp.as_bytes()).unwrap();
            String::from_utf8_lossy(&buf).to_string()
        });
        (port, h)
    }

    fn agent() -> ureq::Agent {
        ureq::Agent::config_builder().http_status_as_error(false).build().into()
    }

    #[test]
    fn forwards_a_call_with_the_bearer_token() {
        let (port, seen) = fake_local("200 OK", "Content-Type: application/json\r\n", r#"{"jsonrpc":"2.0","id":3,"result":{"ok":true}}"#);
        let local = Local { port, token: "secret".into(), require_token: true };
        let sessions = Mutex::new(HashMap::new());
        let msg = json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/list" });
        let f = forward(&agent(), &local, &sessions, "q1", "client", &msg);
        assert_eq!(f["id"], "q1");
        assert_eq!(f["response"]["result"]["ok"], true);
        assert!(f["initialized"].is_null());
        let req = seen.join().unwrap().to_ascii_lowercase();
        assert!(req.contains("authorization: bearer secret"), "{req}");
        assert!(req.starts_with("post /mcp "), "{req}");
    }

    #[test]
    fn initialize_keeps_the_local_session_id() {
        let (port, _seen) = fake_local("200 OK", "Mcp-Session-Id: local-1\r\n", r#"{"jsonrpc":"2.0","id":1,"result":{}}"#);
        let local = Local { port, token: "t".into(), require_token: false };
        let sessions = Mutex::new(HashMap::new());
        let msg = json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "clientInfo": { "name": "Claude", "version": "1" } } });
        let f = forward(&agent(), &local, &sessions, "q2", "x", &msg);
        assert_eq!(f["initialized"], "Claude 1");
        assert_eq!(sessions.lock().unwrap().get("Claude 1").map(String::as_str), Some("local-1"));
    }

    #[test]
    fn notification_answer_is_null_and_errors_are_rpc_errors() {
        let (port, _s) = fake_local("202 Accepted", "", "");
        let local = Local { port, token: "t".into(), require_token: true };
        let sessions = Mutex::new(HashMap::new());
        let note = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
        assert!(forward(&agent(), &local, &sessions, "q3", "c", &note)["response"].is_null());

        let (port, _s) = fake_local("401 Unauthorized", "", "no");
        let local = Local { port, token: "t".into(), require_token: true };
        let msg = json!({ "jsonrpc": "2.0", "id": 9, "method": "tools/list" });
        let f = forward(&agent(), &local, &sessions, "q4", "c", &msg);
        assert_eq!(f["response"]["id"], 9);
        assert!(f["response"]["error"]["message"].as_str().unwrap().contains("token"));

        // Nothing listening: an RPC error, not a hang.
        let dead = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = dead.local_addr().unwrap().port();
        drop(dead);
        let local = Local { port, token: "t".into(), require_token: false };
        let f = forward(&agent(), &local, &sessions, "q5", "c", &msg);
        assert!(f["response"]["error"]["message"].as_str().unwrap().contains("unreachable"));
    }
}
