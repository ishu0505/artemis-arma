use crate::{
    Result,
    model::{Eligibility, Mode, Moment, Request, SessionKey},
    paths::{detect_git_branch, detect_git_root},
    service::{Resolution, Service, Submission},
};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, DirBuilder, File, OpenOptions, Permissions},
    io::{self, Read, Write},
    os::unix::{
        fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt},
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const MAX_CONNECTIONS: usize = 32;
const MAX_FRAME_BYTES: usize = 4096;
const READ_TIMEOUT: Duration = Duration::from_secs(2);

struct Capability {
    generation: u64,
    token: String,
}

struct Authorized {
    session_id: i64,
    token: String,
    discovery: bool,
}

struct Waiting {
    authorized: Authorized,
    request_id: String,
}

enum State {
    Reading { bytes: Vec<u8>, deadline: Instant },
    Waiting(Waiting),
}

struct Client {
    stream: UnixStream,
    state: State,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransportProfile {
    Simulation,
    Simple,
}

impl TransportProfile {
    pub fn name(self) -> &'static str {
        match self {
            Self::Simulation => "simulation",
            Self::Simple => "simple",
        }
    }
}

/// A session-scoped adapter transport. It exposes no policy mutation commands.
pub struct IpcServer {
    profile: TransportProfile,
    listener: UnixListener,
    socket_path: PathBuf,
    socket_identity: (u64, u64),
    capabilities: HashMap<i64, Capability>,
    revoked_discovery: HashSet<i64>,
    discovery_token: Option<String>,
    clients: Vec<Client>,
}

impl IpcServer {
    pub fn bind(directory: &Path) -> Result<Self> {
        Self::bind_profile(directory, TransportProfile::Simulation)
    }

    pub fn bind_simple(directory: &Path) -> Result<Self> {
        Self::bind_profile(directory, TransportProfile::Simple)
    }

