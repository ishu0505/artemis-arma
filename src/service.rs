pub use crate::store::HistoryRow;
use crate::{
    Result,
    model::{
        Effect, Eligibility, Mode, Moment, ProviderOutcome, Request, Rule, Session, SessionKey,
    },
    store::Store,
};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::Path,
    time::{Duration, Instant},
};

const MAX_DELAY_MS: u64 = 60_000;
const STALE_AFTER: Duration = Duration::from_secs(30 * 60);

struct LiveSession {
    generation: u64,
    mode: Mode,
    last_seen: Instant,
    seen: HashSet<String>,
}

struct Pending {
    request: Request,
    started: Instant,
    deadline: Instant,
}

#[derive(Debug, Eq, PartialEq)]
pub enum Submission {
    Pending,
    Fallback(String),
    Duplicate,
}

#[derive(Debug, Eq, PartialEq)]
pub struct Resolution {
    pub session_id: i64,
    pub request_id: String,
    pub approved: bool,
    pub reason: String,
}

#[derive(Debug)]
pub struct PendingStatus {
    pub session_id: i64,
    pub request_id: String,
    pub tool: String,
    pub operation: Option<String>,
    pub remaining_ms: u128,
}

#[derive(Debug)]
pub struct SessionStatus {
    pub session: Session,
    pub active_mode: Mode,
    pub live: bool,
    pub pending: usize,
}

enum Policy {
    Approve(String),
    Fallback(String),
}

/// Single-owner state machine for the foreground simulation controller.
pub struct Service {
    store: Store,
    live: HashMap<i64, LiveSession>,
    pending: BTreeMap<(i64, String), Pending>,
    last_prune: Instant,
    next_generation: u64,
}

impl Service {
    pub fn open(path: &Path, now: Moment) -> Result<Self> {
        Ok(Self {
            store: Store::open(path, now.wall_ms)?,
            live: HashMap::new(),
            pending: BTreeMap::new(),
            last_prune: now.monotonic,
            next_generation: 1,
        })
    }

    pub fn register(&mut self, key: &SessionKey, now: Moment) -> Result<i64> {
        let key = SessionKey::new(&key.provider, &key.provider_id, key.scope.clone())?;
        let id = self.store.register(&key, now.wall_ms)?;
        if self.live.get(&id).is_some_and(|session| {
            now.monotonic.saturating_duration_since(session.last_seen) >= STALE_AFTER
        }) {
            self.close(id, now)?;
        }
        if let Some(live) = self.live.get_mut(&id) {
            live.last_seen = now.monotonic;
        } else {
            let generation = self.next_generation;
            self.next_generation = generation
                .checked_add(1)
                .ok_or("session generation exhausted")?;
            self.live.insert(
                id,
                LiveSession {
                    generation,
                    mode: Mode::Native,
                    last_seen: now.monotonic,
                    seen: HashSet::new(),
                },
            );
        }
        Ok(id)
    }

    pub fn live_generation(&self, id: i64, now: Moment) -> Result<u64> {
        self.require_live(id, now)?;
        Ok(self.live.get(&id).ok_or("unknown session")?.generation)
    }

    pub fn live_key(&self, id: i64, now: Moment) -> Result<SessionKey> {
        self.require_live(id, now)?;
        Ok(self.session(id)?.key)
    }

    pub fn heartbeat(&mut self, id: i64, now: Moment) -> Result<()> {
        self.require_live(id, now)?;
        self.store.touch(id, now.wall_ms)?;
        self.live.get_mut(&id).ok_or("unknown session")?.last_seen = now.monotonic;
        Ok(())
    }

    pub fn rename(&self, id: i64, name: &str) -> Result<()> {
        if name.trim().is_empty() || name.len() > 120 || name.chars().any(char::is_control) {
            return Err("invalid session name".into());
        }
        self.store.rename(id, name)
    }

    pub fn metadata(&self, id: i64, field: &str, value: Option<&str>) -> Result<()> {
        if value.is_some_and(|value| {
            value.trim().is_empty() || value.len() > 160 || value.chars().any(char::is_control)
        }) {
            return Err("invalid session metadata".into());
        }
        self.store.metadata(id, field, value)
    }

