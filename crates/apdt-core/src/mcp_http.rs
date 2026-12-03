//! Exposed local Streamable HTTP MCP server (`std::net::TcpListener`).
//!
//! Runs the same JSON-RPC 2.0 MCP engine as stdio (`crate::mcp`) over HTTP so
//! local AI clients, IDEs, and scripts can connect to `http://127.0.0.1:41737/mcp`
//! without spawning or re-configuring per-session stdio processes.

use crate::{ErrorCode, TauError, mcp, skill_kb};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, VecDeque, hash_map::RandomState},
    hash::BuildHasher,
    io::{self, BufRead, BufReader, Read, Write},
    net::{Shutdown, TcpListener, TcpStream},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub const DEFAULT_PORT: u16 = 41737;
const MAX_BODY_BYTES: usize = 16 << 20;
const MAX_LINE_BYTES: usize = 8 * 1024;
const MAX_HEADERS: usize = 64;
const MAX_HEADER_BYTES: usize = 32 * 1024;
const MAX_TRAILER_LINES: usize = 16;
const MAX_CONCURRENT_CONNS: usize = 64;
const MAX_SESSIONS: usize = 1024;
const SESSION_TTL_SECS: u64 = 86_400;
const MAX_RECENT_LOGS: usize = 40;

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct McpHttpConfig {
    pub host: String,
    pub port: u16,
    pub auth_token: Option<String>,
}

impl Default for McpHttpConfig {
    fn default() -> Self {
        Self {
            host: "127.0.0.1".to_string(),
            port: DEFAULT_PORT,
            auth_token: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct McpRequestLog {
    pub timestamp: u64,
    pub method: String,
    pub tool_name: Option<String>,
    pub ok: bool,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct McpServerSnapshot {
    pub running: bool,
    pub host: String,
    pub port: u16,
    pub url: String,
    pub auth_required: bool,
    pub auth_token: Option<String>,
    pub started_at: u64,
    pub request_count: u64,
    pub recent_requests: Vec<McpRequestLog>,
}

#[derive(Clone)]
struct SessionInfo {
    protocol_version: String,
    client_name: Option<String>,
    last_seen: u64,
}

struct SharedState {
    host: String,
    port: u16,
    auth_token: Option<String>,
    started_at: u64,
    skill_root: PathBuf,
    request_count: AtomicU64,
    active_connections: AtomicUsize,
    entropy_seq: AtomicU64,
    sessions: Mutex<HashMap<String, SessionInfo>>,
    terminated_sessions: Mutex<HashMap<String, u64>>,
    recent: Mutex<VecDeque<McpRequestLog>>,
}

pub struct McpHttpServer {
    stop: Arc<AtomicBool>,
    state: Arc<SharedState>,
    handle: Option<JoinHandle<()>>,
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

pub fn endpoint_url(host: &str, port: u16) -> String {
    let connect_host = if host == "0.0.0.0" {
        "127.0.0.1"
    } else if host == "::" {
        "::1"
    } else {
        host
    };
    if connect_host.contains(':') {
        format!("http://[{connect_host}]:{port}/mcp")
    } else {
        format!("http://{connect_host}:{port}/mcp")
    }
}

impl McpHttpServer {
    pub fn start(
        config: McpHttpConfig,
        callbacks: Option<Arc<mcp::McpCallbacks>>,
    ) -> Result<Self, TauError> {
        let host = if config.host.trim().is_empty() {
            "127.0.0.1".to_string()
        } else {
            config.host.trim().to_string()
        };
        let listener = TcpListener::bind((host.as_str(), config.port)).map_err(|e| {
            TauError::e(
                ErrorCode::Io,
                format!(
                    "Could not bind MCP HTTP server on {host}:{}: {e}",
                    config.port
                ),
            )
        })?;
        let bound_port = listener
            .local_addr()
            .map(|a| a.port())
            .unwrap_or(config.port);
        listener.set_nonblocking(true)?;

        let skill_root = callbacks
            .as_ref()
            .and_then(|c| c.skill_root.clone())
            .unwrap_or_else(skill_kb::default_skill_root);
        let _ = skill_kb::ensure_seeded(&skill_root);

        let explicit_token = config
            .auth_token
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let auth_token = if is_loopback_bind(&host) {
            explicit_token
        } else {
            Some(explicit_token.unwrap_or_else(|| random_hex_token(32, 0)))
        };

        let stop = Arc::new(AtomicBool::new(false));
        let state = Arc::new(SharedState {
            host,
            port: bound_port,
            auth_token,
            started_at: unix_now(),
            skill_root,
            request_count: AtomicU64::new(0),
            active_connections: AtomicUsize::new(0),
            entropy_seq: AtomicU64::new(1),
            sessions: Mutex::new(HashMap::new()),
            terminated_sessions: Mutex::new(HashMap::new()),
            recent: Mutex::new(VecDeque::with_capacity(MAX_RECENT_LOGS)),
        });

        let stop_bg = Arc::clone(&stop);
        let state_bg = Arc::clone(&state);
        let handle = thread::spawn(move || {
            while !stop_bg.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _addr)) => {
                        // The listener is non-blocking and BSD/macOS accepted sockets inherit that, which made
                        // reads fail with EAGAIN mid-request. Connections use blocking I/O with timeouts.
                        let _ = stream.set_nonblocking(false);
                        let prev = state_bg.active_connections.fetch_add(1, Ordering::AcqRel);
                        if prev >= MAX_CONCURRENT_CONNS {
                            state_bg.active_connections.fetch_sub(1, Ordering::AcqRel);
                            let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
                            let _ = write_json(
                                &mut stream,
                                "503 Service Unavailable",
                                &json!({ "error": "Too many concurrent MCP HTTP connections." }),
                                None,
                                &[],
                            );
                            continue;
                        }
                        let st = Arc::clone(&state_bg);
                        let cb = callbacks.clone();
                        thread::spawn(move || {
                            struct ConnGuard(Arc<SharedState>);
                            impl Drop for ConnGuard {
                                fn drop(&mut self) {
                                    self.0.active_connections.fetch_sub(1, Ordering::AcqRel);
                                }
                            }
                            let _guard = ConnGuard(Arc::clone(&st));
                            let closer = stream.try_clone().ok();
                            let _ = handle_connection(stream, &st, cb.as_deref());
                            if let Some(c) = closer {
                                linger_close(c);
                            }
                        });
                    }
                    Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(30));
                    }
                    Err(_) => {
                        thread::sleep(Duration::from_millis(50));
                    }
                }
            }
        });

