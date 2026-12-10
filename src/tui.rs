//! Interactive terminal UI (`maca tui`).
//!
//! The screen is a full-screen console: a masthead, numbered tabs, a list, and
//! an inspector. Tabs: **Installed**, **Search**, **Groups**, **Snapshots**.
//! `?` opens help. Remove and snapshot restore ask for confirmation; while
//! that overlay or the help overlay is open, `q` does not quit.
//!
//! Keys:
//! - `1`..`4` switch tab, `q` / `Ctrl-C` quit
//! - `j` / `k` or arrows move the selection
//! - `/` focus search, `Enter` run search, `Esc` clear
//! - `i` install the selected search result
//! - `r` remove the selected installed package (confirms first)
//! - `u` upgrade the selected installed package
//! - `s` snapshot the prefix
//! - `g` install the selected group
//! - `f` cycle the installed kind filter
//! - `p` pin or unpin the selected installed package
//! - `z` restore the selected snapshot (confirms first)

use std::collections::BTreeMap;
use std::io;
use std::time::Duration;

use crossterm::ExecutableCommand;
use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, BorderType, Borders, Clear, Fill, HighlightSpacing, List, ListItem, ListState, Padding,
    Paragraph, Tabs, Wrap,
};
use tokio::sync::mpsc;

use crate::Result;
use crate::backend::Package;
use crate::group::{Group, Kind};
use crate::snapshot;
use crate::state::{self, Ledger};
use crate::tui_theme::th;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Installed,
    Search,
    Groups,
    Snapshots,
}

