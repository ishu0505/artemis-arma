use artemis_arma::{
    Result,
    install::{
        InstallOptions, UninstallOptions, install, render_launchd_plist, render_systemd_unit,
        uninstall,
    },
    paths::{UserPaths, detect_git_branch},
};
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::PathBuf,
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
fn install_and_uninstall_preserve_existing_hooks_and_clean_up() -> Result<()> {
    let root = temp_dir("install-test")?;
    let paths = UserPaths::from_root(root.clone());

    // Pre-seed user hooks and settings in all three provider configs.
    fs::create_dir_all(paths.claude_settings().parent().unwrap())?;
    fs::write(
        paths.claude_settings(),
        serde_json::to_string_pretty(&json!({
            "theme": "dark",
            "hooks": {
                "PermissionRequest": [
                    {"matcher": "Read", "hooks": [{"type": "command", "command": "/usr/local/bin/user-hook"}]}
                ]
            }
        }))?,
    )?;
    fs::create_dir_all(paths.codex_hooks().parent().unwrap())?;
    fs::write(
        paths.codex_hooks(),
        serde_json::to_string_pretty(&json!({
            "hooks": {
                "PermissionRequest": [
                    {"matcher": "Bash", "hooks": [{"type": "command", "command": "/usr/local/bin/other-codex-hook"}]}
                ]
            }
        }))?,
    )?;
    fs::create_dir_all(paths.agy_hooks().parent().unwrap())?;
    fs::write(
        paths.agy_hooks(),
        serde_json::to_string_pretty(&json!({
            "my-existing-hook": {
                "PreToolUse": [{"matcher": "run_command", "hooks": [{"type": "command", "command": "echo hi"}]}]
            }
        }))?,
    )?;

    let fake_bin = root.join("artemis-source");
    fs::write(&fake_bin, b"#!/bin/sh\necho fake\n")?;

    // Pre-seed an unmanaged user slash command at ~/.claude/commands/artemis.md.
    fs::create_dir_all(paths.claude_artemis_command().parent().unwrap())?;
    fs::write(paths.claude_artemis_command(), "My custom user command\n")?;

    let opts = InstallOptions {
        providers: vec!["claude".into(), "codex".into(), "agy".into()],
        install_service: false,
        dry_run: false,
        source_binary: Some(fake_bin),
    };
    install(&paths, &opts)?;
    // Re-running install must be idempotent (no duplicate entries).
    install(&paths, &opts)?;

    assert!(paths.binary_path().exists());
    assert!(paths.manifest_path().exists());

    let claude: Value = serde_json::from_str(&fs::read_to_string(paths.claude_settings())?)?;
    assert_eq!(claude["theme"], "dark");
    assert_eq!(claude["hooks"]["PermissionRequest"].as_array().unwrap().len(), 2);

    let codex: Value = serde_json::from_str(&fs::read_to_string(paths.codex_hooks())?)?;
    assert_eq!(codex["hooks"]["PermissionRequest"].as_array().unwrap().len(), 2);

    let agy: Value = serde_json::from_str(&fs::read_to_string(paths.agy_hooks())?)?;
    assert!(agy.get("my-existing-hook").is_some());
    assert!(agy.get("artemis-arma").is_some());

    // Simulate a DB file to verify default history deletion on uninstall.
    fs::write(paths.db_path(), b"placeholder-db")?;

    uninstall(
        &paths,
        &UninstallOptions {
            keep_config: false,
            remove_data: false,
            dry_run: false,
        },
    )?;

    assert!(!paths.binary_path().exists());
    assert!(!paths.manifest_path().exists());
    assert!(!paths.db_path().exists());

    let claude_after: Value = serde_json::from_str(&fs::read_to_string(paths.claude_settings())?)?;
    assert_eq!(claude_after["theme"], "dark");
    let claude_entries = claude_after["hooks"]["PermissionRequest"].as_array().unwrap();
    assert_eq!(claude_entries.len(), 1);
    assert_eq!(
        claude_entries[0]["hooks"][0]["command"],
        "/usr/local/bin/user-hook"
    );

    let codex_after: Value = serde_json::from_str(&fs::read_to_string(paths.codex_hooks())?)?;
    assert_eq!(
        codex_after["hooks"]["PermissionRequest"].as_array().unwrap().len(),
        1
    );

    let agy_after: Value = serde_json::from_str(&fs::read_to_string(paths.agy_hooks())?)?;
    assert!(agy_after.get("my-existing-hook").is_some());
    assert!(agy_after.get("artemis-arma").is_none());

    // Unmanaged user slash command must survive both install and uninstall untouched.
    assert_eq!(
        fs::read_to_string(paths.claude_artemis_command())?,
        "My custom user command\n"
    );

    fs::remove_dir_all(root)?;
    Ok(())
}

