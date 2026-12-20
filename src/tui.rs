use crate::{Result, ipc::control_request_args};
use crossterm::{
    event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers},
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use ratatui::{
    Frame, Terminal,
    backend::CrosstermBackend,
    layout::{Constraint, Direction, Layout},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Cell, Gauge, Paragraph, Row, Table, TableState, Tabs},
};
use serde_json::Value;
use std::{
    io,
    path::Path,
    time::{Duration, Instant},
};

const DELAY_STEPS_MS: &[u64] = &[5, 200, 500, 2000, 5000];
const POLL_INTERVAL: Duration = Duration::from_millis(120);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Tab {
    Pending,
    Rules,
    History,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InputMode {
    Normal,
    Filter,
    Rename,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SessionSnapshot {
    pub id: i64,
    pub provider: String,
    pub provider_id: String,
    pub name: String,
    pub scope: String,
    pub branch: Option<String>,
    pub live: bool,
    pub active_mode: String,
    pub saved_mode: String,
    pub delay_ms: u64,
    pub pending: usize,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PendingSnapshot {
    pub session_id: i64,
    pub request_id: String,
    pub tool: String,
    pub operation: Option<String>,
    pub remaining_ms: u64,
    pub delay_ms: u64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RuleSnapshot {
    pub scope: i64,
    pub effect: String,
    pub field: String,
    pub value: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HistorySnapshot {
    pub session_id: i64,
    pub provider: String,
    pub tool: String,
    pub operation: Option<String>,
    pub mode: String,
    pub outcome: String,
    pub reason: String,
    pub latency_ms: Option<u64>,
}

#[derive(Debug)]
pub struct TuiState {
    pub profile: String,
    pub daemon_online: bool,
    pub banner: Option<String>,
    pub sessions: Vec<SessionSnapshot>,
    pub pending: Vec<PendingSnapshot>,
    pub rules: Vec<RuleSnapshot>,
    pub history: Vec<HistorySnapshot>,
    pub selected_session_id: Option<i64>,
    pub active_tab: Tab,
    pub filter: String,
    pub filter_before_edit: String,
    pub rename_target_id: Option<i64>,
    pub input_mode: InputMode,
    pub input_buffer: String,
}

impl TuiState {
    pub fn new(initial_filter: Option<String>) -> Self {
        Self {
            profile: "simple".into(),
            daemon_online: false,
            banner: None,
            sessions: Vec::new(),
            pending: Vec::new(),
            rules: Vec::new(),
            history: Vec::new(),
            selected_session_id: None,
            active_tab: Tab::Pending,
            filter: initial_filter.unwrap_or_default(),
            filter_before_edit: String::new(),
            rename_target_id: None,
            input_mode: InputMode::Normal,
            input_buffer: String::new(),
        }
    }

    pub fn filtered_sessions(&self) -> Vec<&SessionSnapshot> {
        let needle = self.filter.trim().to_ascii_lowercase();
        if needle.is_empty() {
            return self.sessions.iter().collect();
        }
        self.sessions
            .iter()
            .filter(|s| {
                s.scope.to_ascii_lowercase().contains(&needle)
                    || s.name.to_ascii_lowercase().contains(&needle)
                    || s.provider.to_ascii_lowercase().contains(&needle)
                    || s.provider_id.to_ascii_lowercase().contains(&needle)
                    || s.branch
                        .as_deref()
                        .is_some_and(|b| b.to_ascii_lowercase().contains(&needle))
            })
            .collect()
    }

    pub fn selected_index(&self) -> Option<usize> {
        let visible = self.filtered_sessions();
        if visible.is_empty() {
            return None;
        }
        if let Some(target_id) = self.selected_session_id
            && let Some(pos) = visible.iter().position(|s| s.id == target_id)
        {
            return Some(pos);
        }
        Some(0)
    }

    pub fn selected_session(&self) -> Option<&SessionSnapshot> {
        let visible = self.filtered_sessions();
        let idx = self.selected_index()?;
        Some(visible[idx])
    }

    /// Pending countdown for the currently selected session (single source of truth for UI and `c`).
    pub fn active_pending(&self) -> Option<&PendingSnapshot> {
        let selected = self.selected_session()?;
        self.pending.iter().find(|p| p.session_id == selected.id)
    }

    pub fn sync_selection(&mut self) {
        self.selected_session_id = self.selected_session().map(|s| s.id);
    }

    pub fn move_selection(&mut self, delta: isize) {
        let visible = self.filtered_sessions();
        if visible.is_empty() {
            self.selected_session_id = None;
            return;
        }
        let current = self.selected_index().unwrap_or(0) as isize;
        let next = (current + delta).clamp(0, (visible.len() - 1) as isize) as usize;
        self.selected_session_id = Some(visible[next].id);
    }

    pub fn apply_status_json(&mut self, raw: &str) -> Result<()> {
        let value: Value = serde_json::from_str(raw)?;
        self.profile = value
            .get("profile")
            .and_then(Value::as_str)
            .unwrap_or("simple")
            .to_owned();
        self.sessions = value
            .get("sessions")
            .and_then(Value::as_array)
            .map(|rows| rows.iter().filter_map(parse_session).collect())
            .unwrap_or_default();
        self.pending = value
            .get("pending")
            .and_then(Value::as_array)
            .map(|rows| rows.iter().filter_map(parse_pending).collect())
            .unwrap_or_default();
        self.daemon_online = true;
        self.sync_selection();
        Ok(())
    }

    pub fn apply_rules_json(&mut self, raw: &str) -> Result<()> {
        let value: Value = serde_json::from_str(raw)?;
        self.rules = value
            .as_array()
            .map(|rows| rows.iter().filter_map(parse_rule).collect())
            .unwrap_or_default();
        Ok(())
    }

    pub fn apply_history_json(&mut self, raw: &str) -> Result<()> {
        let value: Value = serde_json::from_str(raw)?;
        self.history = value
            .as_array()
            .map(|rows| rows.iter().filter_map(parse_history).collect())
            .unwrap_or_default();
        Ok(())
    }
}

pub fn next_mode(current: &str) -> &'static str {
    match current {
        "native" => "whitelist",
        "whitelist" => "all",
        _ => "native",
    }
}

pub fn step_delay(current: u64, increase: bool) -> u64 {
    if increase {
        for &step in DELAY_STEPS_MS {
            if step > current {
                return step;
            }
        }
        *DELAY_STEPS_MS.last().unwrap_or(&5000)
    } else {
        for &step in DELAY_STEPS_MS.iter().rev() {
            if step < current {
                return step;
            }
        }
        *DELAY_STEPS_MS.first().unwrap_or(&5)
    }
}

struct TerminalGuard;

impl TerminalGuard {
    fn enter() -> Result<Self> {
        enable_raw_mode()?;
        if let Err(error) = execute!(io::stdout(), EnterAlternateScreen) {
            let _ = disable_raw_mode();
            return Err(error.into());
        }
        Ok(Self)
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
        let _ = execute!(io::stdout(), LeaveAlternateScreen);
    }
}

/// Run the interactive terminal dashboard talking to the background daemon's control socket.
pub fn run_tui(control_socket: &Path, initial_filter: Option<String>) -> Result<()> {
    let _guard = TerminalGuard::enter()?;
    let backend = CrosstermBackend::new(io::stdout());
    let mut terminal = Terminal::new(backend)?;
    let mut state = TuiState::new(initial_filter);
    refresh(&mut state, control_socket);
    let mut last_poll = Instant::now();

    loop {
        terminal.draw(|frame| render(frame, &state))?;
        let timeout = POLL_INTERVAL.saturating_sub(last_poll.elapsed());
        if event::poll(timeout)?
            && let Event::Key(key) = event::read()?
        {
            if handle_key(&mut state, key, control_socket) {
                break;
            }
            refresh(&mut state, control_socket);
            last_poll = Instant::now();
            continue;
        }
        if last_poll.elapsed() >= POLL_INTERVAL {
            refresh(&mut state, control_socket);
            last_poll = Instant::now();
        }
    }
    Ok(())
}

fn refresh(state: &mut TuiState, socket: &Path) {
    match control_request_args(socket, &["status-json".into()]) {
        Ok(raw) => {
            if let Err(error) = state.apply_status_json(&raw) {
                state.banner = Some(format!("invalid status payload: {error}"));
            } else if state
                .banner
                .as_deref()
                .is_some_and(|msg| msg.starts_with("daemon offline"))
            {
                state.banner = None;
            }
        }
        Err(_) => {
            state.daemon_online = false;
            state.sessions.clear();
            state.pending.clear();
            state.rules.clear();
            state.history.clear();
            state.selected_session_id = None;
            state.banner = Some("daemon offline — start with `artemis-arma daemon`".into());
            return;
        }
    }
    match state.active_tab {
        Tab::Pending => {}
        Tab::Rules => {
            let scope = state
                .selected_session()
                .map_or_else(|| "global".into(), |s| s.id.to_string());
            if let Ok(raw) = control_request_args(socket, &["rules-json".into(), scope]) {
                let _ = state.apply_rules_json(&raw);
            }
        }
        Tab::History => {
            if let Ok(raw) = control_request_args(socket, &["history-json".into(), "30".into()]) {
                let _ = state.apply_history_json(&raw);
            }
        }
    }
}

/// Handle one keypress; returns true when the dashboard should exit.
pub fn handle_key(state: &mut TuiState, key: KeyEvent, socket: &Path) -> bool {
    if key.kind != KeyEventKind::Press {
        return false;
    }
    if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
        return true;
    }
    match state.input_mode {
        InputMode::Filter => handle_filter_key(state, key),
        InputMode::Rename => handle_rename_key(state, key, socket),
        InputMode::Normal => handle_normal_key(state, key, socket),
    }
}

fn handle_filter_key(state: &mut TuiState, key: KeyEvent) -> bool {
    match key.code {
        KeyCode::Enter => {
            state.filter = state.input_buffer.clone();
            state.input_mode = InputMode::Normal;
            state.sync_selection();
        }
        KeyCode::Esc => {
            state.filter = state.filter_before_edit.clone();
            state.input_buffer.clear();
            state.input_mode = InputMode::Normal;
            state.sync_selection();
        }
        KeyCode::Backspace => {
            state.input_buffer.pop();
            state.filter = state.input_buffer.clone();
        }
        KeyCode::Char(ch) if !ch.is_control() => {
            state.input_buffer.push(ch);
            state.filter = state.input_buffer.clone();
        }
        _ => {}
    }
    false
}

fn handle_rename_key(state: &mut TuiState, key: KeyEvent, socket: &Path) -> bool {
    match key.code {
        KeyCode::Enter => {
            let new_name = state.input_buffer.trim().to_owned();
            let target_id = state.rename_target_id.take();
            state.input_mode = InputMode::Normal;
            if let Some(id) = target_id
                && !new_name.is_empty()
            {
                let args = vec!["rename".into(), id.to_string(), new_name];
                send_action(state, socket, &args);
            }
        }
        KeyCode::Esc => {
            state.input_buffer.clear();
            state.rename_target_id = None;
            state.input_mode = InputMode::Normal;
        }
        KeyCode::Backspace => {
            state.input_buffer.pop();
        }
        KeyCode::Char(ch) if !ch.is_control() => {
            state.input_buffer.push(ch);
        }
        _ => {}
    }
    false
}

fn handle_normal_key(state: &mut TuiState, key: KeyEvent, socket: &Path) -> bool {
    match key.code {
        KeyCode::Char('q') => return true,
        KeyCode::Up | KeyCode::Char('k') => state.move_selection(-1),
        KeyCode::Down | KeyCode::Char('j') => state.move_selection(1),
        KeyCode::Tab => {
            state.active_tab = match state.active_tab {
                Tab::Pending => Tab::Rules,
                Tab::Rules => Tab::History,
                Tab::History => Tab::Pending,
            };
        }
        KeyCode::Char('1') => state.active_tab = Tab::Pending,
        KeyCode::Char('2') => state.active_tab = Tab::Rules,
        KeyCode::Char('3') => state.active_tab = Tab::History,
        KeyCode::Char('/') => {
            state.filter_before_edit = state.filter.clone();
            state.input_buffer = state.filter.clone();
            state.input_mode = InputMode::Filter;
        }
        KeyCode::Esc => {
            if !state.filter.is_empty() {
                state.filter.clear();
                state.sync_selection();
            }
        }
        KeyCode::Char('r') => {
            if let Some(session) = state.selected_session().cloned() {
                state.rename_target_id = Some(session.id);
                state.input_buffer = session.name;
                state.input_mode = InputMode::Rename;
            }
        }
        KeyCode::Char('m') => {
            if let Some(session) = state.selected_session().cloned() {
                if !session.live {
                    state.banner = Some(format!("session #{} is not live", session.id));
                } else {
                    let next = next_mode(&session.active_mode);
                    let args = vec![
                        "mode".into(),
                        session.id.to_string(),
                        next.into(),
                        session.delay_ms.to_string(),
                    ];
                    send_action(state, socket, &args);
                }
            }
        }
        KeyCode::Char('+') | KeyCode::Char('=') | KeyCode::Char('-') => {
            let increase = !matches!(key.code, KeyCode::Char('-'));
            if let Some(session) = state.selected_session().cloned() {
                if !session.live {
                    state.banner = Some(format!("session #{} is not live", session.id));
                } else {
                    let delay = step_delay(session.delay_ms, increase);
                    let args = vec![
                        "mode".into(),
                        session.id.to_string(),
                        session.active_mode,
                        delay.to_string(),
                    ];
                    send_action(state, socket, &args);
                }
            }
        }
        KeyCode::Char('o') => {
            if let Some(session) = state.selected_session().cloned() {
                let args = vec!["off".into(), session.id.to_string()];
                send_action(state, socket, &args);
            }
        }
        KeyCode::Char('X') => {
            let args = vec!["off".into(), "all".into()];
            send_action(state, socket, &args);
        }
        KeyCode::Char('c') => {
            if let Some(pending) = state.active_pending().cloned() {
                let args = vec![
                    "cancel".into(),
                    pending.session_id.to_string(),
                    pending.request_id,
                ];
                send_action(state, socket, &args);
            }
        }
        _ => {}
    }
    false
}

fn send_action(state: &mut TuiState, socket: &Path, args: &[String]) {
    match control_request_args(socket, args) {
        Ok(reply) => {
            let line = reply.lines().next().unwrap_or("ok").trim().to_owned();
            state.banner = Some(line);
        }
        Err(error) => {
            state.banner = Some(format!("error: {error}"));
        }
    }
}

pub fn render(frame: &mut Frame, state: &TuiState) {
    let constraints = if state.input_mode == InputMode::Normal {
        vec![
            Constraint::Length(3),
            Constraint::Min(8),
            Constraint::Length(10),
        ]
    } else {
        vec![
            Constraint::Length(3),
            Constraint::Min(8),
            Constraint::Length(10),
            Constraint::Length(3),
        ]
    };
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints(constraints)
        .split(frame.area());

    render_header(frame, chunks[0], state);
    render_sessions(frame, chunks[1], state);
    render_bottom(frame, chunks[2], state);
    if state.input_mode != InputMode::Normal {
        render_input(frame, chunks[3], state);
    }
}

fn render_header(frame: &mut Frame, area: ratatui::layout::Rect, state: &TuiState) {
    let live_count = state.sessions.iter().filter(|s| s.live).count();
    let status_span = if state.daemon_online {
        Span::styled("● daemon ok", Style::default().fg(Color::Green))
    } else {
        Span::styled("○ daemon offline", Style::default().fg(Color::Red))
    };
    let mut spans = vec![
        Span::styled(
            format!(" Artemis Arma [{}]  ", state.profile),
            Style::default().add_modifier(Modifier::BOLD),
        ),
        status_span,
        Span::raw(format!(
            "   Live: {live_count}   Pending: {}   ",
            state.pending.len()
        )),
        Span::styled(
            "[X] OFF ALL",
            Style::default()
                .fg(Color::Red)
                .add_modifier(Modifier::BOLD),
        ),
    ];
    if !state.filter.is_empty() {
        spans.push(Span::styled(
            format!("   Filter: {}", state.filter),
            Style::default().fg(Color::Yellow),
        ));
    }
    if let Some(msg) = state.banner.as_deref() {
        spans.push(Span::styled(
            format!("   | {msg}"),
            Style::default().fg(Color::Cyan),
        ));
    }
    let header = Paragraph::new(Line::from(spans)).block(
        Block::default()
            .borders(Borders::ALL)
            .title("Status (q quit, / filter, m mode, +/- delay, c cancel, r rename, o off)"),
    );
    frame.render_widget(header, area);
}

fn render_sessions(frame: &mut Frame, area: ratatui::layout::Rect, state: &TuiState) {
    let visible = state.filtered_sessions();
    let rows: Vec<Row> = visible
        .iter()
        .map(|s| {
            let mode_color = match s.active_mode.as_str() {
                "all" => Color::Yellow,
                "whitelist" => Color::Green,
                _ => Color::Gray,
            };
            let branch = s.branch.as_deref().unwrap_or("-");
            let live_badge = if s.live { "live" } else { "idle" };
            Row::new(vec![
                Cell::from(format!("#{}", s.id)),
                Cell::from(s.provider.clone()),
                Cell::from(s.name.clone()),
                Cell::from(format!("{} ({branch})", s.scope)),
                Cell::from(live_badge),
                Cell::from(Span::styled(
                    s.active_mode.clone(),
                    Style::default().fg(mode_color),
                )),
                Cell::from(format!("{}ms", s.delay_ms)),
                Cell::from(s.pending.to_string()),
            ])
        })
        .collect();

    let header = Row::new(vec![
        "ID", "Agent", "Name", "Folder (Branch)", "State", "Mode", "Delay", "Pend",
    ])
    .style(Style::default().add_modifier(Modifier::BOLD));

    let table = Table::new(
        rows,
        [
            Constraint::Length(5),
            Constraint::Length(8),
            Constraint::Length(18),
            Constraint::Min(24),
            Constraint::Length(6),
            Constraint::Length(10),
            Constraint::Length(8),
            Constraint::Length(5),
        ],
    )
    .header(header)
    .block(
        Block::default()
            .borders(Borders::ALL)
            .title(format!("Tracked Sessions ({})", visible.len())),
    )
    .row_highlight_style(
        Style::default()
            .bg(Color::DarkGray)
            .add_modifier(Modifier::BOLD),
    )
    .highlight_symbol("> ");

    let mut table_state = TableState::default();
    if let Some(idx) = state.selected_index() {
        table_state.select(Some(idx));
    }
    frame.render_stateful_widget(table, area, &mut table_state);
}

fn render_bottom(frame: &mut Frame, area: ratatui::layout::Rect, state: &TuiState) {
    let inner = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(3), Constraint::Min(4)])
        .split(area);

    let tab_idx = match state.active_tab {
        Tab::Pending => 0,
        Tab::Rules => 1,
        Tab::History => 2,
    };
    let tabs = Tabs::new(vec![
        format!("[1] Pending ({})", state.pending.len()),
        "[2] Rules".into(),
        "[3] History".into(),
    ])
    .select(tab_idx)
    .block(Block::default().borders(Borders::ALL).title("Details (Tab)"))
    .highlight_style(
        Style::default()
            .fg(Color::Yellow)
            .add_modifier(Modifier::BOLD),
    );
    frame.render_widget(tabs, inner[0]);

    match state.active_tab {
        Tab::Pending => render_pending(frame, inner[1], state),
        Tab::Rules => render_rules(frame, inner[1], state),
        Tab::History => render_history(frame, inner[1], state),
    }
}

fn render_pending(frame: &mut Frame, area: ratatui::layout::Rect, state: &TuiState) {
    let Some(first) = state.active_pending() else {
        let msg = if state.pending.is_empty() {
            "No active countdowns. Press `m` on a live session to enable whitelist/all mode."
        } else {
            "No active countdown for the selected session (other sessions have pending requests)."
        };
        let empty = Paragraph::new(msg).block(Block::default().borders(Borders::ALL));
        frame.render_widget(empty, area);
        return;
    };
    let ratio = if first.delay_ms == 0 {
        1.0
    } else {
        let elapsed = first.delay_ms.saturating_sub(first.remaining_ms);
        (elapsed as f64 / first.delay_ms as f64).clamp(0.0, 1.0)
    };
    let op = first.operation.as_deref().unwrap_or(&first.tool);
    let label = format!(
        "#{} {} — {}ms remaining (press c to cancel)",
        first.session_id, op, first.remaining_ms
    );
    let gauge = Gauge::default()
        .block(
            Block::default()
                .borders(Borders::ALL)
                .title(format!("Active Countdown ({} total)", state.pending.len())),
        )
        .gauge_style(Style::default().fg(Color::Yellow))
        .ratio(ratio)
        .label(label);
    frame.render_widget(gauge, area);
}

fn render_rules(frame: &mut Frame, area: ratatui::layout::Rect, state: &TuiState) {
    let lines: Vec<Line> = if state.rules.is_empty() {
        vec![Line::from(
            "No rules configured. Add one via CLI: `artemis-arma rule add global allow operation git:status`",
        )]
    } else {
        state
            .rules
            .iter()
            .map(|r| {
                let scope = if r.scope == 0 {
                    "global".into()
                } else {
                    format!("#{}", r.scope)
                };
                Line::from(format!("  {scope:<8} {:<9} {}={}", r.effect, r.field, r.value))
            })
            .collect()
    };
    let widget = Paragraph::new(lines).block(Block::default().borders(Borders::ALL));
    frame.render_widget(widget, area);
}

fn render_history(frame: &mut Frame, area: ratatui::layout::Rect, state: &TuiState) {
    let lines: Vec<Line> = if state.history.is_empty() {
        vec![Line::from("No approval history recorded yet.")]
    } else {
        state
            .history
            .iter()
            .take(6)
            .map(|h| {
                let op = h.operation.as_deref().unwrap_or(&h.tool);
                let lat = h
                    .latency_ms
                    .map_or_else(|| "-".into(), |ms| format!("{ms}ms"));
                Line::from(format!(
                    "  #{} {:<6} {:<16} {:<15} {:<7} ({})",
                    h.session_id, h.provider, op, h.outcome, lat, h.reason
                ))
            })
            .collect()
    };
    let widget = Paragraph::new(lines).block(Block::default().borders(Borders::ALL));
    frame.render_widget(widget, area);
}

fn render_input(frame: &mut Frame, area: ratatui::layout::Rect, state: &TuiState) {
    let title = match state.input_mode {
        InputMode::Filter => "Filter by path / name / agent (Enter apply, Esc cancel)",
        InputMode::Rename => "Rename selected session (Enter save, Esc cancel)",
        InputMode::Normal => "",
    };
    let prompt = Paragraph::new(format!("> {}", state.input_buffer)).block(
        Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(Color::Yellow))
            .title(title),
    );
    frame.render_widget(prompt, area);
}

