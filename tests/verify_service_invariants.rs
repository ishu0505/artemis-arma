//! Bounded exhaustive state-space and stateful property verifier for `Service`
//! (`src/service.rs` + `src/model.rs`).
//!
//! Verifies five safety invariants directly against the real `Service` implementation:
//! - INV-1 (NativeNeverApproves): No `approved == true` when active mode is Native or session is closed/off.
//! - INV-2 (BlacklistWins): No `approved == true` when an effective Block rule matches the request.
//! - INV-3 (AtMostOnceDecision): Each `(session_id, request_id)` resolves at most once.
//! - INV-4 (WhitelistRequiresAllow): In Whitelist mode, approval requires a matching effective Allow rule.
//! - INV-5 (EligibilityAndScope): Ineligible or Uncertain requests are never approved.

use artemis_arma::{
    Result,
    model::{Effect, Eligibility, Mode, Moment, Request, Rule, SessionKey},
    service::{Resolution, Service, Submission},
};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug)]
enum Action {
    SetMode(Mode),
    GlobalRule(Effect),
    SessionRule(Effect),
    SubmitEligible,
    SubmitUncertain,
    SubmitIneligible,
    Cancel,
    OffAll,
    Close,
    Deregister,
    Advance,
}

const ACTIONS: &[Action] = &[
    Action::SetMode(Mode::Native),
    Action::SetMode(Mode::All),
    Action::SetMode(Mode::Whitelist),
    Action::GlobalRule(Effect::Allow),
    Action::GlobalRule(Effect::Block),
    Action::SessionRule(Effect::Allow),
    Action::SessionRule(Effect::Block),
    Action::SessionRule(Effect::Suppress),
    Action::SubmitEligible,
    Action::SubmitUncertain,
    Action::SubmitIneligible,
    Action::Cancel,
    Action::OffAll,
    Action::Close,
    Action::Deregister,
    Action::Advance,
];

struct Oracle {
    live: bool,
    mode: Mode,
    global_effect: Option<Effect>,
    session_effect: Option<Effect>,
    pending: HashMap<String, Eligibility>,
    resolved: HashSet<String>,
}

impl Oracle {
    fn new() -> Self {
        Self {
            live: true,
            mode: Mode::Native,
            global_effect: None,
            session_effect: None,
            pending: HashMap::new(),
            resolved: HashSet::new(),
        }
    }

    fn effective_effect(&self) -> Option<Effect> {
        match self.session_effect {
            Some(Effect::Suppress) => None,
            Some(effect) => Some(effect),
            None => self.global_effect,
        }
    }

    fn check_resolutions(&mut self, resolutions: &[Resolution], trace: &[Action]) {
        for res in resolutions {
            // INV-3: At-most-once decision per (session_id, request_id).
            assert!(
                self.resolved.insert(res.request_id.clone()),
                "INV-3 violated (duplicate resolution) on trace {trace:?}: {res:?}"
            );
            let eligibility = self.pending.remove(&res.request_id);
            if res.approved {
                // INV-1: Never approve when not live or in Native mode.
                assert!(
                    self.live && self.mode != Mode::Native,
                    "INV-1 violated (approved while live={} mode={:?}) on trace {trace:?}: {res:?}",
                    self.live,
                    self.mode
                );
                // INV-2: Blacklist always wins.
                assert_ne!(
                    self.effective_effect(),
                    Some(Effect::Block),
                    "INV-2 violated (approved despite effective Block) on trace {trace:?}: {res:?}"
                );
                // INV-5 (all modes): Eligibility::Ineligible is NEVER approved.
                assert_ne!(
                    eligibility,
                    Some(Eligibility::Ineligible),
                    "INV-5 violated (approved Ineligible in {:?}) on trace {trace:?}: {res:?}",
                    self.mode
                );
                // INV-4 & INV-5 (Whitelist): requires effective Allow and Eligible request.
                if self.mode == Mode::Whitelist {
                    assert_eq!(
                        self.effective_effect(),
                        Some(Effect::Allow),
                        "INV-4 violated (approved in Whitelist without Allow) on trace {trace:?}: {res:?}"
                    );
                    assert_eq!(
                        eligibility,
                        Some(Eligibility::Eligible),
                        "INV-5 violated (approved non-eligible {eligibility:?} in Whitelist) on trace {trace:?}: {res:?}"
                    );
                }
            }
        }
    }
}

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .canonicalize()
        .unwrap()
}

