use crate::{
    Result,
    ipc::control_request_args,
    paths::{load_pinned_sessions, prune_pinned_sessions, update_pinned_session},
    radar::{RADAR_INTERVAL, RadarProcess, RadarScanner, deduplicate_radar},
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, HashMap},
    fs::File,
    io::{self, BufRead, BufReader, Read, Write},
    net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream},
    path::PathBuf,
    process::Command,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::Duration,
};

const WEB_UI_HTML: &str = include_str!("web_ui.html");
const MAX_HEAD_BYTES: usize = 8 * 1024;
const MAX_BODY_BYTES: usize = 16 * 1024;
const MAX_ACTIVE_CONNS: usize = 16;
const IO_TIMEOUT: Duration = Duration::from_secs(2);
const ACCEPT_POLL: Duration = Duration::from_millis(50);

/// Parsed HTTP/1.1 request with bounded header and body sizes.
#[derive(Debug)]
pub struct HttpRequest {
    pub method: String,
    pub path: String,
    pub query: String,
    pub headers: HashMap<String, String>,
    pub body: Vec<u8>,
}

/// Simple HTTP/1.1 response returned by the local web dashboard server.
#[derive(Debug)]
pub struct HttpResponse {
    pub status: u16,
    pub reason: &'static str,
    pub content_type: &'static str,
    pub body: Vec<u8>,
    pub csp: Option<&'static str>,
}

impl HttpResponse {
    fn json(status: u16, reason: &'static str, value: &Value) -> Self {
        Self {
            status,
            reason,
            content_type: "application/json; charset=utf-8",
            body: value.to_string().into_bytes(),
            csp: None,
        }
    }

    fn html(body: &'static str) -> Self {
        Self {
            status: 200,
            reason: "OK",
            content_type: "text/html; charset=utf-8",
            body: body.as_bytes().to_vec(),
            csp: Some(
                "default-src 'self'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; connect-src 'self'; frame-ancestors 'none'",
            ),
        }
    }

    fn error(status: u16, reason: &'static str, message: &str) -> Self {
        Self::json(status, reason, &json!({ "error": message }))
    }

    fn write_to(&self, stream: &mut impl Write) -> io::Result<()> {
        let mut head = format!(
            "HTTP/1.1 {} {}\r\n\
             Content-Type: {}\r\n\
             Content-Length: {}\r\n\
             Connection: close\r\n\
             Cache-Control: no-store\r\n\
             X-Content-Type-Options: nosniff\r\n\
             X-Frame-Options: DENY\r\n\
             Referrer-Policy: no-referrer\r\n",
            self.status,
            self.reason,
            self.content_type,
            self.body.len()
        );
        if let Some(csp) = self.csp {
            head.push_str("Content-Security-Policy: ");
            head.push_str(csp);
            head.push_str("\r\n");
        }
        head.push_str("\r\n");
        stream.write_all(head.as_bytes())?;
        stream.write_all(&self.body)?;
        stream.flush()
    }
}

struct WebContext {
    control_socket: PathBuf,
    port: u16,
    token: String,
    initial_filter: String,
    pinned_file: Option<PathBuf>,
    pinned_ids: Mutex<BTreeSet<i64>>,
    radar: Mutex<RadarState>,
}

struct RadarState {
    scanner: Option<RadarScanner>,
    cached: Vec<RadarProcess>,
}

impl RadarState {
    fn snapshot(&mut self) -> Vec<RadarProcess> {
        if let Some(scanner) = self.scanner.as_mut()
            && let Some(latest) = scanner.take_latest()
        {
            self.cached = latest;
        }
        self.cached.clone()
    }
}

struct ConnGuard(Arc<AtomicUsize>);

impl Drop for ConnGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Loopback-only local HTTP server for the clickable Artemis Arma web dashboard.
pub struct WebServer {
    listener: TcpListener,
    ctx: Arc<WebContext>,
}

impl WebServer {
    /// Bind strictly to `127.0.0.1:<port>` with a fresh 256-bit CSPRNG session token.
    pub fn bind(
        control_socket: PathBuf,
        port: u16,
        initial_filter: Option<String>,
        enable_radar: bool,
    ) -> Result<Self> {
        Self::bind_with_pins(control_socket, port, initial_filter, None, enable_radar)
    }

