use artemis_arma::{
    Result,
    radar::RadarProcess,
    tui::{InputMode, SessionView, Tab, TuiState, VisibleRow, handle_key, next_mode, render, step_delay},
};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{Terminal, backend::TestBackend};
use serde_json::json;
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicU64, Ordering},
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

#[test]
fn tui_state_filters_navigates_and_renders_cleanly() -> Result<()> {
    let mut state = TuiState::new(None);
    let payload = json!({
        "profile": "simple",
        "sessions": [
            {
                "id": 1,
                "provider": "claude",
                "provider_id": "c-1",
                "name": "notes-app",
                "scope": "/home/user/notes",
                "branch": "main",
                "live": true,
                "active_mode": "whitelist",
                "saved_mode": "whitelist",
                "delay_ms": 500,
                "pending": 1
            },
            {
                "id": 2,
                "provider": "agy",
                "provider_id": "a-2",
                "name": "api-server",
                "scope": "/home/user/api",
                "branch": "dev",
                "live": true,
                "active_mode": "native",
                "saved_mode": "native",
                "delay_ms": 200,
                "pending": 0
            }
        ],
        "pending": [
            {
                "session_id": 1,
                "request_id": "req-1",
                "tool": "Bash",
                "operation": "git:status",
                "remaining_ms": 250,
                "delay_ms": 500
            }
        ]
    });
    state.apply_status_json(&payload.to_string())?;
    assert!(state.daemon_online);
    assert_eq!(state.filtered_sessions().len(), 2);
    assert_eq!(state.selected_session().unwrap().id, 1);

    let dummy_sock = Path::new("/nonexistent/control.sock");
    assert!(!handle_key(
        &mut state,
        KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
        dummy_sock
    ));
    assert_eq!(state.selected_session().unwrap().id, 2);

    // Filter by path substring.
    handle_key(
        &mut state,
        KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE),
        dummy_sock,
    );
    assert_eq!(state.input_mode, InputMode::Filter);
    for ch in "notes".chars() {
        handle_key(
            &mut state,
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            dummy_sock,
        );
    }
    handle_key(
        &mut state,
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        dummy_sock,
    );
    assert_eq!(state.input_mode, InputMode::Normal);
    assert_eq!(state.filtered_sessions().len(), 1);
    assert_eq!(state.selected_session().unwrap().id, 1);

    // Render all 3 tabs into an in-memory TestBackend to verify layout never panics.
    let backend = TestBackend::new(100, 30);
    let mut terminal = Terminal::new(backend)?;
    for tab in [Tab::Pending, Tab::Rules, Tab::History] {
        state.active_tab = tab;
        terminal.draw(|frame| render(frame, &state))?;
    }

    assert_eq!(next_mode("native"), "whitelist");
    assert_eq!(next_mode("whitelist"), "all");
    assert_eq!(next_mode("all"), "native");
    assert_eq!(step_delay(500, true), 2000);
    assert_eq!(step_delay(500, false), 200);

    // Quit key returns true.
    assert!(handle_key(
        &mut state,
        KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE),
        dummy_sock
    ));
    Ok(())
}