        Ok(Self {
            stop,
            state,
            handle: Some(handle),
        })
    }

    pub fn snapshot(&self) -> McpServerSnapshot {
        let recent_requests = self
            .state
            .recent
            .lock()
            .map(|q| q.iter().cloned().collect())
            .unwrap_or_default();
        McpServerSnapshot {
            running: !self.stop.load(Ordering::Relaxed),
            host: self.state.host.clone(),
            port: self.state.port,
            url: endpoint_url(&self.state.host, self.state.port),
            auth_required: self.state.auth_token.is_some(),
            auth_token: self.state.auth_token.clone(),
            started_at: self.state.started_at,
            request_count: self.state.request_count.load(Ordering::Relaxed),
            recent_requests,
        }
    }

    pub fn stop(mut self) {
        self.shutdown_inner();
    }

    fn shutdown_inner(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

impl Drop for McpHttpServer {
    fn drop(&mut self) {
        self.shutdown_inner();
    }
}

struct HttpRequest {
    method: String,
    path: String,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

struct HttpParseErr {
    status: &'static str,
    msg: String,
}

impl HttpParseErr {
    fn bad(msg: impl Into<String>) -> Self {
        Self {
            status: "400 Bad Request",
            msg: msg.into(),
        }
    }

    fn too_large(msg: impl Into<String>) -> Self {
        Self {
            status: "431 Request Header Fields Too Large",
            msg: msg.into(),
        }
    }
}

fn read_line_limited<R: BufRead>(
    reader: &mut R,
    max_bytes: usize,
) -> Result<Option<String>, HttpParseErr> {
    let mut buf = Vec::new();
    loop {
        let chunk = reader
            .fill_buf()
            .map_err(|e| HttpParseErr::bad(e.to_string()))?;
        if chunk.is_empty() {
            if buf.is_empty() {
                return Ok(None);
            }
            return Err(HttpParseErr::bad("unexpected EOF reading HTTP line"));
        }
        if let Some(pos) = chunk.iter().position(|b| *b == b'\n') {
            let take = pos + 1;
            if buf.len() + take > max_bytes {
                return Err(HttpParseErr::too_large("HTTP header line too large"));
            }
            buf.extend_from_slice(&chunk[..take]);
            reader.consume(take);
            break;
        }
        let n = chunk.len();
        if buf.len() + n > max_bytes {
            return Err(HttpParseErr::too_large("HTTP header line too large"));
        }
        buf.extend_from_slice(chunk);
        reader.consume(n);
    }
    String::from_utf8(buf)
        .map(Some)
        .map_err(|_| HttpParseErr::bad("invalid UTF-8 in HTTP headers"))
}

fn read_chunked_body<R: BufRead>(reader: &mut R) -> Result<Vec<u8>, HttpParseErr> {
    let mut out = Vec::new();
    loop {
        let Some(line) = read_line_limited(reader, MAX_LINE_BYTES)? else {
            return Err(HttpParseErr::bad("unexpected EOF reading chunk size"));
        };
        let hex_len = line.split(';').next().unwrap_or("").trim();
        let size = usize::from_str_radix(hex_len, 16)
            .map_err(|_| HttpParseErr::bad("invalid chunk size"))?;
        if size == 0 {
            for _ in 0..MAX_TRAILER_LINES {
                match read_line_limited(reader, MAX_LINE_BYTES)? {
                    Some(t) if t == "\r\n" || t == "\n" => return Ok(out),
                    Some(_) => continue,
                    None => return Ok(out),
                }
            }
            return Err(HttpParseErr::too_large("too many chunked trailer headers"));
        }
        if out.len().saturating_add(size) > MAX_BODY_BYTES {
            return Err(HttpParseErr::bad("request body too large"));
        }
        let mut chunk = vec![0u8; size];
        reader
            .read_exact(&mut chunk)
            .map_err(|_| HttpParseErr::bad("unexpected EOF in chunked body"))?;
        out.extend_from_slice(&chunk);
        let mut crlf = [0u8; 2];
        reader
            .read_exact(&mut crlf)
            .map_err(|_| HttpParseErr::bad("missing chunk terminator"))?;
        if &crlf != b"\r\n" {
            return Err(HttpParseErr::bad("malformed chunk CRLF terminator"));
        }
    }
}

fn parse_request(stream: &TcpStream) -> Result<Option<HttpRequest>, HttpParseErr> {
    let mut reader = BufReader::new(stream);
    let Some(request_line) = read_line_limited(&mut reader, MAX_LINE_BYTES)? else {
        return Ok(None);
    };
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("").to_ascii_uppercase();
    let raw_target = parts.next().unwrap_or("/");
    if method.is_empty() || !raw_target.starts_with('/') {
        return Err(HttpParseErr::bad("malformed HTTP request line"));
    }
    let path = raw_target.split('?').next().unwrap_or("/").to_string();

    let mut headers = HashMap::new();
    let mut total_header_bytes = request_line.len();
    let mut header_count = 0usize;
    loop {
        let Some(line) = read_line_limited(&mut reader, MAX_LINE_BYTES)? else {
            return Err(HttpParseErr::bad("unexpected EOF before header terminator"));
        };
        if line == "\r\n" || line == "\n" {
            break;
        }
        header_count += 1;
        total_header_bytes += line.len();
        if header_count > MAX_HEADERS || total_header_bytes > MAX_HEADER_BYTES {
            return Err(HttpParseErr::too_large("HTTP headers exceed size limit"));
        }
        let Some((k, v)) = line.split_once(':') else {
            return Err(HttpParseErr::bad("malformed HTTP header line"));
        };
        let key = k.trim().to_ascii_lowercase();
        let val = v.trim().to_string();
        if headers.contains_key(&key)
            && matches!(
                key.as_str(),
                "host"
                    | "origin"
                    | "content-length"
                    | "transfer-encoding"
                    | "authorization"
                    | "mcp-session-id"
                    | "mcp-protocol-version"
            )
        {
            return Err(HttpParseErr::bad(format!(
                "duplicate '{key}' header not allowed"
            )));
        }
        headers.insert(key, val);
    }

    let has_te = headers.contains_key("transfer-encoding");
    let has_cl = headers.contains_key("content-length");
    if has_te && has_cl {
        return Err(HttpParseErr::bad(
            "Transfer-Encoding and Content-Length cannot both be present",
        ));
    }

    let is_chunked = headers
        .get("transfer-encoding")
        .is_some_and(|v| v.to_ascii_lowercase().contains("chunked"));
    let body = if is_chunked {
        read_chunked_body(&mut reader)?
    } else if let Some(len_str) = headers.get("content-length") {
        let len: usize = len_str
            .parse()
            .map_err(|_| HttpParseErr::bad("bad content-length"))?;
        if len > MAX_BODY_BYTES {
            return Err(HttpParseErr::bad("request body too large"));
        }
        let mut buf = vec![0u8; len];
        reader
            .read_exact(&mut buf)
            .map_err(|_| HttpParseErr::bad("unexpected EOF reading request body"))?;
        buf
    } else {
        Vec::new()
    };

    Ok(Some(HttpRequest {
        method,
        path,
        headers,
        body,
    }))
}

fn parse_host_and_port(authority: &str) -> Option<(&str, Option<u16>)> {
    let trimmed = authority.trim();
    if trimmed.is_empty()
        || trimmed.contains(['/', '?', '#', '@'])
        || trimmed.chars().any(char::is_whitespace)
    {
        return None;
    }
    if let Some(after_bracket) = trimmed.strip_prefix('[') {
        let close = after_bracket.find(']')?;
        let host = &trimmed[..close + 2];
        let rest = &after_bracket[close + 1..];
        if rest.is_empty() {
            return Some((host, None));
        }
        let port_str = rest.strip_prefix(':')?;
        if port_str.is_empty() || !port_str.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let port = port_str.parse::<u16>().ok()?;
        return Some((host, Some(port)));
    }
    if let Some((host, port_str)) = trimmed.rsplit_once(':') {
        if host.contains(':') {
            // Unbracketed IPv6 without explicit port (e.g. `::1`).
            return Some((trimmed, None));
        }
        if host.is_empty() || port_str.is_empty() || !port_str.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let port = port_str.parse::<u16>().ok()?;
        return Some((host, Some(port)));
    }
    Some((trimmed, None))
}

fn is_loopback_host_name(host: &str) -> bool {
    let lower = host.to_ascii_lowercase();
    matches!(lower.as_str(), "localhost" | "127.0.0.1" | "[::1]" | "::1")
}

/// Validates an HTTP `Origin` header per the MCP Streamable HTTP specification:
/// only `http://` or `https://` localhost / loopback / Tauri webview origins are accepted.
pub fn is_allowed_origin(origin: &str) -> bool {
    let trimmed = origin.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("null") {
        return false;
    }
    let Some((scheme, rest)) = trimmed.split_once("://") else {
        return false;
    };
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return false;
    }
    let Some((host, _port)) = parse_host_and_port(rest) else {
        return false;
    };
    let lower = host.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "localhost" | "127.0.0.1" | "[::1]" | "tauri.localhost"
    )
}

