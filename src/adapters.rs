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
    let subcommand = words.next();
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
    // Build scripts, package hooks, and command wrappers can invoke other operations.
    let eligibility = if matches!(executable, "cargo" | "npm" | "pip" | "uv") {
        Eligibility::Uncertain
    } else {
        Eligibility::Eligible
    };
    (Some(executable.into()), Some(operation), eligibility)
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