#[test]
fn tui_pins_selection_by_id_scopes_cancel_and_restores_filter_on_esc() -> Result<()> {
    let mut state = TuiState::new(Some("prod".into()));
    let initial = json!({
        "profile": "simple",
        "sessions": [
            {"id": 1, "provider": "claude", "provider_id": "s1", "name": "prod-one", "scope": "/prod/one", "branch": "main", "live": true, "active_mode": "native", "saved_mode": "native", "delay_ms": 500, "pending": 1},
            {"id": 3, "provider": "agy", "provider_id": "s3", "name": "prod-api", "scope": "/prod/api", "branch": "main", "live": true, "active_mode": "native", "saved_mode": "native", "delay_ms": 500, "pending": 0}
        ],
        "pending": [
            {"session_id": 1, "request_id": "req-1", "tool": "Bash", "operation": "git:status", "remaining_ms": 200, "delay_ms": 500}
        ]
    });
    state.apply_status_json(&initial.to_string())?;
    let dummy_sock = Path::new("/nonexistent/control.sock");
    handle_key(
        &mut state,
        KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
        dummy_sock,
    );
    assert_eq!(state.selected_session().unwrap().id, 3);

    // 1. A new session (#2) appears earlier in the list on refresh -> selection stays pinned to #3!
    let refreshed = json!({
        "profile": "simple",
        "sessions": [
            {"id": 1, "provider": "claude", "provider_id": "s1", "name": "prod-one", "scope": "/prod/one", "branch": "main", "live": true, "active_mode": "native", "saved_mode": "native", "delay_ms": 500, "pending": 1},
            {"id": 2, "provider": "codex", "provider_id": "s2", "name": "prod-worker", "scope": "/prod/worker", "branch": "main", "live": true, "active_mode": "native", "saved_mode": "native", "delay_ms": 500, "pending": 0},
            {"id": 3, "provider": "agy", "provider_id": "s3", "name": "prod-api", "scope": "/prod/api", "branch": "main", "live": true, "active_mode": "native", "saved_mode": "native", "delay_ms": 500, "pending": 0}
        ],
        "pending": [
            {"session_id": 1, "request_id": "req-1", "tool": "Bash", "operation": "git:status", "remaining_ms": 200, "delay_ms": 500}
        ]
    });
    state.apply_status_json(&refreshed.to_string())?;
    assert_eq!(state.selected_session().unwrap().id, 3);

    // 2. active_pending() is None for #3 (does NOT show or cancel #1's pending request).
    assert!(state.active_pending().is_none());
    handle_key(
        &mut state,
        KeyEvent::new(KeyCode::Char('c'), KeyModifiers::NONE),
        dummy_sock,
    );
    assert!(state.banner.is_none());

    // 3. Typing a draft filter, receiving daemon + radar refreshes mid-filter,
    //    and pressing Esc still restores prior filter ("prod") AND selection (#3).
    handle_key(
        &mut state,
        KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE),
        dummy_sock,
    );
    for ch in "zzz".chars() {
        handle_key(
            &mut state,
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            dummy_sock,
        );
    }
    state.apply_status_json(&refreshed.to_string())?;
    state.apply_radar(vec![RadarProcess {
        pid: 8888,
        provider: "claude".into(),
        scope: PathBuf::from("/prod/unhooked"),
        branch: Some("main".into()),
    }]);
    assert!(state.filtered_sessions().is_empty());
    handle_key(
        &mut state,
        KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        dummy_sock,
    );
    assert_eq!(state.input_mode, InputMode::Normal);
    assert_eq!(state.filter, "prod");
    assert_eq!(state.filtered_sessions().len(), 3);
    assert_eq!(state.selected_session().unwrap().id, 3);
    Ok(())
}

#[test]
fn daemon_json_endpoints_power_tui_state_and_actions() -> Result<()> {
    let root = temp_dir("tui-daemon-test")?;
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

    run_cli(&["register", "claude", "tui-sess", cwd.to_str().unwrap()])?;
    run_cli(&["rule", "add", "global", "allow", "operation", "git:status"])?;

    let mut state = TuiState::new(None);
    state.apply_status_json(&run_cli(&["status-json"])?)?;
    state.apply_rules_json(&run_cli(&["rules-json", "1"])?)?;
    state.apply_history_json(&run_cli(&["history-json", "10"])?)?;

    assert_eq!(state.sessions.len(), 1);
    assert_eq!(state.sessions[0].active_mode, "native");
    assert_eq!(state.rules.len(), 1);
    assert_eq!(state.rules[0].value, "git:status");

    // Pressing `m` sends `mode 1 whitelist 500` over control.sock!
    handle_key(
        &mut state,
        KeyEvent::new(KeyCode::Char('m'), KeyModifiers::NONE),
        &control_sock,
    );
    state.apply_status_json(&run_cli(&["status-json"])?)?;
    assert_eq!(state.sessions[0].active_mode, "whitelist");

    // Pressing `X` sends emergency `off all`.
    handle_key(
        &mut state,
        KeyEvent::new(KeyCode::Char('X'), KeyModifiers::SHIFT),
        &control_sock,
    );
    state.apply_status_json(&run_cli(&["status-json"])?)?;
    assert_eq!(state.sessions[0].active_mode, "native");

    run_cli(&["stop"])?;
    assert!(daemon.wait()?.success());
    fs::remove_dir_all(root)?;
    Ok(())
}

