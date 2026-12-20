use crate::paths::{detect_git_branch, detect_git_root};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread,
    time::Duration,
};

pub const RADAR_INTERVAL: Duration = Duration::from_millis(2500);
const LSOF_PID_CHUNK: usize = 64;
const STOP_POLL_SLICE: Duration = Duration::from_millis(100);

const EXCLUDED_SUBCOMMANDS: &[&str] = &[
    "app-server",
    "mcp-server",
    "mcp",
    "daemon",
    "serve",
    "hook",
    "update",
    "login",
    "logout",
    "version",
    "help",
    "doctor",
    "config",
    "--version",
    "-V",
    "--help",
    "-h",
];

/// Read-only OS process detected by the radar before its first approval hook fires.
/// Intentionally carries no `session_id` so unhooked rows can never trigger automation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RadarProcess {
    pub pid: u32,
    pub provider: String,
    pub scope: PathBuf,
    pub branch: Option<String>,
}

/// Non-blocking background scanner that refreshes OS process radar snapshots periodically.
pub struct RadarScanner {
    latest: Arc<Mutex<Vec<RadarProcess>>>,
    generation: Arc<AtomicU64>,
    seen_generation: u64,
    stop: Arc<AtomicBool>,
}

impl RadarScanner {
    /// Start a background thread that scans for running agent CLIs every `interval`.
    pub fn spawn(interval: Duration) -> Self {
        let latest = Arc::new(Mutex::new(Vec::new()));
        let generation = Arc::new(AtomicU64::new(0));
        let stop = Arc::new(AtomicBool::new(false));

        let latest_bg = Arc::clone(&latest);
        let gen_bg = Arc::clone(&generation);
        let stop_bg = Arc::clone(&stop);

        let _ = thread::Builder::new()
            .name("artemis-radar".into())
            .spawn(move || {
                while !stop_bg.load(Ordering::Relaxed) {
                    let snapshot = scan_processes();
                    if let Ok(mut guard) = latest_bg.lock() {
                        *guard = snapshot;
                        gen_bg.fetch_add(1, Ordering::Release);
                    }
                    sleep_interruptible(interval, &stop_bg);
                }
            });

        Self {
            latest,
            generation,
            seen_generation: 0,
            stop,
        }
    }

    /// Return the newest radar snapshot if a scan completed since the last call.
    pub fn take_latest(&mut self) -> Option<Vec<RadarProcess>> {
        let current = self.generation.load(Ordering::Acquire);
        if current == self.seen_generation {
            return None;
        }
        let snapshot = self.latest.lock().ok()?.clone();
        self.seen_generation = current;
        Some(snapshot)
    }
}