impl Tab {
    const ALL: [Tab; 4] = [Tab::Installed, Tab::Search, Tab::Groups, Tab::Snapshots];
    fn title(&self) -> &'static str {
        match self {
            Tab::Installed => "Installed",
            Tab::Search => "Search",
            Tab::Groups => "Groups",
            Tab::Snapshots => "Snapshots",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Overlay {
    None,
    Help,
    ConfirmRemove(usize),
    ConfirmRestore(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KindFilter {
    All,
    App,
    Plugin,
    Cli,
    Library,
    Other,
}

struct App {
    /// The prefix the TUI works on; the installed list shows only its packages.
    prefix: std::path::PathBuf,
    tab: Tab,
    installed: Vec<state::Record>,
    groups: Vec<Group>,
    snapshots: Vec<snapshot::SnapshotManifest>,
    search_input: String,
    search_results: Vec<Package>,
    search_state: ListState,
    installed_state: ListState,
    group_state: ListState,
    snapshot_state: ListState,
    status: String,
    input_mode: bool,
    overlay: Overlay,
    kind_filter: KindFilter,
    pins: BTreeMap<String, String>,
    rx: mpsc::UnboundedReceiver<Vec<Package>>,
    tx: mpsc::UnboundedSender<Vec<Package>>,
}

impl App {
    fn new(prefix: &std::path::Path) -> Self {
        let (tx, rx) = mpsc::unbounded_channel();
        let mut app = Self {
            prefix: prefix.to_path_buf(),
            tab: Tab::Installed,
            installed: Vec::new(),
            groups: Vec::new(),
            snapshots: Vec::new(),
            search_input: String::new(),
            search_results: Vec::new(),
            search_state: ListState::default(),
            installed_state: ListState::default(),
            group_state: ListState::default(),
            snapshot_state: ListState::default(),
            status: "ready".into(),
            input_mode: false,
            overlay: Overlay::None,
            kind_filter: KindFilter::All,
            pins: BTreeMap::new(),
            rx,
            tx,
        };
        app.reload();
        app
    }

    fn reload(&mut self) {
        let ledger = Ledger::load().unwrap_or_default();
        self.installed = ledger.in_prefix(&self.prefix).cloned().collect();
        self.groups = Group::list().unwrap_or_default();
        self.snapshots = snapshot::list().unwrap_or_default();
        match state::load_pins() {
            Ok(pins) => self.pins = pins,
            Err(e) => self.status = format!("pins unreadable: {e}"),
        }
        self.clamp_selection();
    }

    fn visible_installed(&self) -> Vec<state::Record> {
        self.installed
            .iter()
            .filter(|r| kind_allowed(self.kind_filter, r.kind))
            .cloned()
            .collect()
    }

    fn clamp_selection(&mut self) {
        let len = match self.tab {
            Tab::Installed => self.visible_installed().len(),
            Tab::Search => self.search_results.len(),
            Tab::Groups => self.groups.len(),
            Tab::Snapshots => self.snapshots.len(),
        };
        let state = match self.tab {
            Tab::Installed => &mut self.installed_state,
            Tab::Search => &mut self.search_state,
            Tab::Groups => &mut self.group_state,
            Tab::Snapshots => &mut self.snapshot_state,
        };
        if len == 0 {
            state.select(None);
        } else {
            let sel = state.selected().unwrap_or(0).min(len - 1);
            state.select(Some(sel));
        }
    }

    fn selected_search(&self) -> Option<Package> {
        self.search_state
            .selected()
            .and_then(|i| self.search_results.get(i).cloned())
    }

    fn selected_installed(&self) -> Option<state::Record> {
        self.installed_state
            .selected()
            .and_then(|i| self.visible_installed().get(i).cloned())
    }

    fn selected_group(&self) -> Option<Group> {
        self.group_state
            .selected()
            .and_then(|i| self.groups.get(i).cloned())
    }

    fn move_selection(&mut self, delta: isize) {
        let len = match self.tab {
            Tab::Installed => self.visible_installed().len(),
            Tab::Search => self.search_results.len(),
            Tab::Groups => self.groups.len(),
            Tab::Snapshots => self.snapshots.len(),
        };
        if len == 0 {
            return;
        }
        let state = match self.tab {
            Tab::Installed => &mut self.installed_state,
            Tab::Search => &mut self.search_state,
            Tab::Groups => &mut self.group_state,
            Tab::Snapshots => &mut self.snapshot_state,
        };
        let cur = state.selected().unwrap_or(0) as isize;
        let next = (cur + delta).clamp(0, len as isize - 1) as usize;
        state.select(Some(next));
    }

    fn run_search(&mut self) {
        let query = self.search_input.clone();
        self.status = format!("searching for '{query}'...");
        let tx = self.tx.clone();
        tracing::info!("TUI search started: {query}");
        tokio::spawn(async move {
            // `search_all` already orders by `insight::rank_packages`.
            let results = crate::backend::search_all(&query, 25).await;
            tracing::info!("TUI search finished: {} results", results.len());
            let _ = tx.send(results);
        });
    }
}

/// Run the TUI. Returns when the user quits.
pub async fn run(prefix: std::path::PathBuf) -> Result<()> {
    crate::tui_theme::init(crate::tui_theme::Theme::from_env().map_err(crate::Error::Config)?);
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    stdout.execute(EnterAlternateScreen)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let mut app = App::new(&prefix);
    let result = event_loop(&mut terminal, &mut app, &prefix).await;

    disable_raw_mode()?;
    terminal.backend_mut().execute(LeaveAlternateScreen)?;
    terminal.show_cursor()?;
    result
}

async fn event_loop(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    app: &mut App,
    prefix: &std::path::Path,
) -> Result<()> {
    loop {
        // Drain any completed searches.
        while let Ok(results) = app.rx.try_recv() {
            tracing::info!("TUI drained {} search results", results.len());
            app.search_results = results;
            app.search_state.select(None);
            app.clamp_selection();
            app.status = format!("{} results", app.search_results.len());
        }
        terminal.draw(|f| draw(f, app))?;
        if !event::poll(Duration::from_millis(150))? {
            continue;
        }
        let Event::Key(key) = event::read()? else {
            continue;
        };
        if key.kind != KeyEventKind::Press {
            continue;
        }
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            return Ok(());
        }
        if overlay_consumes_quit(app.overlay) {
            match key.code {
                KeyCode::Char('q') | KeyCode::Char('n') | KeyCode::Esc => {
                    app.overlay = Overlay::None;
                }
                KeyCode::Char('y') => {
                    confirm_yes(app, prefix).await;
                }
                KeyCode::Char('?') => {
                    app.overlay = if app.overlay == Overlay::Help {
                        Overlay::None
                    } else {
                        Overlay::Help
                    };
                }
                _ => {}
            }
            continue;
        }
        if app.input_mode {
            match key.code {
                KeyCode::Enter => {
                    app.input_mode = false;
                    app.run_search();
                }
                KeyCode::Esc => {
                    app.input_mode = false;
                }
                KeyCode::Backspace => {
                    app.search_input.pop();
                }
                KeyCode::Char(c) => app.search_input.push(c),
                _ => {}
            }
            continue;
        }
        // Mutating keys take the prefix lock for that one action (never for
        // the whole session; `u` takes it itself, after its network check).
        // Remove and restore only lock when the confirmation is accepted.
        // A TUI left open does not block other maca commands.
        let mutating = matches!(key.code, KeyCode::Char('i' | 's' | 'g'));
        let _lock = if mutating {
            match crate::lock::PrefixLock::try_acquire(prefix) {
                Ok(Some(lock)) => Some(lock),
                Ok(None) => {
                    app.status = "prefix busy: another maca command is running".into();
                    continue;
                }
                Err(e) => {
                    app.status = format!("cannot lock prefix: {e}");
                    continue;
                }
            }
        } else {
            None
        };
        match key.code {
            KeyCode::Char('q') => return Ok(()),
            KeyCode::Char('?') => app.overlay = Overlay::Help,
            KeyCode::Char('1') => switch_tab(app, Tab::Installed),
            KeyCode::Char('2') => switch_tab(app, Tab::Search),
            KeyCode::Char('3') => switch_tab(app, Tab::Groups),
            KeyCode::Char('4') => switch_tab(app, Tab::Snapshots),
            KeyCode::Char('/') => {
                app.input_mode = true;
                app.tab = Tab::Search;
            }
            KeyCode::Char('j') | KeyCode::Down => app.move_selection(1),
            KeyCode::Char('k') | KeyCode::Up => app.move_selection(-1),
            KeyCode::Enter if app.tab == Tab::Search => app.run_search(),
            KeyCode::Char('i') => {
                if let Some(pkg) = app.selected_search() {
                    install_pkg(prefix, &pkg.name, &pkg.backend, &mut app.status).await;
                    app.reload();
                }
            }
            KeyCode::Char('r') => {
                if app.tab == Tab::Installed
                    && let Some(i) = app.installed_state.selected()
                    && app.visible_installed().get(i).is_some()
                {
                    app.overlay = Overlay::ConfirmRemove(i);
                }
            }
            KeyCode::Char('f') if app.tab == Tab::Installed => {
                app.kind_filter = cycle_kind_filter(app.kind_filter);
                app.clamp_selection();
                app.status = format!("kind filter: {}", kind_filter_label(app.kind_filter));
            }
            KeyCode::Char('p') => {
                if let Some(rec) = app.selected_installed() {
                    let name = rec.name.clone();
                    let version = rec.version.clone();
                    if let Some(_lock) = try_prefix_lock(app, prefix) {
                        toggle_pin_on_disk(app, &name, &version);
                    }
                }
            }
            KeyCode::Char('u') => {
                if let Some(rec) = app.selected_installed() {
                    upgrade_pkg(prefix, &rec.name, &mut app.status).await;
                    app.reload();
                }
            }
            KeyCode::Char('s') => {
                match snapshot::create(prefix, "manual from tui", &[]) {
                    Ok(m) => app.status = format!("snapshot {} created", m.id),
                    Err(e) => app.status = format!("snapshot failed: {e}"),
                }
                app.reload();
            }
            KeyCode::Char('g') => {
                if let Some(group) = app.selected_group() {
                    install_group(prefix, &group, &mut app.status).await;
                    app.reload();
                }
            }
            KeyCode::Char('z') => {
                if app.tab == Tab::Snapshots
                    && let Some(i) = app.snapshot_state.selected()
                    && app.snapshots.get(i).is_some()
                {
                    app.overlay = Overlay::ConfirmRestore(i);
                }
            }
            _ => {}
        }
    }
}

fn switch_tab(app: &mut App, tab: Tab) {
    app.tab = tab;
    app.clamp_selection();
}

fn try_prefix_lock(app: &mut App, prefix: &std::path::Path) -> Option<crate::lock::PrefixLock> {
    match crate::lock::PrefixLock::try_acquire(prefix) {
        Ok(Some(lock)) => Some(lock),
        Ok(None) => {
            app.status = "prefix busy: another maca command is running".into();
            None
        }
        Err(e) => {
            app.status = format!("cannot lock prefix: {e}");
            None
        }
    }
}

async fn confirm_yes(app: &mut App, prefix: &std::path::Path) {
    let overlay = app.overlay;
    app.overlay = Overlay::None;
    let Some(_lock) = try_prefix_lock(app, prefix) else {
        return;
    };
    match overlay {
        Overlay::ConfirmRemove(i) => {
            if let Some(rec) = app.visible_installed().get(i).cloned() {
                remove_pkg(prefix, &rec.name, &mut app.status);
                app.reload();
            }
        }
        Overlay::ConfirmRestore(i) => {
            if let Some(id) = app.snapshots.get(i).map(|s| s.id.clone()) {
                restore_snap(prefix, &id, &mut app.status);
                app.reload();
            }
        }
        Overlay::Help | Overlay::None => {}
    }
}

fn toggle_pin_on_disk(app: &mut App, name: &str, version: &str) {
    let Ok(_state) = state::state_lock() else {
        app.status = "cannot lock pin file".into();
        return;
    };
    let pins = match state::load_pins() {
        Ok(pins) => pins,
        Err(e) => {
            app.status = format!("pins unreadable: {e}");
            return;
        }
    };
    let (next, message) = toggle_pin(&pins, name, version);
    match state::save_pins(&next) {
        Ok(()) => {
            app.pins = next;
            app.status = message;
        }
        Err(e) => app.status = format!("pin failed: {e}"),
    }
}

fn restore_snap(prefix: &std::path::Path, id: &str, status: &mut String) {
    let snap = match snapshot_before(prefix, "restore") {
        Ok(s) => s,
        Err(msg) => {
            *status = msg;
            return;
        }
    };
    *status = match snapshot::restore(id, prefix) {
        Ok(_) => format!("restored {id} (snapshot {})", snap.id),
        Err(e) => format!("restore failed: {e}; {}", roll_back(prefix, &snap)),
    };
}

/// Snapshot the prefix before a TUI action, as the CLI commands do. The caller
/// holds the prefix lock for this action only.
fn snapshot_before(
    prefix: &std::path::Path,
    what: &str,
) -> std::result::Result<crate::snapshot::SnapshotManifest, String> {
    crate::snapshot::create(prefix, &format!("tui: before {what}"), &[])
        .map_err(|e| format!("{what} not started: snapshot failed: {e}"))
}

/// Undo a failed action; returns the text to append to the status line.
fn roll_back(prefix: &std::path::Path, snap: &crate::snapshot::SnapshotManifest) -> String {
    match crate::snapshot::restore(&snap.id, prefix) {
        Ok(_) => format!("rolled back to snapshot {}", snap.id),
        Err(e) => format!("rollback also failed: {e}"),
    }
}

async fn install_pkg(prefix: &std::path::Path, name: &str, backend: &str, status: &mut String) {
    let snap = match snapshot_before(prefix, "install") {
        Ok(s) => s,
        Err(msg) => {
            *status = msg;
            return;
        }
    };
    let opts = crate::backend::InstallOptions {
        dry_run: false,
        prefix: prefix.to_path_buf(),
        cellar: None,
        link_apps: false,
        ..Default::default()
    };
    let result = crate::backend::install_with_backend(backend, name, &opts).await;
    *status = match result {
        Ok(out) => format!("installed {} {}", out.name, out.version),
        Err(e) => format!("install failed: {e}; {}", roll_back(prefix, &snap)),
    };
}

fn remove_pkg(prefix: &std::path::Path, name: &str, status: &mut String) {
    let snap = match snapshot_before(prefix, "remove") {
        Ok(s) => s,
        Err(msg) => {
            *status = msg;
            return;
        }
    };
    *status = match crate::backend::remove_with_prefix(prefix, name) {
        Ok(()) => format!("removed {name} (snapshot {})", snap.id),
        Err(e) => format!("remove failed: {e}; {}", roll_back(prefix, &snap)),
    };
}

/// Lock-ordering contract (guarded by `upgrade_takes_the_lock_after_the_check`):
/// the network check runs first with no lock; the prefix lock is taken only
/// afterwards, here, and `event_loop` must not take it for `u` (flock is not
/// re-entrant, so that would always report "prefix busy").
async fn upgrade_pkg(prefix: &std::path::Path, name: &str, status: &mut String) {
    // Version check first, with no lock held (it is a network call).
    let planned = match crate::backend::plan_upgrade(prefix, name).await {
        Ok(Ok(p)) => p,
        Ok(Err(msg)) => {
            *status = msg;
            return;
        }
        Err(e) => {
            *status = format!("upgrade check failed: {e}");
            return;
        }
    };
    // Lock only around the state change; the plan is re-validated under it.
    let _lock = match crate::lock::PrefixLock::try_acquire(prefix) {
        Ok(Some(lock)) => lock,
        Ok(None) => {
            *status = "prefix busy: another maca command is running".into();
            return;
        }
        Err(e) => {
            *status = format!("cannot lock prefix: {e}");
            return;
        }
    };
    let snap = match snapshot_before(prefix, "upgrade") {
        Ok(s) => s,
        Err(msg) => {
            *status = msg;
            return;
        }
    };
    *status = match crate::backend::apply_planned_upgrade(prefix, &planned).await {
        Ok(msg) => msg,
        Err(e) => format!("upgrade failed: {e}; {}", roll_back(prefix, &snap)),
    };
}

async fn install_group(prefix: &std::path::Path, group: &Group, status: &mut String) {
    let snap = match snapshot_before(prefix, "group install") {
        Ok(s) => s,
        Err(msg) => {
            *status = msg;
            return;
        }
    };
    let mut installed = 0;
    let mut failed = 0;
    for entry in &group.packages {
        let backend = entry.backend.as_deref().unwrap_or("auto");
        let opts = crate::backend::InstallOptions {
            dry_run: false,
            prefix: prefix.to_path_buf(),
            cellar: None,
            kind: entry.kind,
            link_apps: false,
            ..Default::default()
        };
        match crate::backend::install_with_backend(backend, &entry.name, &opts).await {
            Ok(_) => installed += 1,
            Err(e) => {
                failed += 1;
                tracing::warn!("group {}: {} failed: {e}", group.name, entry.name);
            }
        }
    }
    *status = if failed > 0 {
        format!(
            "group {}: {failed} of {} failed; {}",
            group.name,
            installed + failed,
            roll_back(prefix, &snap)
        )
    } else {
        format!("group {}: {installed} installed", group.name)
    };
}

// Theme colors live in crate::tui_theme; `th()` resolves the active preset
// palette installed by run() from MACA_TUI_THEME / MACA_TUI_ACCENT / NO_COLOR.
// The `maca` preset reproduces the original hard-coded values exactly.

fn draw(f: &mut ratatui::Frame, app: &App) {
    f.render_widget(Fill::new(" ").style(Style::new().bg(th().ink)), f.area());
    let area = frame_area(f.area());
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(4),
            Constraint::Min(3),
            Constraint::Length(4),
        ])
        .split(area);

    draw_header(f, app, chunks[0]);
    let (list_area, detail_area) = list_and_detail(chunks[1]);
    match app.tab {
        Tab::Installed => draw_installed(f, app, list_area),
        Tab::Search => draw_search(f, app, list_area),
        Tab::Groups => draw_groups(f, app, list_area),
        Tab::Snapshots => draw_snapshots(f, app, list_area),
    }
    draw_detail(f, app, detail_area);
    draw_footer(f, app, chunks[2]);

    if app.overlay != Overlay::None {
        draw_overlay(f, app);
    }
    if app.input_mode {
        draw_query(f, app);
    }
}

fn frame_area(area: Rect) -> Rect {
    if area.width < 48 || area.height < 16 {
        return area;
    }
    Rect {
        x: area.x + 1,
        y: area.y + 1,
        width: area.width - 2,
        height: area.height - 2,
    }
}

fn shell() -> Block<'static> {
    Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(th().line))
        .style(Style::new().bg(th().panel).fg(th().paper))
        .padding(Padding::horizontal(1))
}

