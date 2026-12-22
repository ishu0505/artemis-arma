use artemis_arma::{
    Result,
    ipc::{IpcServer, read_capability},
    model::{Mode, Moment, SessionKey},
    service::{Resolution, Service},
};
use std::{
    fs,
    io::{Read, Write},
    os::unix::{fs::PermissionsExt, net::UnixStream},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};

static NEXT_DIRECTORY: AtomicU64 = AtomicU64::new(0);

struct Fixture {
    directory: PathBuf,
    server: IpcServer,
    service: Service,
    now: Moment,
}

impl Fixture {
    fn new() -> Result<Self> {
        Self::new_profile(false)
    }

    fn new_profile(simple: bool) -> Result<Self> {
        let parent = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("runtime");
        fs::create_dir_all(&parent)?;
        let directory = parent.join(format!(
            "ipc-test-{}-{}",
            std::process::id(),
            NEXT_DIRECTORY.fetch_add(1, Ordering::Relaxed)
        ));
        let now = Moment {
            monotonic: Instant::now(),
            wall_ms: 1_800_000_000_000,
        };
        let service = Service::open(Path::new(":memory:"), now)?;
        let server = if simple {
            IpcServer::bind_simple(&directory)?
        } else {
            IpcServer::bind(&directory)?
        };
        Ok(Self {
            directory,
            server,
            service,
            now,
        })
    }

    fn register(&mut self, name: &str) -> Result<(i64, String)> {
        let key = SessionKey::new("codex", name, root())?;
        let id = self.service.register(&key, self.now)?;
        let token = self.server.issue_token(&self.service, id, self.now)?;
        Ok((id, token))
    }

    fn poll(&mut self, ms: u64) -> Result<Vec<Resolution>> {
        let now = Moment {
            monotonic: self.now.monotonic + Duration::from_millis(ms),
            wall_ms: self.now.wall_ms + ms as i64,
        };
        let mut results = self.server.poll(&mut self.service, now)?;
        self.server.publish(&results);
        let advanced = self.service.advance(now)?;
        self.server.publish(&advanced);
        results.extend(advanced);
        Ok(results)
    }

    fn connect(&self, id: i64, token: &str, fields: &str) -> Result<UnixStream> {
        let mut client = UnixStream::connect(self.server.socket_path())?;
        client.set_read_timeout(Some(Duration::from_secs(1)))?;
        client.write_all(format!("{id}\t{token}\t{fields}\n").as_bytes())?;
        Ok(client)
    }

    fn request(&self, id: i64, token: &str, request_id: &str) -> Result<UnixStream> {
        self.connect(
            id,
            token,
            &format!(
                "request\t{request_id}\tBash\tshell\tgit\tgit:status\teligible\t{}",
                root().display()
            ),
        )
    }

    fn cleanup(self) -> Result<()> {
        drop(self.server);
        assert!(!self.directory.join("sim.sock").exists());
        assert!(!self.directory.join("agent.sock").exists());
        fs::remove_dir(self.directory)?;
        Ok(())
    }
}

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .canonicalize()
        .unwrap()
}

fn reply(mut stream: UnixStream) -> Result<String> {
    let mut text = String::new();
    stream.read_to_string(&mut text)?;
    Ok(text)
}