impl Drop for RadarScanner {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn sleep_interruptible(total: Duration, stop: &AtomicBool) {
    let mut elapsed = Duration::ZERO;
    while elapsed < total && !stop.load(Ordering::Relaxed) {
        let step = (total - elapsed).min(STOP_POLL_SLICE);
        thread::sleep(step);
        elapsed += step;
    }
}

/// Scan the local OS for running `claude`, `codex`, and `agy` CLI processes.
pub fn scan_processes() -> Vec<RadarProcess> {
    let self_pid = std::process::id();
    #[cfg(target_os = "macos")]
    {
        scan_macos(self_pid)
    }
    #[cfg(target_os = "linux")]
    {
        scan_proc_root(Path::new("/proc"), self_pid)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = self_pid;
        Vec::new()
    }
}

#[cfg(target_os = "macos")]
fn scan_macos(self_pid: u32) -> Vec<RadarProcess> {
    let Ok(ps_out) = Command::new("ps").args(["-x", "-o", "pid=,args="]).output() else {
        return Vec::new();
    };
    if !ps_out.status.success() {
        return Vec::new();
    }
    let candidates = parse_ps_output(&String::from_utf8_lossy(&ps_out.stdout), self_pid);
    if candidates.is_empty() {
        return Vec::new();
    }
    let cwds = fetch_macos_cwds(&candidates);
    let mut results = Vec::new();
    for (pid, provider) in candidates {
        if let Some(cwd) = cwds.get(&pid) {
            results.push(build_radar_process(pid, provider, cwd.clone()));
        }
    }
    sort_radar_processes(&mut results);
    results
}

#[cfg(target_os = "macos")]
fn fetch_macos_cwds(candidates: &[(u32, String)]) -> HashMap<u32, PathBuf> {
    let mut cwds = HashMap::new();
    for chunk in candidates.chunks(LSOF_PID_CHUNK) {
        let pid_list = chunk
            .iter()
            .map(|(pid, _)| pid.to_string())
            .collect::<Vec<_>>()
            .join(",");
        // lsof exits non-zero if any requested PID exited mid-scan while still printing the rest.
        let Ok(output) = Command::new("lsof")
            .args(["-a", "-d", "cwd", "-Fn", "-p", &pid_list])
            .output()
        else {
            continue;
        };
        let parsed = parse_lsof_cwd_output(&String::from_utf8_lossy(&output.stdout));
        cwds.extend(parsed);
    }
    cwds
}

/// Scan a Linux `/proc`-style root directory for running agent CLI processes.
pub fn scan_proc_root(proc_root: &Path, self_pid: u32) -> Vec<RadarProcess> {
    let Ok(entries) = fs::read_dir(proc_root) else {
        return Vec::new();
    };
    let mut results = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Ok(pid) = name.to_string_lossy().parse::<u32>() else {
            continue;
        };
        if pid == self_pid {
            continue;
        }
        let pid_dir = entry.path();
        let Ok(raw_cmd) = fs::read(pid_dir.join("cmdline")) else {
            continue;
        };
        let args = parse_proc_cmdline(&raw_cmd);
        let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let Some(provider) = classify_process_args(&arg_refs) else {
            continue;
        };
        let Ok(cwd) = fs::read_link(pid_dir.join("cwd")) else {
            continue;
        };
        if !cwd.is_absolute() {
            continue;
        }
        results.push(build_radar_process(pid, provider.to_owned(), cwd));
    }
    sort_radar_processes(&mut results);
    results
}

/// Parse `ps -x -o pid=,args=` output into `(pid, provider)` candidates.
pub fn parse_ps_output(raw: &str, self_pid: u32) -> Vec<(u32, String)> {
    let mut matches = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut tokens = trimmed.split_whitespace();
        let Some(pid_str) = tokens.next() else {
            continue;
        };
        let Ok(pid) = pid_str.parse::<u32>() else {
            continue;
        };
        if pid == self_pid {
            continue;
        }
        let args: Vec<&str> = tokens.collect();
        if let Some(provider) = classify_process_args(&args) {
            matches.push((pid, provider.to_owned()));
        }
    }
    matches
}

/// Parse `lsof -a -d cwd -Fn -p ...` output into a map from PID to working directory.
pub fn parse_lsof_cwd_output(raw: &str) -> HashMap<u32, PathBuf> {
    let mut cwds = HashMap::new();
    let mut current_pid: Option<u32> = None;
    let mut in_cwd = false;

    for line in raw.lines() {
        if let Some(pid_str) = line.strip_prefix('p') {
            current_pid = pid_str.parse::<u32>().ok();
            in_cwd = false;
            continue;
        }
        if let Some(fd) = line.strip_prefix('f') {
            in_cwd = fd == "cwd";
            continue;
        }
        if let Some(path_str) = line.strip_prefix('n')
            && in_cwd
            && let Some(pid) = current_pid
            && path_str.starts_with('/')
        {
            cwds.insert(pid, PathBuf::from(path_str));
        }
    }
    cwds
}

/// Parse Linux `/proc/<pid>/cmdline` NUL-delimited bytes into argv strings.
pub fn parse_proc_cmdline(bytes: &[u8]) -> Vec<String> {
    bytes
        .split(|&byte| byte == 0)
        .filter(|slice| !slice.is_empty())
        .map(|slice| String::from_utf8_lossy(slice).into_owned())
        .collect()
}

