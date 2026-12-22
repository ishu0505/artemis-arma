use artemis_arma::{
    Result,
    radar::{
        RadarProcess, classify_process_args, deduplicate_radar, parse_lsof_cwd_output,
        parse_macos_ps_tables, parse_proc_cmdline, scan_proc_root,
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
        classify_process_args(&["/usr/local/bin/claude", "--model", "sonnet"]),
        Some("claude")
    );
    assert_eq!(classify_process_args(&["codex"]), Some("codex"));
    assert_eq!(classify_process_args(&["agy"]), Some("agy"));
    assert_eq!(
        classify_process_args(&["node", "--no-warnings", "/opt/homebrew/bin/claude"]),
        Some("claude")
    );
    assert_eq!(
        classify_process_args(&["env", "FOO=1", "bun", "/usr/local/lib/codex.js"]),
        Some("codex")
    );

    // YOLO / skip-permissions sessions never fire approval hooks and must be excluded.
    assert_eq!(
        classify_process_args(&["claude", "--dangerously-skip-permissions"]),
        None
    );
    assert_eq!(classify_process_args(&["codex", "--yolo"]), None);
    assert_eq!(
        classify_process_args(&["agy", "--dangerously-skip-permissions"]),
        None
    );

    // Background daemons, helper binaries, runtime eval/preload flags, and unrelated commands.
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
        classify_process_args(&["codex", "--config", "model=o3", "app-server"]),
        None
    );
    assert_eq!(
        classify_process_args(&["/Users/ishu/.codex/bin/codex-code-mode-host"]),
        None
    );
    assert_eq!(classify_process_args(&["claude", "mcp", "serve"]), None);
    assert_eq!(classify_process_args(&["claude", "--version"]), None);
    assert_eq!(classify_process_args(&["node", "-e", "claude"]), None);
    assert_eq!(
        classify_process_args(&["node", "-r", "/tmp/claude.js", "server.js"]),
        None
    );
    assert_eq!(
        classify_process_args(&["artemis-arma", "hook", "claude"]),
        None
    );
    assert_eq!(classify_process_args(&["grep", "claude"]), None);
    assert_eq!(classify_process_args(&[]), None);
}

#[test]
fn parses_macos_ps_tables_with_spaces_and_lsof_cwd_output() {
    let comm_raw = "\
 9805 /Users/ishu/.codex/bin/codex
56685 /Users/ishu/.codex/bin/codex-code-mode-host
12146 claude
12345 /Applications/My App/claude
22222 /Users/alice/claude helper/my-tool
60195 agy
61939 codex
99999 claude
";
    let args_raw = "\
 9805 /Users/ishu/.codex/bin/codex app-server --listen unix://
56685 /Users/ishu/.codex/bin/codex-code-mode-host --listen grpc+stdio://
12146 claude
12345 /Applications/My App/claude --model sonnet
22222 /Users/alice/claude helper/my-tool --run
60195 agy
61939 codex
99999 claude
";
    let candidates = parse_macos_ps_tables(comm_raw, args_raw, 99999);
    assert_eq!(
        candidates,
        vec![
            (12146, "claude".into()),
            (12345, "claude".into()),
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
        b"/usr/local/bin/claude\0--model\0sonnet\0",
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
fn deduplicates_radar_with_multiset_counts_and_subdir_scopes() -> Result<()> {
    let root = temp_dir("radar-dedup-subdir")?;
    let repo = root.join("repo-a");
    let subdir = repo.join("src");
    fs::create_dir_all(repo.join(".git"))?;
    fs::create_dir_all(&subdir)?;
    let canon_repo = repo.canonicalize()?;

    let radar = vec![
        RadarProcess {
            pid: 101,
            provider: "claude".into(),
            scope: canon_repo.clone(),
            branch: Some("main".into()),
        },
        RadarProcess {
            pid: 102,
            provider: "claude".into(),
            scope: canon_repo.clone(),
            branch: Some("main".into()),
        },
        RadarProcess {
            pid: 201,
            provider: "codex".into(),
            scope: canon_repo,
            branch: Some("main".into()),
        },
    ];

    // Live session registered on repo subdirectory still deduplicates against git-root radar process.
    let subdir_str = subdir.to_string_lossy().into_owned();
    let one_claude = deduplicate_radar(&radar, &[("claude", subdir_str.as_str())]);
    assert_eq!(
        one_claude.iter().map(|p| p.pid).collect::<Vec<_>>(),
        vec![102, 201]
    );

    let two_claudes = deduplicate_radar(
        &radar,
        &[
            ("claude", subdir_str.as_str()),
            ("claude", subdir_str.as_str()),
        ],
    );
    assert_eq!(
        two_claudes.iter().map(|p| p.pid).collect::<Vec<_>>(),
        vec![201]
    );

    fs::remove_dir_all(root)?;
    Ok(())
}

#[test]
fn exhaustive_multiset_deduplication_invariant_holds() {
    // Exhaustively check exact multiset subtraction across 2 providers x 2 scopes (4^4 = 256 cases).
    let buckets = [
        ("claude", "/synth/repo-1"),
        ("claude", "/synth/repo-2"),
        ("codex", "/synth/repo-1"),
        ("agy", "/synth/repo-2"),
    ];
    for r0 in 0..=3usize {
        for r1 in 0..=3usize {
            for l0 in 0..=3usize {
                for l1 in 0..=3usize {
                    let mut radar = Vec::new();
                    let mut next_pid = 100u32;
                    for (idx, count) in [(0, r0), (1, r1), (2, 1), (3, 1)] {
                        for _ in 0..count {
                            radar.push(RadarProcess {
                                pid: next_pid,
                                provider: buckets[idx].0.into(),
                                scope: PathBuf::from(buckets[idx].1),
                                branch: None,
                            });
                            next_pid += 1;
                        }
                    }
                    let mut live = Vec::new();
                    for _ in 0..l0 {
                        live.push(buckets[0]);
                    }
                    for _ in 0..l1 {
                        live.push(buckets[1]);
                    }
                    let out = deduplicate_radar(&radar, &live);
                    let count_bucket = |b: (&str, &str)| {
                        out.iter()
                            .filter(|p| p.provider == b.0 && p.scope.as_os_str() == b.1)
                            .count()
                    };
                    assert_eq!(count_bucket(buckets[0]), r0.saturating_sub(l0));
                    assert_eq!(count_bucket(buckets[1]), r1.saturating_sub(l1));
                    assert_eq!(count_bucket(buckets[2]), 1);
                    assert_eq!(count_bucket(buckets[3]), 1);
                    // Output preserves ascending PID order within input (subset, no fabrication).
                    assert!(out.windows(2).all(|w| w[0].pid < w[1].pid));
                }
            }
        }
    }
}