fn panel(title: &str) -> Block<'static> {
    shell()
        .title(format!(" {title} "))
        .title_style(Style::new().fg(th().amber).add_modifier(Modifier::BOLD))
}

fn on_panel(text: impl Into<String>, color: Color) -> Span<'static> {
    Span::styled(text.into(), Style::new().fg(color).bg(th().panel))
}

fn on_panel_bold(text: impl Into<String>, color: Color) -> Span<'static> {
    Span::styled(
        text.into(),
        Style::new()
            .fg(color)
            .bg(th().panel)
            .add_modifier(Modifier::BOLD),
    )
}

fn draw_header(f: &mut ratatui::Frame, app: &App, area: Rect) {
    let block = panel("maca");
    let inner = block.inner(area);
    f.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Min(1)])
        .split(inner);
    f.render_widget(Paragraph::new(masthead(app, rows[0].width)), rows[0]);
    let titles: Vec<Line> = Tab::ALL
        .iter()
        .map(|tab| tab_label(*tab, *tab == app.tab))
        .collect();
    let tabs = Tabs::new(titles)
        .select(Tab::ALL.iter().position(|tab| *tab == app.tab).unwrap_or(0))
        .highlight_style(Style::new())
        .divider(on_panel("  ", th().line))
        .style(Style::new().bg(th().panel).fg(th().fog));
    f.render_widget(tabs, rows[1]);
}

