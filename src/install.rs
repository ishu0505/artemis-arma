use crate::{Result, ipc::control_request, paths::UserPaths};
use serde_json::{Map, Value, json};
use std::{
    fs::{self, DirBuilder, Permissions},
    io,
    os::unix::fs::{DirBuilderExt, PermissionsExt},
    path::{Path, PathBuf},
    process::Command,
};

const LAUNCHD_LABEL: &str = "io.artemis-arma.daemon";
const AGY_HOOK_KEY: &str = "artemis-arma";
const HOOK_TIMEOUT_SECS: u64 = 70;
const REGISTER_TIMEOUT_SECS: u64 = 10;
const CLAUDE_ARTEMIS_CMD_BODY: &str = "\
<!-- artemis-arma-managed -->
Acknowledge in one short sentence that this session is now registered with Artemis Arma. Do not run any tools or commands.
";

#[derive(Clone, Debug)]
pub struct InstallOptions {
    pub providers: Vec<String>,
    pub install_service: bool,
    pub dry_run: bool,
    pub source_binary: Option<PathBuf>,
}

#[derive(Clone, Debug)]
pub struct UninstallOptions {
    pub keep_config: bool,
    pub remove_data: bool,
    pub dry_run: bool,
}

/// Install the Simple-profile binary, optional user background service, and opt-in hooks.
pub fn install(paths: &UserPaths, options: &InstallOptions) -> Result<Vec<String>> {
    validate_providers(&options.providers)?;
    let source = match &options.source_binary {
        Some(path) => path.clone(),
        None => std::env::current_exe()?,
    };
    let target_bin = paths.binary_path();
    let mut notes = Vec::new();

    if options.dry_run {
        notes.push(format!(
            "[dry-run] copy {} -> {}",
            source.display(),
            target_bin.display()
        ));
        notes.push(format!(
            "[dry-run] create private dirs {} and {}",
            paths.data_dir.display(),
            paths.runtime_dir.display()
        ));
        for provider in &options.providers {
            let config_path = provider_config_path(paths, provider)?;
            notes.push(format!(
                "[dry-run] wire {provider} hook in {}",
                config_path.display()
            ));
        }
        if options.install_service {
            let unit = service_unit_path(paths);
            notes.push(format!(
                "[dry-run] install user service at {}",
                unit.display()
            ));
        }
        return Ok(notes);
    }

    ensure_private_dir(&paths.data_dir)?;
    ensure_private_dir(&paths.runtime_dir)?;
    fs::create_dir_all(&paths.bin_dir)?;

    let installed_binary = install_binary(&source, &target_bin)?;
    notes.push(format!("binary installed: {}", installed_binary.display()));

    for provider in &options.providers {
        let config_path = provider_config_path(paths, provider)?;
        wire_provider_hook(provider, &config_path, &installed_binary)?;
        if provider == "claude" && !install_claude_command(&paths.claude_artemis_command())? {
            notes.push(format!(
                "kept existing unmanaged slash command: {}",
                paths.claude_artemis_command().display()
            ));
        }
        notes.push(format!(
            "{provider} hook wired: {}",
            config_path.display()
        ));
        if provider == "codex" {
            notes.push(
                "note: Codex requires reviewing and trusting the hook in its interactive hook browser"
                    .into(),
            );
        }
    }

    let mut service_record = Value::Null;
    if options.install_service {
        let (unit_path, unit_body) = write_service_unit(paths, &installed_binary)?;
        service_record = json!({
            "path": unit_path.to_string_lossy(),
            "hash": fnv1a_hex(unit_body.as_bytes()),
        });
        notes.push(format!("service unit written: {}", unit_path.display()));
        match activate_service(&unit_path) {
            Ok(msg) => notes.push(msg),
            Err(error) => notes.push(format!(
                "warning: service unit written but activation failed ({error}); run `artemis-arma daemon` manually or reload the service"
            )),
        }
    }

    let mut merged_providers = read_manifest(&paths.manifest_path())
        .and_then(|value| value.get("providers").cloned())
        .and_then(|value| value.as_array().cloned())
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    for provider in &options.providers {
        if !merged_providers.contains(provider) {
            merged_providers.push(provider.clone());
        }
    }

    let manifest = json!({
        "profile": "simple",
        "binary": installed_binary.to_string_lossy(),
        "providers": merged_providers,
        "service": service_record,
    });
    write_json_pretty(&paths.manifest_path(), &manifest)?;
    notes.push(format!(
        "install manifest saved: {}",
        paths.manifest_path().display()
    ));
    Ok(notes)
}