#[test]
fn unhooked_radar_rows_are_readonly_and_deduplicate_on_hook() -> Result<()> {
    let mut state = TuiState::new(None);
    let dummy_sock = Path::new("/nonexistent/control.sock");

    // Idle historical session in the same repo must NOT hide a newly running unhooked CLI.
    let idle_payload = json!({
        "profile": "simple",
        "sessions": [
            {
                "id": 1,
                "provider": "claude",
                "provider_id": "old-sess",
                "name": "old-repo",
                "scope": "/work/repo-a",
                "branch": "main",
                "live": false,
                "active_mode": "native",
                "saved_mode": "native",
                "delay_ms": 500,
                "pending": 0
            }
        ],
        "pending": []
    });
    state.apply_status_json(&idle_payload.to_string())?;
    state.apply_radar(vec![
        RadarProcess {
            pid: 4242,
            provider: "claude".into(),
            scope: PathBuf::from("/work/repo-a"),
            branch: Some("main".into()),
        },
        RadarProcess {
            pid: 5353,
            provider: "agy".into(),
            scope: PathBuf::from("/work/repo-b"),
            branch: Some("dev".into()),
        },
    ]);

    // Unhooked rows are hidden by default; pressing `u` reveals them.
    assert_eq!(state.visible_rows().len(), 1);
    handle_key(
        &mut state,
        KeyEvent::new(KeyCode::Char('u'), KeyModifiers::NONE),
        dummy_sock,
    );
    assert!(state.show_unhooked);
    assert_eq!(state.visible_rows().len(), 3);
    assert_eq!(state.unhooked_processes().len(), 2);

    // Move selection onto the unhooked claude row (index 1).
    handle_key(
        &mut state,
        KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
        dummy_sock,
    );
    assert!(matches!(
        state.selected_visible_row(),
        Some(VisibleRow::Unhooked(proc)) if proc.pid == 4242
    ));
    assert!(state.selected_session().is_none());

    // Every mutating key (m, +, -, o, r, p, d) must be rejected as read-only without hitting control.sock.
    for key in ['m', '+', '=', '-', 'o', 'r', 'p', '*', 'd'] {
        state.banner = None;
        handle_key(
            &mut state,
            KeyEvent::new(KeyCode::Char(key), KeyModifiers::NONE),
            dummy_sock,
        );
        assert_eq!(state.input_mode, InputMode::Normal);
        assert!(
            state
                .banner
                .as_deref()
                .is_some_and(|msg| msg.contains("read-only")),
            "key `{key}` should show read-only banner on unhooked row"
        );
    }

    // Render with both tracked and unhooked rows to verify layout never panics.
    let backend = TestBackend::new(110, 30);
    let mut terminal = Terminal::new(backend)?;
    terminal.draw(|frame| render(frame, &state))?;

    // Once the first hook fires and registers a live claude session for /work/repo-a,
    // the unhooked claude row (pid 4242) deduplicates away cleanly while agy (pid 5353) stays.
    let live_payload = json!({
        "profile": "simple",
        "sessions": [
            {
                "id": 2,
                "provider": "claude",
                "provider_id": "live-sess",
                "name": "repo-a",
                "scope": "/work/repo-a",
                "branch": "main",
                "live": true,
                "active_mode": "native",
                "saved_mode": "native",
                "delay_ms": 500,
                "pending": 0
            }
        ],
        "pending": []
    });
    state.apply_status_json(&live_payload.to_string())?;
    assert_eq!(state.unhooked_processes().len(), 1);
    assert_eq!(state.unhooked_processes()[0].pid, 5353);
    assert_eq!(state.visible_rows().len(), 2);

    // Exhaustive printable-ASCII key sweep on an unhooked row:
    // never enters Rename mode and never dispatches a per-session control socket call
    // (only global emergency `X` touches control.sock; `q` exits; `/` enters Filter).
    let mut sweep = TuiState::new(None);
    sweep.show_unhooked = true;
    sweep.apply_radar(vec![RadarProcess {
        pid: 7070,
        provider: "codex".into(),
        scope: PathBuf::from("/work/isolated"),
        branch: Some("main".into()),
    }]);
    for byte in b' '..=b'~' {
        let ch = byte as char;
        if matches!(ch, 'q' | '/' | 'X') {
            continue;
        }
        sweep.banner = None;
        sweep.input_mode = InputMode::Normal;
        assert!(!handle_key(
            &mut sweep,
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            dummy_sock
        ));
        assert_ne!(
            sweep.input_mode,
            InputMode::Rename,
            "key `{ch}` must never enter Rename mode on an unhooked row"
        );
        assert!(
            !sweep
                .banner
                .as_deref()
                .is_some_and(|msg| msg.starts_with("error:")),
            "key `{ch}` must never attempt a control.sock RPC on an unhooked row"
        );
    }
    Ok(())
}