    /// Bind strictly to `127.0.0.1:<port>` with optional shared pinned-sessions persistence.
    pub fn bind_with_pins(
        control_socket: PathBuf,
        port: u16,
        initial_filter: Option<String>,
        pinned_file: Option<PathBuf>,
        enable_radar: bool,
    ) -> Result<Self> {
        let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port);
        let listener = TcpListener::bind(addr)?;
        let actual_port = listener.local_addr()?.port();
        listener.set_nonblocking(true)?;
        let token = generate_token()?;
        let scanner = enable_radar.then(|| RadarScanner::spawn(RADAR_INTERVAL));
        let initial_pins = pinned_file
            .as_deref()
            .map(load_pinned_sessions)
            .unwrap_or_default();
        let ctx = Arc::new(WebContext {
            control_socket,
            port: actual_port,
            token,
            initial_filter: initial_filter.unwrap_or_default(),
            pinned_file,
            pinned_ids: Mutex::new(initial_pins),
            radar: Mutex::new(RadarState {
                scanner,
                cached: Vec::new(),
            }),
        });
        Ok(Self { listener, ctx })
    }

    pub fn port(&self) -> u16 {
        self.ctx.port
    }

    pub fn token(&self) -> &str {
        &self.ctx.token
    }

    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}/#token={}", self.ctx.port, self.ctx.token)
    }

    /// Serve requests until `stop` becomes true.
    pub fn serve_until(&self, stop: Arc<AtomicBool>) -> Result<()> {
        let active = Arc::new(AtomicUsize::new(0));
        while !stop.load(Ordering::Relaxed) {
            match self.listener.accept() {
                Ok((stream, _peer)) => {
                    if active.fetch_add(1, Ordering::AcqRel) >= MAX_ACTIVE_CONNS {
                        active.fetch_sub(1, Ordering::AcqRel);
                        let mut stream = stream;
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
                        let _ = HttpResponse::error(503, "Service Unavailable", "too many connections")
                            .write_to(&mut stream);
                        continue;
                    }
                    let ctx = Arc::clone(&self.ctx);
                    let guard = ConnGuard(Arc::clone(&active));
                    thread::spawn(move || {
                        let _guard = guard;
                        handle_connection(stream, &ctx);
                    });
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    thread::sleep(ACCEPT_POLL);
                }
                Err(error) => return Err(error.into()),
            }
        }
        Ok(())
    }
}

/// Launch the local web dashboard, optionally opening the default browser.
pub fn run_web(
    control_socket: PathBuf,
    pinned_file: Option<PathBuf>,
    port: u16,
    initial_filter: Option<String>,
    open_browser: bool,
    stop: Arc<AtomicBool>,
) -> Result<()> {
    let server = WebServer::bind_with_pins(control_socket, port, initial_filter, pinned_file, true)?;
    let url = server.url();
    println!("Artemis Arma web UI: {url}");
    println!("Press Ctrl+C to stop.");
    if open_browser {
        let _ = open_in_browser(&url);
    }
    server.serve_until(stop)
}

fn open_in_browser(url: &str) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        Command::new("open").arg(url).spawn()?;
        Ok(())
    }
    #[cfg(target_os = "linux")]
    {
        Command::new("xdg-open").arg(url).spawn()?;
        Ok(())
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = url;
        Ok(())
    }
}

fn handle_connection(mut stream: TcpStream, ctx: &WebContext) {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
    let _ = stream.set_write_timeout(Some(IO_TIMEOUT));

    let response = match parse_http_request(&stream) {
        Ok(req) => route_request(&req, ctx),
        Err(resp) => resp,
    };
    let _ = response.write_to(&mut stream);
}

