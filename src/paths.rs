use crate::Result;
use std::{
    collections::BTreeSet,
    env,
    fs::{self, File, OpenOptions, Permissions},
    os::unix::{
        fs::{OpenOptionsExt, PermissionsExt},
        io::AsRawFd,
    },
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT_TMP: AtomicU64 = AtomicU64::new(0);

/// Standard per-user paths for macOS and Linux (XDG-compatible, no root required).
#[derive(Clone, Debug)]
pub struct UserPaths {
    pub home_dir: PathBuf,
    pub data_dir: PathBuf,
    pub runtime_dir: PathBuf,
    pub bin_dir: PathBuf,
}

impl UserPaths {
    pub fn resolve() -> Result<Self> {
        let home_dir = PathBuf::from(env::var("HOME").map_err(|_| "HOME is not set")?);
        let data_dir = env::var_os("ARTEMIS_DATA_DIR")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                env::var_os("XDG_DATA_HOME")
                    .filter(|value| !value.is_empty())
                    .map(|dir| PathBuf::from(dir).join("artemis-arma"))
            })
            .unwrap_or_else(|| home_dir.join(".local/share/artemis-arma"));
        let runtime_dir = env::var_os("ARTEMIS_RUNTIME_DIR")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                env::var_os("XDG_RUNTIME_DIR")
                    .filter(|value| !value.is_empty())
                    .map(|dir| PathBuf::from(dir).join("artemis-arma"))
            })
            .unwrap_or_else(|| data_dir.join("run"));
        let bin_dir = env::var_os("ARTEMIS_BIN_DIR")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home_dir.join(".local/bin"));
        Ok(Self {
            home_dir,
            data_dir,
            runtime_dir,
            bin_dir,
        })
    }

    pub fn from_root(home_dir: PathBuf) -> Self {
        let data_dir = home_dir.join(".local/share/artemis-arma");
        let runtime_dir = data_dir.join("run");
        let bin_dir = home_dir.join(".local/bin");
        Self {
            home_dir,
            data_dir,
            runtime_dir,
            bin_dir,
        }
    }

    pub fn db_path(&self) -> PathBuf {
        self.data_dir.join("artemis.sqlite")
    }

    pub fn agent_socket(&self) -> PathBuf {
        self.runtime_dir.join("agent.sock")
    }

    pub fn control_socket(&self) -> PathBuf {
        self.runtime_dir.join("control.sock")
    }

    pub fn hook_capability_file(&self) -> PathBuf {
        self.runtime_dir.join("hook.cap")
    }

    pub fn manifest_path(&self) -> PathBuf {
        self.data_dir.join("install-manifest.json")
    }

    pub fn pinned_sessions_path(&self) -> PathBuf {
        self.data_dir.join("pinned-sessions.json")
    }

    pub fn binary_path(&self) -> PathBuf {
        self.bin_dir.join("artemis-arma")
    }

    pub fn claude_settings(&self) -> PathBuf {
        self.home_dir.join(".claude/settings.json")
    }

    pub fn claude_artemis_command(&self) -> PathBuf {
        self.home_dir.join(".claude/commands/artemis.md")
    }

    pub fn codex_hooks(&self) -> PathBuf {
        self.home_dir.join(".codex/hooks.json")
    }

    pub fn agy_hooks(&self) -> PathBuf {
        self.home_dir.join(".gemini/config/hooks.json")
    }

    pub fn launchd_plist(&self) -> PathBuf {
        self.home_dir
            .join("Library/LaunchAgents/io.artemis-arma.daemon.plist")
    }

    pub fn systemd_unit(&self) -> PathBuf {
        self.home_dir
            .join(".config/systemd/user/artemis-arma.service")
    }
}

/// Detect the git worktree root directory for a path, if inside a git repository.
pub fn detect_git_root(dir: &Path) -> Option<PathBuf> {
    let mut current = Some(dir);
    while let Some(candidate) = current {
        let dot_git = candidate.join(".git");
        if dot_git.is_dir() || dot_git.is_file() {
            return candidate.canonicalize().ok();
        }
        current = candidate.parent();
    }
    None
}

