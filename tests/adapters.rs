use artemis_arma::{
    Result,
    adapters::{decode_hook, provider_response},
    model::Eligibility,
};
use serde_json::{Value, json};

fn event(provider: &str, command: &str) -> Value {
    let cwd = env!("CARGO_MANIFEST_DIR");
    match provider {
        "agy" => json!({
            "hookEventName": "PreToolUse",
            "conversationId": "agy-session",
            "cwd": cwd,
            "toolCall": {"id": "agy-tool-1", "name": "run_command", "args": {"CommandLine": command}},
            "lastUserInput": "private prompt",
        }),
        _ => json!({
            "hook_event_name": "PermissionRequest",
            "session_id": format!("{provider}-session"),
            "cwd": cwd,
            "tool_name": "Bash",
            "tool_input": {"command": command, "description": "private description"},
        }),
    }
}

#[test]
fn all_three_permission_shapes_decode_and_encode() -> Result<()> {
    for provider in ["codex", "claude", "agy"] {
        let decoded = decode_hook(
            provider,
            &serde_json::to_vec(&event(provider, "git status --short"))?,
        )?;
        assert_eq!(decoded.provider, provider);
        assert_eq!(decoded.provider_id, format!("{provider}-session"));
        assert_eq!(decoded.request.category, "shell");
        assert_eq!(decoded.request.command_type.as_deref(), Some("git"));
        assert_eq!(decoded.request.operation.as_deref(), Some("git:status"));
        assert_eq!(decoded.request.eligibility, Eligibility::Eligible);
        let approved = provider_response(provider, true);
        if provider == "agy" {
            assert_eq!(approved, json!({"decision":"auto_approve"}));
            assert_eq!(decoded.request.id, "agy-tool-1");
        } else {
            assert_eq!(
                approved,
                json!({"hookSpecificOutput":{"hookEventName":"PermissionRequest","decision":{"behavior":"allow"}}})
            );
            assert!(decoded.request.id.starts_with("req-"));
        }
        assert_eq!(provider_response(provider, false), json!({}));
    }
    Ok(())
}

#[test]
fn command_arguments_are_not_retained_and_ambiguous_calls_fall_back() -> Result<()> {
    let decoded = decode_hook(
        "claude",
        &serde_json::to_vec(&event("claude", "git push private-token"))?,
    )?;
    assert_eq!(decoded.request.operation.as_deref(), Some("git:push"));
    assert!(!format!("{decoded:?}").contains("private-token"));
    assert!(!format!("{decoded:?}").contains("private description"));
    for command in [
        "git status && git push",
        "git status > output",
        "git status $(git push)",
        "PATH=bad git status",
        "git -c alias.test=push test",
        "python3 -c print",
        "npm run test",
        "/tmp/git status",
        "unknown-executable action",
        "git rebase --exec=sh HEAD",
        "git fetch --upload-pack=sh origin",
        "rg --pre=sh secret /etc/hosts",
        "rm -rf /",
        "git push --force origin main",
        "cat /etc/passwd",
        "ls ../outside",
    ] {
        let decoded = decode_hook("codex", &serde_json::to_vec(&event("codex", command))?)?;
        assert_eq!(
            decoded.request.eligibility,
            Eligibility::Uncertain,
            "{command}"
        );
    }
    Ok(())
}

#[test]
fn only_documented_event_and_supported_tool_categories_are_eligible() -> Result<()> {
    let mut wrong = event("claude", "git status");
    wrong["hook_event_name"] = json!("PreToolUse");
    assert!(decode_hook("claude", &serde_json::to_vec(&wrong)?).is_err());
    assert!(decode_hook("agy", b"malformed JSON").is_err());
    let mut human = event("claude", "git status");
    human["tool_name"] = json!("AskUserQuestion");
    let decoded = decode_hook("claude", &serde_json::to_vec(&human)?)?;
    assert_eq!(decoded.request.eligibility, Eligibility::Ineligible);
    let mut edit = event("codex", "patch body");
    edit["tool_name"] = json!("apply_patch");
    let decoded = decode_hook("codex", &serde_json::to_vec(&edit)?)?;
    assert_eq!(decoded.request.category, "file-write");
    assert_eq!(decoded.request.eligibility, Eligibility::Uncertain);
    Ok(())
}