#[test]
fn service_unit_generators_render_macos_and_linux_units() {
    let bin = PathBuf::from("/home/user/.local/bin/artemis-arma");
    let data = PathBuf::from("/home/user/.local/share/artemis-arma");
    let plist = render_launchd_plist(&bin, &data);
    assert!(plist.contains("io.artemis-arma.daemon"));
    assert!(plist.contains("<string>/home/user/.local/bin/artemis-arma</string>"));
    assert!(plist.contains("<string>daemon</string>"));

    let unit = render_systemd_unit(&bin);
    assert!(unit.contains("ExecStart=\"/home/user/.local/bin/artemis-arma\" daemon"));
    assert!(unit.contains("WantedBy=default.target"));

    // Verify XML escaping, KeepAlive SuccessfulExit=false, and quoting for paths with spaces & ampersands.
    let tricky_bin = PathBuf::from("/Users/Jane & Doe/.local/bin/artemis-arma");
    let tricky_data = PathBuf::from("/Users/Jane & Doe/.local/share/artemis-arma");
    let tricky_plist = render_launchd_plist(&tricky_bin, &tricky_data);
    assert!(tricky_plist.contains("Jane &amp; Doe"));
    assert!(tricky_plist.contains("<key>SuccessfulExit</key>"));
    let tricky_unit = render_systemd_unit(&tricky_bin);
    assert!(tricky_unit.contains("ExecStart=\"/Users/Jane & Doe/.local/bin/artemis-arma\" daemon"));
}

