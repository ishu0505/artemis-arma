---
name: verify-service-core
description: Bounded exhaustive state-space and stateful property verifier for Artemis Arma's Service approval state machine (INV-1 through INV-5).
sync_commit: 4e2cf12
---

# Verify: Service approval state machine

Verifies the five core safety invariants of `Service` directly against the real Rust implementation (`src/service.rs` and `src/model.rs`).

## Covered files
- `src/service.rs`: `register`, `set_mode`, `set_rule`, `remove_rule`, `policy`, `submit`, `cancel`, `off_all`, `close`, `deregister`, `deregister_idle`, `advance`, `shutdown`
- `src/model.rs`: `Mode`, `Effect`, `Eligibility`, `Rule::matches`

## Properties verified
1. **INV-1 (NativeNeverApproves):** No `approved == true` when active mode is `Native` or after `off_all`, `close`, `deregister`, or `shutdown`.
2. **INV-2 (BlacklistWins):** No `approved == true` when an effective `Effect::Block` rule matches the request.
3. **INV-3 (AtMostOnceDecision):** Each `(session_id, request_id)` resolves at most once.
4. **INV-4 (WhitelistRequiresAllow):** In `Mode::Whitelist`, approval requires a matching effective `Effect::Allow` rule.
5. **INV-5 (EligibilityAndScope):** `Eligibility::Ineligible` requests (human-input/plan gates) are never approved in any mode; non-`Eligible` requests are never approved in `Mode::Whitelist`.

## Bounds & assumptions
- Exhaustive bounded exploration of all `16^3 = 4,096` 3-step interleavings (including `deregister` and `SubmitIneligible`) followed by a timer advance (`bounded_exhaustive_three_step_interleavings_hold_all_invariants`).
- Deterministic 1,000-step 2-session concurrent interleaving trace (`deterministic_two_session_interleaving_stress_holds_isolation_and_invariants`).
- Uses in-memory SQLite (`:memory:`) and deterministic monotonic clocks. Does not verify OS-level file locking or multi-process IPC scheduling.

## Run command
```sh
cargo test --test verify_service_invariants -- --nocapture
```

## Mutation check (verified)
- Removing the `Effect::Block` early return in `src/service.rs` triggers an immediate failure on trace `[SetMode(All), GlobalRule(Block), SubmitEligible, Advance]`.
- Removing the `Eligibility::Ineligible` early return in `src/service.rs` triggers an immediate failure on trace `[SetMode(Native), SetMode(All), SubmitIneligible, Advance]`.