#[test]
fn tui_pin_active_tab_search_by_name_and_persistence() -> Result<()> {
    let root = temp_dir("tui-pin-test")?;
    let pin_file = root.join("pinned-sessions.json");
    let dummy_sock = Path::new("/nonexistent/control.sock");

    let mut state = TuiState::new(None);
    state.attach_pinned_file(pin_file.clone());
    assert_eq!(state.session_view, SessionView::All);

    let payload = json!({
        "profile": "simple",
        "sessions": [
            {"id": 1, "provider": "claude", "provider_id": "c1", "name": "billing-api", "scope": "/work/billing", "branch": "main", "live": true, "active_mode": "native", "saved_mode": "native", "delay_ms": 500, "pending": 0},
            {"id": 2, "provider": "codex", "provider_id": "c2", "name": "frontend-web", "scope": "/work/web", "branch": "dev", "live": true, "active_mode": "whitelist", "saved_mode": "whitelist", "delay_ms": 500, "pending": 0}
        ],
        "pending": []
    });
    state.apply_status_json(&payload.to_string())?;
    state.apply_radar(vec![RadarProcess {
        pid: 9001,
        provider: "agy".into(),
        scope: PathBuf::from("/work/idle"),
        branch: Some("main".into()),
    }]);
    // Unhooked radar rows are hidden by default.
    assert_eq!(state.visible_rows().len(), 2);

    // Move to #2 ("frontend-web") and press `p` to pin it to the Active tab.
    handle_key(
        &mut state,
        KeyEvent::new(KeyCode::Down, KeyModifiers::NONE),
        dummy_sock,
    );
    handle_key(
        &mut state,
        KeyEvent::new(KeyCode::Char('p'), KeyModifiers::NONE),
        dummy_sock,
    );
    assert!(state.pinned_ids.contains(&2));

    // Switch to Active tab (`a`) -> shows ONLY pinned session #2 (no unpinned, no unhooked).
    handle_key(
        &mut state,
        KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE),
        dummy_sock,
    );
    assert_eq!(state.session_view, SessionView::Active);
    assert_eq!(state.visible_rows().len(), 1);
    assert_eq!(state.selected_session().unwrap().id, 2);

    // Search by session name works in All view too.
    handle_key(
        &mut state,
        KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE),
        dummy_sock,
    );
    handle_key(
        &mut state,
        KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE),
        dummy_sock,
    );
    for ch in "billing".chars() {
        handle_key(
            &mut state,
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE),
            dummy_sock,
        );
    }
    handle_key(
        &mut state,
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        dummy_sock,
    );
    assert_eq!(state.visible_rows().len(), 1);
    assert_eq!(state.selected_session().unwrap().name, "billing-api");

    // A fresh TuiState attached to the same pin file opens in Active view once matching session #2 arrives.
    let mut reloaded = TuiState::new(None);
    reloaded.attach_pinned_file(pin_file.clone());
    reloaded.apply_status_json(&payload.to_string())?;
    assert_eq!(reloaded.session_view, SessionView::Active);
    assert!(reloaded.pinned_ids.contains(&2));

    // Pressing `d` when deregister fails (daemon offline) must NOT drop the user's pin.
    handle_key(
        &mut reloaded,
        KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE),
        dummy_sock,
    );
    assert!(reloaded.pinned_ids.contains(&2));

    // Explicit CLI --search filter overrides auto-Active so matching unpinned sessions are visible.
    let mut searched = TuiState::new(Some("billing".into()));
    searched.attach_pinned_file(pin_file.clone());
    searched.apply_status_json(&payload.to_string())?;
    assert_eq!(searched.session_view, SessionView::All);
    assert_eq!(searched.visible_rows().len(), 1);
    assert_eq!(searched.selected_session().unwrap().name, "billing-api");

    // Stale/deleted pinned IDs must NOT trap the user on an empty Active tab.
    let stale_file = root.join("stale-pins.json");
    fs::write(&stale_file, "[99]\n")?;
    let mut stale_state = TuiState::new(None);
    stale_state.attach_pinned_file(stale_file);
    stale_state.apply_status_json(&payload.to_string())?;
    assert_eq!(stale_state.session_view, SessionView::All);
    assert_eq!(stale_state.visible_rows().len(), 2);

    fs::remove_dir_all(root)?;
    Ok(())
}