fn masthead(app: &App, width: u16) -> Line<'static> {
    let version = env!("CARGO_PKG_VERSION");
    let pinned = app
        .installed
        .iter()
        .filter(|record| {
            app.pins
                .keys()
                .any(|key| key.eq_ignore_ascii_case(&record.name))
        })
        .count();
    let left = format!("maca  {version}");
    let right = format!(
        "{} installed   {} pinned   {}",
        app.installed.len(),
        pinned,
        short_path(&app.prefix, 28)
    );
    let width = usize::from(width);
    let gap = width.saturating_sub(left.chars().count() + right.chars().count());
    let right = if gap == 0 {
        fit(
            &right,
            width.saturating_sub(left.chars().count()).saturating_sub(1),
        )
    } else {
        right
    };
    Line::from(vec![
        on_panel_bold(left, th().amber),
        on_panel(" ".repeat(gap.max(1)), th().fog),
        on_panel(right, th().fog),
    ])
}

fn tab_label(tab: Tab, selected: bool) -> Line<'static> {
    let index = match tab {
        Tab::Installed => "1",
        Tab::Search => "2",
        Tab::Groups => "3",
        Tab::Snapshots => "4",
    };
    let chip = if selected { th().amber } else { th().line };
    let name = if selected {
        on_panel_bold(format!(" {} ", tab.title()), th().amber)
    } else {
        on_panel(format!(" {} ", tab.title()), th().fog)
    };
    Line::from(vec![
        Span::styled(
            format!(" {index} "),
            Style::new()
                .fg(th().ink)
                .bg(chip)
                .add_modifier(Modifier::BOLD),
        ),
        name,
    ])
}

fn draw_footer(f: &mut ratatui::Frame, app: &App, area: Rect) {
    let color = status_color(&app.status);
    let lines = vec![
        Line::from(vec![
            on_panel_bold("● ", color),
            on_panel(app.status.clone(), color),
        ]),
        Line::from(keycaps(footer_hints(app.tab))),
    ];
    f.render_widget(Paragraph::new(lines).block(shell()), area);
}

fn footer_hints(tab: Tab) -> &'static [(&'static str, &'static str)] {
    match tab {
        Tab::Installed => &[
            ("j/k", "move"),
            ("f", "kind"),
            ("p", "pin"),
            ("u", "upgrade"),
            ("r", "remove"),
            ("s", "snapshot"),
            ("?", "help"),
        ],
        Tab::Search => &[
            ("/", "query"),
            ("enter", "search"),
            ("i", "install"),
            ("j/k", "move"),
            ("?", "help"),
        ],
        Tab::Groups => &[("j/k", "move"), ("g", "install"), ("?", "help")],
        Tab::Snapshots => &[("j/k", "move"), ("z", "restore"), ("?", "help")],
    }
}

fn keycaps(hints: &[(&str, &str)]) -> Vec<Span<'static>> {
    let mut spans = Vec::new();
    for (index, (key, label)) in hints.iter().enumerate() {
        if index > 0 {
            spans.push(on_panel("  ", th().fog));
        }
        spans.push(Span::styled(
            format!(" {key} "),
            Style::new()
                .fg(th().ink)
                .bg(th().amber)
                .add_modifier(Modifier::BOLD),
        ));
        spans.push(on_panel(format!(" {label}"), th().fog));
    }
    spans
}

