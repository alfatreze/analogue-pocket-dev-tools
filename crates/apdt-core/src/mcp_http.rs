//! Exposed local Streamable HTTP MCP server (`std::net::TcpListener`).
//!
//! Runs the same JSON-RPC 2.0 MCP engine as stdio (`crate::mcp`) over HTTP so
//! local AI clients, IDEs, and scripts can connect to `http://127.0.0.1:41737/mcp`
//! without spawning or re-configuring per-session stdio processes.

use crate::{ErrorCode, TauError, mcp, skill_kb};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, VecDeque},
    io::{self, BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub const DEFAULT_PORT: u16 = 41737;
const MAX_BODY_BYTES: usize = 16 << 20;
const MAX_RECENT_LOGS: usize = 40;

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct McpHttpConfig {
    pub host: String,
    pub port: u16,
}

impl Default for McpHttpConfig {
    fn default() -> Self {
        Self {
            host: "127.0.0.1".to_string(),
            port: DEFAULT_PORT,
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
    pub started_at: u64,
    pub request_count: u64,
    pub recent_requests: Vec<McpRequestLog>,
}

struct SharedState {
    host: String,
    port: u16,
    started_at: u64,
    skill_root: PathBuf,
    request_count: AtomicU64,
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

        let stop = Arc::new(AtomicBool::new(false));
        let state = Arc::new(SharedState {
            host,
            port: bound_port,
            started_at: unix_now(),
            skill_root,
            request_count: AtomicU64::new(0),
            recent: Mutex::new(VecDeque::with_capacity(MAX_RECENT_LOGS)),
        });

        let stop_bg = Arc::clone(&stop);
        let state_bg = Arc::clone(&state);
        let handle = thread::spawn(move || {
            while !stop_bg.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _addr)) => {
                        let st = Arc::clone(&state_bg);
                        let cb = callbacks.clone();
                        thread::spawn(move || {
                            let _ = handle_connection(stream, &st, cb.as_deref());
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

fn read_chunked_body<R: BufRead>(reader: &mut R) -> io::Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut line = String::new();
    loop {
        line.clear();
        if reader.read_line(&mut line)? == 0 {
            break;
        }
        let hex_len = line.split(';').next().unwrap_or("").trim();
        let size = usize::from_str_radix(hex_len, 16)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid chunk size"))?;
        if size == 0 {
            // Consume optional trailer / trailing CRLF.
            let mut trailer = String::new();
            let _ = reader.read_line(&mut trailer);
            break;
        }
        if out.len().saturating_add(size) > MAX_BODY_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "request body too large",
            ));
        }
        let mut chunk = vec![0u8; size];
        reader.read_exact(&mut chunk)?;
        out.extend_from_slice(&chunk);
        let mut crlf = [0u8; 2];
        reader.read_exact(&mut crlf)?;
    }
    Ok(out)
}

fn parse_request(stream: &TcpStream) -> io::Result<Option<HttpRequest>> {
    let mut reader = BufReader::new(stream);
    let mut request_line = String::new();
    let n = reader.read_line(&mut request_line)?;
    if n == 0 {
        return Ok(None);
    }
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("").to_ascii_uppercase();
    let raw_target = parts.next().unwrap_or("/");
    let path = raw_target.split('?').next().unwrap_or("/").to_string();

    let mut headers = HashMap::new();
    let mut line = String::new();
    loop {
        line.clear();
        let read = reader.read_line(&mut line)?;
        if read == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }

    let is_chunked = headers
        .get("transfer-encoding")
        .is_some_and(|v| v.to_ascii_lowercase().contains("chunked"));
    let body = if is_chunked {
        read_chunked_body(&mut reader)?
    } else if let Some(len_str) = headers.get("content-length") {
        let len: usize = len_str
            .parse()
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "bad content-length"))?;
        if len > MAX_BODY_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "request body too large",
            ));
        }
        let mut buf = vec![0u8; len];
        reader.read_exact(&mut buf)?;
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