    fn bind_profile(directory: &Path, profile: TransportProfile) -> Result<Self> {
        match DirBuilder::new().mode(0o700).create(directory) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error.into()),
        }
        let metadata = fs::symlink_metadata(directory)?;
        if !metadata.is_dir() || metadata.permissions().mode() & 0o777 != 0o700 {
            return Err("IPC directory must be a private, non-symlink directory (0700)".into());
        }
        let socket_name = match profile {
            TransportProfile::Simulation => "sim.sock",
            TransportProfile::Simple => "agent.sock",
        };
        let socket_path = directory.canonicalize()?.join(socket_name);
        // Never unlink a pre-existing socket: another process may still own it.
        let listener = UnixListener::bind(&socket_path)?;
        let metadata = fs::symlink_metadata(&socket_path)?;
        let server = Self {
            profile,
            listener,
            socket_path,
            socket_identity: (metadata.dev(), metadata.ino()),
            capabilities: HashMap::new(),
            revoked_discovery: HashSet::new(),
            discovery_token: None,
            clients: Vec::new(),
        };
        fs::set_permissions(&server.socket_path, Permissions::from_mode(0o600))?;
        server.listener.set_nonblocking(true)?;
        Ok(server)
    }

    pub fn profile(&self) -> TransportProfile {
        self.profile
    }

    pub fn socket_path(&self) -> &Path {
        &self.socket_path
    }

    /// Issue a fresh adapter capability for the current live generation only.
    pub fn issue_token(&mut self, service: &Service, id: i64, now: Moment) -> Result<String> {
        let generation = service.live_generation(id, now)?;
        let token = generate_token()?;
        self.revoked_discovery.remove(&id);
        self.capabilities.insert(
            id,
            Capability {
                generation,
                token: token.clone(),
            },
        );
        Ok(token)
    }

    /// Write a capability to a newly created private file for a configured hook.
    pub fn issue_file(
        &mut self,
        service: &Service,
        id: i64,
        path: &Path,
        now: Moment,
    ) -> Result<()> {
        service.live_generation(id, now)?;
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)?;
        let result = (|| -> Result<()> {
            let token = self.issue_token(service, id, now)?;
            writeln!(file, "{token}")?;
            file.sync_all()?;
            Ok(())
        })();
        if result.is_err() {
            self.revoke_token(id);
            fs::remove_file(path)?;
        }
        result
    }

    pub fn revoke_token(&mut self, id: i64) {
        self.capabilities.remove(&id);
        self.revoked_discovery.insert(id);
    }

    /// Provision a daemon-lifetime private capability file for automatic session discovery.
    pub fn issue_discovery_file(&mut self, path: &Path) -> Result<()> {
        if self.profile != TransportProfile::Simple {
            return Err("discovery capability is only available in the Simple profile".into());
        }
        if let Ok(metadata) = fs::symlink_metadata(path) {
            if !metadata.is_file() {
                return Err("discovery capability path must be a regular file".into());
            }
            fs::remove_file(path)?;
        }
        let token = generate_token()?;
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)?;
        writeln!(file, "{token}")?;
        file.sync_all()?;
        self.discovery_token = Some(token);
        Ok(())
    }

    fn matches_discovery(&self, token: &str) -> bool {
        self.discovery_token
            .as_deref()
            .is_some_and(|expected| constant_time_eq(expected, token))
    }

    fn authorized(&self, service: &Service, auth: &Authorized, now: Moment) -> bool {
        if auth.discovery {
            return !self.revoked_discovery.contains(&auth.session_id)
                && self.matches_discovery(&auth.token)
                && service.live_generation(auth.session_id, now).is_ok();
        }
        let Some(capability) = self.capabilities.get(&auth.session_id) else {
            return false;
        };
        let Ok(generation) = service.live_generation(auth.session_id, now) else {
            return false;
        };
        capability.generation == generation && constant_time_eq(&capability.token, &auth.token)
    }

    fn accept(&mut self, now: Moment) -> Result<()> {
        for _ in 0..MAX_CONNECTIONS {
            match self.listener.accept() {
                Ok((stream, _)) => {
                    if self.clients.len() >= MAX_CONNECTIONS {
                        continue;
                    }
                    stream.set_nonblocking(true)?;
                    self.clients.push(Client {
                        stream,
                        state: State::Reading {
                            bytes: Vec::new(),
                            deadline: now.monotonic + READ_TIMEOUT,
                        },
                    });
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                Err(error) => return Err(error.into()),
            }
        }
        Ok(())
    }

    /// Poll clients before processing timer expiry, including disconnects and revoked tokens.
    pub fn poll(&mut self, service: &mut Service, now: Moment) -> Result<Vec<Resolution>> {
        self.accept(now)?;
        let mut resolutions = Vec::new();
        for mut client in std::mem::take(&mut self.clients) {
            match &mut client.state {
                State::Reading { bytes, deadline } => {
                    match read_frame(&mut client.stream, bytes, *deadline, now.monotonic) {
                        Frame::Incomplete => self.clients.push(client),
                        Frame::Invalid => respond(&mut client.stream, "FALLBACK\tinvalid-frame"),
                        Frame::Complete(frame) => match self.handle(service, &frame, now) {
                            Ok(Handle::Reply(reply)) => respond(&mut client.stream, &reply),
                            Ok(Handle::Wait(waiting)) => {
                                client.state = State::Waiting(waiting);
                                self.clients.push(client);
                            }
                            Ok(Handle::Cancel(result)) => {
                                respond(&mut client.stream, "OK\tcancelled");
                                resolutions.push(result);
                            }
                            Err(error) => {
                                if error.downcast_ref::<rusqlite::Error>().is_some() {
                                    return Err(error);
                                }
                                respond(&mut client.stream, "FALLBACK\tinvalid-or-unauthorized");
                            }
                        },
                        Frame::Disconnected => {}
                    }
                }
                State::Waiting(waiting) => {
                    let authorized = self.authorized(service, &waiting.authorized, now);
                    let mut extra = [0u8; 1];
                    let connected = matches!(client.stream.read(&mut extra), Err(error) if error.kind() == io::ErrorKind::WouldBlock);
                    if authorized && connected {
                        self.clients.push(client);
                        continue;
                    }
                    let id = waiting.authorized.session_id;
                    let request_id = &waiting.request_id;
                    if service.pending_status(now).iter().any(|pending| {
                        pending.session_id == id && pending.request_id == *request_id
                    }) {
                        resolutions.push(service.cancel(id, request_id, now)?);
                    }
                    if connected {
                        respond(&mut client.stream, "FALLBACK\tcapability-revoked");
                    }
                }
            }
        }
        Ok(resolutions)
    }

    fn handle(&mut self, service: &mut Service, frame: &str, now: Moment) -> Result<Handle> {
        let fields: Vec<_> = frame.split('\t').collect();
        if fields.len() < 3 {
            return Err("incomplete frame".into());
        }
        let raw_session_id: i64 = fields[0].parse()?;
        let token = fields[1];
        if raw_session_id == 0 && self.profile == TransportProfile::Simple {
            if !self.matches_discovery(token) {
                return Err("unauthorized".into());
            }
            return self.handle_discovery_hook(service, token, &fields[2..], now);
        }
        let auth = Authorized {
            session_id: raw_session_id,
            token: token.into(),
            discovery: false,
        };
        if !self.authorized(service, &auth, now) {
            return Err("unauthorized".into());
        }
        match fields[2..] {
            ["status"] => {
                let status = service
                    .status(now)?
                    .into_iter()
                    .find(|row| row.session.id == auth.session_id)
                    .ok_or("unknown session")?;
                Ok(Handle::Reply(format!(
                    "OK\t{}\t{}\t{}",
                    status.active_mode.name(),
                    status.session.delay_ms,
                    status.pending
                )))
            }
            ["heartbeat"] => {
                service.heartbeat(auth.session_id, now)?;
                Ok(Handle::Reply("OK\theartbeat".into()))
            }
            ["cancel", request_id] => Ok(Handle::Cancel(service.cancel(
                auth.session_id,
                request_id,
                now,
            )?)),
            ["request", ..] if self.profile == TransportProfile::Simulation => {
                submit_fields(service, auth, &fields[3..], now)
            }
            ["hook", provider, provider_id, ..] if self.profile == TransportProfile::Simple => {
                let key = service.live_key(auth.session_id, now)?;
                if key.provider != provider || key.provider_id != provider_id {
                    return Err("provider session identity mismatch".into());
                }
                submit_fields(service, auth, &fields[5..], now)
            }
            _ => Err("adapter command not allowed".into()),
        }
    }

    fn handle_discovery_hook(
        &mut self,
        service: &mut Service,
        token: &str,
        command_fields: &[&str],
        now: Moment,
    ) -> Result<Handle> {
        if let ["register-hook", provider, provider_id, cwd_raw, rest @ ..] = command_fields {
            if rest.len() > 1 {
                return Err("invalid register-hook fields".into());
            }
            let canonical_cwd = PathBuf::from(cwd_raw).canonicalize()?;
            let scope = detect_git_root(&canonical_cwd).unwrap_or(canonical_cwd);
            let key = SessionKey::new(provider, provider_id, scope)?;
            let id = service.register(&key, now)?;
            if self.revoked_discovery.contains(&id) {
                return Err("capability revoked".into());
            }
            if let Some(branch) = detect_git_branch(&key.scope) {
                let _ = service.metadata(id, "branch", Some(&branch));
            }
            if let Some(name) = rest.first().copied()
                && !name.is_empty()
                && name != "-"
            {
                let _ = service.rename(id, name);
            }
            return Ok(Handle::Reply(format!("OK\tregistered\t{id}")));
        }

        let ["hook", provider, provider_id, request_fields @ ..] = command_fields else {
            return Err("adapter command not allowed".into());
        };
        if request_fields.len() != 7 {
            return Err("invalid request fields".into());
        }
        let canonical_cwd = PathBuf::from(request_fields[6]).canonicalize()?;
        let statuses = service.status(now)?;
        let matching_live: Vec<_> = statuses
            .iter()
            .filter(|row| {
                row.live
                    && !self.revoked_discovery.contains(&row.session.id)
                    && row.session.key.provider == *provider
                    && row.session.key.provider_id == *provider_id
            })
            .collect();
        let existing_live = matching_live
            .iter()
            .copied()
            .filter(|row| canonical_cwd.starts_with(&row.session.key.scope))
            .max_by_key(|row| row.session.key.scope.as_os_str().len())
            .or_else(|| {
                if matching_live.len() == 1 && matching_live[0].active_mode == Mode::All {
                    Some(matching_live[0])
                } else {
                    None
                }
            })
            .map(|row| row.session.id);

        let Some(session_id) = existing_live else {
            return Err("session not registered (opt in with /artemis)".into());
        };
        if self.revoked_discovery.contains(&session_id) {
            return Err("capability revoked".into());
        }
        let auth = Authorized {
            session_id,
            token: token.into(),
            discovery: true,
        };
        submit_fields(service, auth, request_fields, now)
    }

    /// Deliver a single simulation result to the original waiting connection.
    pub fn publish(&mut self, resolutions: &[Resolution]) {
        let profile = self.profile;
        self.clients.retain_mut(|client| {
            let State::Waiting(waiting) = &client.state else {
                return true;
            };
            let Some(result) = resolutions.iter().find(|result| {
                result.session_id == waiting.authorized.session_id
                    && result.request_id == waiting.request_id
            }) else {
                return true;
            };
            let outcome = match (result.approved, profile) {
                (true, TransportProfile::Simple) => "APPROVAL",
                (true, TransportProfile::Simulation) => "SIMULATED_APPROVAL",
                (false, _) => "FALLBACK",
            };
            respond(
                &mut client.stream,
                &format!("{outcome}\t{}", safe_reason(&result.reason)),
            );
            false
        });
    }
}

