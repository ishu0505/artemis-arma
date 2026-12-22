use artemis_arma::{
    Result,
    adapters::{MAX_HOOK_BYTES, decode_hook, decode_register_trigger, provider_response},
    install::{InstallOptions, UninstallOptions, install, uninstall},
    ipc::{
        ControlServer, IpcServer, TransportProfile, adapter_request, control_reply,
        control_request, control_request_args, read_capability, remove_stale_socket,
    },
    model::{Effect, Eligibility, Mode, Moment, ProviderOutcome, Request, Rule, SessionKey},
    paths::UserPaths,
    service::{Resolution, Service, Submission},
    tui::run_tui,
    web::run_web,
};
use serde_json::json;
use std::{
    fs::{self, DirBuilder, Permissions},
    io::{self, BufRead, Read, Write},
    os::unix::fs::{DirBuilderExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};

static STOP_REQUESTED: AtomicBool = AtomicBool::new(false);

extern "C" fn handle_termination_signal(_sig: i32) {
    STOP_REQUESTED.store(true, Ordering::Relaxed);
}

fn install_signal_handlers() {
    const SIGINT: i32 = 2;
    const SIGTERM: i32 = 15;
    unsafe extern "C" {
        fn signal(sig: i32, handler: extern "C" fn(i32)) -> usize;
    }
    STOP_REQUESTED.store(false, Ordering::Relaxed);
    unsafe {
        signal(SIGINT, handle_termination_signal);
        signal(SIGTERM, handle_termination_signal);
    }
}

const USAGE: &str = "Usage:
  artemis-arma daemon
  artemis-arma ui [--path <filter>] [--search <query>]
  artemis-arma web [--port <port>] [--no-open] [--path <filter>] [--search <query>]
  artemis-arma status | watch | stop
  artemis-arma mode <session> <native|all|whitelist> [delay-ms]
  artemis-arma off <session|all>
  artemis-arma cancel <session> <request-id>
  artemis-arma rename <session> <name>
  artemis-arma deregister <session|idle>
  artemis-arma rule add <global|session> <allow|block|suppress> <tool|category|command|operation|cwd> <value>
  artemis-arma rule remove <global|session> <field> <value>
  artemis-arma rules <global|session>
  artemis-arma history [session|provider|tool|category|operation|outcome|provider-outcome <value>]
  artemis-arma install [--profile simple] [--providers claude,codex,agy] [--no-service] [--dry-run]
  artemis-arma uninstall [--keep-config] [--remove-data] [--dry-run]
  artemis-arma hook <codex|claude|agy> [socket-path session-id capability-file]
  artemis-arma hook-register <codex|claude|agy>
  artemis-arma profiles
  artemis-arma simulate [database-path]
  artemis-arma serve-sim [database-path] [socket-directory]
  artemis-arma serve-local [database-path] [socket-directory]
  artemis-arma adapter-sim <socket-path> <session-id> <adapter-command> [fields]";

const HELP: &str = "Controller commands:
  register <codex|claude|agy> <provider-session-id> <absolute-worktree>
  rename <session> <name>
  metadata <session> <terminal|branch|activity> <value|->
  status
  issue-token <session> (serve-sim only)
  issue-file <session> <new-capability-file> (serve-local only)
  revoke-token <session>
  heartbeat <session>
  mode <session> <native|all|whitelist> [delay-ms]
  off <session|all>
  close <session>
  rule add <global|session> <allow|block|suppress> <tool|category|command|operation|cwd> <value>
  rule remove <global|session> <field> <value>
  rules <global|session>
  request <session> <request-id> <tool> <category> <command-type|-> <operation|-> <eligible|ineligible|uncertain> [cwd] (simulation only)
  cancel <session> <request-id>
  observe <session> <request-id> <manual|denied|cancelled|executed> <latency-ms|-> (simulation only)
  history [session|provider|tool|category|operation|outcome|provider-outcome <value>]
  help
  quit";

fn main() {
    if let Err(error) = run() {
        eprintln!("artemis: {error}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let Some(command) = args.next() else {
        println!("{USAGE}");
        return Ok(());
    };
    match command.as_str() {
        "adapter-sim" => run_adapter(args),
        "hook" => run_hook(args),
        "hook-register" => run_hook_register(args),
        "profiles" => {
            println!("simple: available\nprotected: planned, not yet available");
            Ok(())
        }
        "daemon" => run_daemon(args),
        "install" => run_install(args),
        "uninstall" => run_uninstall(args),
        "ui" | "tui" => run_ui(args),
        "web" => run_web_cli(args),
        "watch" => run_watch(),
        "status" | "status-json" | "mode" | "off" | "cancel" | "rename" | "close" | "deregister"
        | "metadata" | "rule" | "rules" | "rules-json" | "history" | "history-json" | "stop"
        | "register" | "heartbeat" => {
            let paths = UserPaths::resolve()?;
            let mut full = vec![command];
            full.extend(args);
            let response = control_request_args(&paths.control_socket(), &full)?;
            print!("{response}");
            if response.starts_with("error:") {
                std::process::exit(1);
            }
            Ok(())
        }
        "simulate" => run_interactive(None, args),
        "serve-sim" => run_interactive(Some(TransportProfile::Simulation), args),
        "serve-local" => run_interactive(Some(TransportProfile::Simple), args),
        "help" | "--help" | "-h" => {
            println!("{USAGE}");
            Ok(())
        }
        _ => Err(format!("unknown command '{command}'; run `artemis-arma --help`").into()),
    }
}

fn run_daemon(mut args: impl Iterator<Item = String>) -> Result<()> {
    if args.next().is_some() {
        return Err("daemon takes no positional arguments (use ARTEMIS_DATA_DIR / ARTEMIS_RUNTIME_DIR to override paths)".into());
    }
    let paths = UserPaths::resolve()?;
    ensure_private_dir(&paths.data_dir)?;
    ensure_private_dir(&paths.runtime_dir)?;
    remove_stale_socket(&paths.agent_socket())?;
    remove_stale_socket(&paths.control_socket())?;

    let mut service = Service::open(&paths.db_path(), Moment::now()?)?;
    let mut ipc = IpcServer::bind_simple(&paths.runtime_dir)?;
    ipc.issue_discovery_file(&paths.hook_capability_file())?;
    let mut control = ControlServer::bind(&paths.runtime_dir)?;
    install_signal_handlers();

    eprintln!(
        "artemis daemon started (profile=simple db={} agent={} control={})",
        paths.db_path().display(),
        ipc.socket_path().display(),
        control.socket_path().display()
    );

    let mut running = true;
    while running && !STOP_REQUESTED.load(Ordering::Relaxed) {
        let now = Moment::now()?;
        for (mut stream, line) in control.poll_commands(now)? {
            let parts: Vec<&str> = if line.contains('\t') {
                line.split('\t').collect()
            } else {
                line.split_whitespace().collect()
            };
            if parts.first().copied() == Some("stop") {
                control_reply(&mut stream, "artemis daemon stopping\n");
                running = false;
                break;
            }
            let mut buffer = Vec::new();
            let mut wrapped = Some(ipc);
            let result = execute_args(&mut service, &mut wrapped, &parts, now, &mut buffer);
            ipc = wrapped.expect("ipc server present");
            match result {
                Ok(()) => control_reply(&mut stream, &String::from_utf8_lossy(&buffer)),
                Err(error) => {
                    if error.downcast_ref::<rusqlite::Error>().is_some() {
                        return Err(error);
                    }
                    control_reply(&mut stream, &format!("error: {error}\n"));
                }
            }
        }
        let now = Moment::now()?;
        let resolutions = ipc.poll(&mut service, now)?;
        ipc.publish(&resolutions);
        let advanced = service.advance(now)?;
        ipc.publish(&advanced);
        thread::sleep(Duration::from_millis(10));
    }

    let shutdown = service.shutdown(Moment::now()?)?;
    ipc.publish(&shutdown);
    let _ = fs::remove_file(paths.hook_capability_file());
    eprintln!("artemis daemon stopped");
    Ok(())
}

fn run_ui(mut args: impl Iterator<Item = String>) -> Result<()> {
    let mut filter = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--path" => {
                let raw = args.next().ok_or("missing value for --path")?;
                let resolved = Path::new(&raw)
                    .canonicalize()
                    .ok()
                    .and_then(|p| p.to_str().map(str::to_owned))
                    .unwrap_or(raw);
                filter = Some(resolved);
            }
            "--filter" | "--search" => {
                filter = Some(args.next().ok_or("missing value for --search/--filter")?);
            }
            other => return Err(format!("unknown ui option: {other}").into()),
        }
    }
    let paths = UserPaths::resolve()?;
    run_tui(
        &paths.control_socket(),
        Some(paths.pinned_sessions_path()),
        filter,
    )
}