/// Validates an HTTP `Host` header against loopback names to defend against DNS rebinding.
pub fn is_allowed_host(host_header: &str) -> bool {
    let Some((host, _port)) = parse_host_and_port(host_header) else {
        return false;
    };
    is_loopback_host_name(host)
}

fn is_loopback_bind(host: &str) -> bool {
    is_loopback_host_name(host.trim())
}

fn random_hex_token(num_bytes: usize, seed_hint: u64) -> String {
    let mut raw = vec![0u8; num_bytes.max(8)];
    #[cfg(unix)]
    if let Ok(mut f) = std::fs::File::open("/dev/urandom")
        && f.read_exact(&mut raw).is_ok()
    {
        return raw.iter().map(|b| format!("{b:02x}")).collect();
    }
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0u128, |d| d.as_nanos());
    let mut filled = 0usize;
    let mut round = 0u64;
    while filled < raw.len() {
        let s1 = RandomState::new().hash_one(round.wrapping_add(seed_hint));
        let s2 = RandomState::new().hash_one(nanos);
        let mut h = Sha256::new();
        h.update(s1.to_le_bytes());
        h.update(s2.to_le_bytes());
        h.update(std::process::id().to_le_bytes());
        h.update(nanos.to_le_bytes());
        h.update(seed_hint.to_le_bytes());
        h.update(round.to_le_bytes());
        let digest = h.finalize();
        let take = (raw.len() - filled).min(digest.len());
        raw[filled..filled + take].copy_from_slice(&digest[..take]);
        filled += take;
        round += 1;
    }
    raw.iter().map(|b| format!("{b:02x}")).collect()
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn is_valid_session_id(s: &str) -> bool {
    !s.is_empty() && s.len() <= 128 && s.bytes().all(|b| (0x21..=0x7E).contains(&b))
}