/// Stop Artemis, remove only Artemis-owned hooks/service/binary, and handle local data.
pub fn uninstall(paths: &UserPaths, options: &UninstallOptions) -> Result<Vec<String>> {
    let mut notes = Vec::new();
    let manifest = read_manifest(&paths.manifest_path());
    // Always scan all known providers so incremental installs never leak dangling hooks.
    let providers = vec!["claude".to_owned(), "codex".to_owned(), "agy".to_owned()];

    if options.dry_run {
        notes.push("[dry-run] send `off all` and `stop` to daemon if running".into());
        for provider in &providers {
            let config_path = provider_config_path(paths, provider)?;
            notes.push(format!(
                "[dry-run] remove Artemis hook from {}",
                config_path.display()
            ));
        }
        notes.push(format!(
            "[dry-run] remove service unit {}",
            service_unit_path(paths).display()
        ));
        notes.push(format!(
            "[dry-run] remove binary {}",
            paths.binary_path().display()
        ));
        return Ok(notes);
    }

    let control_sock = paths.control_socket();
    if control_sock.exists() {
        let _ = control_request(&control_sock, "off all");
    }

    let unit_path = service_unit_path(paths);
    if unit_path.exists() {
        let _ = deactivate_service(&unit_path);
        let expected_hash = manifest
            .as_ref()
            .and_then(|value| value.get("service"))
            .and_then(|value| value.get("hash"))
            .and_then(Value::as_str);
        let modified = expected_hash.is_some_and(|expected| {
            fs::read(&unit_path)
                .map(|bytes| fnv1a_hex(&bytes) != expected)
                .unwrap_or(false)
        });
        if modified {
            notes.push(format!(
                "kept modified service file (user changes detected): {}",
                unit_path.display()
            ));
        } else {
            fs::remove_file(&unit_path)?;
            notes.push(format!("service unit removed: {}", unit_path.display()));
        }
    }

    if control_sock.exists() && control_request(&control_sock, "stop").is_ok() {
        notes.push("running daemon stopped and switched to Native".into());
    }

    for provider in &providers {
        let config_path = provider_config_path(paths, provider)?;
        if unwire_provider_hook(provider, &config_path)? {
            notes.push(format!(
                "removed Artemis hook from {}",
                config_path.display()
            ));
        }
    }
    if remove_claude_command(&paths.claude_artemis_command())? {
        notes.push(format!(
            "removed Artemis slash command: {}",
            paths.claude_artemis_command().display()
        ));
    }

    let cap_file = paths.hook_capability_file();
    if cap_file.exists() {
        let _ = fs::remove_file(&cap_file);
    }

    let binary_path = paths.binary_path();
    if binary_path.exists() {
        let _ = fs::remove_file(&binary_path);
        notes.push(format!("binary removed: {}", binary_path.display()));
    }

    if paths.manifest_path().exists() {
        let _ = fs::remove_file(paths.manifest_path());
    }

    if options.remove_data {
        if paths.runtime_dir.exists() {
            let _ = fs::remove_dir_all(&paths.runtime_dir);
        }
        if paths.data_dir.exists() {
            let _ = fs::remove_dir_all(&paths.data_dir);
        }
        notes.push(format!(
            "local data removed: {}",
            paths.data_dir.display()
        ));
    } else if !options.keep_config {
        let db = paths.db_path();
        if db.exists() {
            fs::remove_file(&db)?;
            notes.push(format!(
                "local SQLite database and approval history removed: {}",
                db.display()
            ));
        }
    } else {
        notes.push(format!(
            "kept local database as requested: {}",
            paths.db_path().display()
        ));
    }

    notes.push("providers returned to native approval flow".into());
    Ok(notes)
}