    pub fn status(&self, now: Moment) -> Result<Vec<SessionStatus>> {
        self.store
            .sessions()?
            .into_iter()
            .map(|session| {
                let live = self.live.get(&session.id).filter(|live| {
                    now.monotonic.saturating_duration_since(live.last_seen) < STALE_AFTER
                });
                let pending = self
                    .pending
                    .keys()
                    .filter(|(id, _)| *id == session.id)
                    .count();
                Ok(SessionStatus {
                    session,
                    active_mode: live.map_or(Mode::Native, |live| live.mode),
                    live: live.is_some(),
                    pending,
                })
            })
            .collect()
    }

    fn require_live(&self, id: i64, now: Moment) -> Result<()> {
        let live = self.live.get(&id).ok_or("session is not live")?;
        if now.monotonic.saturating_duration_since(live.last_seen) >= STALE_AFTER {
            return Err("session is stale; register it again".into());
        }
        Ok(())
    }

    fn session(&self, id: i64) -> Result<Session> {
        self.store
            .sessions()?
            .into_iter()
            .find(|session| session.id == id)
            .ok_or_else(|| "unknown session".into())
    }

    pub fn set_mode(
        &mut self,
        id: i64,
        mode: Mode,
        delay: u64,
        now: Moment,
    ) -> Result<Vec<Resolution>> {
        self.require_live(id, now)?;
        if !(1..=MAX_DELAY_MS).contains(&delay) {
            return Err("delay must be from 1 to 60000 milliseconds".into());
        }
        let cancelled = self.cancel_scope(Some(id), "session-policy-changed", now)?;
        self.store.mode(id, mode, delay)?;
        self.live.get_mut(&id).ok_or("unknown session")?.mode = mode;
        Ok(cancelled)
    }

    pub fn off_all(&mut self, now: Moment) -> Result<Vec<Resolution>> {
        let cancelled = self.cancel_scope(None, "emergency-off", now)?;
        for session in self.live.values_mut() {
            session.mode = Mode::Native;
        }
        for session in self.store.sessions()? {
            self.store
                .mode(session.id, Mode::Native, session.delay_ms)?;
        }
        Ok(cancelled)
    }

    pub fn close(&mut self, id: i64, now: Moment) -> Result<Vec<Resolution>> {
        let cancelled = self.cancel_scope(Some(id), "session-closed", now)?;
        self.live.remove(&id);
        Ok(cancelled)
    }

    /// Permanently deregister one session, cancelling any pending countdowns as native fallback.
    pub fn deregister(&mut self, id: i64, now: Moment) -> Result<Vec<Resolution>> {
        self.session(id)?;
        let cancelled = self.cancel_scope(Some(id), "session-deregistered", now)?;
        self.live.remove(&id);
        self.store.delete_session(id)?;
        Ok(cancelled)
    }

    /// Remove all non-live (idle/stale) sessions from the registry.
    pub fn deregister_idle(&mut self, now: Moment) -> Result<usize> {
        let idle_ids: Vec<i64> = self
            .status(now)?
            .into_iter()
            .filter(|row| !row.live)
            .map(|row| row.session.id)
            .collect();
        let mut removed = 0;
        for id in idle_ids {
            let _ = self.deregister(id, now)?;
            removed += 1;
        }
        Ok(removed)
    }

    pub fn rules(&self, id: i64) -> Result<Vec<Rule>> {
        self.store.rules(id)
    }

    pub fn set_rule(&mut self, mut rule: Rule, now: Moment) -> Result<Vec<Resolution>> {
        rule.validate()?;
        if rule.scope != 0 {
            self.session(rule.scope)?;
        }
        if rule.field == "cwd" {
            rule.value = Path::new(&rule.value)
                .canonicalize()?
                .to_str()
                .ok_or("non-UTF-8 rule path")?
                .to_owned();
        }
        let scope = (rule.scope != 0).then_some(rule.scope);
        let cancelled = self.cancel_scope(scope, "rule-changed", now)?;
        self.store.put_rule(&rule)?;
        Ok(cancelled)
    }

