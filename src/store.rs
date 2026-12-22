use crate::{
    Result,
    model::{Effect, Mode, ProviderOutcome, Request, Rule, Session, SessionKey},
};
use rusqlite::{Connection, OptionalExtension, params};
use std::{
    fs::OpenOptions, io::ErrorKind, os::unix::fs::OpenOptionsExt, path::Path, time::Duration,
};

pub const RETENTION_MS: i64 = 10 * 24 * 60 * 60 * 1000;

pub struct Store {
    db: Connection,
}

#[derive(Debug)]
pub struct HistoryRow {
    pub session_id: i64,
    pub request_id: String,
    pub provider: String,
    pub session_name: String,
    pub tool: String,
    pub category: String,
    pub command_type: Option<String>,
    pub operation: Option<String>,
    pub cwd: String,
    pub mode: String,
    pub outcome: String,
    pub reason: String,
    pub delay_ms: u64,
    pub latency_ms: Option<u64>,
    pub arrived_ms: i64,
    pub decided_ms: Option<i64>,
    pub provider_outcome: Option<String>,
    pub provider_latency_ms: Option<u64>,
    pub frequency: u64,
}

impl Store {
    pub fn open(path: &Path, now: i64) -> Result<Self> {
        if path != Path::new(":memory:") {
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(path)
            {
                Ok(_) => {}
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error.into()),
            }
        }
        let db = Connection::open(path)?;
        db.busy_timeout(Duration::from_secs(1))?;
        db.execute_batch(
            "PRAGMA foreign_keys=ON; PRAGMA locking_mode=EXCLUSIVE; PRAGMA secure_delete=ON;",
        )?;
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS sessions (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                provider TEXT NOT NULL,
                provider_id TEXT NOT NULL,
                scope TEXT NOT NULL,
                name TEXT NOT NULL,
                terminal TEXT,
                branch TEXT,
                activity TEXT,
                saved_mode TEXT NOT NULL DEFAULT 'native',
                delay_ms INTEGER NOT NULL DEFAULT 500,
                last_seen_ms INTEGER NOT NULL,
                UNIQUE(provider,provider_id,scope)
            );
            CREATE TABLE IF NOT EXISTS rules (
                scope INTEGER NOT NULL,
                field TEXT NOT NULL,
                value TEXT NOT NULL,
                effect TEXT NOT NULL,
                PRIMARY KEY(scope,field,value)
            );
            CREATE TABLE IF NOT EXISTS history (
                session_id INTEGER NOT NULL REFERENCES sessions(id),
                request_id TEXT NOT NULL,
                tool TEXT NOT NULL,
                category TEXT NOT NULL,
                command_type TEXT,
                operation TEXT,
                cwd TEXT NOT NULL,
                mode TEXT NOT NULL,
                outcome TEXT NOT NULL,
                reason TEXT NOT NULL,
                delay_ms INTEGER NOT NULL,
                latency_ms INTEGER,
                arrived_ms INTEGER NOT NULL,
                decided_ms INTEGER,
                provider_outcome TEXT,
                provider_latency_ms INTEGER,
                PRIMARY KEY(session_id,request_id)
            );
            CREATE INDEX IF NOT EXISTS history_arrived ON history(arrived_ms);",
        )?;
        let store = Self { db };
        store.db.execute(
            "UPDATE history SET outcome='cancelled',reason='service-restart',decided_ms=?1
             WHERE outcome='pending'",
            [now],
        )?;
        store.prune(now)?;
        Ok(store)
    }

    pub fn register(&self, key: &SessionKey, now: i64) -> Result<i64> {
        self.db.execute(
            "INSERT INTO sessions(provider,provider_id,scope,name,last_seen_ms)
             VALUES(?1,?2,?3,?2,?4)
             ON CONFLICT(provider,provider_id,scope) DO UPDATE SET last_seen_ms=excluded.last_seen_ms",
            params![key.provider,key.provider_id,key.scope.to_str().ok_or("non-UTF-8 scope")?,now],
        )?;
        Ok(self.db.query_row(
            "SELECT id FROM sessions WHERE provider=?1 AND provider_id=?2 AND scope=?3",
            params![
                key.provider,
                key.provider_id,
                key.scope.to_str().ok_or("non-UTF-8 scope")?
            ],
            |row| row.get(0),
        )?)
    }

    pub fn sessions(&self) -> Result<Vec<Session>> {
        let mut stmt = self.db.prepare("SELECT id,provider,provider_id,scope,name,saved_mode,delay_ms,last_seen_ms,terminal,branch,activity FROM sessions ORDER BY id")?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, String>(5)?,
                row.get::<_, u64>(6)?,
                row.get::<_, i64>(7)?,
                row.get::<_, Option<String>>(8)?,
                row.get::<_, Option<String>>(9)?,
                row.get::<_, Option<String>>(10)?,
            ))
        })?;
        let mut sessions = Vec::new();
        for row in rows {
            let (
                id,
                provider,
                provider_id,
                scope,
                name,
                mode,
                delay_ms,
                last_seen_ms,
                terminal,
                branch,
                activity,
            ) = row?;
            sessions.push(Session {
                id,
                key: SessionKey {
                    provider,
                    provider_id,
                    scope: scope.into(),
                },
                name,
                terminal,
                branch,
                activity,
                saved_mode: Mode::parse(&mode)?,
                delay_ms,
                last_seen_ms,
            });
        }
        Ok(sessions)
    }

    pub fn touch(&self, id: i64, now: i64) -> Result<()> {
        self.db.execute(
            "UPDATE sessions SET last_seen_ms=?1 WHERE id=?2",
            params![now, id],
        )?;
        Ok(())
    }

    pub fn rename(&self, id: i64, name: &str) -> Result<()> {
        if self
            .db
            .execute("UPDATE sessions SET name=?1 WHERE id=?2", params![name, id])?
            != 1
        {
            return Err("unknown session".into());
        }
        Ok(())
    }

    pub fn delete_session(&mut self, id: i64) -> Result<()> {
        let tx = self.db.transaction()?;
        tx.execute("DELETE FROM history WHERE session_id=?1", params![id])?;
        tx.execute("DELETE FROM rules WHERE scope=?1", params![id])?;
        let deleted = tx.execute("DELETE FROM sessions WHERE id=?1", params![id])?;
        if deleted != 1 {
            return Err("unknown session".into());
        }
        tx.commit()?;
        Ok(())
    }

    pub fn metadata(&self, id: i64, field: &str, value: Option<&str>) -> Result<()> {
        let sql = match field {
            "terminal" => "UPDATE sessions SET terminal=?1 WHERE id=?2",
            "branch" => "UPDATE sessions SET branch=?1 WHERE id=?2",
            "activity" => "UPDATE sessions SET activity=?1 WHERE id=?2",
            _ => return Err("metadata field must be terminal, branch or activity".into()),
        };
        if self.db.execute(sql, params![value, id])? != 1 {
            return Err("unknown session".into());
        }
        Ok(())
    }

    pub fn mode(&self, id: i64, mode: Mode, delay: u64) -> Result<()> {
        if self.db.execute(
            "UPDATE sessions SET saved_mode=?1,delay_ms=?2 WHERE id=?3",
            params![mode.name(), delay, id],
        )? != 1
        {
            return Err("unknown session".into());
        }
        Ok(())
    }

    pub fn rules(&self, id: i64) -> Result<Vec<Rule>> {
        let mut stmt = self.db.prepare("SELECT scope,field,value,effect FROM rules WHERE scope IN (0,?1) ORDER BY scope,field,value")?;
        let rows = stmt.query_map([id], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
            ))
        })?;
        let mut rules = Vec::new();
        for row in rows {
            let (scope, field, value, effect) = row?;
            rules.push(Rule {
                scope,
                field,
                value,
                effect: Effect::parse(&effect)?,
            });
        }
        Ok(rules)
    }

    pub fn put_rule(&self, rule: &Rule) -> Result<()> {
        self.db.execute(
            "INSERT INTO rules(scope,field,value,effect) VALUES(?1,?2,?3,?4)
             ON CONFLICT(scope,field,value) DO UPDATE SET effect=excluded.effect",
            params![rule.scope, rule.field, rule.value, rule.effect.name()],
        )?;
        Ok(())
    }

    pub fn remove_rule(&self, scope: i64, field: &str, value: &str) -> Result<()> {
        self.db.execute(
            "DELETE FROM rules WHERE scope=?1 AND field=?2 AND value=?3",
            params![scope, field, value],
        )?;
        Ok(())
    }

    pub fn has_request(&self, id: i64, request_id: &str) -> Result<bool> {
        Ok(self
            .db
            .query_row(
                "SELECT 1 FROM history WHERE session_id=?1 AND request_id=?2",
                params![id, request_id],
                |_| Ok(()),
            )
            .optional()?
            .is_some())
    }

    pub fn record_request(
        &self,
        id: i64,
        request: &Request,
        mode: Mode,
        delay: u64,
        now: i64,
    ) -> Result<()> {
        self.db.execute(
            "INSERT INTO history(session_id,request_id,tool,category,command_type,operation,cwd,mode,outcome,reason,delay_ms,arrived_ms)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,'pending','awaiting-policy',?9,?10)",
            params![id,request.id,request.tool,request.category,request.command_type,request.operation,
                request.cwd.to_str().ok_or("non-UTF-8 working directory")?,mode.name(),delay,now],
        )?;
        Ok(())
    }

    pub fn finish(
        &self,
        id: i64,
        request_id: &str,
        outcome: &str,
        reason: &str,
        latency: u64,
        now: i64,
    ) -> Result<()> {
        if self.db.execute(
            "UPDATE history SET outcome=?1,reason=?2,latency_ms=?3,decided_ms=?4
             WHERE session_id=?5 AND request_id=?6 AND outcome='pending'",
            params![outcome, reason, latency, now, id, request_id],
        )? != 1
        {
            return Err("request is no longer pending".into());
        }
        Ok(())
    }

    pub fn provider_result(
        &self,
        id: i64,
        request_id: &str,
        outcome: ProviderOutcome,
        latency: Option<u64>,
    ) -> Result<()> {
        let changed = self.db.execute(
            "UPDATE history SET provider_outcome=?1,provider_latency_ms=?2
             WHERE session_id=?3 AND request_id=?4 AND outcome!='pending'
               AND (provider_outcome IS NULL OR (provider_outcome=?1 AND provider_latency_ms IS ?2))",
            params![outcome.name(),latency,id,request_id],
        )?;
        if changed != 1 {
            return Err(
                "provider outcome is unavailable, pending, or conflicts with a recorded result"
                    .into(),
            );
        }
        Ok(())
    }

    pub fn prune(&self, now: i64) -> Result<()> {
        self.db.execute(
            "DELETE FROM history WHERE arrived_ms <= ?1",
            [now.saturating_sub(RETENTION_MS)],
        )?;
        Ok(())
    }

    pub fn history(&self, now: i64) -> Result<Vec<HistoryRow>> {
        self.prune(now)?;
        let mut stmt = self.db.prepare(
            "SELECT h.session_id,h.request_id,s.provider,s.name,h.tool,h.category,h.command_type,h.operation,
                    h.cwd,h.mode,h.outcome,h.reason,h.delay_ms,h.latency_ms,h.arrived_ms,h.decided_ms,
                    h.provider_outcome,h.provider_latency_ms,
                    COUNT(*) OVER (PARTITION BY s.provider,h.tool,h.category,h.command_type,h.operation)
             FROM history h JOIN sessions s ON h.session_id=s.id ORDER BY h.arrived_ms DESC,h.request_id"
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(HistoryRow {
                session_id: r.get(0)?,
                request_id: r.get(1)?,
                provider: r.get(2)?,
                session_name: r.get(3)?,
                tool: r.get(4)?,
                category: r.get(5)?,
                command_type: r.get(6)?,
                operation: r.get(7)?,
                cwd: r.get(8)?,
                mode: r.get(9)?,
                outcome: r.get(10)?,
                reason: r.get(11)?,
                delay_ms: r.get(12)?,
                latency_ms: r.get(13)?,
                arrived_ms: r.get(14)?,
                decided_ms: r.get(15)?,
                provider_outcome: r.get(16)?,
                provider_latency_ms: r.get(17)?,
                frequency: r.get(18)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}