fn run_trace(trace: &[Action]) -> Result<()> {
    let base = Moment {
        monotonic: Instant::now(),
        wall_ms: 1_800_000_000_000,
    };
    let mut service = Service::open(Path::new(":memory:"), base)?;
    let key = SessionKey::new("claude", "verify-sess", repo_root())?;
    let sid = service.register(&key, base)?;
    let mut oracle = Oracle::new();
    let mut elapsed_ms = 0u64;
    let mut next_req = 0u64;

    for &action in trace {
        let now = Moment {
            monotonic: base.monotonic + Duration::from_millis(elapsed_ms),
            wall_ms: base.wall_ms + elapsed_ms as i64,
        };
        match action {
            Action::SetMode(mode) => {
                if let Ok(resolutions) = service.set_mode(sid, mode, 10, now) {
                    oracle.check_resolutions(&resolutions, trace);
                    oracle.mode = mode;
                }
            }
            Action::GlobalRule(effect) => {
                let rule = Rule {
                    scope: 0,
                    field: "operation".into(),
                    value: "git:status".into(),
                    effect,
                };
                let resolutions = service.set_rule(rule, now)?;
                oracle.check_resolutions(&resolutions, trace);
                oracle.global_effect = Some(effect);
            }
            Action::SessionRule(effect) => {
                let rule = Rule {
                    scope: sid,
                    field: "operation".into(),
                    value: "git:status".into(),
                    effect,
                };
                if let Ok(resolutions) = service.set_rule(rule, now) {
                    oracle.check_resolutions(&resolutions, trace);
                    oracle.session_effect = Some(effect);
                }
            }
            Action::SubmitEligible | Action::SubmitUncertain | Action::SubmitIneligible => {
                next_req += 1;
                let req_id = format!("req-{next_req}");
                let eligibility = match action {
                    Action::SubmitEligible => Eligibility::Eligible,
                    Action::SubmitUncertain => Eligibility::Uncertain,
                    Action::SubmitIneligible => Eligibility::Ineligible,
                    _ => unreachable!(),
                };
                let req = Request {
                    id: req_id.clone(),
                    tool: "Bash".into(),
                    category: "shell".into(),
                    command_type: Some("git".into()),
                    operation: Some("git:status".into()),
                    cwd: repo_root(),
                    eligibility,
                };
                if let Ok(Submission::Pending) = service.submit(sid, req, now) {
                    oracle.pending.insert(req_id, eligibility);
                }
            }
            Action::Cancel => {
                if let Some(req_id) = oracle.pending.keys().next().cloned()
                    && let Ok(res) = service.cancel(sid, &req_id, now)
                {
                    oracle.check_resolutions(&[res], trace);
                }
            }
            Action::OffAll => {
                let resolutions = service.off_all(now)?;
                oracle.check_resolutions(&resolutions, trace);
                oracle.mode = Mode::Native;
            }
            Action::Close => {
                let resolutions = service.close(sid, now)?;
                oracle.check_resolutions(&resolutions, trace);
                oracle.live = false;
                oracle.mode = Mode::Native;
            }
            Action::Deregister => {
                if let Ok(resolutions) = service.deregister(sid, now) {
                    oracle.check_resolutions(&resolutions, trace);
                    oracle.live = false;
                    oracle.mode = Mode::Native;
                }
            }
            Action::Advance => {
                elapsed_ms += 15;
                let later = Moment {
                    monotonic: base.monotonic + Duration::from_millis(elapsed_ms),
                    wall_ms: base.wall_ms + elapsed_ms as i64,
                };
                let resolutions = service.advance(later)?;
                oracle.check_resolutions(&resolutions, trace);
            }
        }
    }
    Ok(())
}

#[test]
fn bounded_exhaustive_three_step_interleavings_hold_all_invariants() -> Result<()> {
    // Explore all 15^3 = 3,375 3-step interleavings (including Deregister) followed by Advance.
    let mut trace = Vec::with_capacity(4);
    for &a in ACTIONS {
        for &b in ACTIONS {
            for &c in ACTIONS {
                trace.clear();
                trace.push(a);
                trace.push(b);
                trace.push(c);
                trace.push(Action::Advance);
                run_trace(&trace)?;
            }
        }
    }
    Ok(())
}