fn mint_session_id(state: &SharedState) -> String {
    let seq = state.entropy_seq.fetch_add(1, Ordering::Relaxed);
    format!("apdt-{}", random_hex_token(16, seq ^ state.started_at))
}

fn prune_sessions(map: &mut HashMap<String, SessionInfo>, now: u64) {
    map.retain(|_, info| now.saturating_sub(info.last_seen) <= SESSION_TTL_SECS);
    while map.len() >= MAX_SESSIONS {
        if let Some(oldest) = map
            .iter()
            .min_by_key(|(_, info)| info.last_seen)
            .map(|(k, _)| k.clone())
        {
            map.remove(&oldest);
        } else {
            break;
        }
    }
}

fn prune_terminated(map: &mut HashMap<String, u64>, now: u64) {
    map.retain(|_, ts| now.saturating_sub(*ts) <= SESSION_TTL_SECS);
    while map.len() >= MAX_SESSIONS {
        if let Some(oldest) = map.iter().min_by_key(|(_, ts)| *ts).map(|(k, _)| k.clone()) {
            map.remove(&oldest);
        } else {
            break;
        }
    }
}

fn write_response(
    stream: &mut TcpStream,
    status: &str,
    content_type: Option<&str>,
    body: &[u8],
    cors_origin: Option<&str>,
    extra_headers: &[(&str, &str)],
) -> io::Result<()> {
    let mut head = format!(
        "HTTP/1.1 {status}\r\n\
         Content-Length: {}\r\n\
         Connection: close\r\n",
        body.len()
    );
    if let Some(origin) = cors_origin {
        head.push_str(&format!(
            "Access-Control-Allow-Origin: {origin}\r\n\
             Vary: Origin\r\n\
             Access-Control-Allow-Methods: GET, POST, DELETE, OPTIONS\r\n\
             Access-Control-Allow-Headers: Content-Type, Accept, Authorization, Mcp-Session-Id, MCP-Protocol-Version\r\n\
             Access-Control-Expose-Headers: Mcp-Session-Id, MCP-Protocol-Version\r\n"
        ));
    }
    if let Some(ct) = content_type {
        head.push_str(&format!("Content-Type: {ct}\r\n"));
    }
    for (k, v) in extra_headers {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes())?;
    if !body.is_empty() {
        stream.write_all(body)?;
    }
    stream.flush()
}