impl Drop for IpcServer {
    fn drop(&mut self) {
        let owns_socket = fs::symlink_metadata(&self.socket_path).is_ok_and(|metadata| {
            metadata.file_type().is_socket()
                && (metadata.dev(), metadata.ino()) == self.socket_identity
        });
        if owns_socket {
            let _ = fs::remove_file(&self.socket_path);
        }
    }
}

fn submit_fields(
    service: &mut Service,
    auth: Authorized,
    fields: &[&str],
    now: Moment,
) -> Result<Handle> {
    let [
        request_id,
        tool,
        category,
        command,
        operation,
        eligibility,
        cwd,
    ] = fields
    else {
        return Err("invalid request fields".into());
    };
    let request = Request {
        id: (*request_id).into(),
        tool: (*tool).into(),
        category: (*category).into(),
        command_type: (*command != "-").then(|| (*command).into()),
        operation: (*operation != "-").then(|| (*operation).into()),
        eligibility: Eligibility::parse(eligibility)?,
        cwd: PathBuf::from(cwd),
    };
    match service.submit(auth.session_id, request, now)? {
        Submission::Pending => Ok(Handle::Wait(Waiting {
            authorized: auth,
            request_id: (*request_id).into(),
        })),
        Submission::Fallback(reason) => {
            Ok(Handle::Reply(format!("FALLBACK\t{}", safe_reason(&reason))))
        }
        Submission::Duplicate => Ok(Handle::Reply("FALLBACK\tduplicate".into())),
    }
}