fn draw_query(f: &mut ratatui::Frame, app: &App) {
    let area = centered_rect(62, 5, f.area());
    f.render_widget(Clear, area);
    let lines = vec![
        Line::from(on_panel_bold(format!("❯ {}", app.search_input), th().paper)),
        Line::from(on_panel("enter runs    esc cancels", th().fog)),
    ];
    let block = panel("search").border_style(Style::new().fg(th().amber));
    f.render_widget(Paragraph::new(lines).block(block), area);
}

fn list_and_detail(area: Rect) -> (Rect, Rect) {
    if area.width >= 60 {
        let chunks = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(62), Constraint::Percentage(38)])
            .split(area);
        (chunks[0], chunks[1])
    } else {
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Percentage(62), Constraint::Percentage(38)])
            .split(area);
        (chunks[0], chunks[1])
    }
}

fn status_color(status: &str) -> Color {
    let lower = status.to_ascii_lowercase();
    if lower.contains("fail")
        || lower.contains("rollback")
        || lower.contains("unreadable")
        || lower.contains("busy")
    {
        th().clay
    } else if lower.contains("searching") {
        th().amber
    } else {
        th().mint
    }
}

fn draw_detail(f: &mut ratatui::Frame, app: &App, area: Rect) {
    let title = match app.tab {
        Tab::Installed => "inspector",
        Tab::Search => "result",
        Tab::Groups => "group",
        Tab::Snapshots => "snapshot",
    };
    let paragraph = Paragraph::new(detail_lines(app))
        .wrap(Wrap { trim: false })
        .block(panel(title));
    f.render_widget(paragraph, area);
}

fn detail_lines(app: &App) -> Vec<Line<'static>> {
    match app.tab {
        Tab::Installed => match app.selected_installed() {
            Some(record) => {
                let pinned = app
                    .pins
                    .keys()
                    .any(|key| key.eq_ignore_ascii_case(&record.name));
                vec![
                    headline(&record.name),
                    rule(),
                    field("version", &record.version),
                    field("backend", &record.backend),
                    field("kind", record.kind.as_str()),
                    field("pin", if pinned { "held" } else { "free" }),
                    field("cellar", &record.cellar.display().to_string()),
                ]
            }
            None => quiet("No package selected"),
        },
        Tab::Search => match app.selected_search() {
            Some(package) => vec![
                headline(&package.name),
                rule(),
                field("version", &package.version),
                field("backend", &package.backend),
                field("home", &package.homepage),
                Line::from(""),
                Line::from(on_panel(package.description, th().paper)),
            ],
            None => quiet(if app.search_input.is_empty() {
                "Press / to search"
            } else {
                "No result selected"
            }),
        },
        Tab::Groups => match app.selected_group() {
            Some(group) => {
                let mut lines = vec![
                    headline(&group.name),
                    rule(),
                    Line::from(on_panel(group.description, th().paper)),
                    Line::from(on_panel("members", th().fog)),
                ];
                if group.packages.is_empty() {
                    lines.push(Line::from(on_panel("  none", th().fog)));
                } else {
                    for entry in &group.packages {
                        let label = match &entry.version {
                            Some(version) => format!("{}  {version}", entry.name),
                            None => entry.name.clone(),
                        };
                        lines.push(Line::from(on_panel(format!("  {label}"), th().paper)));
                    }
                }
                lines
            }
            None => quiet("No group selected"),
        },
        Tab::Snapshots => match app.snapshot_state.selected() {
            Some(index) => match app.snapshots.get(index) {
                Some(snap) => {
                    let mut lines = vec![
                        headline(&snap.id),
                        rule(),
                        field("reason", &snap.reason),
                        field("packages", &snap.packages.len().to_string()),
                    ];
                    if let Some(older) = app.snapshots.get(index + 1) {
                        lines.push(Line::from(""));
                        lines.push(Line::from(on_panel(
                            snapshot_change_summary(older, snap),
                            th().fog,
                        )));
                    }
                    lines
                }
                None => quiet("No snapshot selected"),
            },
            None => quiet("No snapshot selected"),
        },
    }
}

fn headline(text: &str) -> Line<'static> {
    Line::from(on_panel_bold(text.to_string(), th().amber))
}

fn rule() -> Line<'static> {
    Line::from(on_panel("────────", th().line))
}

fn field(label: &str, value: &str) -> Line<'static> {
    Line::from(vec![
        on_panel(format!("{label:<8} "), th().fog),
        on_panel(value.to_string(), th().paper),
    ])
}

fn quiet(text: &str) -> Vec<Line<'static>> {
    vec![Line::from(on_panel(text.to_string(), th().fog))]
}

fn draw_overlay(f: &mut ratatui::Frame, app: &App) {
    let (title, lines, border, height) = match app.overlay {
        Overlay::Help => ("help", help_lines(), th().amber, 14),
        Overlay::ConfirmRemove(index) => {
            let name = app
                .visible_installed()
                .get(index)
                .map(|record| record.name.clone())
                .unwrap_or_else(|| "package".into());
            (
                "remove",
                confirm_lines(&format!("Remove {name}?")),
                th().clay,
                8,
            )
        }
        Overlay::ConfirmRestore(index) => {
            let id = app
                .snapshots
                .get(index)
                .map(|snap| snap.id.clone())
                .unwrap_or_else(|| "snapshot".into());
            (
                "restore",
                confirm_lines(&format!("Restore {id}?")),
                th().clay,
                8,
            )
        }
        Overlay::None => return,
    };
    let area = centered_rect(72, height, f.area());
    f.render_widget(Clear, area);
    let paragraph = Paragraph::new(lines)
        .wrap(Wrap { trim: false })
        .block(panel(title).border_style(Style::new().fg(border)));
    f.render_widget(paragraph, area);
}