/// Detect the current git branch for a directory without spawning git.
pub fn detect_git_branch(dir: &Path) -> Option<String> {
    let mut current = Some(dir);
    while let Some(candidate) = current {
        let dot_git = candidate.join(".git");
        let head_path = if dot_git.is_dir() {
            dot_git.join("HEAD")
        } else if dot_git.is_file() {
            let pointer = fs::read_to_string(&dot_git).ok()?;
            let gitdir = pointer.trim().strip_prefix("gitdir:")?.trim();
            let resolved = PathBuf::from(gitdir);
            if resolved.is_absolute() {
                resolved.join("HEAD")
            } else {
                candidate.join(resolved).join("HEAD")
            }
        } else {
            current = candidate.parent();
            continue;
        };
        let head = fs::read_to_string(head_path).ok()?;
        let branch = head.trim().strip_prefix("ref: refs/heads/")?;
        if !branch.is_empty() && branch.len() <= 120 && !branch.chars().any(char::is_control) {
            return Some(branch.to_owned());
        }
        return None;
    }
    None
}

/// Load the user's pinned ("Active" tab) session IDs from disk; returns empty if absent.
pub fn load_pinned_sessions(path: &Path) -> BTreeSet<i64> {
    let Ok(text) = fs::read_to_string(path) else {
        return BTreeSet::new();
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
        return BTreeSet::new();
    };
    value
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(serde_json::Value::as_i64)
                .filter(|&id| id > 0)
                .collect()
        })
        .unwrap_or_default()
}

/// Atomically persist the user's pinned ("Active" tab) session IDs with 0600 permissions.
pub fn save_pinned_sessions(path: &Path, pinned: &BTreeSet<i64>) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let ids: Vec<i64> = pinned.iter().copied().filter(|&id| id > 0).collect();
    let body = serde_json::to_string(&ids)?;
    let seq = NEXT_TMP.fetch_add(1, Ordering::Relaxed);
    let staged = path.with_extension(format!("json.{}.{seq}.tmp", std::process::id()));
    fs::write(&staged, format!("{body}\n"))?;
    fs::set_permissions(&staged, Permissions::from_mode(0o600))?;
    if let Err(error) = fs::rename(&staged, path) {
        let _ = fs::remove_file(&staged);
        return Err(error.into());
    }
    Ok(())
}

/// Atomically read-modify-write one pinned session ID under an exclusive advisory file lock.
pub fn update_pinned_session(path: &Path, session_id: i64, pinned: bool) -> Result<BTreeSet<i64>> {
    if session_id <= 0 {
        return Err("session ID must be positive".into());
    }
    let _lock = lock_pinned_file(path)?;
    let mut set = load_pinned_sessions(path);
    if pinned {
        set.insert(session_id);
    } else {
        set.remove(&session_id);
    }
    save_pinned_sessions(path, &set)?;
    Ok(set)
}

/// Atomically toggle one pinned session ID under an exclusive advisory file lock.
pub fn toggle_pinned_session(path: &Path, session_id: i64) -> Result<(bool, BTreeSet<i64>)> {
    if session_id <= 0 {
        return Err("session ID must be positive".into());
    }
    let _lock = lock_pinned_file(path)?;
    let mut set = load_pinned_sessions(path);
    let now_pinned = if set.contains(&session_id) {
        set.remove(&session_id);
        false
    } else {
        set.insert(session_id);
        true
    };
    save_pinned_sessions(path, &set)?;
    Ok((now_pinned, set))
}

/// Atomically retain only pinned IDs present in `valid_ids` under an exclusive advisory lock.
pub fn prune_pinned_sessions(path: &Path, valid_ids: &BTreeSet<i64>) -> Result<BTreeSet<i64>> {
    let _lock = lock_pinned_file(path)?;
    let mut set = load_pinned_sessions(path);
    set.retain(|id| valid_ids.contains(id));
    save_pinned_sessions(path, &set)?;
    Ok(set)
}

struct FileLockGuard(File);

impl Drop for FileLockGuard {
    fn drop(&mut self) {
        const LOCK_UN: i32 = 8;
        unsafe extern "C" {
            fn flock(fd: i32, operation: i32) -> i32;
        }
        unsafe {
            let _ = flock(self.0.as_raw_fd(), LOCK_UN);
        }
    }
}

fn lock_pinned_file(path: &Path) -> Result<FileLockGuard> {
    const LOCK_EX: i32 = 2;
    unsafe extern "C" {
        fn flock(fd: i32, operation: i32) -> i32;
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let lock_path = path.with_extension("lock");
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .mode(0o600)
        .open(&lock_path)?;
    if unsafe { flock(file.as_raw_fd(), LOCK_EX) } != 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(FileLockGuard(file))
}