enum Handle {
    Reply(String),
    Wait(Waiting),
    Cancel(Resolution),
}

enum Frame {
    Incomplete,
    Complete(String),
    Invalid,
    Disconnected,
}

fn read_frame(
    stream: &mut UnixStream,
    bytes: &mut Vec<u8>,
    deadline: Instant,
    now: Instant,
) -> Frame {
    if now >= deadline {
        return Frame::Invalid;
    }
    let mut chunk = [0u8; 1024];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => return Frame::Disconnected,
            Ok(count) => {
                bytes.extend_from_slice(&chunk[..count]);
                if bytes.len() > MAX_FRAME_BYTES {
                    return Frame::Invalid;
                }
                if let Some(newline) = bytes.iter().position(|byte| *byte == b'\n') {
                    if newline + 1 != bytes.len() {
                        return Frame::Invalid;
                    }
                    let Ok(frame) = std::str::from_utf8(&bytes[..newline]) else {
                        return Frame::Invalid;
                    };
                    if frame.chars().any(|ch| ch.is_control() && ch != '\t') {
                        return Frame::Invalid;
                    }
                    return Frame::Complete(frame.to_owned());
                }
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Frame::Incomplete,
            Err(_) => return Frame::Disconnected,
        }
    }
}

fn safe_reason(reason: &str) -> String {
    reason
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .take(1024)
        .collect()
}

