use artemis_arma::{
    Result,
    radar::{
        RadarProcess, classify_process_args, deduplicate_radar, parse_lsof_cwd_output,
        parse_proc_cmdline, parse_ps_output, scan_proc_root,
    },
};
use std::{
    fs,
    os::unix::fs::symlink,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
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
fn classifies_interactive_agent_clis_and_excludes_daemons() {
    assert_eq!(classify_process_args(&["claude"]), Some("claude"));
    assert_eq!(
        classify_process_args(&["/usr/local/bin/claude", "--dangerously-skip-permissions"]),
        Some("claude")
    );
    assert_eq!(classify_process_args(&["codex", "--yolo"]), Some("codex"));
    assert_eq!(
        classify_process_args(&["agy", "--dangerously-skip-permissions"]),
        Some("agy")
    );
    assert_eq!(
        classify_process_args(&["node", "--no-warnings", "/opt/homebrew/bin/claude"]),
        Some("claude")
    );
    assert_eq!(
        classify_process_args(&["env", "FOO=1", "bun", "/usr/local/lib/codex.js"]),
        Some("codex")
    );

    // Background daemons, helper binaries, and unrelated commands must be excluded.
    assert_eq!(
        classify_process_args(&[
            "/Users/ishu/.codex/bin/codex",
            "app-server",
            "--listen",
            "unix://"
        ]),
        None
    );
    assert_eq!(
        classify_process_args(&["/Users/ishu/.codex/bin/codex-code-mode-host"]),
        None
    );
    assert_eq!(classify_process_args(&["claude", "mcp", "serve"]), None);
    assert_eq!(classify_process_args(&["claude", "--version"]), None);
    assert_eq!(
        classify_process_args(&["artemis-arma", "hook", "claude"]),
        None
    );
    assert_eq!(classify_process_args(&["grep", "claude"]), None);
    assert_eq!(classify_process_args(&[]), None);
}

#[test]
fn parses_macos_ps_and_lsof_cwd_output() {
    let ps_raw = "\
 9805 /Users/ishu/.codex/bin/codex app-server --listen unix://
56685 /Users/ishu/.codex/bin/codex-code-mode-host --listen grpc+stdio://
12146 claude --dangerously-skip-permissions
60195 agy --dangerously-skip-permissions
61939 codex --yolo
99999 claude
";
    let candidates = parse_ps_output(ps_raw, 99999);
    assert_eq!(
        candidates,
        vec![
            (12146, "claude".into()),
            (60195, "agy".into()),
            (61939, "codex".into()),
        ]
    );

    let lsof_raw = "\
p12146
fcwd
n/Users/ishu/My Projects/notes
ftxt
n/usr/local/bin/claude
p60195
fcwd
n/Users/ishu/Projects/api
p61939
fcwd
p77777
fcwd
nrelative/ignored
";
    let cwds = parse_lsof_cwd_output(lsof_raw);
    assert_eq!(cwds.len(), 2);
    assert_eq!(
        cwds.get(&12146),
        Some(&PathBuf::from("/Users/ishu/My Projects/notes"))
    );
    assert_eq!(
        cwds.get(&60195),
        Some(&PathBuf::from("/Users/ishu/Projects/api"))
    );
    assert!(!cwds.contains_key(&61939));
    assert!(!cwds.contains_key(&77777));
}

#[test]
fn parses_linux_proc_cmdline_and_scans_synthetic_proc_root() -> Result<()> {
    assert_eq!(
        parse_proc_cmdline(b"/usr/bin/codex\0--yolo\0"),
        vec!["/usr/bin/codex", "--yolo"]
    );

    let root = temp_dir("radar-proc-test")?;
    let repo = root.join("my-repo");
    let subdir = repo.join("crates/app");
    fs::create_dir_all(repo.join(".git"))?;
    fs::write(repo.join(".git/HEAD"), "ref: refs/heads/feat/radar\n")?;
    fs::create_dir_all(&subdir)?;

    let proc_root = root.join("proc");
    fs::create_dir_all(proc_root.join("1001"))?;
    fs::write(
        proc_root.join("1001/cmdline"),
        b"/usr/local/bin/claude\0--dangerously-skip-permissions\0",
    )?;
    symlink(&subdir, proc_root.join("1001/cwd"))?;

    // Excluded daemon subcommand should not appear.
    fs::create_dir_all(proc_root.join("1002"))?;
    fs::write(proc_root.join("1002/cmdline"), b"codex\0app-server\0")?;
    symlink(&subdir, proc_root.join("1002/cwd"))?;

    // Self PID should be skipped.
    fs::create_dir_all(proc_root.join("1003"))?;
    fs::write(proc_root.join("1003/cmdline"), b"agy\0")?;
    symlink(&subdir, proc_root.join("1003/cwd"))?;

    // Non-numeric /proc entry should be ignored.
    fs::create_dir_all(proc_root.join("self"))?;

    let found = scan_proc_root(&proc_root, 1003);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].pid, 1001);
    assert_eq!(found[0].provider, "claude");
    assert_eq!(found[0].scope, repo.canonicalize()?);
    assert_eq!(found[0].branch.as_deref(), Some("feat/radar"));

    fs::remove_dir_all(root)?;
    Ok(())
}

#[test]
fn deduplicates_radar_with_multiset_counts_per_provider_and_scope() {
    let radar = vec![
        RadarProcess {
            pid: 101,
            provider: "claude".into(),
            scope: PathBuf::from("/work/repo-a/"),
            branch: Some("main".into()),
        },
        RadarProcess {
            pid: 102,
            provider: "claude".into(),
            scope: PathBuf::from("/work/repo-a"),
            branch: Some("main".into()),
        },
        RadarProcess {
            pid: 201,
            provider: "codex".into(),
            scope: PathBuf::from("/work/repo-a"),
            branch: Some("main".into()),
        },
    ];

    // No live sessions -> all 3 unhooked processes visible.
    assert_eq!(deduplicate_radar(&radar, &[]).len(), 3);

    // One live claude session in /work/repo-a -> hides 1 claude, keeps the 2nd claude + codex.
    let one_claude = deduplicate_radar(&radar, &[("claude", "/work/repo-a")]);
    assert_eq!(
        one_claude.iter().map(|p| p.pid).collect::<Vec<_>>(),
        vec![102, 201]
    );

    // Two live claude sessions in /work/repo-a -> hides both claudes, keeps codex.
    let two_claudes = deduplicate_radar(
        &radar,
        &[("claude", "/work/repo-a"), ("claude", "/work/repo-a")],
    );
    assert_eq!(
        two_claudes.iter().map(|p| p.pid).collect::<Vec<_>>(),
        vec![201]
    );
}