/// Parse one HTTP/1.1 request with strict size limits and no chunked smuggling.
pub fn parse_http_request(stream: impl Read) -> std::result::Result<HttpRequest, HttpResponse> {
    let mut reader = BufReader::new(stream);
    let mut head_bytes = 0usize;
    let mut request_line = String::new();
    let n = read_bounded_line(&mut reader, &mut request_line, MAX_HEAD_BYTES)?;
    if n == 0 || !request_line.ends_with('\n') {
        return Err(HttpResponse::error(
            400,
            "Bad Request",
            "incomplete request line",
        ));
    }
    head_bytes += n;

    let mut parts = request_line.trim_end_matches(['\r', '\n']).split(' ');
    let method = parts
        .next()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| HttpResponse::error(400, "Bad Request", "missing method"))?
        .to_owned();
    let target = parts
        .next()
        .filter(|s| s.starts_with('/'))
        .ok_or_else(|| HttpResponse::error(400, "Bad Request", "invalid request target"))?;
    let version = parts.next().unwrap_or("");
    if parts.next().is_some() || !matches!(version, "HTTP/1.1" | "HTTP/1.0") {
        return Err(HttpResponse::error(400, "Bad Request", "unsupported HTTP version"));
    }

    let (path, query) = match target.split_once('?') {
        Some((p, q)) => (p.to_owned(), q.to_owned()),
        None => (target.to_owned(), String::new()),
    };

    let mut headers = HashMap::new();
    loop {
        let mut line = String::new();
        let remaining = MAX_HEAD_BYTES.saturating_sub(head_bytes);
        if remaining == 0 {
            return Err(HttpResponse::error(
                431,
                "Request Header Fields Too Large",
                "headers too large",
            ));
        }
        let read = read_bounded_line(&mut reader, &mut line, remaining)?;
        if read == 0 || !line.ends_with('\n') {
            return Err(HttpResponse::error(
                400,
                "Bad Request",
                "incomplete headers",
            ));
        }
        head_bytes += read;
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        let Some((name, value)) = trimmed.split_once(':') else {
            return Err(HttpResponse::error(400, "Bad Request", "malformed header"));
        };
        let key = name.trim().to_ascii_lowercase();
        let val = value.trim().to_owned();
        if headers.contains_key(&key) {
            return Err(HttpResponse::error(400, "Bad Request", "duplicate header"));
        }
        headers.insert(key, val);
    }

    if headers.contains_key("transfer-encoding") {
        return Err(HttpResponse::error(
            400,
            "Bad Request",
            "transfer-encoding not supported",
        ));
    }

    let content_len = match headers.get("content-length") {
        Some(raw) => raw
            .parse::<usize>()
            .map_err(|_| HttpResponse::error(400, "Bad Request", "invalid content-length"))?,
        None => 0,
    };
    if content_len > MAX_BODY_BYTES {
        return Err(HttpResponse::error(
            413,
            "Payload Too Large",
            "request body too large",
        ));
    }

    let mut body = vec![0u8; content_len];
    if content_len > 0 {
        reader
            .read_exact(&mut body)
            .map_err(|_| HttpResponse::error(400, "Bad Request", "truncated request body"))?;
    }

    Ok(HttpRequest {
        method,
        path,
        query,
        headers,
        body,
    })
}

fn read_bounded_line(
    reader: &mut impl BufRead,
    out: &mut String,
    limit: usize,
) -> std::result::Result<usize, HttpResponse> {
    let mut buf = Vec::new();
    let n = reader
        .take((limit + 1) as u64)
        .read_until(b'\n', &mut buf)
        .map_err(|_| HttpResponse::error(400, "Bad Request", "read failed"))?;
    if n > limit {
        return Err(HttpResponse::error(
            431,
            "Request Header Fields Too Large",
            "header line too large",
        ));
    }
    *out = String::from_utf8(buf)
        .map_err(|_| HttpResponse::error(400, "Bad Request", "non-UTF-8 header"))?;
    Ok(n)
}