fn run_web_cli(mut args: impl Iterator<Item = String>) -> Result<()> {
    let mut port: u16 = 0;
    let mut open_browser = true;
    let mut filter = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--port" => {
                let raw = args.next().ok_or("missing value for --port")?;
                port = raw.parse().map_err(|_| "invalid port number")?;
            }
            "--no-open" => open_browser = false,
            "--path" => {
                let raw = args.next().ok_or("missing value for --path")?;
                let resolved = Path::new(&raw)
                    .canonicalize()
                    .ok()
                    .and_then(|p| p.to_str().map(str::to_owned))
                    .unwrap_or(raw);
                filter = Some(resolved);
            }
            "--filter" | "--search" => {
                filter = Some(args.next().ok_or("missing value for --search/--filter")?);
            }
            other => return Err(format!("unknown web option: {other}").into()),
        }
    }
    let paths = UserPaths::resolve()?;
    install_signal_handlers();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_watcher = Arc::clone(&stop);
    thread::spawn(move || {
        while !stop_watcher.load(Ordering::Relaxed) {
            if STOP_REQUESTED.load(Ordering::Relaxed) {
                stop_watcher.store(true, Ordering::Relaxed);
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
    });
    run_web(
        paths.control_socket(),
        Some(paths.pinned_sessions_path()),
        port,
        filter,
        open_browser,
        stop,
    )
}

fn run_watch() -> Result<()> {
    let paths = UserPaths::resolve()?;
    let socket = paths.control_socket();
    loop {
        let output = control_request(&socket, "status")?;
        print!("\x1b[2J\x1b[HArtemis Arma — live status (Ctrl+C to exit)\n\n{output}");
        io::stdout().flush()?;
        thread::sleep(Duration::from_millis(250));
    }
}

fn run_install(mut args: impl Iterator<Item = String>) -> Result<()> {
    let mut providers = vec!["claude".into(), "codex".into(), "agy".into()];
    let mut install_service = true;
    let mut dry_run = false;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--profile" => {
                let profile = args.next().ok_or("missing value for --profile")?;
                if profile != "simple" {
                    return Err("only the 'simple' profile is currently available".into());
                }
            }
            "--providers" => {
                let raw = args.next().ok_or("missing value for --providers")?;
                providers = raw
                    .split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .collect();
            }
            "--no-service" => install_service = false,
            "--dry-run" => dry_run = true,
            other => return Err(format!("unknown install option: {other}").into()),
        }
    }
    let paths = UserPaths::resolve()?;
    let notes = install(
        &paths,
        &InstallOptions {
            providers,
            install_service,
            dry_run,
            source_binary: None,
        },
    )?;
    for note in notes {
        println!("{note}");
    }
    Ok(())
}