#[test]
fn capability_scope_and_controller_role_are_enforced() -> Result<()> {
    let mut fixture = Fixture::new()?;
    let (a, token_a) = fixture.register("one")?;
    let (b, token_b) = fixture.register("two")?;
    assert_ne!(token_a, token_b);
    assert_eq!(token_a.len(), 64);
    assert_eq!(
        fs::metadata(&fixture.directory)?.permissions().mode() & 0o777,
        0o700
    );
    assert_eq!(
        fs::metadata(fixture.server.socket_path())?
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    assert!(IpcServer::bind(&fixture.directory).is_err());

    let good = fixture.connect(a, &token_a, "status")?;
    let cross_session = fixture.connect(b, &token_a, "status")?;
    let invalid = fixture.connect(a, &"0".repeat(64), "status")?;
    let enable = fixture.connect(a, &token_a, "mode\tall\t5")?;
    let rule = fixture.connect(a, &token_a, "rule\tallow\ttool\tBash")?;
    let issue = fixture.connect(a, &token_a, "issue-token")?;
    let native = fixture.request(a, &token_a, "native")?;
    fixture.poll(0)?;
    assert_eq!(reply(good)?, "OK\tnative\t500\t0\n");
    for denied in [cross_session, invalid, enable, rule, issue] {
        assert_eq!(reply(denied)?, "FALLBACK\tinvalid-or-unauthorized\n");
    }
    assert_eq!(reply(native)?, "FALLBACK\tnative-mode\n");
    assert!(
        fixture
            .service
            .status(fixture.now)?
            .iter()
            .all(|row| row.active_mode == Mode::Native)
    );
    assert!(fixture.service.rules(a)?.is_empty());
    fixture.cleanup()
}

#[test]
fn concurrent_socket_requests_resolve_once_and_can_be_cancelled() -> Result<()> {
    let mut fixture = Fixture::new()?;
    let (a, token_a) = fixture.register("one")?;
    let (b, token_b) = fixture.register("two")?;
    fixture.service.set_mode(a, Mode::All, 500, fixture.now)?;
    fixture.service.set_mode(b, Mode::All, 200, fixture.now)?;
    let first = fixture.request(a, &token_a, "same")?;
    let second = fixture.request(b, &token_b, "same")?;
    let duplicate = fixture.request(a, &token_a, "same")?;
    assert!(fixture.poll(0)?.is_empty());
    assert_eq!(reply(duplicate)?, "FALLBACK\tduplicate\n");
    assert!(fixture.poll(199)?.is_empty());
    let result = fixture.poll(200)?;
    assert_eq!(result.len(), 1);
    assert_eq!(result[0].session_id, b);
    assert_eq!(reply(second)?, "SIMULATED_APPROVAL\tapprove-all\n");
    let cancel = fixture.connect(a, &token_a, "cancel\tsame")?;
    assert_eq!(fixture.poll(250)?.len(), 1);
    assert_eq!(reply(cancel)?, "OK\tcancelled\n");
    assert_eq!(reply(first)?, "FALLBACK\tuser-cancelled\n");
    assert!(fixture.poll(500)?.is_empty());
    fixture.cleanup()
}

#[test]
fn disconnected_and_revoked_clients_cannot_receive_approval() -> Result<()> {
    let mut fixture = Fixture::new()?;
    let (a, token) = fixture.register("one")?;
    fixture.service.set_mode(a, Mode::All, 500, fixture.now)?;
    let client = fixture.request(a, &token, "disconnect")?;
    fixture.poll(0)?;
    drop(client);
    let cancelled = fixture.poll(500)?;
    assert_eq!(cancelled.len(), 1);
    assert!(!cancelled[0].approved);

    let old = fixture.request(a, &token, "rotate")?;
    fixture.poll(501)?;
    let replacement = fixture
        .server
        .issue_token(&fixture.service, a, fixture.now)?;
    let cancelled = fixture.poll(600)?;
    assert_eq!(cancelled.len(), 1);
    assert!(!cancelled[0].approved);
    assert_eq!(reply(old)?, "FALLBACK\tcapability-revoked\n");
    let expired = fixture.connect(a, &token, "status")?;
    let good = fixture.connect(a, &replacement, "status")?;
    fixture.poll(601)?;
    assert_eq!(reply(expired)?, "FALLBACK\tinvalid-or-unauthorized\n");
    assert_eq!(reply(good)?, "OK\tall\t500\t0\n");
    fixture.service.close(a, fixture.now)?;
    let (again, new_token) = fixture.register("one")?;
    assert_eq!(again, a);
    let previous = fixture.connect(a, &replacement, "status")?;
    let current = fixture.connect(a, &new_token, "status")?;
    fixture.poll(602)?;
    assert_eq!(reply(previous)?, "FALLBACK\tinvalid-or-unauthorized\n");
    assert_eq!(reply(current)?, "OK\tnative\t500\t0\n");
    fixture.cleanup()
}

#[test]
fn malformed_frames_timeout_and_do_not_mutate_state() -> Result<()> {
    let mut fixture = Fixture::new()?;
    let (id, token) = fixture.register("one")?;
    let mut oversized = UnixStream::connect(fixture.server.socket_path())?;
    oversized.set_read_timeout(Some(Duration::from_secs(1)))?;
    oversized.write_all(&vec![b'x'; 4097])?;
    fixture.poll(0)?;
    assert_eq!(reply(oversized)?, "FALLBACK\tinvalid-frame\n");
    let mut partial = UnixStream::connect(fixture.server.socket_path())?;
    partial.set_read_timeout(Some(Duration::from_secs(1)))?;
    partial.write_all(format!("{id}\t{token}").as_bytes())?;
    fixture.poll(1)?;
    fixture.poll(2001)?;
    assert_eq!(reply(partial)?, "FALLBACK\tinvalid-frame\n");
    assert_eq!(
        fixture.service.status(fixture.now)?[0].active_mode,
        Mode::Native
    );
    fixture.cleanup()
}

#[test]
fn re_registration_and_shutdown_invalidate_old_capabilities() -> Result<()> {
    let mut fixture = Fixture::new()?;
    let (id, old) = fixture.register("reused")?;
    fixture.service.close(id, fixture.now)?;
    let same = fixture
        .service
        .register(&SessionKey::new("codex", "reused", root())?, fixture.now)?;
    assert_eq!(same, id);
    let reused = fixture.connect(id, &old, "status")?;
    fixture.poll(0)?;
    assert_eq!(reply(reused)?, "FALLBACK\tinvalid-or-unauthorized\n");
    let token = fixture
        .server
        .issue_token(&fixture.service, id, fixture.now)?;
    fixture.service.set_mode(id, Mode::All, 500, fixture.now)?;
    let awaiting = fixture.request(id, &token, "quit")?;
    fixture.poll(1)?;
    let results = fixture.service.shutdown(fixture.now)?;
    fixture.server.publish(&results);
    assert_eq!(reply(awaiting)?, "FALLBACK\tservice-shutdown\n");
    let after_shutdown = fixture.connect(id, &token, "status")?;
    fixture.poll(2)?;
    assert_eq!(
        reply(after_shutdown)?,
        "FALLBACK\tinvalid-or-unauthorized\n"
    );
    fixture.cleanup()
}

#[test]
fn invalid_socket_directory_is_not_modified() -> Result<()> {
    let parent = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("runtime");
    fs::create_dir_all(&parent)?;
    let path = parent.join(format!(
        "ipc-open-{}-{}",
        std::process::id(),
        NEXT_DIRECTORY.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir(&path)?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755))?;
    assert!(IpcServer::bind(&path).is_err());
    assert_eq!(fs::metadata(&path)?.permissions().mode() & 0o777, 0o755);
    fs::remove_dir(path)?;
    Ok(())
}

#[test]
fn simple_profile_uses_exact_provider_identity_and_private_capability_files() -> Result<()> {
    let mut fixture = Fixture::new_profile(true)?;
    let (id, _) = fixture.register("one")?;
    let path = fixture.directory.join("capability");
    fixture
        .server
        .issue_file(&fixture.service, id, &path, fixture.now)?;
    assert!(
        fixture
            .server
            .issue_file(&fixture.service, id, &path, fixture.now)
            .is_err()
    );
    let token = read_capability(&path)?;
    fixture.service.set_mode(id, Mode::All, 5, fixture.now)?;
    let simulated = fixture.request(id, &token, "simulated")?;
    let wrong_provider = fixture.connect(
        id,
        &token,
        &format!(
            "hook\tclaude\tone\twrong-provider\tBash\tshell\tgit\tgit:status\teligible\t{}",
            root().display()
        ),
    )?;
    let wrong_id = fixture.connect(
        id,
        &token,
        &format!(
            "hook\tcodex\ttwo\twrong-id\tBash\tshell\tgit\tgit:status\teligible\t{}",
            root().display()
        ),
    )?;
    let correct = fixture.connect(
        id,
        &token,
        &format!(
            "hook\tcodex\tone\tcorrect\tBash\tshell\tgit\tgit:status\teligible\t{}",
            root().display()
        ),
    )?;
    fixture.poll(0)?;
    for rejected in [simulated, wrong_provider, wrong_id] {
        assert_eq!(reply(rejected)?, "FALLBACK\tinvalid-or-unauthorized\n");
    }
    let decisions = fixture.poll(5)?;
    assert_eq!(decisions.len(), 1);
    assert_eq!(reply(correct)?, "APPROVAL\tapprove-all\n");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644))?;
    assert!(read_capability(&path).is_err());
    fs::remove_file(path)?;
    fixture.cleanup()
}