    pub fn remove_rule(
        &mut self,
        scope: i64,
        field: &str,
        value: &str,
        now: Moment,
    ) -> Result<Vec<Resolution>> {
        let rule = Rule {
            scope,
            field: field.into(),
            value: value.into(),
            effect: Effect::Allow,
        };
        rule.validate()?;
        let value = if field == "cwd" && Path::new(value).exists() {
            Path::new(value)
                .canonicalize()?
                .to_str()
                .ok_or("non-UTF-8 rule path")?
                .to_owned()
        } else {
            value.to_owned()
        };
        let cancelled = self.cancel_scope((scope != 0).then_some(scope), "rule-changed", now)?;
        self.store.remove_rule(scope, field, &value)?;
        Ok(cancelled)
    }

    fn policy(&self, session: &Session, request: &Request, now: Moment) -> Result<Policy> {
        if self.require_live(session.id, now).is_err() {
            return Ok(Policy::Fallback("session-not-live".into()));
        }
        let live = self.live.get(&session.id).ok_or("unknown session")?;
        if live.mode == Mode::Native {
            return Ok(Policy::Fallback("native-mode".into()));
        }
        if request.eligibility == Eligibility::Ineligible {
            return Ok(Policy::Fallback("ineligible-tool".into()));
        }

        let mut effective = BTreeMap::new();
        for rule in self.store.rules(session.id)? {
            effective.insert((rule.field.clone(), rule.value.clone()), rule);
        }
        let mut allow = None;
        for rule in effective.values().filter(|rule| rule.matches(request)) {
            let reason = format!("{}:{}={}", rule.scope, rule.field, rule.value);
            match rule.effect {
                Effect::Block => return Ok(Policy::Fallback(format!("blacklist:{reason}"))),
                Effect::Allow => allow = Some(reason),
                Effect::Suppress => {}
            }
        }
        if live.mode == Mode::All {
            if request.category == "shell"
                && has_uncheckable_shell_blacklist(&effective, request)
            {
                return Ok(Policy::Fallback(
                    "unclassified-shell-with-active-blacklist".into(),
                ));
            }
            return Ok(Policy::Approve("approve-all".into()));
        }
        if request.eligibility != Eligibility::Eligible
            || !request.cwd.starts_with(&session.key.scope)
        {
            return Ok(Policy::Fallback("ineligible-or-uncertain-scope".into()));
        }
        if request.category == "shell"
            && (request.command_type.is_none() || request.operation.is_none())
        {
            return Ok(Policy::Fallback("incomplete-command-classification".into()));
        }
        if let Some(reason) = allow {
            return Ok(Policy::Approve(format!("whitelist:{reason}")));
        }
        Ok(Policy::Fallback("no-whitelist-match".into()))
    }

    pub fn submit(&mut self, id: i64, mut request: Request, now: Moment) -> Result<Submission> {
        request.validate()?;
        request.cwd = request.cwd.canonicalize()?;
        let session = self.session(id)?;
        let seen = self
            .live
            .get(&id)
            .is_some_and(|live| live.seen.contains(&request.id));
        if seen || self.store.has_request(id, &request.id)? {
            return Ok(Submission::Duplicate);
        }
        let mode = self.live.get(&id).map_or(Mode::Native, |live| live.mode);
        let policy = self.policy(&session, &request, now)?;
        if self.require_live(id, now).is_ok() {
            self.heartbeat(id, now)?;
        }
        self.store
            .record_request(id, &request, mode, session.delay_ms, now.wall_ms)?;
        if let Some(live) = self.live.get_mut(&id) {
            live.seen.insert(request.id.clone());
        }
        if let Policy::Fallback(reason) = policy {
            self.store
                .finish(id, &request.id, "native_fallback", &reason, 0, now.wall_ms)?;
            return Ok(Submission::Fallback(reason));
        }
        let deadline = now.monotonic + Duration::from_millis(session.delay_ms);
        self.pending.insert(
            (id, request.id.clone()),
            Pending {
                request,
                started: now.monotonic,
                deadline,
            },
        );
        Ok(Submission::Pending)
    }