fn respond(stream: &mut UnixStream, reply: &str) {
    // One bounded line. A partial write or disconnect must be treated as fallback by clients.
    let _ = stream.write_all(format!("{reply}\n").as_bytes());
}

/// Send one bounded adapter frame and keep the connection open while the timer runs.
pub fn adapter_request(
    socket: &Path,
    session_id: i64,
    token: &str,
    fields: &[String],
) -> Result<String> {
    if token.len() != 64 || !token.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("invalid adapter capability".into());
    }
    if fields.is_empty()
        || fields
            .iter()
            .any(|field| field.chars().any(char::is_control))
    {
        return Err("invalid adapter fields".into());
    }
    let frame = format!("{session_id}\t{token}\t{}\n", fields.join("\t"));
    if frame.len() > MAX_FRAME_BYTES {
        return Err("adapter frame exceeds limit".into());
    }
    let mut stream = UnixStream::connect(socket)?;
    stream.set_read_timeout(Some(Duration::from_secs(65)))?;
    stream.set_write_timeout(Some(READ_TIMEOUT))?;
    stream.write_all(frame.as_bytes())?;
    let mut response = String::new();
    stream
        .take(MAX_FRAME_BYTES as u64 + 1)
        .read_to_string(&mut response)?;
    if response.len() > MAX_FRAME_BYTES
        || !response.ends_with('\n')
        || response[..response.len() - 1].contains('\n')
    {
        return Err("incomplete or invalid adapter response".into());
    }
    Ok(response.trim_end_matches('\n').to_owned())
}

/// Read one capability from a private regular file provisioned by the controller.
pub fn read_capability(path: &Path) -> Result<String> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_file() || metadata.permissions().mode() & 0o777 != 0o600 {
        return Err("capability file must be a non-symlink regular file with mode 0600".into());
    }
    let mut text = String::new();
    File::open(path)?.take(66).read_to_string(&mut text)?;
    if text.len() != 65 || !text.ends_with('\n') {
        return Err("invalid capability file".into());
    }
    let token = text.trim_end_matches('\n');
    if !token.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("invalid capability file".into());
    }
    Ok(token.into())
}

const MAX_CONTROL_RESPONSE_BYTES: usize = 256 * 1024;

fn generate_token() -> Result<String> {
    let mut bytes = [0u8; 32];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn constant_time_eq(left: &str, right: &str) -> bool {
    if left.len() != right.len() {
        return false;
    }
    left.bytes()
        .zip(right.bytes())
        .fold(0u8, |diff, (a, b)| diff | (a ^ b))
        == 0
}

/// Remove a leftover socket only if no live daemon is listening on it.
pub fn remove_stale_socket(path: &Path) -> Result<()> {
    let Ok(metadata) = fs::symlink_metadata(path) else {
        return Ok(());
    };
    if !metadata.file_type().is_socket() {
        return Err("socket path exists and is not a Unix socket".into());
    }
    match UnixStream::connect(path) {
        Ok(_) => Err("another artemis daemon is already running".into()),
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::ConnectionRefused | io::ErrorKind::NotFound
            ) =>
        {
            fs::remove_file(path)?;
            Ok(())
        }
        Err(error) => Err(error.into()),
    }
}

struct ControlClient {
    stream: UnixStream,
    bytes: Vec<u8>,
    deadline: Instant,
}

/// Private user-level control socket for CLI controller commands against a background daemon.
pub struct ControlServer {
    listener: UnixListener,
    socket_path: PathBuf,
    socket_identity: (u64, u64),
    clients: Vec<ControlClient>,
}