/// Wire only the Artemis hook entries for one provider, preserving all existing hooks and settings.
pub fn wire_provider_hook(provider: &str, config_path: &Path, binary: &Path) -> Result<()> {
    let quoted_bin = shell_quote(&binary.to_string_lossy());
    let perm_command = format!("{quoted_bin} hook {provider}");
    let reg_command = format!("{quoted_bin} hook-register {provider}");
    if let Some(parent) = config_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut root = read_json_object(config_path)?;
    match provider {
        "claude" | "codex" => {
            let hooks = ensure_object(&mut root, "hooks")?;
            let entries = ensure_array(hooks, "PermissionRequest")?;
            prune_artemis_hook_entries(entries, provider);
            entries.push(json!({
                "matcher": "Bash",
                "hooks": [
                    {
                        "type": "command",
                        "command": perm_command,
                        "timeout": HOOK_TIMEOUT_SECS
                    }
                ]
            }));
            let prompt_entries = ensure_array(hooks, "UserPromptSubmit")?;
            prune_artemis_hook_entries(prompt_entries, provider);
            prompt_entries.push(json!({
                "matcher": "*",
                "hooks": [
                    {
                        "type": "command",
                        "command": reg_command,
                        "timeout": REGISTER_TIMEOUT_SECS
                    }
                ]
            }));
        }
        "agy" => {
            root.insert(
                AGY_HOOK_KEY.into(),
                json!({
                    "PreInvocation": [
                        {
                            "matcher": "*",
                            "hooks": [
                                {
                                    "type": "command",
                                    "command": reg_command,
                                    "timeout": REGISTER_TIMEOUT_SECS
                                }
                            ]
                        }
                    ],
                    "PreToolUse": [
                        {
                            "matcher": "run_command",
                            "hooks": [
                                {
                                    "type": "command",
                                    "command": perm_command,
                                    "timeout": HOOK_TIMEOUT_SECS
                                }
                            ]
                        }
                    ]
                }),
            );
        }
        _ => return Err(format!("unsupported provider: {provider}").into()),
    }
    write_json_pretty(config_path, &Value::Object(root))
}

/// Remove only the Artemis hook entries for one provider; returns true if anything was removed.
pub fn unwire_provider_hook(provider: &str, config_path: &Path) -> Result<bool> {
    if !config_path.exists() {
        return Ok(false);
    }
    let mut root = read_json_object(config_path)?;
    let changed = match provider {
        "claude" | "codex" => {
            let Some(hooks) = root.get_mut("hooks").and_then(Value::as_object_mut) else {
                return Ok(false);
            };
            let mut removed = false;
            for event in ["PermissionRequest", "UserPromptSubmit"] {
                if let Some(entries) = hooks.get_mut(event).and_then(Value::as_array_mut)
                    && prune_artemis_hook_entries(entries, provider)
                {
                    removed = true;
                }
            }
            removed
        }
        "agy" => root.remove(AGY_HOOK_KEY).is_some(),
        _ => return Err(format!("unsupported provider: {provider}").into()),
    };
    if changed {
        write_json_pretty(config_path, &Value::Object(root))?;
    }
    Ok(changed)
}

pub fn render_launchd_plist(binary: &Path, data_dir: &Path) -> String {
    let log_path = data_dir.join("daemon.log");
    let escaped_bin = xml_escape(&binary.to_string_lossy());
    let escaped_log = xml_escape(&log_path.to_string_lossy());
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>
<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">
<plist version=\"1.0\">
<dict>
  <key>Label</key>
  <string>{LAUNCHD_LABEL}</string>
  <key>ProgramArguments</key>
  <array>
    <string>{escaped_bin}</string>
    <string>daemon</string>
  </array>
  <key>RunAtLoad</key>
  <true/>
  <key>KeepAlive</key>
  <dict>
    <key>SuccessfulExit</key>
    <false/>
  </dict>
  <key>StandardOutPath</key>
  <string>{escaped_log}</string>
  <key>StandardErrorPath</key>
  <string>{escaped_log}</string>
</dict>
</plist>
"
    )
}