    fn resolve(
        &mut self,
        key: &(i64, String),
        approved: bool,
        outcome: &str,
        reason: &str,
        now: Moment,
    ) -> Result<Resolution> {
        let pending = self.pending.get(key).ok_or("request is not pending")?;
        let latency: u64 = now
            .monotonic
            .saturating_duration_since(pending.started)
            .as_millis()
            .try_into()?;
        self.store
            .finish(key.0, &key.1, outcome, reason, latency, now.wall_ms)?;
        self.pending.remove(key);
        Ok(Resolution {
            session_id: key.0,
            request_id: key.1.clone(),
            approved,
            reason: reason.into(),
        })
    }

    pub fn cancel(&mut self, id: i64, request_id: &str, now: Moment) -> Result<Resolution> {
        self.resolve(
            &(id, request_id.into()),
            false,
            "cancelled",
            "user-cancelled",
            now,
        )
    }

    fn cancel_scope(
        &mut self,
        scope: Option<i64>,
        reason: &str,
        now: Moment,
    ) -> Result<Vec<Resolution>> {
        let keys: Vec<_> = self
            .pending
            .keys()
            .filter(|(id, _)| scope.is_none_or(|scope| scope == *id))
            .cloned()
            .collect();
        let mut resolutions = Vec::new();
        for key in keys {
            resolutions.push(self.resolve(&key, false, "cancelled", reason, now)?);
        }
        Ok(resolutions)
    }

    pub fn advance(&mut self, now: Moment) -> Result<Vec<Resolution>> {
        let stale: Vec<_> = self
            .live
            .iter()
            .filter(|(_, live)| {
                now.monotonic.saturating_duration_since(live.last_seen) >= STALE_AFTER
            })
            .map(|(id, _)| *id)
            .collect();
        let mut resolutions = Vec::new();
        for id in stale {
            resolutions.extend(self.cancel_scope(Some(id), "session-stale", now)?);
            self.live.remove(&id);
        }
        let due: Vec<_> = self
            .pending
            .iter()
            .filter(|(_, pending)| pending.deadline <= now.monotonic)
            .map(|(key, _)| key.clone())
            .collect();
        for key in due {
            let session = self.session(key.0)?;
            let pending = self.pending.get(&key).ok_or("request is not pending")?;
            let (approved, outcome, reason) = match self.policy(&session, &pending.request, now)? {
                Policy::Approve(reason) => (true, "automatic", reason),
                Policy::Fallback(reason) => (false, "native_fallback", reason),
            };
            resolutions.push(self.resolve(&key, approved, outcome, &reason, now)?);
        }
        if now.monotonic.saturating_duration_since(self.last_prune) >= Duration::from_secs(1) {
            self.store.prune(now.wall_ms)?;
            self.last_prune = now.monotonic;
        }
        Ok(resolutions)
    }

    pub fn pending_status(&self, now: Moment) -> Vec<PendingStatus> {
        self.pending
            .iter()
            .map(|((id, request_id), pending)| PendingStatus {
                session_id: *id,
                request_id: request_id.clone(),
                tool: pending.request.tool.clone(),
                operation: pending.request.operation.clone(),
                remaining_ms: pending
                    .deadline
                    .saturating_duration_since(now.monotonic)
                    .as_millis(),
            })
            .collect()
    }

    pub fn shutdown(&mut self, now: Moment) -> Result<Vec<Resolution>> {
        let cancelled = self.cancel_scope(None, "service-shutdown", now)?;
        self.live.clear();
        Ok(cancelled)
    }

    pub fn observe_provider_result(
        &self,
        id: i64,
        request_id: &str,
        outcome: ProviderOutcome,
        latency: Option<u64>,
        now: Moment,
    ) -> Result<()> {
        self.store.prune(now.wall_ms)?;
        self.store.provider_result(id, request_id, outcome, latency)
    }

    pub fn history(&self, now: Moment) -> Result<Vec<HistoryRow>> {
        self.store.history(now.wall_ms)
    }
}

fn has_uncheckable_shell_blacklist(
    effective: &BTreeMap<(String, String), Rule>,
    request: &Request,
) -> bool {
    for rule in effective.values() {
        if rule.effect != Effect::Block {
            continue;
        }
        if rule.field == "command" && request.command_type.is_none() {
            return true;
        }
        if rule.field == "operation" && request.operation.is_none() {
            return true;
        }
    }
    false
}