impl ControlServer {
    pub fn bind(directory: &Path) -> Result<Self> {
        match DirBuilder::new().mode(0o700).create(directory) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error.into()),
        }
        let metadata = fs::symlink_metadata(directory)?;
        if !metadata.is_dir() || metadata.permissions().mode() & 0o777 != 0o700 {
            return Err("IPC directory must be a private, non-symlink directory (0700)".into());
        }
        let socket_path = directory.canonicalize()?.join("control.sock");
        let listener = UnixListener::bind(&socket_path)?;
        let metadata = fs::symlink_metadata(&socket_path)?;
        fs::set_permissions(&socket_path, Permissions::from_mode(0o600))?;
        listener.set_nonblocking(true)?;
        Ok(Self {
            listener,
            socket_path,
            socket_identity: (metadata.dev(), metadata.ino()),
            clients: Vec::new(),
        })
    }

    pub fn socket_path(&self) -> &Path {
        &self.socket_path
    }

    /// Accept and return complete single-line controller commands.
    pub fn poll_commands(&mut self, now: Moment) -> Result<Vec<(UnixStream, String)>> {
        for _ in 0..MAX_CONNECTIONS {
            match self.listener.accept() {
                Ok((stream, _)) => {
                    if self.clients.len() >= MAX_CONNECTIONS {
                        continue;
                    }
                    stream.set_nonblocking(true)?;
                    self.clients.push(ControlClient {
                        stream,
                        bytes: Vec::new(),
                        deadline: now.monotonic + READ_TIMEOUT,
                    });
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                Err(error) => return Err(error.into()),
            }
        }
        let mut ready = Vec::new();
        for mut client in std::mem::take(&mut self.clients) {
            match read_frame(
                &mut client.stream,
                &mut client.bytes,
                client.deadline,
                now.monotonic,
            ) {
                Frame::Incomplete => self.clients.push(client),
                Frame::Complete(command) => ready.push((client.stream, command)),
                Frame::Invalid => {
                    let _ = client.stream.write_all(b"error: invalid control frame\n");
                }
                Frame::Disconnected => {}
            }
        }
        Ok(ready)
    }
}

impl Drop for ControlServer {
    fn drop(&mut self) {
        let owns_socket = fs::symlink_metadata(&self.socket_path).is_ok_and(|metadata| {
            metadata.file_type().is_socket()
                && (metadata.dev(), metadata.ino()) == self.socket_identity
        });
        if owns_socket {
            let _ = fs::remove_file(&self.socket_path);
        }
    }
}

/// Write a response body back to a connected controller client.
pub fn control_reply(stream: &mut UnixStream, body: &str) {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_write_timeout(Some(READ_TIMEOUT));
    let _ = stream.write_all(body.as_bytes());
}

/// Send one controller command (tab-delimited arguments) to the running daemon.
pub fn control_request_args(socket: &Path, args: &[String]) -> Result<String> {
    if args.is_empty()
        || args
            .iter()
            .any(|arg| arg.chars().any(char::is_control))
    {
        return Err("invalid control command".into());
    }
    let frame = format!("{}\n", args.join("\t"));
    if frame.len() > MAX_FRAME_BYTES {
        return Err("control command exceeds frame limit".into());
    }
    let mut stream = UnixStream::connect(socket).map_err(|_| {
        format!(
            "artemis daemon is not running (could not connect to {})",
            socket.display()
        )
    })?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    stream.set_write_timeout(Some(READ_TIMEOUT))?;
    stream.write_all(frame.as_bytes())?;
    let mut response = String::new();
    stream
        .take(MAX_CONTROL_RESPONSE_BYTES as u64)
        .read_to_string(&mut response)?;
    Ok(response)
}

/// Send one whitespace-delimited controller command to the running daemon.
pub fn control_request(socket: &Path, command: &str) -> Result<String> {
    let args: Vec<String> = command.split_whitespace().map(str::to_owned).collect();
    control_request_args(socket, &args)
}
