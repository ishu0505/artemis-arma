use artemis_arma::{
    Result,
    tui::TuiState,
    web::{WebServer, constant_time_eq, parse_http_request, validate_host, validate_origin},
};
use serde_json::{Value, json};
use std::{
    fs,
    io::{Read, Write},
    net::TcpStream,
    path::PathBuf,
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread,
    time::Duration,
};

static NEXT_DIR: AtomicU64 = AtomicU64::new(0);

fn temp_dir(prefix: &str) -> Result<PathBuf> {
    let parent = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("runtime");
    fs::create_dir_all(&parent)?;
    let dir = parent.join(format!(
        "{prefix}-{}-{}",
        std::process::id(),
        NEXT_DIR.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

fn raw_http(port: u16, request: &str) -> Result<(u16, String, String)> {
    let mut stream = TcpStream::connect(("127.0.0.1", port))?;
    stream.set_read_timeout(Some(Duration::from_secs(3)))?;
    stream.write_all(request.as_bytes())?;
    stream.flush()?;
    let mut raw = String::new();
    stream.read_to_string(&mut raw)?;
    let (head, body) = raw.split_once("\r\n\r\n").ok_or("missing HTTP separator")?;
    let status = head
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .ok_or("missing HTTP status code")?;
    Ok((status, head.to_owned(), body.to_owned()))
}

#[test]
fn validates_host_origin_token_and_http_parser_bounds() {
    assert!(validate_host(Some("127.0.0.1:8080"), 8080));
    assert!(validate_host(Some("LOCALHOST:8080"), 8080));
    assert!(validate_host(Some("127.0.0.1"), 80));
    assert!(validate_host(Some("localhost"), 80));
    assert!(!validate_host(Some("127.0.0.1"), 8080));
    assert!(!validate_host(None, 8080));
    assert!(!validate_host(Some("127.0.0.1:9999"), 8080));
    assert!(!validate_host(Some("evil.com:8080"), 8080));
    assert!(!validate_host(Some("127.0.0.1.evil.com:8080"), 8080));
    assert!(!validate_host(Some("127.0.0.1@evil.com:8080"), 8080));

    assert!(validate_origin("http://127.0.0.1:8080", 8080));
    assert!(validate_origin("http://localhost:8080", 8080));
    assert!(validate_origin("http://127.0.0.1", 80));
    assert!(validate_origin("http://localhost", 80));
    assert!(!validate_origin("http://127.0.0.1", 8080));
    assert!(!validate_origin("https://127.0.0.1:8080", 8080));
    assert!(!validate_origin("http://evil.com", 8080));
    assert!(!validate_origin("http://localhost:8080.evil.com", 8080));
    assert!(!validate_origin("null", 8080));

    assert!(constant_time_eq(b"secret", b"secret"));
    assert!(!constant_time_eq(b"secret", b"secreT"));
    assert!(!constant_time_eq(b"secret", b"short"));

    // Exhaustive prefix truncation invariant: every truncated prefix before `\r\n\r\n` must fail with 400.
    let valid_post = b"POST /api/off-all HTTP/1.1\r\nHost: 127.0.0.1:8080\r\nX-Artemis-Token: abc\r\n\r\n";
    assert!(parse_http_request(&valid_post[..]).is_ok());
    for prefix_len in 0..valid_post.len() {
        let err = parse_http_request(&valid_post[..prefix_len])
            .expect_err(&format!("prefix len {prefix_len} must be rejected as incomplete"));
        assert_eq!(err.status, 400);
    }

    // Rejects Transfer-Encoding: chunked, duplicate headers, non-relative targets, oversized bodies.
    let chunked = b"POST /api/off-all HTTP/1.1\r\nHost: 127.0.0.1:80\r\nTransfer-Encoding: chunked\r\n\r\n";
    assert_eq!(parse_http_request(&chunked[..]).unwrap_err().status, 400);

    let dup = b"GET / HTTP/1.1\r\nHost: 127.0.0.1:80\r\nHost: evil.com:80\r\n\r\n";
    assert_eq!(parse_http_request(&dup[..]).unwrap_err().status, 400);

    let abs_target = b"GET http://evil.com/ HTTP/1.1\r\nHost: 127.0.0.1:80\r\n\r\n";
    assert_eq!(parse_http_request(&abs_target[..]).unwrap_err().status, 400);

    let huge_body = b"POST /api/mode HTTP/1.1\r\nHost: 127.0.0.1:80\r\nContent-Length: 999999\r\n\r\n";
    assert_eq!(parse_http_request(&huge_body[..]).unwrap_err().status, 413);

    let huge_head = format!("GET / HTTP/1.1\r\nHost: 127.0.0.1:80\r\nX-Pad: {}\r\n\r\n", "a".repeat(9000));
    assert_eq!(
        parse_http_request(huge_head.as_bytes()).unwrap_err().status,
        431
    );
}

#[test]
fn web_server_sandbox_security_and_end_to_end_controls() -> Result<()> {
    let root = temp_dir("web-sandbox-test")?;
    let data_dir = root.join("data");
    let runtime_dir = root.join("run");
    let bin = PathBuf::from(env!("CARGO_BIN_EXE_artemis-arma"));
    let cwd = PathBuf::from(env!("CARGO_MANIFEST_DIR")).canonicalize()?;

    let mut daemon = Command::new(&bin)
        .arg("daemon")
        .env("ARTEMIS_DATA_DIR", &data_dir)
        .env("ARTEMIS_RUNTIME_DIR", &runtime_dir)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;

    let control_sock = runtime_dir.join("control.sock");
    for _ in 0..100 {
        if control_sock.exists() {
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    assert!(control_sock.exists());

    let run_cli = |args: &[&str]| -> Result<String> {
        let output = Command::new(&bin)
            .args(args)
            .env("ARTEMIS_DATA_DIR", &data_dir)
            .env("ARTEMIS_RUNTIME_DIR", &runtime_dir)
            .output()?;
        assert!(
            output.status.success(),
            "cli {:?} failed: {}",
            args,
            String::from_utf8_lossy(&output.stderr)
        );
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    };
    run_cli(&["register", "claude", "web-sess", cwd.to_str().unwrap()])?;

    let pin_file = data_dir.join("pinned-sessions.json");
    let server = WebServer::bind_with_pins(
        control_sock.clone(),
        0,
        Some("artemis".into()),
        Some(pin_file.clone()),
        false,
    )?;
    let port = server.port();
    let token = server.token().to_owned();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_bg = Arc::clone(&stop);
    let handle = thread::spawn(move || {
        let _ = server.serve_until(stop_bg);
    });

    // 1. HTML page serves with strict CSP and anti-clickjacking headers.
    let (status, head, body) = raw_http(
        port,
        &format!("GET / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n"),
    )?;
    assert_eq!(status, 200);
    assert!(head.contains("Content-Security-Policy:"));
    assert!(head.contains("X-Frame-Options: DENY"));
    assert!(head.contains("Cache-Control: no-store"));
    assert!(body.contains("Artemis Arma"));

    // 2. DNS rebinding (wrong Host) and CSRF (wrong Origin) are blocked with 403.
    let (status, _, _) = raw_http(
        port,
        &format!("GET /api/state HTTP/1.1\r\nHost: evil.local:{port}\r\nX-Artemis-Token: {token}\r\n\r\n"),
    )?;
    assert_eq!(status, 403);

    let (status, _, _) = raw_http(
        port,
        &format!(
            "POST /api/off-all HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: https://evil.example\r\nX-Artemis-Token: {token}\r\nContent-Length: 2\r\n\r\n{{}}"
        ),
    )?;
    assert_eq!(status, 403);

    // 3. Missing or wrong token returns 401.
    let (status, _, _) = raw_http(
        port,
        &format!("GET /api/state HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n"),
    )?;
    assert_eq!(status, 401);

    let (status, _, _) = raw_http(
        port,
        &format!("GET /api/state HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nX-Artemis-Token: deadbeef\r\n\r\n"),
    )?;
    assert_eq!(status, 401);

    // 4. Authenticated GET /api/state reflects the live sandbox daemon.
    let (status, _, body) = raw_http(
        port,
        &format!("GET /api/state HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nX-Artemis-Token: {token}\r\n\r\n"),
    )?;
    assert_eq!(status, 200);
    let state: Value = serde_json::from_str(&body)?;
    assert_eq!(state["daemon_online"], true);
    assert_eq!(state["initial_filter"], "artemis");
    assert_eq!(state["sessions"][0]["active_mode"], "native");

    // 5. Invalid API inputs rejected with 400 (cannot target unhooked/invalid IDs or inject control chars).
    let post = |path: &str, payload: &Value| -> Result<(u16, String)> {
        let json_str = payload.to_string();
        let req = format!(
            "POST {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:{port}\r\nX-Artemis-Token: {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{json_str}",
            json_str.len()
        );
        let (st, _, b) = raw_http(port, &req)?;
        Ok((st, b))
    };
    assert_eq!(
        post("/api/mode", &json!({"session_id": 0, "mode": "all", "delay_ms": 500}))?.0,
        400
    );
    assert_eq!(
        post("/api/mode", &json!({"session_id": 1, "mode": "yolo", "delay_ms": 500}))?.0,
        400
    );
    assert_eq!(
        post("/api/rename", &json!({"session_id": 1, "name": "bad\tname"}))?.0,
        400
    );

    // 6. Valid mode (including 1ms boundary matching Service::set_mode), rename, rule add/remove, and off-all round-trip cleanly.
    assert_eq!(
        post("/api/mode", &json!({"session_id": 1, "mode": "whitelist", "delay_ms": 1}))?.0,
        200
    );
    assert_eq!(
        post("/api/mode", &json!({"session_id": 1, "mode": "whitelist", "delay_ms": 2000}))?.0,
        200
    );
    assert_eq!(
        post("/api/rename", &json!({"session_id": 1, "name": "web-renamed"}))?.0,
        200
    );
    assert_eq!(
        post(
            "/api/rule/add",
            &json!({"scope": "global", "effect": "allow", "field": "operation", "value": "git:status"})
        )?
        .0,
        200
    );

    let (status, _, body) = raw_http(
        port,
        &format!("GET /api/rules?scope=global HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nX-Artemis-Token: {token}\r\n\r\n"),
    )?;
    assert_eq!(status, 200);
    let rules: Value = serde_json::from_str(&body)?;
    assert_eq!(rules.as_array().unwrap().len(), 1);
    assert_eq!(rules[0]["value"], "git:status");

    assert_eq!(
        post(
            "/api/rule/remove",
            &json!({"scope": "global", "field": "operation", "value": "git:status"})
        )?
        .0,
        200
    );
    assert_eq!(post("/api/off-all", &json!({}))?.0, 200);

    // 7. Pinning and unpinning sessions persists to disk and surfaces in /api/state.
    assert_eq!(
        post("/api/pin", &json!({"session_id": 0, "pinned": true}))?.0,
        400
    );
    assert_eq!(
        post("/api/pin", &json!({"session_id": 1, "pinned": true}))?.0,
        200
    );
    let (_, _, body) = raw_http(
        port,
        &format!("GET /api/state HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nX-Artemis-Token: {token}\r\n\r\n"),
    )?;
    let pinned_state: Value = serde_json::from_str(&body)?;
    assert_eq!(pinned_state["pinned_ids"], json!([1]));
    assert!(pin_file.exists());

    assert_eq!(
        post("/api/pin", &json!({"session_id": 1, "pinned": false}))?.0,
        200
    );

    let (_, _, body) = raw_http(
        port,
        &format!("GET /api/state HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nX-Artemis-Token: {token}\r\n\r\n"),
    )?;
    let final_state: Value = serde_json::from_str(&body)?;
    assert_eq!(final_state["sessions"][0]["active_mode"], "native");
    assert_eq!(final_state["sessions"][0]["name"], "web-renamed");
    assert_eq!(final_state["pinned_ids"], json!([]));

    // 8. Deregister removes the session completely and AUTOINCREMENT never recycles its ID.
    assert_eq!(post("/api/pin", &json!({"session_id": 1, "pinned": true}))?.0, 200);
    run_cli(&["close", "1"])?;
    assert_eq!(post("/api/deregister-idle", &json!({}))?.0, 200);
    let (_, _, body) = raw_http(
        port,
        &format!("GET /api/state HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nX-Artemis-Token: {token}\r\n\r\n"),
    )?;
    let empty_state: Value = serde_json::from_str(&body)?;
    assert_eq!(empty_state["sessions"].as_array().unwrap().len(), 0);
    assert_eq!(empty_state["pinned_ids"], json!([]));

    // Registering a brand-new session gets ID 2 (never recycled ID 1).
    let new_reg = run_cli(&["register", "codex", "fresh-sess", cwd.to_str().unwrap()])?;
    assert!(new_reg.trim() == "session 2", "expected session 2, got {new_reg}");
    assert_eq!(post("/api/deregister", &json!({"session_id": 2}))?.0, 200);

    stop.store(true, Ordering::Relaxed);
    let _ = handle.join();
    run_cli(&["stop"])?;
    assert!(daemon.wait()?.success());
    fs::remove_dir_all(root)?;
    Ok(())
}

#[test]
fn concurrent_tui_and_web_pins_stay_in_sync_and_save_error_preserves_memory() -> Result<()> {
    let root = temp_dir("web-tui-pin-sync")?;
    let pin_file = root.join("pinned-sessions.json");
    let dummy_sock = root.join("missing-control.sock");

    let server = WebServer::bind_with_pins(
        dummy_sock.clone(),
        0,
        None,
        Some(pin_file.clone()),
        false,
    )?;
    let port = server.port();
    let token = server.token().to_owned();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_bg = Arc::clone(&stop);
    let handle = thread::spawn(move || {
        let _ = server.serve_until(stop_bg);
    });

    let mut tui = TuiState::new(None);
    tui.attach_pinned_file(pin_file.clone());

    // 1. Web UI pins #1 -> TUI reloads from disk and sees #1, then TUI pins #2 without clobbering #1.
    let body = json!({"session_id": 1, "pinned": true}).to_string();
    let (status, _, _) = raw_http(
        port,
        &format!(
            "POST /api/pin HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:{port}\r\nX-Artemis-Token: {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        ),
    )?;
    assert_eq!(status, 200);

    tui.reload_pinned_from_disk();
    assert!(tui.pinned_ids.contains(&1));
    assert!(tui.toggle_pin(2)?);

    // 2. Web UI GET /api/state immediately reflects both {1, 2} from disk.
    let (status, _, resp_body) = raw_http(
        port,
        &format!("GET /api/state HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nX-Artemis-Token: {token}\r\n\r\n"),
    )?;
    assert_eq!(status, 200);
    let state: Value = serde_json::from_str(&resp_body)?;
    assert_eq!(state["pinned_ids"], json!([1, 2]));

    stop.store(true, Ordering::Relaxed);
    let _ = handle.join();

    // 3. Disk save failure (pin path is an existing directory) returns 500 and does NOT mutate memory.
    let bad_pin_dir = root.join("pin-dir-not-file");
    fs::create_dir_all(&bad_pin_dir)?;
    let err_server = WebServer::bind_with_pins(dummy_sock, 0, None, Some(bad_pin_dir), false)?;
    let err_port = err_server.port();
    let err_token = err_server.token().to_owned();
    let err_stop = Arc::new(AtomicBool::new(false));
    let err_stop_bg = Arc::clone(&err_stop);
    let err_handle = thread::spawn(move || {
        let _ = err_server.serve_until(err_stop_bg);
    });

    let body = json!({"session_id": 7, "pinned": true}).to_string();
    let (status, _, _) = raw_http(
        err_port,
        &format!(
            "POST /api/pin HTTP/1.1\r\nHost: 127.0.0.1:{err_port}\r\nOrigin: http://127.0.0.1:{err_port}\r\nX-Artemis-Token: {err_token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        ),
    )?;
    assert_eq!(status, 500);

    let (status, _, resp_body) = raw_http(
        err_port,
        &format!("GET /api/state HTTP/1.1\r\nHost: 127.0.0.1:{err_port}\r\nX-Artemis-Token: {err_token}\r\n\r\n"),
    )?;
    assert_eq!(status, 200);
    let after_err: Value = serde_json::from_str(&resp_body)?;
    assert_eq!(after_err["pinned_ids"], json!([]));

    err_stop.store(true, Ordering::Relaxed);
    let _ = err_handle.join();
    fs::remove_dir_all(root)?;
    Ok(())
}
