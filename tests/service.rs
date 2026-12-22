use artemis_arma::{
    Result,
    model::{Effect, Eligibility, Mode, Moment, ProviderOutcome, Request, Rule, SessionKey},
    service::{Service, Submission},
};
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

fn time() -> Moment {
    Moment {
        monotonic: Instant::now(),
        wall_ms: 1_800_000_000_000,
    }
}

fn later(now: Moment, ms: u64) -> Moment {
    Moment {
        monotonic: now.monotonic + Duration::from_millis(ms),
        wall_ms: now.wall_ms + ms as i64,
    }
}

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .canonicalize()
        .unwrap()
}

fn register(service: &mut Service, provider: &str, id: &str, now: Moment) -> i64 {
    service
        .register(&SessionKey::new(provider, id, root()).unwrap(), now)
        .unwrap()
}

fn request(id: &str, operation: &str) -> Request {
    Request {
        id: id.into(),
        tool: "Bash".into(),
        category: "shell".into(),
        command_type: Some("git".into()),
        operation: Some(operation.into()),
        cwd: root(),
        eligibility: Eligibility::Eligible,
    }
}

fn rule(scope: i64, field: &str, value: &str, effect: Effect) -> Rule {
    Rule {
        scope,
        field: field.into(),
        value: value.into(),
        effect,
    }
}

#[test]
fn mode_timing_and_duplicate_requests() -> Result<()> {
    let now = time();
    let mut service = Service::open(Path::new(":memory:"), now)?;
    let id = register(&mut service, "codex", "one", now);
    assert_eq!(
        service.submit(id, request("native", "git:status"), now)?,
        Submission::Fallback("native-mode".into())
    );
    service.set_mode(id, Mode::All, 500, now)?;
    assert_eq!(
        service.submit(id, request("one", "git:status"), now)?,
        Submission::Pending
    );
    assert_eq!(
        service.submit(id, request("one", "git:status"), now)?,
        Submission::Duplicate
    );
    assert!(service.advance(later(now, 499))?.is_empty());
    assert_eq!(service.pending_status(later(now, 499))[0].remaining_ms, 1);
    let results = service.advance(later(now, 500))?;
    assert_eq!(results.len(), 1);
    assert!(results[0].approved);
    assert!(service.advance(later(now, 501))?.is_empty());
    assert_eq!(
        service.submit(id, request("one", "git:status"), later(now, 501))?,
        Submission::Duplicate
    );
    let history = service.history(later(now, 501))?;
    assert_eq!(history.len(), 2);
    let approval = history.iter().find(|row| row.request_id == "one").unwrap();
    assert_eq!(approval.latency_ms, Some(500));
    assert_eq!(approval.outcome, "automatic");
    assert_eq!(approval.frequency, 2);
    Ok(())
}

#[test]
fn global_rule_override_and_blacklist_precedence() -> Result<()> {
    let now = time();
    let mut service = Service::open(Path::new(":memory:"), now)?;
    let a = register(&mut service, "claude", "a", now);
    let b = register(&mut service, "claude", "b", now);
    service.set_rule(rule(0, "operation", "git:status", Effect::Allow), now)?;
    service.set_rule(rule(0, "operation", "git:push", Effect::Block), now)?;
    service.set_mode(a, Mode::Whitelist, 5, now)?;
    service.set_mode(b, Mode::All, 5, now)?;
    assert_eq!(
        service.submit(a, request("yes", "git:status"), now)?,
        Submission::Pending
    );
    assert_eq!(
        service.submit(a, request("miss", "git:fetch"), now)?,
        Submission::Fallback("no-whitelist-match".into())
    );
    assert!(
        matches!(service.submit(b, request("blocked","git:push"), now)?, Submission::Fallback(reason) if reason.starts_with("blacklist"))
    );
    service.set_rule(rule(b, "operation", "git:push", Effect::Allow), now)?;
    assert_eq!(
        service.submit(b, request("override", "git:push"), now)?,
        Submission::Pending
    );
    assert!(
        matches!(service.submit(a, request("stillblocked","git:push"), now)?, Submission::Fallback(reason) if reason.starts_with("blacklist"))
    );
    let results = service.advance(later(now, 5))?;
    assert_eq!(results.len(), 2);
    assert!(results.iter().all(|result| result.approved));
    service.set_rule(rule(0, "category", "shell", Effect::Block), later(now, 6))?;
    assert!(
        matches!(service.submit(b, request("blockedagain","git:push"), later(now, 6))?, Submission::Fallback(reason) if reason.starts_with("blacklist"))
    );
    service.set_rule(
        rule(b, "category", "shell", Effect::Suppress),
        later(now, 7),
    )?;
    assert_eq!(
        service.submit(b, request("suppressed", "git:push"), later(now, 7))?,
        Submission::Pending
    );
    Ok(())
}

