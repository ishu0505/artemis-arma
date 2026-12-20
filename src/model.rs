use crate::Result;
use std::{
    path::PathBuf,
    time::{Instant, SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mode {
    Native,
    All,
    Whitelist,
}

impl Mode {
    pub fn parse(value: &str) -> Result<Self> {
        match value {
            "native" => Ok(Self::Native),
            "all" => Ok(Self::All),
            "whitelist" => Ok(Self::Whitelist),
            _ => Err("mode must be native, all or whitelist".into()),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Native => "native",
            Self::All => "all",
            Self::Whitelist => "whitelist",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Eligibility {
    Eligible,
    Ineligible,
    Uncertain,
}

impl Eligibility {
    pub fn parse(value: &str) -> Result<Self> {
        match value {
            "eligible" => Ok(Self::Eligible),
            "ineligible" => Ok(Self::Ineligible),
            "uncertain" => Ok(Self::Uncertain),
            _ => Err("eligibility must be eligible, ineligible or uncertain".into()),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Eligible => "eligible",
            Self::Ineligible => "ineligible",
            Self::Uncertain => "uncertain",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProviderOutcome {
    Manual,
    Denied,
    Cancelled,
    Executed,
}

impl ProviderOutcome {
    pub fn parse(value: &str) -> Result<Self> {
        match value {
            "manual" => Ok(Self::Manual),
            "denied" => Ok(Self::Denied),
            "cancelled" => Ok(Self::Cancelled),
            "executed" => Ok(Self::Executed),
            _ => Err("provider outcome must be manual, denied, cancelled or executed".into()),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Manual => "manual",
            Self::Denied => "denied",
            Self::Cancelled => "cancelled",
            Self::Executed => "executed",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SessionKey {
    pub provider: String,
    pub provider_id: String,
    pub scope: PathBuf,
}

impl SessionKey {
    pub fn new(provider: &str, provider_id: &str, scope: PathBuf) -> Result<Self> {
        if !matches!(provider, "codex" | "claude" | "agy") {
            return Err("provider must be codex, claude or agy".into());
        }
        validate_label(provider_id)?;
        let scope = scope.canonicalize()?;
        if !scope.is_dir() {
            return Err("session scope must be an existing directory".into());
        }
        Ok(Self {
            provider: provider.into(),
            provider_id: provider_id.into(),
            scope,
        })
    }
}

#[derive(Clone, Debug)]
pub struct Session {
    pub id: i64,
    pub key: SessionKey,
    pub name: String,
    pub terminal: Option<String>,
    pub branch: Option<String>,
    pub activity: Option<String>,
    pub saved_mode: Mode,
    pub delay_ms: u64,
    pub last_seen_ms: i64,
}

#[derive(Clone, Debug)]
pub struct Request {
    pub id: String,
    pub tool: String,
    pub category: String,
    pub command_type: Option<String>,
    pub operation: Option<String>,
    pub cwd: PathBuf,
    pub eligibility: Eligibility,
}

impl Request {
    pub fn validate(&self) -> Result<()> {
        validate_label(&self.id)?;
        validate_label(&self.tool)?;
        if !matches!(
            self.category.as_str(),
            "shell" | "file-read" | "file-write" | "network" | "mcp" | "other"
        ) {
            return Err("invalid action category".into());
        }
        for value in [&self.command_type, &self.operation].into_iter().flatten() {
            validate_label(value)?;
        }
        if !self.cwd.is_absolute() {
            return Err("request working directory must be absolute".into());
        }
        Ok(())
    }
}

/// Accept structured labels, never full shell commands or tool arguments.
pub fn validate_label(value: &str) -> Result<()> {
    if value.is_empty()
        || value.len() > 120
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.' | b':'))
    {
        return Err("invalid structured label".into());
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Effect {
    Allow,
    Block,
    Suppress,
}

impl Effect {
    pub fn parse(value: &str) -> Result<Self> {
        match value {
            "allow" => Ok(Self::Allow),
            "block" => Ok(Self::Block),
            "suppress" => Ok(Self::Suppress),
            _ => Err("rule effect must be allow, block or suppress".into()),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Allow => "allow",
            Self::Block => "block",
            Self::Suppress => "suppress",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Rule {
    pub scope: i64,
    pub field: String,
    pub value: String,
    pub effect: Effect,
}

impl Rule {
    pub fn validate(&self) -> Result<()> {
        if self.scope < 0 || (self.scope == 0 && self.effect == Effect::Suppress) {
            return Err("suppress is only valid for session rules".into());
        }
        if self.field == "cwd" {
            let path = PathBuf::from(&self.value);
            if !path.is_absolute() {
                return Err("cwd rule must be an absolute path".into());
            }
            return Ok(());
        }
        if !matches!(
            self.field.as_str(),
            "tool" | "category" | "command" | "operation"
        ) {
            return Err("rule field must be tool, category, command, operation or cwd".into());
        }
        validate_label(&self.value)
    }

    pub fn matches(&self, request: &Request) -> bool {
        match self.field.as_str() {
            "tool" => request.tool == self.value,
            "category" => request.category == self.value,
            "command" => request.command_type.as_deref() == Some(&self.value),
            "operation" => request.operation.as_deref() == Some(&self.value),
            "cwd" => request.cwd.starts_with(&self.value),
            _ => false,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Moment {
    pub monotonic: Instant,
    pub wall_ms: i64,
}

impl Moment {
    pub fn now() -> Result<Self> {
        Ok(Self {
            monotonic: Instant::now(),
            wall_ms: SystemTime::now()
                .duration_since(UNIX_EPOCH)?
                .as_millis()
                .try_into()?,
        })
    }
}