fn run_uninstall(args: impl Iterator<Item = String>) -> Result<()> {
    let mut keep_config = false;
    let mut remove_data = false;
    let mut dry_run = false;
    for arg in args {
        match arg.as_str() {
            "--keep-config" => keep_config = true,
            "--remove-data" => remove_data = true,
            "--dry-run" => dry_run = true,
            other => return Err(format!("unknown uninstall option: {other}").into()),
        }
    }
    let paths = UserPaths::resolve()?;
    let notes = uninstall(
        &paths,
        &UninstallOptions {
            keep_config,
            remove_data,
            dry_run,
        },
    )?;
    for note in notes {
        println!("{note}");
    }
    Ok(())
}

fn run_interactive(
    profile: Option<TransportProfile>,
    mut args: impl Iterator<Item = String>,
) -> Result<()> {
    let default_db = if profile == Some(TransportProfile::Simple) {
        "runtime/artemis-local.sqlite"
    } else {
        "runtime/artemis-sim.sqlite"
    };
    let path = PathBuf::from(args.next().unwrap_or_else(|| default_db.into()));
    let socket_directory = profile.map(|profile| {
        let default_dir = if profile == TransportProfile::Simple {
            "runtime/local-ipc"
        } else {
            "runtime/ipc"
        };
        PathBuf::from(args.next().unwrap_or_else(|| default_dir.into()))
    });
    if args.next().is_some() {
        return Err("unexpected argument".into());
    }
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent)?;
    }
    let mut service = Service::open(&path, Moment::now()?)?;
    let mut ipc = match socket_directory {
        Some(directory) => {
            if let Some(parent) = directory
                .parent()
                .filter(|parent| !parent.as_os_str().is_empty())
            {
                fs::create_dir_all(parent)?;
            }
            let server = if profile == Some(TransportProfile::Simple) {
                IpcServer::bind_simple(&directory)?
            } else {
                IpcServer::bind(&directory)?
            };
            println!(
                "{} adapter socket: {}",
                server.profile().name(),
                server.socket_path().display()
            );
            Some(server)
        }
        None => None,
    };
    println!(
        "Artemis profile: {} — {}",
        profile.map_or("simulation", TransportProfile::name),
        path.display()
    );
    println!("{HELP}");
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        for line in io::stdin().lock().lines() {
            if sender.send(line).is_err() {
                return;
            }
        }
    });
    let mut stdout = io::stdout();
    loop {
        match receiver.recv_timeout(Duration::from_millis(10)) {
            Ok(line) => {
                let line = line?;
                if line.trim() == "quit" {
                    break;
                }
                if let Err(error) =
                    execute(&mut service, &mut ipc, line.trim(), Moment::now()?, &mut stdout)
                {
                    if error.downcast_ref::<rusqlite::Error>().is_some() {
                        return Err(error);
                    }
                    eprintln!("error: {error}");
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
        let now = Moment::now()?;
        if let Some(server) = ipc.as_mut() {
            let resolutions = server.poll(&mut service, now)?;
            show_resolutions(&mut ipc, resolutions, &mut stdout)?;
        }
        let advanced = service.advance(now)?;
        show_resolutions(&mut ipc, advanced, &mut stdout)?;
        stdout.flush()?;
    }
    let shutdown = service.shutdown(Moment::now()?)?;
    show_resolutions(&mut ipc, shutdown, &mut stdout)?;
    Ok(())
}

fn ensure_private_dir(path: &Path) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    match DirBuilder::new().mode(0o700).create(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            fs::set_permissions(path, Permissions::from_mode(0o700))?;
            Ok(())
        }
        Err(error) => Err(error.into()),
    }
}

