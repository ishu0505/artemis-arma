use crate::{
    Result,
    model::{Eligibility, Request, validate_label},
};
use serde_json::{Value, json};
use std::{fs::File, io::Read, path::PathBuf};

pub const MAX_HOOK_BYTES: usize = 256 * 1024;

#[derive(Debug)]
pub struct HookRequest {
    pub provider: String,
    pub provider_id: String,
    pub request: Request,
}

/// Normalized opt-in `/artemis [name]` registration trigger (never retains raw prompt text).
#[derive(Debug, Eq, PartialEq)]
pub struct RegisterTrigger {
    pub provider: String,
    pub provider_id: String,
    pub cwd: PathBuf,
    pub name: Option<String>,
}

/// Parse a `UserPromptSubmit` (`claude`/`codex`) or `PreInvocation` (`agy`) payload for `/artemis [name]`.
/// Returns `Ok(None)` when the prompt is not an opt-in trigger.
pub fn decode_register_trigger(provider: &str, input: &[u8]) -> Result<Option<RegisterTrigger>> {
    if input.len() > MAX_HOOK_BYTES {
        return Err("hook input too large".into());
    }
    let payload: Value = serde_json::from_slice(input)?;
    let (provider_id, prompt) = match provider {
        "codex" | "claude" => {
            if field(&payload, "hook_event_name")? != "UserPromptSubmit" {
                return Ok(None);
            }
            let prompt = payload
                .get("prompt")
                .and_then(Value::as_str)
                .unwrap_or("");
            (field(&payload, "session_id")?, prompt)
        }
        "agy" => {
            if field(&payload, "hookEventName")? != "PreInvocation" {
                return Ok(None);
            }
            let prompt = payload
                .get("userPrompt")
                .or_else(|| payload.get("prompt"))
                .and_then(Value::as_str)
                .unwrap_or("");
            (field(&payload, "conversationId")?, prompt)
        }
        _ => return Err("unknown provider".into()),
    };
    let Some(name) = parse_artemis_trigger(prompt) else {
        return Ok(None);
    };
    validate_label(provider_id)?;
    let cwd = PathBuf::from(field(&payload, "cwd")?);
    if !cwd.is_absolute() {
        return Err("cwd must be absolute".into());
    }
    Ok(Some(RegisterTrigger {
        provider: provider.into(),
        provider_id: provider_id.into(),
        cwd,
        name,
    }))
}

fn parse_artemis_trigger(prompt: &str) -> Option<Option<String>> {
    // Only inspect the first line so subsequent prompt lines/secrets can never leak into session names.
    let first_line = prompt.trim_start().lines().next().unwrap_or("").trim();
    let lower = first_line.to_ascii_lowercase();
    let rest = if lower == "/artemis" {
        ""
    } else if lower.starts_with("/artemis ") || lower.starts_with("/artemis\t") {
        first_line["/artemis".len()..].trim()
    } else if lower == "artemis:track" {
        ""
    } else if lower.starts_with("artemis:track ") || lower.starts_with("artemis:track\t") {
        first_line["artemis:track".len()..].trim()
    } else {
        return None;
    };
    if rest.is_empty() {
        return Some(None);
    }
    let mut clean = String::new();
    for ch in rest.chars() {
        if ch.is_control() || ch == '\t' {
            continue;
        }
        if clean.len() + ch.len_utf8() > 80 {
            break;
        }
        clean.push(ch);
    }
    let clean = clean.trim().to_owned();
    Some((!clean.is_empty()).then_some(clean))
}

/// Normalize a provider event without retaining the raw command, prompt or tool arguments.
pub fn decode_hook(provider: &str, input: &[u8]) -> Result<HookRequest> {
    if input.len() > MAX_HOOK_BYTES {
        return Err("hook input too large".into());
    }
    let payload: Value = serde_json::from_slice(input)?;
    let (provider_id, tool, command, request_id) = match provider {
        "codex" | "claude" => {
            if field(&payload, "hook_event_name")? != "PermissionRequest" {
                return Err("unsupported hook event".into());
            }
            let invocation_id = payload.get("tool_use_id").and_then(Value::as_str);
            (
                field(&payload, "session_id")?,
                field(&payload, "tool_name")?,
                payload
                    .get("tool_input")
                    .and_then(|input| input.get("command"))
                    .and_then(Value::as_str),
                invocation_id
                    .map(str::to_owned)
                    .map_or_else(random_request_id, Ok)?,
            )
        }
        "agy" => {
            if field(&payload, "hookEventName")? != "PreToolUse" {
                return Err("unsupported hook event".into());
            }
            let call = payload.get("toolCall").ok_or("missing tool call")?;
            (
                field(&payload, "conversationId")?,
                field(call, "name")?,
                call.get("args")
                    .and_then(|input| input.get("CommandLine"))
                    .and_then(Value::as_str),
                field(call, "id")?.to_owned(),
            )
        }
        _ => return Err("unknown provider".into()),
    };
    validate_label(provider_id)?;
    validate_label(tool)?;
    validate_label(&request_id)?;
    let cwd = PathBuf::from(field(&payload, "cwd")?);
    let (category, command_type, operation, eligibility) = classify(tool, command);
    let request = Request {
        id: request_id,
        tool: tool.into(),
        category: category.into(),
        command_type,
        operation,
        cwd,
        eligibility,
    };
    request.validate()?;
    Ok(HookRequest {
        provider: provider.into(),
        provider_id: provider_id.into(),
        request,
    })
}

fn field<'a>(value: &'a Value, key: &str) -> Result<&'a str> {
    value
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("missing hook field {key}").into())
}

fn random_request_id() -> Result<String> {
    let mut bytes = [0u8; 16];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    let id: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    Ok(format!("req-{id}"))
}