pub fn render_systemd_unit(binary: &Path) -> String {
    let escaped = systemd_quote(&binary.to_string_lossy());
    format!(
        "[Unit]
Description=Artemis Arma local approval service
After=default.target

[Service]
Type=simple
ExecStart={escaped} daemon
Restart=on-failure
RestartSec=2

[Install]
WantedBy=default.target
"
    )
}

fn validate_providers(providers: &[String]) -> Result<()> {
    for provider in providers {
        if !matches!(provider.as_str(), "claude" | "codex" | "agy") {
            return Err(format!("unsupported provider: {provider}").into());
        }
    }
    Ok(())
}

fn provider_config_path(paths: &UserPaths, provider: &str) -> Result<PathBuf> {
    match provider {
        "claude" => Ok(paths.claude_settings()),
        "codex" => Ok(paths.codex_hooks()),
        "agy" => Ok(paths.agy_hooks()),
        _ => Err(format!("unsupported provider: {provider}").into()),
    }
}

fn service_unit_path(paths: &UserPaths) -> PathBuf {
    if cfg!(target_os = "macos") {
        paths.launchd_plist()
    } else {
        paths.systemd_unit()
    }
}

fn write_service_unit(paths: &UserPaths, binary: &Path) -> Result<(PathBuf, String)> {
    let unit_path = service_unit_path(paths);
    if let Some(parent) = unit_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let body = if cfg!(target_os = "macos") {
        render_launchd_plist(binary, &paths.data_dir)
    } else {
        render_systemd_unit(binary)
    };
    fs::write(&unit_path, &body)?;
    Ok((unit_path, body))
}

fn activate_service(unit_path: &Path) -> Result<String> {
    if cfg!(target_os = "macos") {
        let uid = current_uid()?;
        let domain = format!("gui/{uid}");
        let _ = Command::new("launchctl")
            .args(["bootout", &domain])
            .arg(unit_path)
            .output();
        let output = Command::new("launchctl")
            .args(["bootstrap", &domain])
            .arg(unit_path)
            .output()?;
        if !output.status.success() {
            return Err(String::from_utf8_lossy(&output.stderr).trim().into());
        }
        Ok(format!("launchd service loaded ({LAUNCHD_LABEL})"))
    } else {
        let reload = Command::new("systemctl")
            .args(["--user", "daemon-reload"])
            .output()?;
        if !reload.status.success() {
            return Err(String::from_utf8_lossy(&reload.stderr).trim().into());
        }
        let enable = Command::new("systemctl")
            .args(["--user", "enable", "--now", "artemis-arma.service"])
            .output()?;
        if !enable.status.success() {
            return Err(String::from_utf8_lossy(&enable.stderr).trim().into());
        }
        Ok("systemd user service enabled and started (artemis-arma.service)".into())
    }
}

fn deactivate_service(unit_path: &Path) -> Result<()> {
    if cfg!(target_os = "macos") {
        let uid = current_uid()?;
        let domain = format!("gui/{uid}");
        let _ = Command::new("launchctl")
            .args(["bootout", &domain])
            .arg(unit_path)
            .output();
    } else {
        let _ = Command::new("systemctl")
            .args(["--user", "disable", "--now", "artemis-arma.service"])
            .output();
    }
    Ok(())
}

fn current_uid() -> Result<String> {
    let output = Command::new("id").arg("-u").output()?;
    if !output.status.success() {
        return Err("failed to determine current user ID".into());
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

fn ensure_private_dir(path: &Path) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    match DirBuilder::new().mode(0o700).create(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            fs::set_permissions(path, Permissions::from_mode(0o700))?;
            Ok(())
        }
        Err(error) => Err(error.into()),
    }
}

fn install_binary(source: &Path, target: &Path) -> Result<PathBuf> {
    let same_file = source
        .canonicalize()
        .ok()
        .zip(target.canonicalize().ok())
        .is_some_and(|(left, right)| left == right);
    if !same_file {
        let staged = target.with_extension("tmp");
        fs::copy(source, &staged)?;
        fs::set_permissions(&staged, Permissions::from_mode(0o755))?;
        fs::rename(&staged, target)?;
    }
    Ok(target.canonicalize()?)
}