fn run_adapter(mut args: impl Iterator<Item = String>) -> Result<()> {
    let socket = PathBuf::from(args.next().ok_or("missing socket path")?);
    let id = args.next().ok_or("missing session ID")?.parse()?;
    let fields: Vec<_> = args.collect();
    let mut token = String::new();
    io::stdin().lock().take(66).read_line(&mut token)?;
    if !token.ends_with('\n') {
        return Err("provide the capability on stdin followed by a newline".into());
    }
    let response = adapter_request(&socket, id, token.trim_end_matches(['\r', '\n']), &fields)?;
    println!("{response}");
    Ok(())
}

fn run_hook(mut args: impl Iterator<Item = String>) -> Result<()> {
    let provider = args.next().unwrap_or_default();
    let approved = forward_hook(&provider, args).unwrap_or(false);
    println!("{}", provider_response(&provider, approved));
    Ok(())
}

fn run_hook_register(mut args: impl Iterator<Item = String>) -> Result<()> {
    let provider = args.next().unwrap_or_default();
    let _ = forward_register_hook(&provider);
    println!("{{}}");
    Ok(())
}

fn forward_register_hook(provider: &str) -> Result<()> {
    let mut input = Vec::new();
    io::stdin()
        .lock()
        .take((MAX_HOOK_BYTES + 1) as u64)
        .read_to_end(&mut input)?;
    let Some(trigger) = decode_register_trigger(provider, &input)? else {
        return Ok(());
    };
    let paths = UserPaths::resolve()?;
    let token = read_capability(&paths.hook_capability_file())?;
    let mut fields = vec![
        "register-hook".into(),
        trigger.provider,
        trigger.provider_id,
        trigger
            .cwd
            .to_str()
            .ok_or("non-UTF-8 request scope")?
            .into(),
    ];
    if let Some(name) = trigger.name {
        fields.push(name);
    }
    let _ = adapter_request(&paths.agent_socket(), 0, &token, &fields)?;
    Ok(())
}

