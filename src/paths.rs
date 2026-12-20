use crate::Result;
use std::{
    env, fs,
    path::{Path, PathBuf},
};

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

    pub fn binary_path(&self) -> PathBuf {
        self.bin_dir.join("artemis-arma")
    }

    pub fn claude_settings(&self) -> PathBuf {
        self.home_dir.join(".claude/settings.json")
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