fn write_json(
    stream: &mut TcpStream,
    status: &str,
    value: &Value,
    cors_origin: Option<&str>,
    extra_headers: &[(&str, &str)],
) -> io::Result<()> {
    let bytes =
        serde_json::to_vec(value).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    write_response(
        stream,
        status,
        Some("application/json; charset=utf-8"),
        &bytes,
        cors_origin,
        extra_headers,
    )
}

fn push_log(state: &SharedState, entry: McpRequestLog) {
    state.request_count.fetch_add(1, Ordering::Relaxed);
    if let Ok(mut q) = state.recent.lock() {
        if q.len() >= MAX_RECENT_LOGS {
            q.pop_back();
        }
        q.push_front(entry);
    }
}

fn log_rpc_result(state: &SharedState, req: &Value, resp: Option<&Value>) {
    let method = req
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or("unknown")
        .to_string();
    let tool_name = if method == "tools/call" {
        req.pointer("/params/name")
            .and_then(Value::as_str)
            .map(str::to_string)
    } else {
        None
    };
    let (ok, detail) = match resp {
        None => (true, "notification".to_string()),
        Some(r) => {
            if let Some(msg) = r.pointer("/error/message").and_then(Value::as_str) {
                (false, msg.to_string())
            } else if r.pointer("/result/isError").and_then(Value::as_bool) == Some(true) {
                let err_txt = r
                    .pointer("/result/content/0/text")
                    .and_then(Value::as_str)
                    .unwrap_or("tool error");
                (false, err_txt.to_string())
            } else {
                (true, "ok".to_string())
            }
        }
    };
    push_log(
        state,
        McpRequestLog {
            timestamp: unix_now(),
            method,
            tool_name,
            ok,
            detail,
        },
    );
}

fn discovery_payload(state: &SharedState) -> Value {
    let origin_policy = if is_loopback_bind(&state.host) {
        "localhost-only"
    } else {
        "localhost-only+bearer-token"
    };
    json!({
        "name": mcp::SERVER_NAME,
        "version": mcp::SERVER_VERSION,
        "protocolVersion": mcp::PROTOCOL_VERSION,
        "supportedProtocolVersions": mcp::SUPPORTED_PROTOCOL_VERSIONS,
        "transport": "streamable-http",
        "endpoint": "/mcp",
        "url": endpoint_url(&state.host, state.port),
        "skillEndpoint": "/skill/SKILL.md",
        "skillIndex": "/skill/index",
        "originPolicy": origin_policy,
        "authRequired": state.auth_token.is_some(),
        "tools": mcp::list_tools().len(),
        "resources": mcp::list_resources().len(),
        "resourceTemplates": mcp::list_resource_templates().len(),
        "prompts": mcp::list_prompts().len(),
        "status": "ok"
    })
}

fn extract_negotiated_protocol(resp: &Value) -> Option<&str> {
    if let Some(items) = resp.as_array() {
        items
            .iter()
            .find_map(|v| v.pointer("/result/protocolVersion").and_then(Value::as_str))
    } else {
        resp.pointer("/result/protocolVersion")
            .and_then(Value::as_str)
    }
}

fn check_accept_json(accept: Option<&str>) -> bool {
    let Some(raw) = accept.map(str::trim).filter(|s| !s.is_empty()) else {
        return true;
    };
    let ranges: Vec<String> = raw
        .split(',')
        .map(|part| {
            part.split(';')
                .next()
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase()
        })
        .filter(|s| !s.is_empty())
        .collect();
    if ranges.is_empty() {
        return true;
    }
    let has_sse = ranges.iter().any(|r| r == "text/event-stream");
    let allows_json = ranges
        .iter()
        .any(|r| r == "application/json" || r == "application/*" || r == "*/*");
    !has_sse || allows_json
}