fn help_lines() -> Vec<Line<'static>> {
    vec![
        Line::from(on_panel_bold("navigate", th().amber)),
        Line::from(keycaps(&[("1-4", "tabs"), ("j/k", "move"), ("q", "quit")])),
        Line::from(""),
        Line::from(on_panel_bold("act", th().amber)),
        Line::from(keycaps(&[
            ("/", "search"),
            ("i", "install"),
            ("u", "upgrade"),
            ("g", "group"),
        ])),
        Line::from(keycaps(&[
            ("r", "remove"),
            ("z", "restore"),
            ("f", "kind"),
            ("p", "pin"),
            ("s", "snapshot"),
        ])),
        Line::from(""),
        Line::from(on_panel(
            "y confirms. n, esc, or q cancels. q does not quit while this overlay is open.",
            th().fog,
        )),
    ]
}

fn confirm_lines(question: &str) -> Vec<Line<'static>> {
    vec![
        Line::from(on_panel_bold(question.to_string(), th().paper)),
        Line::from(""),
        Line::from(keycaps(&[("y", "confirm"), ("n", "cancel")])),
        Line::from(on_panel("esc or q also cancels", th().fog)),
    ]
}

fn centered_rect(percent_x: u16, height: u16, area: Rect) -> Rect {
    let vertical = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length((area.height.saturating_sub(height)) / 2),
            Constraint::Length(height),
            Constraint::Min(0),
        ])
        .split(area);
    Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - percent_x) / 2),
            Constraint::Percentage(percent_x),
            Constraint::Percentage((100 - percent_x) / 2),
        ])
        .split(vertical[1])[1]
}

fn draw_installed(f: &mut ratatui::Frame, app: &App, area: Rect) {
    let visible = app.visible_installed();
    let title = format!("installed · {}", kind_filter_label(app.kind_filter));
    if visible.is_empty() {
        draw_empty(f, area, &title, "Nothing installed in this prefix.");
        return;
    }
    let items: Vec<ListItem> = visible
        .iter()
        .map(|record| {
            let pinned = app
                .pins
                .keys()
                .any(|key| key.eq_ignore_ascii_case(&record.name));
            installed_item(record, pinned, area.width)
        })
        .collect();
    render_list(f, items, &title, area, &mut app.installed_state.clone());
}

fn installed_item(record: &state::Record, pinned: bool, width: u16) -> ListItem<'static> {
    let room = usize::from(width.saturating_sub(6));
    if room < 36 {
        return ListItem::new(Line::from(on_panel_bold(
            fit(&record.name, room.max(1)),
            th().paper,
        )));
    }
    let mut spans = vec![
        on_panel_bold(fit(&record.name, 22), th().paper),
        on_panel("  ", th().fog),
        on_panel(fit(&record.version, 12), th().mint),
        on_panel("  ", th().fog),
        on_panel(fit(&record.backend, 8), th().fog),
        on_panel("  ", th().fog),
        kind_span(record.kind.as_str()),
    ];
    if pinned {
        spans.push(on_panel_bold("  pin", th().amber));
    }
    ListItem::new(Line::from(spans))
}

fn draw_search(f: &mut ratatui::Frame, app: &App, area: Rect) {
    let title = if app.search_input.is_empty() {
        "search".to_string()
    } else {
        format!("search · {}", app.search_input)
    };
    if app.search_results.is_empty() {
        let message = if app.search_input.is_empty() {
            "Press / to search the catalogs."
        } else {
            "No matches."
        };
        draw_empty(f, area, &title, message);
        return;
    }
    let items: Vec<ListItem> = app
        .search_results
        .iter()
        .map(|package| search_item(package, area.width))
        .collect();
    render_list(f, items, &title, area, &mut app.search_state.clone());
}

fn search_item(package: &crate::backend::Package, width: u16) -> ListItem<'static> {
    let room = usize::from(width.saturating_sub(6));
    if room < 40 {
        return ListItem::new(Line::from(on_panel_bold(
            fit(&package.name, room.max(1)),
            th().paper,
        )));
    }
    let description_width = room.saturating_sub(46);
    ListItem::new(Line::from(vec![
        on_panel_bold(fit(&package.name, 22), th().paper),
        on_panel("  ", th().fog),
        on_panel(fit(&package.version, 10), th().mint),
        on_panel("  ", th().fog),
        on_panel(fit(&package.backend, 8), th().fog),
        on_panel("  ", th().fog),
        on_panel(fit(&package.description, description_width), th().fog),
    ]))
}

fn draw_groups(f: &mut ratatui::Frame, app: &App, area: Rect) {
    if app.groups.is_empty() {
        draw_empty(f, area, "groups", "No groups yet.");
        return;
    }
    let items: Vec<ListItem> = app
        .groups
        .iter()
        .map(|group| {
            ListItem::new(Line::from(vec![
                on_panel_bold(fit(&group.name, 22), th().paper),
                on_panel(format!("  {} packages", group.packages.len()), th().fog),
            ]))
        })
        .collect();
    render_list(f, items, "groups", area, &mut app.group_state.clone());
}

fn draw_snapshots(f: &mut ratatui::Frame, app: &App, area: Rect) {
    if app.snapshots.is_empty() {
        draw_empty(f, area, "snapshots", "No snapshots yet.");
        return;
    }
    let items: Vec<ListItem> = app
        .snapshots
        .iter()
        .map(|snap| {
            ListItem::new(Line::from(vec![
                on_panel_bold(fit(&snap.id, 26), th().paper),
                on_panel(format!("  {:>3}", snap.packages.len()), th().mint),
                on_panel(format!("  {}", fit(&snap.reason, 24)), th().fog),
            ]))
        })
        .collect();
    render_list(f, items, "snapshots", area, &mut app.snapshot_state.clone());
}

fn render_list(
    f: &mut ratatui::Frame,
    items: Vec<ListItem<'static>>,
    title: &str,
    area: Rect,
    state: &mut ListState,
) {
    let list = List::new(items)
        .block(panel(title))
        .style(Style::new().bg(th().panel).fg(th().paper))
        .highlight_symbol(on_panel_bold("❯ ", th().amber))
        .highlight_style(
            Style::new()
                .bg(th().select)
                .fg(th().paper)
                .add_modifier(Modifier::BOLD),
        )
        .highlight_spacing(HighlightSpacing::Always);
    f.render_stateful_widget(list, area, state);
}

fn draw_empty(f: &mut ratatui::Frame, area: Rect, title: &str, message: &str) {
    let paragraph = Paragraph::new(on_panel(message.to_string(), th().fog)).block(panel(title));
    f.render_widget(paragraph, area);
}