#[test]
fn cancellation_off_and_rule_changes_are_isolated() -> Result<()> {
    let now = time();
    let mut service = Service::open(Path::new(":memory:"), now)?;
    let a = register(&mut service, "agy", "a", now);
    let b = register(&mut service, "agy", "b", now);
    service.set_mode(a, Mode::All, 500, now)?;
    service.set_mode(b, Mode::All, 500, now)?;
    service.submit(a, request("same", "git:status"), now)?;
    service.submit(b, request("same", "git:status"), now)?;
    service.cancel(a, "same", later(now, 100))?;
    let results = service.advance(later(now, 500))?;
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].session_id, b);
    assert!(results[0].approved);
    service.submit(a, request("off", "git:status"), later(now, 501))?;
    service.submit(b, request("rule", "git:status"), later(now, 501))?;
    let cancelled = service.set_mode(a, Mode::Native, 500, later(now, 600))?;
    assert_eq!(cancelled.len(), 1);
    assert!(!cancelled[0].approved);
    let cancelled =
        service.set_rule(rule(b, "category", "shell", Effect::Block), later(now, 700))?;
    assert_eq!(cancelled.len(), 1);
    assert!(service.advance(later(now, 2000))?.is_empty());
    service.set_mode(a, Mode::All, 500, later(now, 2001))?;
    service.submit(a, request("emergency", "git:status"), later(now, 2001))?;
    assert_eq!(service.off_all(later(now, 2010))?.len(), 1);
    assert!(
        service
            .status(later(now, 2010))?
            .iter()
            .all(|row| row.active_mode == Mode::Native)
    );
    Ok(())
}

#[test]
fn uncertainty_scope_and_stale_sessions_fall_back() -> Result<()> {
    let now = time();
    let mut service = Service::open(Path::new(":memory:"), now)?;
    let a = register(&mut service, "codex", "a", now);
    // In Whitelist mode, uncertain eligibility, incomplete shell classification, and out-of-scope cwd fall back.
    service.set_rule(rule(0, "operation", "git:status", Effect::Allow), now)?;
    service.set_mode(a, Mode::Whitelist, 500, now)?;
    let mut uncertain = request("uncertain", "git:status");
    uncertain.eligibility = Eligibility::Uncertain;
    assert!(matches!(
        service.submit(a, uncertain, now)?,
        Submission::Fallback(_)
    ));
    let mut incomplete = request("incomplete", "git:status");
    incomplete.operation = None;
    assert!(matches!(
        service.submit(a, incomplete, now)?,
        Submission::Fallback(_)
    ));
    let mut outside = request("outside", "git:status");
    outside.cwd = root().parent().unwrap().to_owned();
    assert!(matches!(
        service.submit(a, outside, now)?,
        Submission::Fallback(_)
    ));

    // In All mode, non-blacklisted uncertain/out-of-scope requests are approved,
    // but Eligibility::Ineligible (human-input gates) and active shell blacklists still fall back.
    service.set_mode(a, Mode::All, 500, now)?;
    let mut all_uncertain = request("all-uncertain", "git:status");
    all_uncertain.eligibility = Eligibility::Uncertain;
    all_uncertain.operation = None;
    all_uncertain.cwd = root().parent().unwrap().to_owned();
    assert_eq!(service.submit(a, all_uncertain, now)?, Submission::Pending);
    let approved = service.advance(later(now, 500))?;
    assert_eq!(approved.len(), 1);
    assert!(approved[0].approved);

    let mut ineligible = request("all-ineligible", "git:status");
    ineligible.tool = "AskUserQuestion".into();
    ineligible.category = "other".into();
    ineligible.command_type = None;
    ineligible.operation = None;
    ineligible.eligibility = Eligibility::Ineligible;
    assert_eq!(
        service.submit(a, ineligible, later(now, 500))?,
        Submission::Fallback("ineligible-tool".into())
    );

    service.set_rule(rule(0, "operation", "git:push", Effect::Block), later(now, 500))?;
    let mut unclassified_with_block = request("all-unclassified-block", "git:status");
    unclassified_with_block.command_type = None;
    unclassified_with_block.operation = None;
    unclassified_with_block.eligibility = Eligibility::Uncertain;
    assert_eq!(
        service.submit(a, unclassified_with_block, later(now, 500))?,
        Submission::Fallback("unclassified-shell-with-active-blacklist".into())
    );
    service.remove_rule(0, "operation", "git:push", later(now, 500))?;

    // Stale sessions still expire pending requests and reject mode changes.
    let stale_base = later(now, 500);
    service.submit(a, request("pending", "git:status"), stale_base)?;
    let results = service.advance(later(stale_base, 30 * 60 * 1000))?;
    assert_eq!(results.len(), 1);
    assert!(!results[0].approved);
    let stale = later(stale_base, 30 * 60 * 1000);
    assert!(service.set_mode(a, Mode::All, 500, stale).is_err());
    assert_eq!(register(&mut service, "codex", "a", stale), a);
    assert_eq!(
        service.submit(a, request("again", "git:status"), stale)?,
        Submission::Fallback("native-mode".into())
    );
    Ok(())
}