fn route_request(req: &HttpRequest, ctx: &WebContext) -> HttpResponse {
    if !validate_host(req.headers.get("host").map(String::as_str), ctx.port) {
        return HttpResponse::error(403, "Forbidden", "invalid Host header");
    }
    if let Some(origin) = req.headers.get("origin").map(String::as_str)
        && !validate_origin(origin, ctx.port)
    {
        return HttpResponse::error(403, "Forbidden", "invalid Origin header");
    }

    if req.method == "GET" && (req.path == "/" || req.path == "/index.html") {
        return HttpResponse::html(WEB_UI_HTML);
    }

    if !req.path.starts_with("/api/") {
        return HttpResponse::error(404, "Not Found", "not found");
    }

    let supplied = req
        .headers
        .get("x-artemis-token")
        .map(String::as_str)
        .unwrap_or("");
    if !constant_time_eq(supplied.as_bytes(), ctx.token.as_bytes()) {
        return HttpResponse::error(401, "Unauthorized", "missing or invalid token");
    }

    match (req.method.as_str(), req.path.as_str()) {
        ("GET", "/api/state") => handle_get_state(ctx),
        ("GET", "/api/rules") => handle_get_rules(req, ctx),
        ("GET", "/api/history") => handle_get_history(ctx),
        ("POST", "/api/mode") => handle_post_mode(req, ctx),
        ("POST", "/api/off") => handle_post_off(req, ctx),
        ("POST", "/api/off-all") => handle_control(ctx, &["off".into(), "all".into()]),
        ("POST", "/api/cancel") => handle_post_cancel(req, ctx),
        ("POST", "/api/rename") => handle_post_rename(req, ctx),
        ("POST", "/api/deregister") => handle_post_deregister(req, ctx),
        ("POST", "/api/deregister-idle") => handle_post_deregister_idle(ctx),
        ("POST", "/api/pin") => handle_post_pin(req, ctx),
        ("POST", "/api/rule/add") => handle_post_rule_add(req, ctx),
        ("POST", "/api/rule/remove") => handle_post_rule_remove(req, ctx),
        _ => HttpResponse::error(405, "Method Not Allowed", "unsupported endpoint or method"),
    }
}

fn handle_get_state(ctx: &WebContext) -> HttpResponse {
    let radar = ctx
        .radar
        .lock()
        .map(|mut guard| guard.snapshot())
        .unwrap_or_default();

    let (daemon_online, profile, sessions, pending) =
        match control_request_args(&ctx.control_socket, &["status-json".into()]) {
            Ok(raw) => match serde_json::from_str::<Value>(&raw) {
                Ok(val) => (
                    true,
                    val.get("profile")
                        .and_then(Value::as_str)
                        .unwrap_or("simple")
                        .to_owned(),
                    val.get("sessions")
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default(),
                    val.get("pending")
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default(),
                ),
                Err(_) => (false, "simple".into(), Vec::new(), Vec::new()),
            },
            Err(_) => (false, "simple".into(), Vec::new(), Vec::new()),
        };

    let live_tracked: Vec<(&str, &str)> = sessions
        .iter()
        .filter(|s| s.get("live").and_then(Value::as_bool) == Some(true))
        .filter_map(|s| {
            Some((
                s.get("provider")?.as_str()?,
                s.get("scope")?.as_str()?,
            ))
        })
        .collect();

    let unhooked: Vec<Value> = deduplicate_radar(&radar, &live_tracked)
        .into_iter()
        .map(|proc| {
            json!({
                "pid": proc.pid,
                "provider": proc.provider,
                "scope": proc.scope.to_string_lossy(),
                "branch": proc.branch,
            })
        })
        .collect();

    let pinned_ids: Vec<i64> = if let Some(path) = ctx.pinned_file.as_deref() {
        let from_disk = load_pinned_sessions(path);
        if let Ok(mut guard) = ctx.pinned_ids.lock() {
            *guard = from_disk.clone();
        }
        from_disk.into_iter().collect()
    } else {
        ctx.pinned_ids
            .lock()
            .map(|guard| guard.iter().copied().collect())
            .unwrap_or_default()
    };

    HttpResponse::json(
        200,
        "OK",
        &json!({
            "daemon_online": daemon_online,
            "profile": profile,
            "sessions": sessions,
            "pending": pending,
            "unhooked": unhooked,
            "pinned_ids": pinned_ids,
            "initial_filter": ctx.initial_filter,
        }),
    )
}

fn handle_get_rules(req: &HttpRequest, ctx: &WebContext) -> HttpResponse {
    let scope = query_param(&req.query, "scope").unwrap_or("global");
    if !is_valid_scope(scope) {
        return HttpResponse::error(400, "Bad Request", "invalid scope");
    }
    match control_request_args(&ctx.control_socket, &["rules-json".into(), scope.into()]) {
        Ok(raw) => match serde_json::from_str::<Value>(&raw) {
            Ok(val) => HttpResponse::json(200, "OK", &val),
            Err(_) => HttpResponse::error(502, "Bad Gateway", "invalid rules response"),
        },
        Err(_) => HttpResponse::error(503, "Service Unavailable", "daemon offline"),
    }
}