fn kind_span(kind: &str) -> Span<'static> {
    let color = match kind {
        "app" => th().amber,
        "cli" => th().mint,
        "library" => th().library,
        "plugin" => th().plugin,
        _ => th().fog,
    };
    Span::styled(
        format!(" {kind} "),
        Style::new()
            .fg(th().ink)
            .bg(color)
            .add_modifier(Modifier::BOLD),
    )
}

fn fit(text: &str, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    let count = text.chars().count();
    if count <= width {
        return format!("{text:<width$}");
    }
    if width == 1 {
        return "…".into();
    }
    let keep: String = text.chars().take(width - 1).collect();
    format!("{keep}…")
}

fn short_path(path: &std::path::Path, max: usize) -> String {
    let text = path.display().to_string();
    let count = text.chars().count();
    if count <= max {
        return text;
    }
    let keep = max.saturating_sub(1);
    let tail: String = text.chars().skip(count - keep).collect();
    format!("…{tail}")
}

/// Kind is re-exported for the ledger display.
pub fn kind_label(kind: Kind) -> &'static str {
    kind.as_str()
}

/// `q` closes help and confirmation instead of quitting the TUI.
pub fn overlay_consumes_quit(overlay: Overlay) -> bool {
    !matches!(overlay, Overlay::None)
}

pub fn cycle_kind_filter(filter: KindFilter) -> KindFilter {
    match filter {
        KindFilter::All => KindFilter::App,
        KindFilter::App => KindFilter::Plugin,
        KindFilter::Plugin => KindFilter::Cli,
        KindFilter::Cli => KindFilter::Library,
        KindFilter::Library => KindFilter::Other,
        KindFilter::Other => KindFilter::All,
    }
}

pub fn kind_filter_label(filter: KindFilter) -> &'static str {
    match filter {
        KindFilter::All => "all",
        KindFilter::App => "app",
        KindFilter::Plugin => "plugin",
        KindFilter::Cli => "cli",
        KindFilter::Library => "library",
        KindFilter::Other => "other",
    }
}

pub fn kind_allowed(filter: KindFilter, kind: Kind) -> bool {
    match filter {
        KindFilter::All => true,
        KindFilter::App => kind == Kind::App,
        KindFilter::Plugin => kind == Kind::Plugin,
        KindFilter::Cli => kind == Kind::Cli,
        KindFilter::Library => kind == Kind::Library,
        KindFilter::Other => kind == Kind::Other,
    }
}

/// Keep packages whose name or description contains `query`, then rank them.
pub fn filter_search(query: &str, packages: &[Package]) -> Vec<Package> {
    let q = query.trim().to_ascii_lowercase();
    let matched: Vec<Package> = if q.is_empty() {
        packages.to_vec()
    } else {
        packages
            .iter()
            .filter(|p| {
                p.name.to_ascii_lowercase().contains(&q)
                    || p.description.to_ascii_lowercase().contains(&q)
            })
            .cloned()
            .collect()
    };
    crate::insight::rank_packages(query, matched)
}

/// Insert a pin, or remove it when the name is already pinned (case-insensitive).
pub fn toggle_pin(
    pins: &BTreeMap<String, String>,
    name: &str,
    version: &str,
) -> (BTreeMap<String, String>, String) {
    let mut next = pins.clone();
    if let Some(key) = next.keys().find(|k| k.eq_ignore_ascii_case(name)).cloned() {
        next.remove(&key);
        (next, format!("unpinned {name}"))
    } else {
        next.insert(name.to_string(), version.to_string());
        (next, format!("pinned {name} at {version}"))
    }
}

/// Added, removed, and version-changed packages between two snapshots.
pub fn snapshot_change_summary(
    older: &snapshot::SnapshotManifest,
    newer: &snapshot::SnapshotManifest,
) -> String {
    let delta = crate::insight::diff_snapshots(older, newer);
    format!(
        "since {}: added {} removed {} changed {}",
        older.id,
        list_or_none(&delta.added),
        list_or_none(&delta.removed),
        if delta.changed.is_empty() {
            "none".into()
        } else {
            delta
                .changed
                .iter()
                .map(|c| format!("{} {}->{}", c.name, c.from, c.to))
                .collect::<Vec<_>>()
                .join(", ")
        }
    )
}