#[test]
fn restart_and_ten_day_retention_persist_settings() -> Result<()> {
    let now = time();
    let directory = root()
        .join("runtime")
        .join(format!("service-test-{}", std::process::id()));
    std::fs::create_dir_all(&directory)?;
    let path = directory.join("restart.sqlite");
    let mut service = Service::open(&path, now)?;
    assert!(Service::open(&path, now).is_err());
    let id = register(&mut service, "codex", "persist", now);
    service.rename(id, "Personal session")?;
    service.metadata(id, "terminal", Some("terminal-2"))?;
    service.metadata(id, "branch", Some("main"))?;
    service.metadata(id, "activity", Some("Fixture checks"))?;
    service.set_rule(rule(0, "operation", "git:status", Effect::Allow), now)?;
    service.set_mode(id, Mode::Whitelist, 500, now)?;
    service.submit(id, request("pending", "git:status"), now)?;
    drop(service);

    let mut service = Service::open(&path, later(now, 1000))?;
    let status = service.status(later(now, 1000))?;
    assert_eq!(status[0].session.name, "Personal session");
    assert_eq!(status[0].session.terminal.as_deref(), Some("terminal-2"));
    assert_eq!(status[0].session.branch.as_deref(), Some("main"));
    assert_eq!(
        status[0].session.activity.as_deref(),
        Some("Fixture checks")
    );
    assert_eq!(status[0].session.saved_mode, Mode::Whitelist);
    assert_eq!(status[0].active_mode, Mode::Native);
    assert!(!status[0].live);
    assert_eq!(status[0].pending, 0);
    assert_eq!(
        service.history(later(now, 1000))?[0].reason,
        "service-restart"
    );
    assert_eq!(
        register(&mut service, "codex", "persist", later(now, 1000)),
        id
    );
    assert!(service.advance(later(now, 1000))?.is_empty());
    assert_eq!(service.rules(id)?.len(), 1);
    let ten_days = 10 * 24 * 60 * 60 * 1000;
    assert_eq!(service.history(later(now, ten_days - 1))?.len(), 1);
    assert!(service.history(later(now, ten_days))?.is_empty());
    assert_eq!(service.status(later(now, ten_days))?.len(), 1);
    drop(service);
    std::fs::remove_dir_all(directory)?;
    Ok(())
}

#[test]
fn observed_provider_results_and_worktree_identity() -> Result<()> {
    let now = time();
    let mut service = Service::open(Path::new(":memory:"), now)?;
    let a = register(&mut service, "codex", "same", now);
    let b = service.register(&SessionKey::new("codex", "same", root().join("src"))?, now)?;
    assert_ne!(a, b);
    service.set_mode(a, Mode::All, 5, now)?;
    service.submit(a, request("auto", "git:status"), now)?;
    service.submit(b, request("native", "git:status"), now)?;
    assert!(
        service
            .observe_provider_result(a, "auto", ProviderOutcome::Denied, None, now)
            .is_err()
    );
    assert!(
        service
            .history(now)?
            .iter()
            .all(|row| row.provider_outcome.is_none())
    );
    service.advance(later(now, 5))?;
    service.observe_provider_result(
        a,
        "auto",
        ProviderOutcome::Denied,
        Some(10),
        later(now, 10),
    )?;
    service.observe_provider_result(
        b,
        "native",
        ProviderOutcome::Manual,
        Some(100),
        later(now, 100),
    )?;
    service.observe_provider_result(
        b,
        "native",
        ProviderOutcome::Manual,
        Some(100),
        later(now, 101),
    )?;
    assert!(
        service
            .observe_provider_result(b, "native", ProviderOutcome::Denied, None, later(now, 102))
            .is_err()
    );
    let history = service.history(later(now, 103))?;
    assert_eq!(history.len(), 2);
    assert!(
        history
            .iter()
            .any(|row| row.outcome == "automatic"
                && row.provider_outcome.as_deref() == Some("denied"))
    );
    assert!(
        history.iter().any(|row| row.outcome == "native_fallback"
            && row.provider_outcome.as_deref() == Some("manual"))
    );
    Ok(())
}