fn handle_get_history(ctx: &WebContext) -> HttpResponse {
    match control_request_args(&ctx.control_socket, &["history-json".into(), "50".into()]) {
        Ok(raw) => match serde_json::from_str::<Value>(&raw) {
            Ok(val) => HttpResponse::json(200, "OK", &val),
            Err(_) => HttpResponse::error(502, "Bad Gateway", "invalid history response"),
        },
        Err(_) => HttpResponse::error(503, "Service Unavailable", "daemon offline"),
    }
}

fn handle_post_mode(req: &HttpRequest, ctx: &WebContext) -> HttpResponse {
    let Ok(body) = serde_json::from_slice::<Value>(&req.body) else {
        return HttpResponse::error(400, "Bad Request", "invalid JSON body");
    };
    let Some(id) = positive_id(&body, "session_id") else {
        return HttpResponse::error(400, "Bad Request", "session_id must be a positive integer");
    };
    let Some(mode) = body.get("mode").and_then(Value::as_str) else {
        return HttpResponse::error(400, "Bad Request", "missing mode");
    };
    if !matches!(mode, "native" | "whitelist" | "all") {
        return HttpResponse::error(400, "Bad Request", "mode must be native, whitelist, or all");
    }
    let Some(delay) = body.get("delay_ms").and_then(Value::as_u64) else {
        return HttpResponse::error(400, "Bad Request", "missing delay_ms");
    };
    if !(1..=60_000).contains(&delay) {
        return HttpResponse::error(400, "Bad Request", "delay_ms must be between 1 and 60000");
    }
    handle_control(
        ctx,
        &[
            "mode".into(),
            id.to_string(),
            mode.into(),
            delay.to_string(),
        ],
    )
}

fn handle_post_off(req: &HttpRequest, ctx: &WebContext) -> HttpResponse {
    let Ok(body) = serde_json::from_slice::<Value>(&req.body) else {
        return HttpResponse::error(400, "Bad Request", "invalid JSON body");
    };
    let Some(id) = positive_id(&body, "session_id") else {
        return HttpResponse::error(400, "Bad Request", "session_id must be a positive integer");
    };
    handle_control(ctx, &["off".into(), id.to_string()])
}

fn handle_post_cancel(req: &HttpRequest, ctx: &WebContext) -> HttpResponse {
    let Ok(body) = serde_json::from_slice::<Value>(&req.body) else {
        return HttpResponse::error(400, "Bad Request", "invalid JSON body");
    };
    let Some(id) = positive_id(&body, "session_id") else {
        return HttpResponse::error(400, "Bad Request", "session_id must be a positive integer");
    };
    let Some(req_id) = clean_field(&body, "request_id", 128) else {
        return HttpResponse::error(400, "Bad Request", "invalid request_id");
    };
    handle_control(ctx, &["cancel".into(), id.to_string(), req_id])
}

fn handle_post_rename(req: &HttpRequest, ctx: &WebContext) -> HttpResponse {
    let Ok(body) = serde_json::from_slice::<Value>(&req.body) else {
        return HttpResponse::error(400, "Bad Request", "invalid JSON body");
    };
    let Some(id) = positive_id(&body, "session_id") else {
        return HttpResponse::error(400, "Bad Request", "session_id must be a positive integer");
    };
    let Some(name) = clean_field(&body, "name", 80) else {
        return HttpResponse::error(400, "Bad Request", "invalid session name");
    };
    handle_control(ctx, &["rename".into(), id.to_string(), name])
}