fn list_or_none(names: &[String]) -> String {
    if names.is_empty() {
        "none".into()
    } else {
        names.join(", ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tab_titles_unique() {
        let titles: Vec<&str> = Tab::ALL.iter().map(|t| t.title()).collect();
        let mut sorted = titles.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(titles.len(), sorted.len());
    }

    #[test]
    fn upgrade_takes_the_lock_after_the_check() {
        // Source-level guard: the TUI has no test seam for the network check.
        let src = include_str!("tui.rs");
        let body = &src[src.find("async fn upgrade_pkg(").unwrap()..];
        let body = &body[..body.find("\nfn ").unwrap_or(body.len())];
        let check = body.find("plan_upgrade(").unwrap();
        let lock = body.find("try_acquire(").unwrap();
        let apply = body.find("apply_planned_upgrade(").unwrap();
        assert!(check < lock && lock < apply);
        let mutating = src.find("let mutating = matches!").unwrap();
        let line = &src[mutating..][..src[mutating..].find(';').unwrap()];
        assert!(!line.contains("'u'"), "event_loop must not lock for `u`");
    }

    #[test]
    fn kind_label_matches_kind() {
        assert_eq!(kind_label(Kind::Cli), "cli");
        assert_eq!(kind_label(Kind::App), "app");
    }

    #[test]
    fn kind_filter_cycles_and_hides_other_kinds() {
        let mut filter = KindFilter::All;
        filter = cycle_kind_filter(filter);
        assert_eq!(filter, KindFilter::App);
        assert!(kind_allowed(filter, Kind::App));
        assert!(!kind_allowed(filter, Kind::Cli));
        for _ in 0..5 {
            filter = cycle_kind_filter(filter);
        }
        assert_eq!(filter, KindFilter::All);
        assert!(kind_allowed(filter, Kind::Library));
    }

    #[test]
    fn search_preview_ranks_exact_name_first() {
        let packages = vec![
            Package {
                name: "other".into(),
                version: "1".into(),
                description: "a jq clone".into(),
                homepage: String::new(),
                backend: "custom".into(),
                tags: vec![],
            },
            Package {
                name: "jq".into(),
                version: "1".into(),
                description: "command".into(),
                homepage: String::new(),
                backend: "brew".into(),
                tags: vec![],
            },
            Package {
                name: "jq-front".into(),
                version: "1".into(),
                description: "prefix".into(),
                homepage: String::new(),
                backend: "aqua".into(),
                tags: vec![],
            },
        ];
        let shown = filter_search("jq", &packages);
        let names: Vec<_> = shown.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, vec!["jq", "jq-front", "other"]);
    }

    #[test]
    fn pin_toggle_inserts_then_removes_ignoring_case() {
        let pins = BTreeMap::new();
        let (pins, message) = toggle_pin(&pins, "jq", "1.7");
        assert_eq!(message, "pinned jq at 1.7");
        assert_eq!(pins.get("jq").map(String::as_str), Some("1.7"));
        let (pins, message) = toggle_pin(&pins, "JQ", "1.8");
        assert_eq!(message, "unpinned JQ");
        assert!(pins.is_empty());
    }

    #[test]
    fn help_and_confirm_consume_quit() {
        assert!(!overlay_consumes_quit(Overlay::None));
        assert!(overlay_consumes_quit(Overlay::Help));
        assert!(overlay_consumes_quit(Overlay::ConfirmRemove(0)));
        assert!(overlay_consumes_quit(Overlay::ConfirmRestore(1)));
    }

    #[test]
    fn snapshot_detail_uses_shipped_diff() {
        let older = snapshot::SnapshotManifest {
            id: "old".into(),
            created_at: String::new(),
            reason: String::new(),
            prefix: std::path::PathBuf::from("/prefix"),
            packages: vec![snapshot::SnapshotPackage {
                name: "jq".into(),
                version: "1.7".into(),
                backend: "brew".into(),
                cellar: std::path::PathBuf::from("/cellar/jq"),
            }],
            bin_links: vec![],
            ledger: serde_json::json!({}),
            kegs: None,
            selected: None,
        };
        let mut newer = older.clone();
        newer.id = "new".into();
        newer.packages[0].version = "1.8".into();
        newer.packages.push(snapshot::SnapshotPackage {
            name: "rg".into(),
            version: "14".into(),
            backend: "github".into(),
            cellar: std::path::PathBuf::from("/cellar/rg"),
        });
        let text = snapshot_change_summary(&older, &newer);
        assert!(text.contains("jq 1.7->1.8"), "{text}");
        assert!(text.contains("rg"), "{text}");
    }

    fn sample_app() -> App {
        let (tx, rx) = mpsc::unbounded_channel();
        let mut installed_state = ListState::default();
        installed_state.select(Some(0));
        let mut pins = BTreeMap::new();
        pins.insert("jq".into(), "1.8".into());
        App {
            prefix: std::path::PathBuf::from("/prefix"),
            tab: Tab::Installed,
            installed: vec![state::Record {
                name: "jq".into(),
                version: "1.8".into(),
                backend: "brew".into(),
                cellar: std::path::PathBuf::from("/prefix/cellar/jq/1.8"),
                installed_at: String::new(),
                kind: Kind::Cli,
                depends_on: vec![],
                prefix: std::path::PathBuf::from("/prefix"),
            }],
            groups: vec![Group {
                name: "dev".into(),
                description: "tools".into(),
                packages: vec![],
            }],
            snapshots: vec![],
            search_input: "jq".into(),
            search_results: vec![Package {
                name: "jq".into(),
                version: "1.8".into(),
                description: "command-line json processor".into(),
                homepage: "https://jqlang.org".into(),
                backend: "brew".into(),
                tags: vec![],
            }],
            search_state: {
                let mut state = ListState::default();
                state.select(Some(0));
                state
            },
            installed_state,
            group_state: {
                let mut state = ListState::default();
                state.select(Some(0));
                state
            },
            snapshot_state: ListState::default(),
            status: "ready".into(),
            input_mode: false,
            overlay: Overlay::None,
            kind_filter: KindFilter::All,
            pins,
            rx,
            tx,
        }
    }

    fn screen(app: &App, width: u16, height: u16) -> String {
        let backend = ratatui::backend::TestBackend::new(width, height);
        let mut terminal = ratatui::Terminal::new(backend).expect("test terminal");
        terminal.draw(|frame| draw(frame, app)).expect("draw");
        terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect()
    }

    #[test]
    fn console_shows_masthead_tabs_and_the_selected_package() {
        let text = screen(&sample_app(), 100, 28);
        assert!(text.contains("maca"), "{text}");
        assert!(text.contains(env!("CARGO_PKG_VERSION")), "{text}");
        assert!(text.contains("Installed"), "{text}");
        assert!(text.contains("Search"), "{text}");
        assert!(text.contains("Groups"), "{text}");
        assert!(text.contains("Snapshots"), "{text}");
        assert!(text.contains("jq"), "{text}");
        assert!(text.contains("1.8"), "{text}");
        assert!(text.contains("ready"), "{text}");
        assert!(text.contains("pin"), "{text}");
    }

    #[test]
    fn every_tab_and_overlay_draws() {
        let mut app = sample_app();
        for tab in Tab::ALL {
            app.tab = tab;
            app.overlay = Overlay::None;
            app.input_mode = false;
            let text = screen(&app, 96, 28);
            assert!(text.contains(tab.title()), "{tab:?} {text}");
        }
        app.overlay = Overlay::Help;
        let help = screen(&app, 96, 28);
        assert!(help.contains("upgrade"), "{help}");
        assert!(help.contains("does not quit"), "{help}");
        app.tab = Tab::Installed;
        app.overlay = Overlay::ConfirmRemove(0);
        let confirm = screen(&app, 96, 28);
        assert!(confirm.contains("jq"), "{confirm}");
        assert!(confirm.contains("confirm"), "{confirm}");
        app.input_mode = true;
        app.overlay = Overlay::None;
        let query = screen(&app, 96, 28);
        assert!(query.contains("jq"), "{query}");
    }

    #[test]
    fn narrow_console_still_draws() {
        let text = screen(&sample_app(), 24, 10);
        assert!(
            text.contains("maca") || text.contains("jq") || text.contains("Installed"),
            "{text}"
        );
    }
}