#[test]
fn unwire_preserves_colocated_hooks_and_incremental_installs_clean_up() -> Result<()> {
    let root = temp_dir("install-edge")?;
    let paths = UserPaths::from_root(root.clone());
    let fake_bin = root.join("artemis-source");
    fs::write(&fake_bin, b"#!/bin/sh\n")?;

    // Incremental install: claude first, then codex.
    install(
        &paths,
        &InstallOptions {
            providers: vec!["claude".into()],
            install_service: false,
            dry_run: false,
            source_binary: Some(fake_bin.clone()),
        },
    )?;
    install(
        &paths,
        &InstallOptions {
            providers: vec!["codex".into()],
            install_service: false,
            dry_run: false,
            source_binary: Some(fake_bin),
        },
    )?;

    // Co-locate a user hook inside the same PermissionRequest entry as Artemis.
    let mut claude_json: Value = serde_json::from_str(&fs::read_to_string(paths.claude_settings())?)?;
    claude_json["hooks"]["PermissionRequest"][0]["hooks"]
        .as_array_mut()
        .unwrap()
        .insert(
            0,
            json!({"type": "command", "command": "/usr/local/bin/user-audit-hook"}),
        );
    fs::write(
        paths.claude_settings(),
        serde_json::to_string_pretty(&claude_json)?,
    )?;

    uninstall(
        &paths,
        &UninstallOptions {
            keep_config: false,
            remove_data: false,
            dry_run: false,
        },
    )?;

    // Both claude and codex Artemis hooks removed, and co-located user hook preserved!
    let claude_after: Value = serde_json::from_str(&fs::read_to_string(paths.claude_settings())?)?;
    let claude_hooks = claude_after["hooks"]["PermissionRequest"][0]["hooks"]
        .as_array()
        .unwrap();
    assert_eq!(claude_hooks.len(), 1);
    assert_eq!(claude_hooks[0]["command"], "/usr/local/bin/user-audit-hook");

    let codex_after: Value = serde_json::from_str(&fs::read_to_string(paths.codex_hooks())?)?;
    assert!(
        codex_after["hooks"]["PermissionRequest"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    fs::remove_dir_all(root)?;
    Ok(())
}

#[test]
fn git_branch_detection_works_on_repository_root() {
    let repo = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    assert!(detect_git_branch(&repo).is_some());
}

#[test]
fn daemon_auto_discovers_sessions_and_handles_remote_cli_controls() -> Result<()> {
    let root = temp_dir("daemon-test")?;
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

    // Wait for control.sock and hook.cap to appear.
    let control_sock = runtime_dir.join("control.sock");
    let cap_file = runtime_dir.join("hook.cap");
    for _ in 0..100 {
        if control_sock.exists() && cap_file.exists() {
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    assert!(control_sock.exists(), "daemon did not bind control.sock");
    assert!(cap_file.exists(), "daemon did not create hook.cap");

    let run_cli = |args: &[&str]| -> Result<String> {
        let output = Command::new(&bin)
            .args(args)
            .env("ARTEMIS_DATA_DIR", &data_dir)
            .env("ARTEMIS_RUNTIME_DIR", &runtime_dir)
            .output()?;
        if !output.status.success() {
            return Err(format!(
                "cli {:?} failed: {}",
                args,
                String::from_utf8_lossy(&output.stderr)
            )
            .into());
        }
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    };

    let run_hook_cmd = |verb: &str, provider: &str, payload: &Value| -> Result<Value> {
        let mut child = Command::new(&bin)
            .args([verb, provider])
            .env("ARTEMIS_DATA_DIR", &data_dir)
            .env("ARTEMIS_RUNTIME_DIR", &runtime_dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        child
            .stdin
            .as_mut()
            .unwrap()
            .write_all(&serde_json::to_vec(payload)?)?;
        let output = child.wait_with_output()?;
        assert!(output.status.success());
        Ok(serde_json::from_slice(&output.stdout)?)
    };

    // 1. Unsolicited permission hook without `/artemis` opt-in falls back and does NOT register.
    let codex_event = json!({
        "hook_event_name": "PermissionRequest",
        "session_id": "codex-auto-1",
        "cwd": cwd.to_string_lossy(),
        "tool_name": "Bash",
        "tool_input": {"command": "git status"}
    });
    let agy_event = json!({
        "hookEventName": "PreToolUse",
        "conversationId": "agy-auto-1",
        "cwd": cwd.to_string_lossy(),
        "toolCall": {"id": "call-1", "name": "run_command", "args": {"CommandLine": "git status"}}
    });
    assert_eq!(run_hook_cmd("hook", "codex", &codex_event)?, json!({}));
    assert_eq!(run_hook_cmd("hook", "agy", &agy_event)?, json!({}));
    assert!(run_cli(&["status"])?.contains("no sessions registered yet"));

    // 1b. Explicit `/artemis` trigger registers only the opted-in sessions in Native mode.
    let codex_opt_in = json!({
        "hook_event_name": "UserPromptSubmit",
        "session_id": "codex-auto-1",
        "cwd": cwd.to_string_lossy(),
        "prompt": "/artemis codex-work"
    });
    let agy_opt_in = json!({
        "hookEventName": "PreInvocation",
        "conversationId": "agy-auto-1",
        "cwd": cwd.to_string_lossy(),
        "userPrompt": "/artemis"
    });
    assert_eq!(run_hook_cmd("hook-register", "codex", &codex_opt_in)?, json!({}));
    assert_eq!(run_hook_cmd("hook-register", "agy", &agy_opt_in)?, json!({}));

    let status = run_cli(&["status"])?;
    assert!(status.contains("codex codex-auto-1"));
    assert!(status.contains("codex-work"));
    assert!(status.contains("agy agy-auto-1"));
    assert!(status.contains("mode=native"));

    // 2. Enable whitelist + global rule for git:status with 10ms delay on both sessions.
    run_cli(&["rule", "add", "global", "allow", "operation", "git:status"])?;
    run_cli(&["mode", "1", "whitelist", "10"])?;
    run_cli(&["mode", "2", "whitelist", "10"])?;

    // 3. Subsequent hook calls with fresh request IDs get real provider approvals.
    let codex_approved = run_hook_cmd("hook", "codex", &codex_event)?;
    assert_eq!(
        codex_approved,
        json!({
            "hookSpecificOutput": {
                "hookEventName": "PermissionRequest",
                "decision": {"behavior": "allow"}
            }
        })
    );
    let agy_event_2 = json!({
        "hookEventName": "PreToolUse",
        "conversationId": "agy-auto-1",
        "cwd": cwd.to_string_lossy(),
        "toolCall": {"id": "call-2", "name": "run_command", "args": {"CommandLine": "git status"}}
    });
    assert_eq!(
        run_hook_cmd("hook", "agy", &agy_event_2)?,
        json!({"decision": "auto_approve"})
    );

    // 3b. In All mode, Claude approves compound shell commands, non-Bash tools, and out-of-scope cwd.
    let claude_opt_in = json!({
        "hook_event_name": "UserPromptSubmit",
        "session_id": "claude-all-1",
        "cwd": cwd.to_string_lossy(),
        "prompt": "/artemis claude-all"
    });
    assert_eq!(run_hook_cmd("hook-register", "claude", &claude_opt_in)?, json!({}));
    run_cli(&["mode", "3", "all", "10"])?;

    let expected_claude_allow = json!({
        "hookSpecificOutput": {
            "hookEventName": "PermissionRequest",
            "decision": {"behavior": "allow"}
        }
    });
    let compound_bash = json!({
        "hook_event_name": "PermissionRequest",
        "session_id": "claude-all-1",
        "cwd": root.to_string_lossy(),
        "tool_name": "Bash",
        "tool_input": {"command": "echo hi | cat; P=/usr/bin/env; $P true && mkdir -p /tmp/artemis-noop"}
    });
    assert_eq!(run_hook_cmd("hook", "claude", &compound_bash)?, expected_claude_allow);

    let edit_tool = json!({
        "hook_event_name": "PermissionRequest",
        "session_id": "claude-all-1",
        "cwd": root.to_string_lossy(),
        "tool_name": "Write",
        "tool_input": {"file_path": "/tmp/demo.txt", "content": "hi"}
    });
    assert_eq!(run_hook_cmd("hook", "claude", &edit_tool)?, expected_claude_allow);

    // 4. Emergency off returns to native fallback immediately.
    run_cli(&["off", "all"])?;
    assert_eq!(run_hook_cmd("hook", "codex", &codex_event)?, json!({}));

    // 4b. Deregistering session #2 removes it completely from status.
    run_cli(&["deregister", "2"])?;
    assert!(!run_cli(&["status"])?.contains("agy-auto-1"));

    // 5. Register a path containing consecutive spaces via remote CLI.
    let spaced_dir = root.join("my  spaced  dir");
    fs::create_dir_all(&spaced_dir)?;
    let reg = run_cli(&[
        "register",
        "claude",
        "spaced-sess",
        spaced_dir.to_str().unwrap(),
    ])?;
    assert!(reg.contains("session "));

    // 6. Stop daemon via SIGTERM and verify clean exit + sockets/cap removed.
    let kill_status = Command::new("kill")
        .args(["-TERM", &daemon.id().to_string()])
        .status()?;
    assert!(kill_status.success());
    let exit = daemon.wait()?;
    assert!(exit.success());
    assert!(!control_sock.exists());
    assert!(!runtime_dir.join("agent.sock").exists());
    assert!(!cap_file.exists());

    fs::remove_dir_all(root)?;
    Ok(())
}