fn check_bearer_auth(expected: Option<&str>, headers: &HashMap<String, String>) -> bool {
    let Some(exp) = expected else {
        return true;
    };
    let Some(auth) = headers.get("authorization") else {
        return false;
    };
    let Some((scheme, tok)) = auth.trim().split_once(' ') else {
        return false;
    };
    scheme.eq_ignore_ascii_case("bearer") && ct_eq(tok.trim().as_bytes(), exp.as_bytes())
}

/// Graceful close after a response: send FIN, then drain what the client is still sending (bounded)
/// before the socket is dropped. Closing with unread request bytes makes the OS send a RST, which
/// can discard the response in the client's receive buffer (seen as "Connection reset by peer" on
/// macOS when an early error such as an oversized body is answered before the body is read).
fn linger_close(stream: TcpStream) {
    const MAX_DRAIN: usize = 4 << 20;
    const MAX_WAIT: Duration = Duration::from_millis(500);
    let _ = stream.shutdown(Shutdown::Write);
    let _ = stream.set_read_timeout(Some(Duration::from_millis(100)));
    let started = std::time::Instant::now();
    let mut sink = [0u8; 8192];
    let mut drained = 0usize;
    let mut s = &stream;
    while drained < MAX_DRAIN && started.elapsed() < MAX_WAIT {
        match s.read(&mut sink) {
            Ok(0) | Err(_) => break,
            Ok(n) => drained += n,
        }
    }
}