fn install_claude_command(path: &Path) -> Result<bool> {
    if path.exists() {
        let existing = fs::read_to_string(path).unwrap_or_default();
        if !existing.contains("<!-- artemis-arma-managed -->") {
            return Ok(false);
        }
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, CLAUDE_ARTEMIS_CMD_BODY)?;
    Ok(true)
}

fn remove_claude_command(path: &Path) -> Result<bool> {
    if !path.exists() {
        return Ok(false);
    }
    let content = fs::read_to_string(path).unwrap_or_default();
    if content.contains("<!-- artemis-arma-managed -->") {
        fs::remove_file(path)?;
        return Ok(true);
    }
    Ok(false)
}

fn prune_artemis_hook_entries(entries: &mut Vec<Value>, provider: &str) -> bool {
    let mut changed = false;
    entries.retain_mut(|entry| {
        let Some(hooks) = entry.get_mut("hooks").and_then(Value::as_array_mut) else {
            return true;
        };
        let before = hooks.len();
        hooks.retain(|hook| {
            !hook
                .get("command")
                .and_then(Value::as_str)
                .is_some_and(|cmd| is_artemis_hook_command(cmd, provider))
        });
        if hooks.len() != before {
            changed = true;
        }
        !hooks.is_empty()
    });
    changed
}

fn is_artemis_hook_command(command: &str, provider: &str) -> bool {
    let trimmed = command.trim();
    for verb in ["hook", "hook-register"] {
        let suffix = format!(" {verb} {provider}");
        if let Some(prefix) = trimmed.strip_suffix(&suffix) {
            let unquoted = prefix
                .strip_prefix('\'')
                .and_then(|s| s.strip_suffix('\''))
                .unwrap_or(prefix);
            if unquoted == "artemis-arma" || unquoted.ends_with("/artemis-arma") {
                return true;
            }
        }
    }
    false
}

fn shell_quote(value: &str) -> String {
    if !value.is_empty()
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'.' | b'_' | b'-' | b':'))
    {
        return value.to_owned();
    }
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn xml_escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn systemd_quote(value: &str) -> String {
    let escaped = value.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{escaped}\"")
}

fn read_json_object(path: &Path) -> Result<Map<String, Value>> {
    if !path.exists() {
        return Ok(Map::new());
    }
    let text = fs::read_to_string(path)?;
    if text.trim().is_empty() {
        return Ok(Map::new());
    }
    let value: Value = serde_json::from_str(&text)?;
    value
        .as_object()
        .cloned()
        .ok_or_else(|| format!("{} must contain a JSON object", path.display()).into())
}

fn ensure_object<'a>(map: &'a mut Map<String, Value>, key: &str) -> Result<&'a mut Map<String, Value>> {
    if !map.contains_key(key) {
        map.insert(key.into(), Value::Object(Map::new()));
    }
    map.get_mut(key)
        .and_then(Value::as_object_mut)
        .ok_or_else(|| format!("expected JSON object at key {key}").into())
}

fn ensure_array<'a>(map: &'a mut Map<String, Value>, key: &str) -> Result<&'a mut Vec<Value>> {
    if !map.contains_key(key) {
        map.insert(key.into(), Value::Array(Vec::new()));
    }
    map.get_mut(key)
        .and_then(Value::as_array_mut)
        .ok_or_else(|| format!("expected JSON array at key {key}").into())
}

fn write_json_pretty(path: &Path, value: &Value) -> Result<()> {
    let mut text = serde_json::to_string_pretty(value)?;
    text.push('\n');
    let target = match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => fs::canonicalize(path)?,
        _ => path.to_path_buf(),
    };
    let staged = target.with_extension("json.tmp");
    fs::write(&staged, text)?;
    fs::rename(&staged, &target)?;
    Ok(())
}

fn read_manifest(path: &Path) -> Option<Value> {
    fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
}

fn fnv1a_hex(bytes: &[u8]) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}