/// Identify whether an argv slice belongs to an interactive `claude`, `codex`, or `agy` CLI.
pub fn classify_process_args(args: &[&str]) -> Option<&'static str> {
    let mut index = 0;
    if index >= args.len() {
        return None;
    }

    if basename(args[index]) == Some("env") {
        index += 1;
        while index < args.len()
            && (args[index].starts_with('-') || args[index].contains('='))
        {
            index += 1;
        }
        if index >= args.len() {
            return None;
        }
    }

    let exe = basename(args[index])?;
    if let Some(provider) = match_provider_name(exe) {
        return if is_excluded_invocation(args.get(index + 1).copied()) {
            None
        } else {
            Some(provider)
        };
    }

    if matches!(exe, "node" | "nodejs" | "bun" | "deno") {
        let mut script_idx = index + 1;
        while script_idx < args.len() && args[script_idx].starts_with('-') {
            script_idx += 1;
        }
        let script = basename(args.get(script_idx)?)?;
        let provider = match_provider_name(script)?;
        return if is_excluded_invocation(args.get(script_idx + 1).copied()) {
            None
        } else {
            Some(provider)
        };
    }

    None
}

/// Filter out radar processes already represented by live tracked sessions using multiset counts.
pub fn deduplicate_radar<'a>(
    radar: &'a [RadarProcess],
    live_tracked: &[(&str, &str)],
) -> Vec<&'a RadarProcess> {
    let mut live_counts: HashMap<(String, String), usize> = HashMap::new();
    for &(provider, scope) in live_tracked {
        let key = (
            provider.to_ascii_lowercase(),
            normalize_scope_key(Path::new(scope)),
        );
        *live_counts.entry(key).or_insert(0) += 1;
    }

    let mut remaining = Vec::new();
    for process in radar {
        let key = (
            process.provider.to_ascii_lowercase(),
            normalize_scope_key(&process.scope),
        );
        if let Some(count) = live_counts.get_mut(&key)
            && *count > 0
        {
            *count -= 1;
            continue;
        }
        remaining.push(process);
    }
    remaining
}

fn build_radar_process(pid: u32, provider: String, cwd: PathBuf) -> RadarProcess {
    let canonical = cwd.canonicalize().unwrap_or(cwd);
    let scope = detect_git_root(&canonical).unwrap_or(canonical);
    let branch = detect_git_branch(&scope);
    RadarProcess {
        pid,
        provider,
        scope,
        branch,
    }
}

fn sort_radar_processes(processes: &mut [RadarProcess]) {
    processes.sort_by(|left, right| {
        left.provider
            .cmp(&right.provider)
            .then_with(|| left.scope.cmp(&right.scope))
            .then_with(|| left.pid.cmp(&right.pid))
    });
}

fn basename(token: &str) -> Option<&str> {
    let trimmed = token.trim_start_matches('-');
    if trimmed.is_empty() {
        return None;
    }
    Path::new(trimmed).file_name().and_then(|name| name.to_str())
}

fn match_provider_name(name: &str) -> Option<&'static str> {
    let stem = name
        .strip_suffix(".js")
        .or_else(|| name.strip_suffix(".mjs"))
        .or_else(|| name.strip_suffix(".cjs"))
        .unwrap_or(name);
    match stem {
        "claude" => Some("claude"),
        "codex" => Some("codex"),
        "agy" => Some("agy"),
        _ => None,
    }
}

fn is_excluded_invocation(first_arg: Option<&str>) -> bool {
    first_arg.is_some_and(|arg| EXCLUDED_SUBCOMMANDS.contains(&arg))
}

fn normalize_scope_key(path: &Path) -> String {
    let resolved = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let raw = resolved.to_string_lossy();
    let trimmed = raw.trim_end_matches('/');
    if trimmed.is_empty() {
        "/".into()
    } else {
        trimmed.to_owned()
    }
}