fn classify(
    tool: &str,
    command: Option<&str>,
) -> (&'static str, Option<String>, Option<String>, Eligibility) {
    if matches!(tool, "Bash" | "run_command") {
        let (command, operation, eligibility) = classify_shell(command);
        return ("shell", command, operation, eligibility);
    }
    let category = match tool {
        "Read" | "read_file" | "view_file" => "file-read",
        "Edit" | "Write" | "apply_patch" | "write_file" | "replace_file_content" => "file-write",
        "WebFetch" | "read_url" | "web_search" => "network",
        _ if tool.starts_with("mcp__") => "mcp",
        _ => "other",
    };
    let eligibility = if matches!(tool, "AskUserQuestion" | "ExitPlanMode" | "ask_user") {
        Eligibility::Ineligible
    } else {
        Eligibility::Uncertain
    };
    (category, None, None, eligibility)
}

fn classify_shell(command: Option<&str>) -> (Option<String>, Option<String>, Eligibility) {
    let Some(command) = command else {
        return (None, None, Eligibility::Uncertain);
    };
    if command.len() > 16_384
        || command.chars().any(|ch| {
            ch.is_control()
                || matches!(
                    ch,
                    '&' | '|'
                        | ';'
                        | '<'
                        | '>'
                        | '('
                        | ')'
                        | '$'
                        | '`'
                        | '\\'
                        | '\''
                        | '"'
                        | '*'
                        | '?'
                        | '['
                        | ']'
                        | '{'
                        | '}'
                        | '~'
                )
        })
    {
        return (None, None, Eligibility::Uncertain);
    }
    let mut words = command.split_ascii_whitespace();
    let Some(executable) = words.next() else {
        return (None, None, Eligibility::Uncertain);
    };
    let rest_words: Vec<&str> = words.collect();
    let subcommand = rest_words.first().copied();
    let operations: &[&str] = match executable {
        "git" => &[
            "status",
            "diff",
            "log",
            "show",
            "branch",
            "fetch",
            "pull",
            "push",
            "add",
            "commit",
            "switch",
            "checkout",
            "merge",
            "rebase",
            "reset",
            "restore",
            "rev-parse",
            "remote",
            "tag",
            "--version",
            "--help",
        ],
        "cargo" => &[
            "check",
            "test",
            "build",
            "fmt",
            "clippy",
            "run",
            "fetch",
            "--version",
            "--help",
        ],
        "npm" => &[
            "test",
            "run",
            "install",
            "ci",
            "build",
            "exec",
            "--version",
            "--help",
        ],
        "pip" | "uv" => &["install", "list", "show", "run", "--version", "--help"],
        "printf" | "echo" | "pwd" | "ls" | "cat" | "head" | "tail" | "rg" | "grep" | "touch"
        | "mkdir" | "cp" | "mv" | "rm" | "wc" | "stat" | "sort" | "uniq" | "date" => &[],
        "python" | "python3" | "node" | "ruby" | "perl" | "bash" | "sh" | "zsh" | "env"
        | "sudo" | "xargs" | "find" => {
            return (Some(executable.into()), None, Eligibility::Uncertain);
        }
        _ => return (None, None, Eligibility::Uncertain),
    };
    let operation = if operations.is_empty() {
        executable.to_owned()
    } else if let Some(subcommand) = subcommand.filter(|word| operations.contains(word)) {
        format!("{executable}:{}", subcommand.trim_start_matches('-'))
    } else {
        return (Some(executable.into()), None, Eligibility::Uncertain);
    };
    let has_unsafe_arg = rest_words.iter().any(|arg| is_unsafe_shell_arg(arg));
    // Only conservative read-only operations without command-execution or out-of-scope flags are eligible.
    let safe_operation = matches!(
        operation.as_str(),
        "git:status"
            | "git:diff"
            | "git:log"
            | "git:show"
            | "git:branch"
            | "git:rev-parse"
            | "git:remote"
            | "git:tag"
            | "git:version"
            | "git:help"
            | "printf"
            | "echo"
            | "pwd"
            | "ls"
            | "cat"
            | "head"
            | "tail"
            | "rg"
            | "grep"
            | "wc"
            | "stat"
            | "sort"
            | "uniq"
            | "date"
    );
    let eligibility = if safe_operation && !has_unsafe_arg {
        Eligibility::Eligible
    } else {
        Eligibility::Uncertain
    };
    (Some(executable.into()), Some(operation), eligibility)
}

fn is_unsafe_shell_arg(arg: &str) -> bool {
    if arg.starts_with('/') || arg == ".." || arg.contains("/../") || arg.starts_with("../") || arg.ends_with("/..") {
        return true;
    }
    matches!(
        arg,
        "-c" | "-C" | "-x" | "-o" | "--exec" | "--upload-pack" | "--receive-pack" | "--pre"
            | "--ext-diff" | "--output" | "--config" | "--git-dir" | "--work-tree"
    ) || arg.starts_with("--exec=")
        || arg.starts_with("--upload-pack=")
        || arg.starts_with("--receive-pack=")
        || arg.starts_with("--pre=")
        || arg.starts_with("--output=")
        || arg.starts_with("--config=")
        || arg.starts_with("--git-dir=")
        || arg.starts_with("--work-tree=")
        || arg.starts_with("-c")
        || arg.starts_with("-C")
}

/// Emit only the documented one-request approval shape or the native fallback.
pub fn provider_response(provider: &str, approved: bool) -> Value {
    if !approved {
        return json!({});
    }
    match provider {
        "codex" | "claude" => json!({
            "hookSpecificOutput": {
                "hookEventName": "PermissionRequest",
                "decision": { "behavior": "allow" }
            }
        }),
        "agy" => json!({"decision": "auto_approve"}),
        _ => json!({}),
    }
}