fn forward_hook(provider: &str, mut args: impl Iterator<Item = String>) -> Result<bool> {
    let (socket, session_id, capability_file) = match args.next() {
        None => {
            let paths = UserPaths::resolve()?;
            (paths.agent_socket(), 0, paths.hook_capability_file())
        }
        Some(socket_arg) => {
            let socket = PathBuf::from(socket_arg);
            let session_id = args.next().ok_or("missing registry session ID")?.parse()?;
            let capability_file = PathBuf::from(args.next().ok_or("missing capability file")?);
            if args.next().is_some() {
                return Err("unexpected hook argument".into());
            }
            (socket, session_id, capability_file)
        }
    };
    let mut input = Vec::new();
    io::stdin()
        .lock()
        .take((MAX_HOOK_BYTES + 1) as u64)
        .read_to_end(&mut input)?;
    let normalized = decode_hook(provider, &input)?;
    let token = read_capability(&capability_file)?;
    let request = normalized.request;
    let fields = vec![
        "hook".into(),
        normalized.provider,
        normalized.provider_id,
        request.id,
        request.tool,
        request.category,
        request.command_type.unwrap_or_else(|| "-".into()),
        request.operation.unwrap_or_else(|| "-".into()),
        request.eligibility.name().into(),
        request
            .cwd
            .to_str()
            .ok_or("non-UTF-8 request scope")?
            .into(),
    ];
    let response = adapter_request(&socket, session_id, &token, &fields)?;
    Ok(response
        .strip_prefix("APPROVAL\t")
        .is_some_and(|reason| !reason.is_empty()))
}

fn rest<'a>(parts: &mut impl Iterator<Item = &'a str>) -> String {
    parts.collect::<Vec<_>>().join(" ")
}

fn next<'a>(parts: &mut impl Iterator<Item = &'a str>, label: &str) -> Result<&'a str> {
    parts
        .next()
        .ok_or_else(|| format!("missing {label}").into())
}

fn session_scope(value: &str) -> Result<i64> {
    if value == "global" {
        return Ok(0);
    }
    let id: i64 = value.parse()?;
    if id <= 0 {
        return Err("session ID must be positive".into());
    }
    Ok(id)
}

fn show_resolutions(
    ipc: &mut Option<IpcServer>,
    resolutions: Vec<Resolution>,
    out: &mut impl Write,
) -> Result<()> {
    if let Some(server) = ipc.as_mut() {
        server.publish(&resolutions);
    }
    for result in resolutions {
        let live = ipc
            .as_ref()
            .is_some_and(|server| server.profile() == TransportProfile::Simple);
        writeln!(
            out,
            "{}:{} {} ({})",
            result.session_id,
            result.request_id,
            if result.approved && live {
                "provider approval"
            } else if result.approved {
                "simulated approval"
            } else {
                "native fallback"
            },
            result.reason
        )?;
    }
    Ok(())
}

fn execute(
    service: &mut Service,
    ipc: &mut Option<IpcServer>,
    line: &str,
    now: Moment,
    out: &mut impl Write,
) -> Result<()> {
    let args: Vec<&str> = line.split_whitespace().collect();
    execute_args(service, ipc, &args, now, out)
}