fn write_response(
    stream: &mut TcpStream,
    status: &str,
    content_type: Option<&str>,
    body: &[u8],
    extra_headers: &[(&str, &str)],
) -> io::Result<()> {
    let mut head = format!(
        "HTTP/1.1 {status}\r\n\
         Content-Length: {}\r\n\
         Connection: close\r\n\
         Access-Control-Allow-Origin: *\r\n\
         Access-Control-Allow-Methods: GET, POST, DELETE, OPTIONS\r\n\
         Access-Control-Allow-Headers: Content-Type, Accept, Mcp-Session-Id, MCP-Protocol-Version\r\n",
        body.len()
    );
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
    extra_headers: &[(&str, &str)],
) -> io::Result<()> {
    let bytes =
        serde_json::to_vec(value).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    write_response(
        stream,
        status,
        Some("application/json; charset=utf-8"),
        &bytes,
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
    json!({
        "name": mcp::SERVER_NAME,
        "version": mcp::SERVER_VERSION,
        "protocolVersion": mcp::PROTOCOL_VERSION,
        "transport": "streamable-http",
        "endpoint": "/mcp",
        "url": endpoint_url(&state.host, state.port),
        "skillEndpoint": "/skill/SKILL.md",
        "skillIndex": "/skill/index",
        "tools": mcp::list_tools().len(),
        "resources": mcp::list_resources().len(),
        "prompts": mcp::list_prompts().len(),
        "status": "ok"
    })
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
            return write_json(
                &mut stream,
                "400 Bad Request",
                &json!({ "error": e.to_string() }),
                &[],
            );
        }
    };

    if req.method == "OPTIONS" {
        return write_response(&mut stream, "204 No Content", None, &[], &[]);
    }

    match (req.method.as_str(), req.path.as_str()) {
        ("GET", "/health" | "/.well-known/mcp.json" | "/") => {
            write_json(&mut stream, "200 OK", &discovery_payload(state), &[])
        }
        ("GET", "/skill" | "/skill/SKILL.md") => {
            match skill_kb::read_file(&state.skill_root, "SKILL.md") {
                Ok((_p, md)) => write_response(
                    &mut stream,
                    "200 OK",
                    Some("text/markdown; charset=utf-8"),
                    md.as_bytes(),
                    &[],
                ),
                Err(e) => write_json(
                    &mut stream,
                    "404 Not Found",
                    &json!({ "error": e.to_string() }),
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
                    &[],
                )
            }
            Err(e) => write_json(
                &mut stream,
                "500 Internal Server Error",
                &json!({ "error": e.to_string() }),
                &[],
            ),
        },
        ("GET", p) if p.starts_with("/skill/files/") => {
            let rel = p.trim_start_matches("/skill/files/");
            match skill_kb::read_file(&state.skill_root, rel) {
                Ok((_canon, content)) => write_response(
                    &mut stream,
                    "200 OK",
                    Some("text/markdown; charset=utf-8"),
                    content.as_bytes(),
                    &[],
                ),
                Err(e) => write_json(
                    &mut stream,
                    "404 Not Found",
                    &json!({ "error": e.to_string() }),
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
                    &[("Allow", "POST, DELETE, OPTIONS")],
                )
            } else {
                write_json(&mut stream, "200 OK", &discovery_payload(state), &[])
            }
        }
        ("DELETE", "/mcp") => write_response(&mut stream, "204 No Content", None, &[], &[]),
        ("POST", "/mcp" | "/") => {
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
                        &[],
                    );
                }
            };

            let session = [("Mcp-Session-Id", "apdt-local")];
            if let Some(items) = payload.as_array() {
                let mut responses = Vec::new();
                for item in items {
                    let resp = mcp::handle_message(item, callbacks);
                    log_rpc_result(state, item, resp.as_ref());
                    if let Some(r) = resp {
                        responses.push(r);
                    }
                }
                if responses.is_empty() {
                    write_response(&mut stream, "202 Accepted", None, &[], &session)
                } else {
                    write_json(&mut stream, "200 OK", &Value::Array(responses), &session)
                }
            } else {
                let resp = mcp::handle_message(&payload, callbacks);
                log_rpc_result(state, &payload, resp.as_ref());
                match resp {
                    Some(r) => write_json(&mut stream, "200 OK", &r, &session),
                    None => write_response(&mut stream, "202 Accepted", None, &[], &session),
                }
            }
        }
        _ => write_json(
            &mut stream,
            "404 Not Found",
            &json!({ "error": format!("No route for {} {}", req.method, req.path) }),
            &[],
        ),
    }
}