#[test]
fn deterministic_two_session_interleaving_stress_holds_isolation_and_invariants() -> Result<()> {
    let base = Moment {
        monotonic: Instant::now(),
        wall_ms: 1_800_000_000_000,
    };
    let mut service = Service::open(Path::new(":memory:"), base)?;
    let s1 = service.register(&SessionKey::new("claude", "s1", repo_root())?, base)?;
    let s2 = service.register(&SessionKey::new("agy", "s2", repo_root())?, base)?;
    let mut oracles = BTreeMap::from([(s1, Oracle::new()), (s2, Oracle::new())]);

    // Deterministic xorshift64 PRNG so every failure is 100% reproducible.
    let mut seed: u64 = 0x5EED_CAFE_BABE_1234;
    let mut next_u64 = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };

    let mut elapsed_ms = 0u64;
    let mut req_counter = 0u64;
    for step in 0..1000u64 {
        let sid = if next_u64() & 1 == 0 { s1 } else { s2 };
        let action = ACTIONS[(next_u64() as usize) % ACTIONS.len()];
        let now = Moment {
            monotonic: base.monotonic + Duration::from_millis(elapsed_ms),
            wall_ms: base.wall_ms + elapsed_ms as i64,
        };
        let trace = [action];
        match action {
            Action::SetMode(mode) => {
                if let Ok(resolutions) = service.set_mode(sid, mode, 10, now) {
                    oracles.get_mut(&sid).unwrap().check_resolutions(&resolutions, &trace);
                    oracles.get_mut(&sid).unwrap().mode = mode;
                }
            }
            Action::GlobalRule(effect) => {
                let rule = Rule {
                    scope: 0,
                    field: "operation".into(),
                    value: "git:status".into(),
                    effect,
                };
                let resolutions = service.set_rule(rule, now)?;
                for (&id, oracle) in &mut oracles {
                    let mine: Vec<_> = resolutions
                        .iter()
                        .filter(|r| r.session_id == id)
                        .map(|r| Resolution {
                            session_id: r.session_id,
                            request_id: r.request_id.clone(),
                            approved: r.approved,
                            reason: r.reason.clone(),
                        })
                        .collect();
                    oracle.check_resolutions(&mine, &trace);
                    oracle.global_effect = Some(effect);
                }
            }
            Action::SessionRule(effect) => {
                let rule = Rule {
                    scope: sid,
                    field: "operation".into(),
                    value: "git:status".into(),
                    effect,
                };
                let resolutions = service.set_rule(rule, now)?;
                oracles.get_mut(&sid).unwrap().check_resolutions(&resolutions, &trace);
                oracles.get_mut(&sid).unwrap().session_effect = Some(effect);
            }
            Action::SubmitEligible | Action::SubmitUncertain | Action::SubmitIneligible => {
                req_counter += 1;
                let req_id = format!("stress-{step}-{req_counter}");
                let eligibility = match action {
                    Action::SubmitEligible => Eligibility::Eligible,
                    Action::SubmitUncertain => Eligibility::Uncertain,
                    Action::SubmitIneligible => Eligibility::Ineligible,
                    _ => unreachable!(),
                };
                let req = Request {
                    id: req_id.clone(),
                    tool: "Bash".into(),
                    category: "shell".into(),
                    command_type: Some("git".into()),
                    operation: Some("git:status".into()),
                    cwd: repo_root(),
                    eligibility,
                };
                if let Submission::Pending = service.submit(sid, req, now)? {
                    oracles
                        .get_mut(&sid)
                        .unwrap()
                        .pending
                        .insert(req_id, eligibility);
                }
            }
            Action::Cancel => {
                if let Some(req_id) = oracles[&sid].pending.keys().next().cloned() {
                    let res = service.cancel(sid, &req_id, now)?;
                    oracles.get_mut(&sid).unwrap().check_resolutions(&[res], &trace);
                }
            }
            Action::OffAll => {
                let resolutions = service.off_all(now)?;
                for (&id, oracle) in &mut oracles {
                    let mine: Vec<_> = resolutions
                        .iter()
                        .filter(|r| r.session_id == id)
                        .map(|r| Resolution {
                            session_id: r.session_id,
                            request_id: r.request_id.clone(),
                            approved: r.approved,
                            reason: r.reason.clone(),
                        })
                        .collect();
                    oracle.check_resolutions(&mine, &trace);
                    oracle.mode = Mode::Native;
                }
            }
            Action::Close => {
                let resolutions = service.close(sid, now)?;
                oracles.get_mut(&sid).unwrap().check_resolutions(&resolutions, &trace);
                oracles.get_mut(&sid).unwrap().live = false;
                oracles.get_mut(&sid).unwrap().mode = Mode::Native;
                // Re-register to continue exploring post-close lifecycle (must start Native!).
                let key = if sid == s1 {
                    SessionKey::new("claude", "s1", repo_root())?
                } else {
                    SessionKey::new("agy", "s2", repo_root())?
                };
                service.register(&key, now)?;
                oracles.get_mut(&sid).unwrap().live = true;
                oracles.get_mut(&sid).unwrap().mode = Mode::Native;
            }
            Action::Deregister => {
                // Verify deregistering an independent ephemeral session never affects s1/s2.
                let temp_key = SessionKey::new("codex", "ephemeral", repo_root())?;
                let temp_id = service.register(&temp_key, now)?;
                let resolutions = service.deregister(temp_id, now)?;
                assert!(resolutions.iter().all(|r| !r.approved));
            }
            Action::Advance => {
                elapsed_ms += 15;
                let later = Moment {
                    monotonic: base.monotonic + Duration::from_millis(elapsed_ms),
                    wall_ms: base.wall_ms + elapsed_ms as i64,
                };
                let resolutions = service.advance(later)?;
                for (&id, oracle) in &mut oracles {
                    let mine: Vec<_> = resolutions
                        .iter()
                        .filter(|r| r.session_id == id)
                        .map(|r| Resolution {
                            session_id: r.session_id,
                            request_id: r.request_id.clone(),
                            approved: r.approved,
                            reason: r.reason.clone(),
                        })
                        .collect();
                    oracle.check_resolutions(&mine, &trace);
                }
            }
        }
    }
    Ok(())
}