#[test]
fn discovery_reuses_parent_session_in_subdirectory_and_honors_revoke() -> Result<()> {
    let mut fixture = Fixture::new_profile(true)?;
    let cap_path = fixture.directory.join("hook.cap");
    fixture.server.issue_discovery_file(&cap_path)?;
    let token = read_capability(&cap_path)?;

    let repo_root = root();
    let subdir = repo_root.join("src");

    // 1. Unregistered session hook falls back without auto-registering; explicit register-hook opts in.
    let unreg = fixture.connect(
        0,
        &token,
        &format!(
            "hook\tclaude\tsubdir-sess\treq-0\tBash\tshell\tgit\tgit:status\teligible\t{}",
            repo_root.display()
        ),
    )?;
    fixture.poll(0)?;
    assert_eq!(reply(unreg)?, "FALLBACK\tinvalid-or-unauthorized\n");
    assert_eq!(fixture.service.status(fixture.now)?.len(), 0);

    let reg = fixture.connect(
        0,
        &token,
        &format!("register-hook\tclaude\tsubdir-sess\t{}", repo_root.display()),
    )?;
    fixture.poll(0)?;
    assert!(reply(reg)?.starts_with("OK\tregistered\t"));

    let first = fixture.connect(
        0,
        &token,
        &format!(
            "hook\tclaude\tsubdir-sess\treq-1\tBash\tshell\tgit\tgit:status\teligible\t{}",
            repo_root.display()
        ),
    )?;
    fixture.poll(0)?;
    assert_eq!(reply(first)?, "FALLBACK\tnative-mode\n");
    assert_eq!(fixture.service.status(fixture.now)?.len(), 1);
    let sid = fixture.service.status(fixture.now)?[0].session.id;

    // 2. Enable Approve-all on session 1, then send a discovery hook from a subdirectory.
    fixture.service.set_mode(sid, Mode::All, 5, fixture.now)?;
    let from_subdir = fixture.connect(
        0,
        &token,
        &format!(
            "hook\tclaude\tsubdir-sess\treq-2\tBash\tshell\tgit\tgit:status\teligible\t{}",
            subdir.display()
        ),
    )?;
    fixture.poll(0)?;
    fixture.poll(5)?;
    assert_eq!(reply(from_subdir)?, "APPROVAL\tapprove-all\n");
    assert_eq!(fixture.service.status(fixture.now)?.len(), 1);

    // 3. Revoking session token cancels waiting discovery hook.
    let waiting = fixture.connect(
        0,
        &token,
        &format!(
            "hook\tclaude\tsubdir-sess\treq-3\tBash\tshell\tgit\tgit:status\teligible\t{}",
            subdir.display()
        ),
    )?;
    fixture.poll(6)?;
    fixture.server.revoke_token(sid);
    fixture.poll(12)?;
    assert_eq!(reply(waiting)?, "FALLBACK\tcapability-revoked\n");

    // 4. Replaying register-hook MUST NOT bypass revoke_token on a revoked live session.
    let replay_reg = fixture.connect(
        0,
        &token,
        &format!("register-hook\tclaude\tsubdir-sess\t{}", repo_root.display()),
    )?;
    fixture.poll(13)?;
    assert_eq!(reply(replay_reg)?, "FALLBACK\tinvalid-or-unauthorized\n");

    let after_replay = fixture.connect(
        0,
        &token,
        &format!(
            "hook\tclaude\tsubdir-sess\treq-4\tBash\tshell\tgit\tgit:status\teligible\t{}",
            subdir.display()
        ),
    )?;
    fixture.poll(14)?;
    assert_eq!(reply(after_replay)?, "FALLBACK\tinvalid-or-unauthorized\n");

    fs::remove_file(cap_path)?;
    fixture.cleanup()
}