fn execute_args(
    service: &mut Service,
    ipc: &mut Option<IpcServer>,
    args: &[&str],
    now: Moment,
    out: &mut impl Write,
) -> Result<()> {
    let mut parts = args.iter().copied();
    let Some(command) = parts.next() else {
        return Ok(());
    };
    match command {
        "help" => writeln!(out, "{HELP}")?,
        "register" => {
            let provider = next(&mut parts, "provider")?;
            let provider_id = next(&mut parts, "provider session ID")?;
            let path = rest(&mut parts);
            if path.is_empty() || !Path::new(&path).is_absolute() {
                return Err("register requires an absolute worktree path".into());
            }
            let key = SessionKey::new(provider, provider_id, path.into())?;
            writeln!(out, "session {}", service.register(&key, now)?)?;
        }
        "rename" => {
            let id = next(&mut parts, "session")?.parse()?;
            service.rename(id, &rest(&mut parts))?;
            writeln!(out, "ok")?;
        }
        "metadata" => {
            let id = next(&mut parts, "session")?.parse()?;
            let field = next(&mut parts, "metadata field")?;
            let value = rest(&mut parts);
            service.metadata(id, field, (value != "-").then_some(value.as_str()))?;
            writeln!(out, "ok")?;
        }
        "issue-token" => {
            let id = next(&mut parts, "session")?.parse()?;
            let server = ipc.as_mut().ok_or("adapter socket is not running")?;
            if server.profile() != TransportProfile::Simulation {
                return Err("use issue-file in the Simple profile".into());
            }
            let token = server.issue_token(service, id, now)?;
            writeln!(out, "adapter capability: {token}")?;
        }
        "issue-file" => {
            let id = next(&mut parts, "session")?.parse()?;
            let path = PathBuf::from(rest(&mut parts));
            let server = ipc.as_mut().ok_or("adapter socket is not running")?;
            if server.profile() != TransportProfile::Simple {
                return Err("issue-file is only available in the Simple profile".into());
            }
            server.issue_file(service, id, &path, now)?;
            writeln!(out, "capability file created: {}", path.display())?;
        }
        "revoke-token" => {
            let id = next(&mut parts, "session")?.parse()?;
            let server = ipc.as_mut().ok_or("adapter socket is not running")?;
            server.revoke_token(id);
            writeln!(out, "ok")?;
        }
        "heartbeat" => {
            service.heartbeat(next(&mut parts, "session")?.parse()?, now)?;
            writeln!(out, "ok")?;
        }
        "status-json" => {
            let profile = ipc
                .as_ref()
                .map_or("simulation", |server| server.profile().name());
            let rows = service.status(now)?;
            let delays: std::collections::HashMap<i64, u64> = rows
                .iter()
                .map(|row| (row.session.id, row.session.delay_ms))
                .collect();
            let sessions: Vec<_> = rows
                .into_iter()
                .map(|row| {
                    let s = row.session;
                    json!({
                        "id": s.id,
                        "provider": s.key.provider,
                        "provider_id": s.key.provider_id,
                        "name": s.name,
                        "scope": s.key.scope.to_string_lossy(),
                        "branch": s.branch,
                        "terminal": s.terminal,
                        "activity": s.activity,
                        "live": row.live,
                        "active_mode": row.active_mode.name(),
                        "saved_mode": s.saved_mode.name(),
                        "delay_ms": s.delay_ms,
                        "pending": row.pending,
                        "last_seen_ms": s.last_seen_ms,
                    })
                })
                .collect();
            let pending: Vec<_> = service
                .pending_status(now)
                .into_iter()
                .map(|p| {
                    json!({
                        "session_id": p.session_id,
                        "request_id": p.request_id,
                        "tool": p.tool,
                        "operation": p.operation,
                        "remaining_ms": p.remaining_ms as u64,
                        "delay_ms": delays.get(&p.session_id).copied().unwrap_or(500),
                    })
                })
                .collect();
            writeln!(
                out,
                "{}",
                json!({
                    "profile": profile,
                    "sessions": sessions,
                    "pending": pending,
                })
            )?;
        }
        "rules-json" => {
            let scope = session_scope(next(&mut parts, "scope")?)?;
            let rules: Vec<_> = service
                .rules(scope)?
                .into_iter()
                .map(|r| {
                    json!({
                        "scope": r.scope,
                        "effect": r.effect.name(),
                        "field": r.field,
                        "value": r.value,
                    })
                })
                .collect();
            writeln!(out, "{}", serde_json::Value::Array(rules))?;
        }
        "history-json" => {
            let limit: usize = parts
                .next()
                .map(str::parse)
                .transpose()?
                .unwrap_or(50)
                .min(200);
            let rows: Vec<_> = service
                .history(now)?
                .into_iter()
                .take(limit)
                .map(|row| {
                    json!({
                        "session_id": row.session_id,
                        "request_id": row.request_id,
                        "provider": row.provider,
                        "session_name": row.session_name,
                        "tool": row.tool,
                        "category": row.category,
                        "operation": row.operation,
                        "mode": row.mode,
                        "outcome": row.outcome,
                        "reason": row.reason,
                        "delay_ms": row.delay_ms,
                        "latency_ms": row.latency_ms,
                    })
                })
                .collect();
            writeln!(out, "{}", serde_json::Value::Array(rows))?;
        }
        "status" => {
            if let Some(server) = ipc.as_ref() {
                writeln!(out, "profile={}", server.profile().name())?;
            }
            let rows = service.status(now)?;
            if rows.is_empty() {
                writeln!(out, "no sessions registered yet")?;
            }
            for row in rows {
                let session = row.session;
                writeln!(
                    out,
                    "{} {} {} {} {} live={} mode={} saved={} delay={}ms pending={} last_seen={}ms",
                    session.id,
                    session.key.provider,
                    session.key.provider_id,
                    session.key.scope.display(),
                    session.name,
                    row.live,
                    row.active_mode.name(),
                    session.saved_mode.name(),
                    session.delay_ms,
                    row.pending,
                    session.last_seen_ms
                )?;
                writeln!(
                    out,
                    "  terminal={} branch={} activity={}",
                    session.terminal.as_deref().unwrap_or("unknown"),
                    session.branch.as_deref().unwrap_or("unknown"),
                    session.activity.as_deref().unwrap_or("unknown")
                )?;
            }
            for pending in service.pending_status(now) {
                writeln!(
                    out,
                    "pending {}:{} {} {} {}ms remaining",
                    pending.session_id,
                    pending.request_id,
                    pending.tool,
                    pending.operation.as_deref().unwrap_or("-"),
                    pending.remaining_ms
                )?;
            }
        }
        "mode" => {
            let id: i64 = next(&mut parts, "session")?.parse()?;
            let mode = Mode::parse(next(&mut parts, "mode")?)?;
            let delay = match parts.next() {
                Some(raw) => raw.parse()?,
                None => service
                    .status(now)?
                    .into_iter()
                    .find(|row| row.session.id == id)
                    .ok_or("unknown session")?
                    .session
                    .delay_ms,
            };
            let resolutions = service.set_mode(id, mode, delay, now)?;
            show_resolutions(ipc, resolutions, out)?;
            writeln!(out, "session {id} mode={} delay={delay}ms", mode.name())?;
        }
        "off" => {
            let scope = next(&mut parts, "session or all")?;
            if scope == "all" {
                let resolutions = service.off_all(now)?;
                show_resolutions(ipc, resolutions, out)?;
                writeln!(out, "all sessions set to native")?;
            } else {
                let id = scope.parse()?;
                let delay = service
                    .status(now)?
                    .into_iter()
                    .find(|row| row.session.id == id)
                    .ok_or("unknown session")?
                    .session
                    .delay_ms;
                let resolutions = service.set_mode(id, Mode::Native, delay, now)?;
                show_resolutions(ipc, resolutions, out)?;
                writeln!(out, "session {id} set to native")?;
            }
        }
        "close" => {
            let id = next(&mut parts, "session")?.parse()?;
            let resolutions = service.close(id, now)?;
            show_resolutions(ipc, resolutions, out)?;
            writeln!(out, "session {id} closed")?;
        }
        "deregister" => {
            let target = next(&mut parts, "session or idle")?;
            if target == "idle" {
                let removed = service.deregister_idle(now)?;
                writeln!(out, "deregistered {removed} idle session(s)")?;
            } else {
                let id: i64 = target.parse()?;
                let resolutions = service.deregister(id, now)?;
                if let Some(server) = ipc.as_mut() {
                    server.revoke_token(id);
                }
                show_resolutions(ipc, resolutions, out)?;
                writeln!(out, "session {id} deregistered")?;
            }
        }
        "rule" => {
            let action = next(&mut parts, "action")?;
            let scope = session_scope(next(&mut parts, "scope")?)?;
            match action {
                "add" => {
                    let effect = Effect::parse(next(&mut parts, "effect")?)?;
                    let field = next(&mut parts, "field")?.to_owned();
                    let value = rest(&mut parts);
                    let resolutions = service.set_rule(
                        Rule {
                            scope,
                            field,
                            value,
                            effect,
                        },
                        now,
                    )?;
                    show_resolutions(ipc, resolutions, out)?;
                    writeln!(out, "ok")?;
                }
                "remove" => {
                    let field = next(&mut parts, "field")?;
                    let value = rest(&mut parts);
                    let resolutions = service.remove_rule(scope, field, &value, now)?;
                    show_resolutions(ipc, resolutions, out)?;
                    writeln!(out, "ok")?;
                }
                _ => return Err("rule action must be add or remove".into()),
            }
        }
        "rules" => {
            for rule in service.rules(session_scope(next(&mut parts, "scope")?)?)? {
                writeln!(
                    out,
                    "{} {} {}={}",
                    rule.scope,
                    rule.effect.name(),
                    rule.field,
                    rule.value
                )?;
            }
        }
        "request" => {
            if ipc
                .as_ref()
                .is_some_and(|server| server.profile() == TransportProfile::Simple)
            {
                return Err("controller request simulation is unavailable in Simple".into());
            }
            let id = next(&mut parts, "session")?.parse()?;
            let request_id = next(&mut parts, "request ID")?.into();
            let tool = next(&mut parts, "tool")?.into();
            let category = next(&mut parts, "category")?.into();
            let command_type = next(&mut parts, "command type")?;
            let operation = next(&mut parts, "operation")?;
            let eligibility = Eligibility::parse(next(&mut parts, "eligibility")?)?;
            let path = rest(&mut parts);
            let cwd = if path.is_empty() {
                service
                    .status(now)?
                    .into_iter()
                    .find(|row| row.session.id == id)
                    .ok_or("unknown session")?
                    .session
                    .key
                    .scope
            } else {
                PathBuf::from(path)
            };
            let request = Request {
                id: request_id,
                tool,
                category,
                command_type: (command_type != "-").then(|| command_type.into()),
                operation: (operation != "-").then(|| operation.into()),
                cwd,
                eligibility,
            };
            match service.submit(id, request, now)? {
                Submission::Pending => writeln!(out, "countdown started")?,
                Submission::Fallback(reason) => writeln!(out, "native fallback ({reason})")?,
                Submission::Duplicate => writeln!(out, "duplicate request; no second decision")?,
            }
        }
        "cancel" => {
            let id = next(&mut parts, "session")?.parse()?;
            let request_id = next(&mut parts, "request ID")?;
            let resolution = service.cancel(id, request_id, now)?;
            show_resolutions(ipc, vec![resolution], out)?;
        }
        "observe" => {
            if ipc
                .as_ref()
                .is_some_and(|server| server.profile() == TransportProfile::Simple)
            {
                return Err("controller outcome simulation is unavailable in Simple".into());
            }
            let id = next(&mut parts, "session")?.parse()?;
            let request_id = next(&mut parts, "request ID")?;
            let outcome = ProviderOutcome::parse(next(&mut parts, "provider outcome")?)?;
            let latency = next(&mut parts, "latency")?;
            let latency = if latency == "-" {
                None
            } else {
                Some(latency.parse()?)
            };
            service.observe_provider_result(id, request_id, outcome, latency, now)?;
            writeln!(out, "ok")?;
        }
        "history" => {
            let filter = match parts.next() {
                Some(field) => Some((field, next(&mut parts, "filter value")?)),
                None => None,
            };
            for row in service.history(now)? {
                let matches = match filter {
                    None => true,
                    Some(("session", value)) => row.session_id == value.parse::<i64>()?,
                    Some(("provider", value)) => row.provider == value,
                    Some(("tool", value)) => row.tool == value,
                    Some(("category", value)) => row.category == value,
                    Some(("operation", value)) => row.operation.as_deref() == Some(value),
                    Some(("outcome", value)) => row.outcome == value,
                    Some(("provider-outcome", value)) => {
                        row.provider_outcome.as_deref() == Some(value)
                    }
                    Some(_) => return Err("invalid history filter".into()),
                };
                if matches {
                    writeln!(out, "{row:?}")?;
                }
            }
        }
        _ => return Err("unknown command; use help".into()),
    }
    Ok(())
}