fn parse_session(v: &Value) -> Option<SessionSnapshot> {
    Some(SessionSnapshot {
        id: v.get("id")?.as_i64()?,
        provider: v.get("provider")?.as_str()?.to_owned(),
        provider_id: v.get("provider_id")?.as_str()?.to_owned(),
        name: v.get("name")?.as_str()?.to_owned(),
        scope: v.get("scope")?.as_str()?.to_owned(),
        branch: v.get("branch").and_then(Value::as_str).map(str::to_owned),
        live: v.get("live")?.as_bool()?,
        active_mode: v.get("active_mode")?.as_str()?.to_owned(),
        saved_mode: v.get("saved_mode")?.as_str()?.to_owned(),
        delay_ms: v.get("delay_ms")?.as_u64()?,
        pending: v.get("pending")?.as_u64()? as usize,
    })
}

fn parse_pending(v: &Value) -> Option<PendingSnapshot> {
    Some(PendingSnapshot {
        session_id: v.get("session_id")?.as_i64()?,
        request_id: v.get("request_id")?.as_str()?.to_owned(),
        tool: v.get("tool")?.as_str()?.to_owned(),
        operation: v.get("operation").and_then(Value::as_str).map(str::to_owned),
        remaining_ms: v.get("remaining_ms")?.as_u64()?,
        delay_ms: v.get("delay_ms")?.as_u64()?,
    })
}

fn parse_rule(v: &Value) -> Option<RuleSnapshot> {
    Some(RuleSnapshot {
        scope: v.get("scope")?.as_i64()?,
        effect: v.get("effect")?.as_str()?.to_owned(),
        field: v.get("field")?.as_str()?.to_owned(),
        value: v.get("value")?.as_str()?.to_owned(),
    })
}

fn parse_history(v: &Value) -> Option<HistorySnapshot> {
    Some(HistorySnapshot {
        session_id: v.get("session_id")?.as_i64()?,
        provider: v.get("provider")?.as_str()?.to_owned(),
        tool: v.get("tool")?.as_str()?.to_owned(),
        operation: v.get("operation").and_then(Value::as_str).map(str::to_owned),
        mode: v.get("mode")?.as_str()?.to_owned(),
        outcome: v.get("outcome")?.as_str()?.to_owned(),
        reason: v.get("reason")?.as_str()?.to_owned(),
        latency_ms: v.get("latency_ms").and_then(Value::as_u64),
    })
}