#[test]
fn discovery_out_of_scope_all_fallback_excludes_revoked_and_rejects_ambiguous() -> Result<()> {
    let mut fixture = Fixture::new_profile(true)?;
    let cap_path = fixture.directory.join("hook.cap");
    fixture.server.issue_discovery_file(&cap_path)?;
    let token = fs::read_to_string(&cap_path)?.trim().to_owned();

    let scope_a = root().join("src");
    let scope_b = root().join("tests");
    let outside = root().parent().unwrap().to_path_buf();

    let s1 = fixture
        .service
        .register(&SessionKey::new("claude", "shared-id", scope_a)?, fixture.now)?;
    let s2 = fixture
        .service
        .register(&SessionKey::new("claude", "shared-id", scope_b)?, fixture.now)?;
    fixture.service.set_mode(s1, Mode::All, 5, fixture.now)?;
    fixture.service.set_mode(s2, Mode::All, 5, fixture.now)?;

    // Ambiguous: two live unrevoked sessions share (claude, shared-id) -> fail closed.
    let ambiguous = fixture.connect(
        0,
        &token,
        &format!(
            "hook\tclaude\tshared-id\treq-amb\tBash\tshell\t-\t-\tuncertain\t{}",
            outside.display()
        ),
    )?;
    fixture.poll(0)?;
    assert_eq!(reply(ambiguous)?, "FALLBACK\tinvalid-or-unauthorized\n");

    // Revoking s1 leaves s2 as the sole live non-revoked Mode::All session -> approves out-of-scope.
    fixture.server.revoke_token(s1);
    let after_revoke = fixture.connect(
        0,
        &token,
        &format!(
            "hook\tclaude\tshared-id\treq-ok\tBash\tshell\t-\t-\tuncertain\t{}",
            outside.display()
        ),
    )?;
    fixture.poll(1)?;
    fixture.poll(7)?;
    assert_eq!(reply(after_revoke)?, "APPROVAL\tapprove-all\n");

    fs::remove_file(cap_path)?;
    fixture.cleanup()
}