fn handle_post_deregister(req: &HttpRequest, ctx: &WebContext) -> HttpResponse {
    let Ok(body) = serde_json::from_slice::<Value>(&req.body) else {
        return HttpResponse::error(400, "Bad Request", "invalid JSON body");
    };
    let Some(id) = positive_id(&body, "session_id") else {
        return HttpResponse::error(400, "Bad Request", "session_id must be a positive integer");
    };
    let response = handle_control(ctx, &["deregister".into(), id.to_string()]);
    if response.status == 200 {
        if let Some(path) = ctx.pinned_file.as_deref() {
            if let Ok(updated) = update_pinned_session(path, id, false)
                && let Ok(mut guard) = ctx.pinned_ids.lock()
            {
                *guard = updated;
            }
        } else if let Ok(mut guard) = ctx.pinned_ids.lock() {
            guard.remove(&id);
        }
    }
    response
}

fn handle_post_deregister_idle(ctx: &WebContext) -> HttpResponse {
    let response = handle_control(ctx, &["deregister".into(), "idle".into()]);
    if response.status == 200
        && let Ok(raw) = control_request_args(&ctx.control_socket, &["status-json".into()])
        && let Ok(val) = serde_json::from_str::<Value>(&raw)
    {
        let valid_ids: BTreeSet<i64> = val
            .get("sessions")
            .and_then(Value::as_array)
            .map(|rows| {
                rows.iter()
                    .filter_map(|row| row.get("id").and_then(Value::as_i64))
                    .collect()
            })
            .unwrap_or_default();
        if let Some(path) = ctx.pinned_file.as_deref() {
            if let Ok(pruned) = prune_pinned_sessions(path, &valid_ids)
                && let Ok(mut guard) = ctx.pinned_ids.lock()
            {
                *guard = pruned;
            }
        } else if let Ok(mut guard) = ctx.pinned_ids.lock() {
            guard.retain(|id| valid_ids.contains(id));
        }
    }
    response
}

fn handle_post_pin(req: &HttpRequest, ctx: &WebContext) -> HttpResponse {
    let Ok(body) = serde_json::from_slice::<Value>(&req.body) else {
        return HttpResponse::error(400, "Bad Request", "invalid JSON body");
    };
    let Some(id) = positive_id(&body, "session_id") else {
        return HttpResponse::error(400, "Bad Request", "session_id must be a positive integer");
    };
    let Some(pinned) = body.get("pinned").and_then(Value::as_bool) else {
        return HttpResponse::error(400, "Bad Request", "pinned must be a boolean");
    };
    let Ok(mut guard) = ctx.pinned_ids.lock() else {
        return HttpResponse::error(500, "Internal Server Error", "pin lock poisoned");
    };
    if let Some(path) = ctx.pinned_file.as_deref() {
        match update_pinned_session(path, id, pinned) {
            Ok(updated) => *guard = updated,
            Err(error) => {
                return HttpResponse::error(
                    500,
                    "Internal Server Error",
                    &format!("save pins failed: {error}"),
                );
            }
        }
    } else if pinned {
        guard.insert(id);
    } else {
        guard.remove(&id);
    }
    let pinned_ids: Vec<i64> = guard.iter().copied().collect();
    let msg = if pinned {
        format!("pinned #{id} to Active tab")
    } else {
        format!("unpinned #{id} from Active tab")
    };
    HttpResponse::json(
        200,
        "OK",
        &json!({ "ok": true, "message": msg, "pinned_ids": pinned_ids }),
    )
}

fn handle_post_rule_add(req: &HttpRequest, ctx: &WebContext) -> HttpResponse {
    let Ok(body) = serde_json::from_slice::<Value>(&req.body) else {
        return HttpResponse::error(400, "Bad Request", "invalid JSON body");
    };
    let Some(scope) = body.get("scope").and_then(Value::as_str) else {
        return HttpResponse::error(400, "Bad Request", "missing scope");
    };
    if !is_valid_scope(scope) {
        return HttpResponse::error(400, "Bad Request", "invalid scope");
    }
    let Some(effect) = body.get("effect").and_then(Value::as_str) else {
        return HttpResponse::error(400, "Bad Request", "missing effect");
    };
    if !matches!(effect, "allow" | "block" | "suppress") {
        return HttpResponse::error(400, "Bad Request", "invalid effect");
    }
    let Some(field) = body.get("field").and_then(Value::as_str) else {
        return HttpResponse::error(400, "Bad Request", "missing field");
    };
    if !is_valid_rule_field(field) {
        return HttpResponse::error(400, "Bad Request", "invalid rule field");
    }
    let Some(value) = clean_field(&body, "value", 256) else {
        return HttpResponse::error(400, "Bad Request", "invalid rule value");
    };
    handle_control(
        ctx,
        &[
            "rule".into(),
            "add".into(),
            scope.into(),
            effect.into(),
            field.into(),
            value,
        ],
    )
}