fn handle_connection(
    mut stream: TcpStream,
    state: &SharedState,
    callbacks: Option<&mcp::McpCallbacks>,
) -> io::Result<()> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));

    let req = match parse_request(&stream) {
        Ok(Some(r)) => r,
        Ok(None) => return Ok(()),
        Err(e) => {
            return write_json(&mut stream, e.status, &json!({ "error": e.msg }), None, &[]);
        }
    };

    // Defend against DNS rebinding when bound to loopback.
    if is_loopback_bind(&state.host)
        && let Some(host_hdr) = req.headers.get("host")
        && !is_allowed_host(host_hdr)
    {
        return write_json(
            &mut stream,
            "403 Forbidden",
            &json!({ "error": "Host header not allowed; only loopback hosts are permitted." }),
            None,
            &[],
        );
    }

    // Per MCP Streamable HTTP spec, reject any non-localhost Origin (including preflight OPTIONS)
    // and never send Access-Control-Allow-Origin: *.
    let cors_origin = match req.headers.get("origin") {
        Some(orig) => {
            if !is_allowed_origin(orig) {
                return write_json(
                    &mut stream,
                    "403 Forbidden",
                    &json!({ "error": "Origin not allowed; only localhost origins are permitted." }),
                    None,
                    &[],
                );
            }
            Some(orig.trim())
        }
        None => None,
    };

    if req.method == "OPTIONS" {
        return write_response(&mut stream, "204 No Content", None, &[], cors_origin, &[]);
    }

    let is_health = req.method == "GET" && req.path == "/health";
    if !is_health && !check_bearer_auth(state.auth_token.as_deref(), &req.headers) {
        return write_json(
            &mut stream,
            "401 Unauthorized",
            &json!({ "error": "Bearer token required for remote/LAN MCP access." }),
            cors_origin,
            &[("WWW-Authenticate", "Bearer")],
        );
    }

    match (req.method.as_str(), req.path.as_str()) {
        ("GET", "/health" | "/.well-known/mcp.json" | "/") => write_json(
            &mut stream,
            "200 OK",
            &discovery_payload(state),
            cors_origin,
            &[],
        ),
        ("GET", "/skill" | "/skill/SKILL.md") => {
            match skill_kb::read_file(&state.skill_root, "SKILL.md") {
                Ok((_p, md)) => write_response(
                    &mut stream,
                    "200 OK",
                    Some("text/markdown; charset=utf-8"),
                    md.as_bytes(),
                    cors_origin,
                    &[],
                ),
                Err(e) => write_json(
                    &mut stream,
                    "404 Not Found",
                    &json!({ "error": e.to_string() }),
                    cors_origin,
                    &[],
                ),
            }
        }
        ("GET", "/skill/index") => match skill_kb::overview(&state.skill_root) {
            Ok(ov) => {
                let learnings = skill_kb::list_learnings(&state.skill_root)
                    .map(|v| v.len())
                    .unwrap_or(0);
                write_json(
                    &mut stream,
                    "200 OK",
                    &json!({ "overview": ov, "learnings": learnings }),
                    cors_origin,
                    &[],
                )
            }
            Err(e) => write_json(
                &mut stream,
                "500 Internal Server Error",
                &json!({ "error": e.to_string() }),
                cors_origin,
                &[],
            ),
        },
        ("GET", p) if p.starts_with("/skill/files/") => {
            let rel = mcp::pct_decode(p.trim_start_matches("/skill/files/"));
            match skill_kb::read_file(&state.skill_root, &rel) {
                Ok((_canon, content)) => write_response(
                    &mut stream,
                    "200 OK",
                    Some("text/markdown; charset=utf-8"),
                    content.as_bytes(),
                    cors_origin,
                    &[],
                ),
                Err(e) => write_json(
                    &mut stream,
                    "404 Not Found",
                    &json!({ "error": e.to_string() }),
                    cors_origin,
                    &[],
                ),
            }
        }
        ("GET", "/mcp") => {
            let wants_sse = req
                .headers
                .get("accept")
                .is_some_and(|a| a.to_ascii_lowercase().contains("text/event-stream"));
            if wants_sse {
                write_response(
                    &mut stream,
                    "405 Method Not Allowed",
                    Some("text/plain; charset=utf-8"),
                    b"SSE stream not offered; send JSON-RPC requests via POST /mcp",
                    cors_origin,
                    &[("Allow", "POST, DELETE, OPTIONS")],
                )
            } else {
                write_json(
                    &mut stream,
                    "200 OK",
                    &discovery_payload(state),
                    cors_origin,
                    &[],
                )
            }
        }
        ("DELETE", "/mcp") => {
            let Some(sid) = req
                .headers
                .get("mcp-session-id")
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
            else {
                return write_json(
                    &mut stream,
                    "400 Bad Request",
                    &json!({ "error": "Mcp-Session-Id header is required for DELETE /mcp." }),
                    cors_origin,
                    &[],
                );
            };
            if !is_valid_session_id(sid) {
                return write_json(
                    &mut stream,
                    "400 Bad Request",
                    &json!({ "error": "Invalid Mcp-Session-Id header." }),
                    cors_origin,
                    &[],
                );
            }
            let now = unix_now();
            let removed = state
                .sessions
                .lock()
                .ok()
                .and_then(|mut active| {
                    prune_sessions(&mut active, now);
                    active.remove(sid)
                })
                .is_some();
            if !removed {
                return write_json(
                    &mut stream,
                    "404 Not Found",
                    &json!({ "error": "MCP session not found or already terminated." }),
                    cors_origin,
                    &[],
                );
            }
            if let Ok(mut closed) = state.terminated_sessions.lock() {
                prune_terminated(&mut closed, now);
                closed.insert(sid.to_string(), now);
            }
            write_response(&mut stream, "204 No Content", None, &[], cors_origin, &[])
        }
        ("POST", "/mcp" | "/") => {
            if !check_accept_json(req.headers.get("accept").map(String::as_str)) {
                return write_json(
                    &mut stream,
                    "406 Not Acceptable",
                    &json!({ "error": "Client Accept header must allow application/json." }),
                    cors_origin,
                    &[],
                );
            }

            if let Some(proto_hdr) = req
                .headers
                .get("mcp-protocol-version")
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                && !mcp::SUPPORTED_PROTOCOL_VERSIONS.contains(&proto_hdr)
            {
                return write_json(
                    &mut stream,
                    "400 Bad Request",
                    &json!({
                        "error": format!(
                            "Unsupported MCP-Protocol-Version '{proto_hdr}' (supported: {}).",
                            mcp::SUPPORTED_PROTOCOL_VERSIONS.join(", ")
                        )
                    }),
                    cors_origin,
                    &[],
                );
            }

            let req_session = req
                .headers
                .get("mcp-session-id")
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());

            if let Some(ref sid) = req_session
                && !is_valid_session_id(sid)
            {
                return write_json(
                    &mut stream,
                    "400 Bad Request",
                    &json!({ "error": "Invalid Mcp-Session-Id header." }),
                    cors_origin,
                    &[],
                );
            }

            let payload: Value = match serde_json::from_slice(&req.body) {
                Ok(v) => v,
                Err(e) => {
                    push_log(
                        state,
                        McpRequestLog {
                            timestamp: unix_now(),
                            method: "parse".to_string(),
                            tool_name: None,
                            ok: false,
                            detail: format!("Parse error: {e}"),
                        },
                    );
                    return write_json(
                        &mut stream,
                        "400 Bad Request",
                        &json!({
                            "jsonrpc": "2.0",
                            "id": Value::Null,
                            "error": { "code": -32700, "message": format!("Parse error: {e}") }
                        }),
                        cors_origin,
                        &[],
                    );
                }
            };

            if let Some(items) = payload.as_array()
                && items.is_empty()
            {
                return write_json(
                    &mut stream,
                    "400 Bad Request",
                    &json!({
                        "jsonrpc": "2.0",
                        "id": Value::Null,
                        "error": { "code": -32600, "message": "Invalid Request: empty JSON-RPC batch." }
                    }),
                    cors_origin,
                    &[],
                );
            }

            let now = unix_now();
            let mut active_proto: Option<String> = None;
            let mut active_client: Option<String> = None;
            if let Some(ref sid) = req_session {
                let is_terminated =
                    state
                        .terminated_sessions
                        .lock()
                        .ok()
                        .is_some_and(|mut closed| {
                            prune_terminated(&mut closed, now);
                            closed.contains_key(sid)
                        });
                if is_terminated {
                    return write_json(
                        &mut stream,
                        "404 Not Found",
                        &json!({ "error": "MCP session has been terminated; re-initialize." }),
                        cors_origin,
                        &[],
                    );
                }
                let found_session = state.sessions.lock().ok().and_then(|mut active| {
                    prune_sessions(&mut active, now);
                    if let Some(info) = active.get_mut(sid) {
                        info.last_seen = now;
                        Some((info.protocol_version.clone(), info.client_name.clone()))
                    } else {
                        None
                    }
                });
                let Some((proto, client_name)) = found_session else {
                    return write_json(
                        &mut stream,
                        "404 Not Found",
                        &json!({ "error": "Unknown or expired MCP session; re-initialize." }),
                        cors_origin,
                        &[],
                    );
                };
                active_proto = Some(proto);
                active_client = client_name;
            }

            let extract_client = |v: &Value| -> Option<String> {
                let pick = |item: &Value| -> Option<String> {
                    if item.get("method").and_then(Value::as_str) != Some("initialize") {
                        return None;
                    }
                    item.pointer("/params/clientInfo/name")
                        .and_then(Value::as_str)
                        .map(mcp::normalize_agent_name)
                        .filter(|s| !s.is_empty())
                };
                match v {
                    Value::Array(items) => items.iter().find_map(pick),
                    single => pick(single),
                }
            };
            let ua_client = req
                .headers
                .get("user-agent")
                .map(|u| mcp::normalize_agent_name(u))
                .filter(|n| {
                    matches!(
                        n.as_str(),
                        "claude-code"
                            | "codex"
                            | "antigravity"
                            | "gemini-cli"
                            | "cursor"
                            | "windsurf"
                            | "vscode"
                    )
                });
            let init_client = extract_client(&payload).or(ua_client);
            let effective_client = active_client.or_else(|| init_client.clone());

            let session_proto_hint = active_proto.as_deref().or_else(|| {
                req.headers
                    .get("mcp-protocol-version")
                    .map(|s| s.trim())
                    .filter(|v| mcp::SUPPORTED_PROTOCOL_VERSIONS.contains(v))
            });

            let mut minted_session: Option<String> = None;
            let mut negotiated_proto = session_proto_hint
                .unwrap_or(mcp::PROTOCOL_VERSION)
                .to_string();

            let out_value: Option<Value> =
                mcp::with_caller_agent(effective_client.as_deref(), || {
                    if let Some(items) = payload.as_array() {
                        let mut responses = Vec::new();
                        for item in items {
                            let resp = mcp::handle_message_with_protocol(
                                item,
                                callbacks,
                                session_proto_hint,
                            );
                            log_rpc_result(state, item, resp.as_ref());
                            if let Some(r) = resp {
                                responses.push(r);
                            }
                        }
                        if responses.is_empty() {
                            None
                        } else {
                            Some(Value::Array(responses))
                        }
                    } else {
                        let resp = mcp::handle_message_with_protocol(
                            &payload,
                            callbacks,
                            session_proto_hint,
                        );
                        log_rpc_result(state, &payload, resp.as_ref());
                        resp
                    }
                });

            if let Some(ref v) = out_value
                && let Some(p) = extract_negotiated_protocol(v)
            {
                let sid = mint_session_id(state);
                if let Ok(mut active) = state.sessions.lock() {
                    prune_sessions(&mut active, now);
                    active.insert(
                        sid.clone(),
                        SessionInfo {
                            protocol_version: p.to_string(),
                            client_name: init_client.clone(),
                            last_seen: now,
                        },
                    );
                }
                minted_session = Some(sid);
                negotiated_proto = p.to_string();
            }

            let session_header = minted_session.or(req_session);
            let mut headers_vec: Vec<(&str, &str)> =
                vec![("MCP-Protocol-Version", negotiated_proto.as_str())];
            if let Some(ref sid) = session_header {
                headers_vec.push(("Mcp-Session-Id", sid.as_str()));
            }

            match out_value {
                Some(v) => write_json(&mut stream, "200 OK", &v, cors_origin, &headers_vec),
                None => write_response(
                    &mut stream,
                    "202 Accepted",
                    None,
                    &[],
                    cors_origin,
                    &headers_vec,
                ),
            }
        }
        _ => write_json(
            &mut stream,
            "404 Not Found",
            &json!({ "error": format!("No route for {} {}", req.method, req.path) }),
            cors_origin,
            &[],
        ),
    }
}