fn handle_post_rule_remove(req: &HttpRequest, ctx: &WebContext) -> HttpResponse {
    let Ok(body) = serde_json::from_slice::<Value>(&req.body) else {
        return HttpResponse::error(400, "Bad Request", "invalid JSON body");
    };
    let Some(scope) = body.get("scope").and_then(Value::as_str) else {
        return HttpResponse::error(400, "Bad Request", "missing scope");
    };
    if !is_valid_scope(scope) {
        return HttpResponse::error(400, "Bad Request", "invalid scope");
    }
    let Some(field) = body.get("field").and_then(Value::as_str) else {
        return HttpResponse::error(400, "Bad Request", "missing field");
    };
    if !is_valid_rule_field(field) {
        return HttpResponse::error(400, "Bad Request", "invalid rule field");
    }
    let Some(value) = clean_field(&body, "value", 256) else {
        return HttpResponse::error(400, "Bad Request", "invalid rule value");
    };
    handle_control(
        ctx,
        &[
            "rule".into(),
            "remove".into(),
            scope.into(),
            field.into(),
            value,
        ],
    )
}

fn handle_control(ctx: &WebContext, args: &[String]) -> HttpResponse {
    match control_request_args(&ctx.control_socket, args) {
        Ok(reply) => {
            let line = reply.lines().next().unwrap_or("ok").trim().to_owned();
            if let Some(err) = line.strip_prefix("error:") {
                HttpResponse::error(400, "Bad Request", err.trim())
            } else {
                HttpResponse::json(200, "OK", &json!({ "ok": true, "message": line }))
            }
        }
        Err(_) => HttpResponse::error(503, "Service Unavailable", "daemon offline"),
    }
}

/// Validate that the `Host` header matches loopback on the exact bound port (blocks DNS rebinding).
pub fn validate_host(host: Option<&str>, port: u16) -> bool {
    let Some(host) = host else {
        return false;
    };
    let lower = host.to_ascii_lowercase();
    if lower == format!("127.0.0.1:{port}") || lower == format!("localhost:{port}") {
        return true;
    }
    port == 80 && (lower == "127.0.0.1" || lower == "localhost")
}

/// Validate that an `Origin` header matches loopback on the exact bound port (blocks CSRF).
pub fn validate_origin(origin: &str, port: u16) -> bool {
    let lower = origin.to_ascii_lowercase();
    if lower == format!("http://127.0.0.1:{port}") || lower == format!("http://localhost:{port}") {
        return true;
    }
    port == 80 && (lower == "http://127.0.0.1" || lower == "http://localhost")
}

/// Compare two byte slices in constant time without early exit on content mismatch.
pub fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&a, &b) in left.iter().zip(right.iter()) {
        diff |= a ^ b;
    }
    diff == 0
}

fn generate_token() -> Result<String> {
    let mut bytes = [0u8; 32];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

fn query_param<'a>(query: &'a str, key: &str) -> Option<&'a str> {
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=')
            && k == key
        {
            return Some(v);
        }
    }
    None
}

fn positive_id(body: &Value, key: &str) -> Option<i64> {
    body.get(key)?.as_i64().filter(|&id| id > 0)
}

fn clean_field(body: &Value, key: &str, max_len: usize) -> Option<String> {
    let raw = body.get(key)?.as_str()?.trim();
    if raw.is_empty()
        || raw.len() > max_len
        || raw.chars().any(|c| c.is_control() || c == '\t')
    {
        return None;
    }
    Some(raw.to_owned())
}

fn is_valid_scope(scope: &str) -> bool {
    scope == "global" || scope.parse::<i64>().is_ok_and(|id| id > 0)
}

fn is_valid_rule_field(field: &str) -> bool {
    matches!(field, "tool" | "category" | "command" | "operation" | "cwd")
}
