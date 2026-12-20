pub mod dialogs;
pub mod macos;
pub mod model;
pub mod photo;
pub mod snapshot;
pub mod theme;
pub mod tray;

use crate::bash_bridge::{spawn_script, BridgeEvent, LogStream, OutputLine};
use crate::config::{
    add_repo_to_config, load_config, resolve_config_path,
    write_starter_config, ConfigState, ConfigWatcher,
};
use crate::discovery::{
    refresh_worktrees, relative_time, scan_all_repos_cached, CachedWorktree, RepoSnapshot,
    ScanCache, ScanMode, SortOrder, WorktreeEntry,
};
use crate::gui::dialogs::{CheckResult, CreateDlg, DeleteDlg, Dialog, DialogOutcome, RenameDlg, ResetDlg};
use crate::gui::model::{
    ahead_phrase, group_tasks, parse_check_line, plural, pretty_path, sort_tasks, status_phrase,
    TaskGroup,
};
use crate::gui::theme::{
    dim, faint, hairline, icon_button, paint_icon, pill, status_dot, Btn, Icon, Tone,
    wash, ACCENT, CONTROL_EDGE, DANGER, HOVER, INFO, RADIUS_BADGE, RADIUS_PANEL, RADIUS_ROW,
    SIZE_BODY, SIZE_SMALL, SIZE_TASK, TEXT, TEXT_DIM, TEXT_FAINT, WARN,
};
use crate::gui::tray::{TrayAction, TrayHandle};
use eframe::egui::{
    self, pos2, vec2, Align, Color32, CornerRadius, FontId, Key, Layout, Margin, Modifiers,
    PopupCloseBehavior, Rect, RichText, Sense, Shape, Stroke, Ui,
};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

const MENU_W: f32 = 26.0 + 8.0 + 2.0;
const WINDOW_RADIUS: u8 = RADIUS_PANEL;
/// Minimum time between automatic focus/show refreshes so switching windows
/// doesn't keep the header spinner running constantly.
const AUTO_SCAN_COOLDOWN: Duration = Duration::from_secs(120);

pub fn run_gui(start_visible: bool) -> eframe::Result<()> {
    let viewport = egui::ViewportBuilder::default()
        .with_title("Twigly")
        .with_decorations(false)
        .with_transparent(true)
        // Float above other apps so clicking elsewhere doesn't bury the panel;
        // it only goes away via Esc, the ✕ button, ⌘W or the menu bar icon.
        .with_window_level(egui::WindowLevel::AlwaysOnTop)
        .with_visible(start_visible)
        .with_inner_size([760.0, 700.0])
        .with_min_inner_size([560.0, 420.0])
        .with_resizable(true);

    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    eframe::run_native(
        "Twigly",
        options,
        Box::new(move |cc| {
            theme::install(&cc.egui_ctx);
            Ok(Box::new(TwiglyApp::new(cc.egui_ctx.clone(), start_visible)))
        }),
    )
}

/// Something the user asked for while a view was being drawn; applied after
/// drawing so views can borrow app state immutably.
enum Intent {
    NewTask,
    AddToTask { name: String, repo: String, folder: Option<PathBuf> },
    Rename(TaskGroup),
    /// Rename only the ticked worktrees of a task.
    RenameSelected(TaskGroup),
    ToggleSelect(PathBuf),
    ClearSelection(Vec<PathBuf>),
    SelectAll(Vec<PathBuf>),
    Delete { task: TaskGroup, only: Option<WorktreeEntry> },
    Reset(WorktreeEntry),
    Reveal(PathBuf),
    Terminal(PathBuf),
    Copy(String),
    OpenConfig,
    RevealConfig,
    CopyConfigPath,
    ReloadConfig,
    CreateStarterConfig,
    AddRepo,
    Refresh,
    RefreshTask(TaskGroup),
    Hide,
    Quit,
    ClearSearch,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum StatusTone {
    Ok,
    Err,
    Info,
}

struct Status {
    text: String,
    tone: StatusTone,
}

struct ActionJob {
    rx: Receiver<BridgeEvent>,
    running_label: String,
    success_label: String,
    lines: Vec<OutputLine>,
}

struct PreflightJob {
    rx: Receiver<BridgeEvent>,
    args: Vec<String>,
    lines: Vec<OutputLine>,
}

enum ScanMsg {
    Partial(Vec<RepoSnapshot>),
    Done(Vec<RepoSnapshot>, ScanCache),
}

struct TaskRefreshMsg {
    task_name: String,
    updates: Vec<(WorktreeEntry, CachedWorktree)>,
}

struct TwiglyApp {
    window_visible: bool,
    glass_installed: bool,
    was_focused: bool,
    tray: Option<TrayHandle>,
    config_state: ConfigState,
    config_watcher: Option<ConfigWatcher>,

    snapshots: Vec<RepoSnapshot>,
    tasks: Vec<TaskGroup>,
    scan_cache: ScanCache,
    scan_rx: Option<Receiver<ScanMsg>>,
    is_scanning: bool,
    has_scanned: bool,
    last_scan_at: Option<Instant>,
    refreshing_tasks: HashSet<String>,
    task_refresh_tx: Sender<TaskRefreshMsg>,
    task_refresh_rx: Receiver<TaskRefreshMsg>,

    search: String,
    focus_search: bool,
    sort_order: SortOrder,
    changes_only: bool,
    show_repos: bool,
    /// Ticked worktree rows (by path), for renaming several at once.
    selected: HashSet<PathBuf>,
    photo: photo::Photo,

    dialog: Option<Dialog>,
    action: Option<ActionJob>,
    preflight: Option<PreflightJob>,

    log: Vec<OutputLine>,
    log_open: bool,
    status: Option<Status>,

    snap: Option<snapshot::Snapshotter>,
    snap_scene_done: bool,
    frame_count: u64,
}

impl TwiglyApp {
    fn new(ctx: egui::Context, start_visible: bool) -> Self {
        let tray = match TrayHandle::init(ctx.clone()) {
            Ok(t) => Some(t),
            Err(e) => {
                eprintln!("[twigly] tray init warning: {e}");
                None
            }
        };

        macos::install_reopen_handler(ctx.clone());

        let config_path = resolve_config_path();
        let config_state = load_config(&config_path);
        crate::applog::info("config", &format!("loaded {}: {}", config_path.display(), if config_state.config().is_some() { "ok" } else { "not usable" }));
        let config_watcher = ConfigWatcher::watch(&config_path).ok();

        let (task_refresh_tx, task_refresh_rx) = mpsc::channel();

        let mut app = Self {
            window_visible: start_visible,
            glass_installed: false,
            was_focused: false,
            tray,
            config_state,
            config_watcher,
            snapshots: Vec::new(),
            tasks: Vec::new(),
            scan_cache: ScanCache::load(),
            scan_rx: None,
            is_scanning: false,
            has_scanned: false,
            last_scan_at: None,
            refreshing_tasks: HashSet::new(),
            task_refresh_tx,
            task_refresh_rx,
            search: String::new(),
            focus_search: false,
            sort_order: SortOrder::LastCommitDesc,
            changes_only: false,
            show_repos: false,
            selected: HashSet::new(),
            photo: photo::Photo::default(),
            dialog: None,
            action: None,
            preflight: None,
            log: Vec::new(),
            log_open: false,
            status: None,
            snap: snapshot::Snapshotter::from_env(),
            snap_scene_done: false,
            frame_count: 0,
        };
        app.trigger_scan(&ctx, ScanMode::Incremental);
        app
    }

    // -----------------------------------------------------------------------
    // Background work
    // -----------------------------------------------------------------------

    fn reload_config(&mut self, ctx: &egui::Context, announce: bool) {
        let path = resolve_config_path();
        self.config_state = load_config(&path);
        self.config_watcher = ConfigWatcher::watch(&path).ok();
        crate::applog::info("config", &format!("loaded {}: {}", path.display(), if self.config_state.config().is_some() { "ok" } else { "not usable" }));
        if announce {
            self.set_status(StatusTone::Info, "Config reloaded");
        }
        self.trigger_scan(ctx, ScanMode::Incremental);
    }

    fn trigger_scan(&mut self, ctx: &egui::Context, mode: ScanMode) {
        let Some(cfg) = self.config_state.config().cloned().filter(|c| !c.repos.is_empty()) else {
            self.snapshots.clear();
            self.tasks.clear();
            self.scan_cache = ScanCache::default();
            self.has_scanned = true;
            self.is_scanning = false;
            return;
        };
        if self.is_scanning {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let ctx_clone = ctx.clone();
        let prev_cache = self.scan_cache.clone();
        let send_partial = !self.has_scanned;
        self.is_scanning = true;
        self.scan_rx = Some(rx);
        thread::spawn(move || {
            let (snaps, new_cache) =
                scan_all_repos_cached(&cfg, &prev_cache, mode, |partial| {
                    if send_partial {
                        let _ = tx.send(ScanMsg::Partial(partial));
                        ctx_clone.request_repaint();
                    }
                });
            new_cache.save();
            let _ = tx.send(ScanMsg::Done(snaps, new_cache));
            ctx_clone.request_repaint();
        });
    }

    fn trigger_auto_scan(&mut self, ctx: &egui::Context) {
        if let Some(last) = self.last_scan_at {
            if last.elapsed() < AUTO_SCAN_COOLDOWN {
                return;
            }
        }
        self.trigger_scan(ctx, ScanMode::Incremental);
    }

    fn trigger_task_refresh(&mut self, ctx: &egui::Context, task: TaskGroup) {
        let Some(cfg) = self.config_state.config().cloned() else {
            return;
        };
        if !self.refreshing_tasks.insert(task.name.clone()) {
            return;
        }
        let tx = self.task_refresh_tx.clone();
        let ctx_clone = ctx.clone();
        let task_name = task.name;
        let members = task.members;
        thread::spawn(move || {
            let updates = refresh_worktrees(&members, &cfg);
            let _ = tx.send(TaskRefreshMsg { task_name, updates });
            ctx_clone.request_repaint();
        });
    }

    fn set_status(&mut self, tone: StatusTone, text: impl Into<String>) {
        let text = text.into();
        if matches!(tone, StatusTone::Err) {
            crate::applog::error("status", &text);
        }
        self.status = Some(Status { text, tone });
    }

    fn set_visible(&mut self, ctx: &egui::Context, visible: bool) {
        self.window_visible = visible;
        if visible {
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            macos::activate_app();
            self.trigger_auto_scan(ctx);
        } else {
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            macos::hide_app();
        }
    }

    fn poll_background(&mut self, ctx: &egui::Context) {
        let mut actions = Vec::new();
        if let Some(tray) = &self.tray {
            while let Ok(a) = tray.rx.try_recv() {
                actions.push(a);
            }
        }
        for action in actions {
            match action {
                TrayAction::ToggleWindow => self.set_visible(ctx, !self.window_visible),
                TrayAction::ShowWindow => self.set_visible(ctx, true),
                TrayAction::ReloadConfig => self.reload_config(ctx, true),
                TrayAction::OpenConfig => macos::open_in_default_editor(self.config_state.path()),
                TrayAction::Quit => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            }
        }

        if macos::take_reopen_request() {
            eprintln!("[twigly] reopen requested; showing window");
            self.set_visible(ctx, true);
        }

        let mut config_changed = false;
        if let Some(watcher) = &self.config_watcher {
            while watcher.rx.try_recv().is_ok() {
                config_changed = true;
            }
        }
        if config_changed {
            self.reload_config(ctx, true);
        }

        // Re-scan when the window regains focus, throttled by AUTO_SCAN_COOLDOWN
        // and incremental so old clean worktrees aren't re-indexed.
        let focused = ctx.input(|i| i.focused);
        if focused && !self.was_focused && self.has_scanned {
            self.trigger_auto_scan(ctx);
        }
        self.was_focused = focused;

        let mut finish_scan = false;
        if let Some(rx) = &self.scan_rx {
            loop {
                match rx.try_recv() {
                    Ok(ScanMsg::Partial(snaps)) => {
                        self.tasks = group_tasks(&snaps);
                        self.snapshots = snaps;
                        self.has_scanned = true;
                    }
                    Ok(ScanMsg::Done(snaps, cache)) => {
                        self.tasks = group_tasks(&snaps);
                        let live: HashSet<&PathBuf> = snaps
                            .iter()
                            .flat_map(|s| s.worktrees.iter().map(|w| &w.path))
                            .collect();
                        self.selected.retain(|p| live.contains(p));
                        self.snapshots = snaps;
                        self.scan_cache = cache;
                        self.has_scanned = true;
                        self.last_scan_at = Some(Instant::now());
                        finish_scan = true;
                        break;
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        finish_scan = true;
                        break;
                    }
                }
            }
        }
        if finish_scan {
            self.is_scanning = false;
            self.scan_rx = None;
        }

        // Single-task refresh results → merge in-place without a full scan.
        let mut merged_task = false;
        while let Ok(msg) = self.task_refresh_rx.try_recv() {
            self.refreshing_tasks.remove(&msg.task_name);
            for (updated, cached) in msg.updates {
                self.scan_cache.entries.insert(updated.path.clone(), cached);
                for snap in &mut self.snapshots {
                    if let Some(slot) = snap.worktrees.iter_mut().find(|w| w.path == updated.path) {
                        *slot = updated.clone();
                    }
                }
            }
            merged_task = true;
        }
        if merged_task {
            self.tasks = group_tasks(&self.snapshots);
        }

        // Preflight (read-only) job → feeds the open dialog's checks.
        let mut preflight_done: Option<(Vec<String>, CheckResult)> = None;
        if let Some(job) = &mut self.preflight {
            while let Ok(ev) = job.rx.try_recv() {
                match ev {
                    BridgeEvent::Line(l) => job.lines.push(l),
                    BridgeEvent::Finished { exit_code } => {
                        let lines = job
                            .lines
                            .iter()
                            .filter_map(|l| parse_check_line(&l.text))
                            .collect();
                        preflight_done = Some((
                            job.args.clone(),
                            CheckResult {
                                lines,
                                exit: exit_code,
                            },
                        ));
                    }
                }
            }
        }
        if let Some((args, mut result)) = preflight_done {
            self.preflight = None;
            let bases = model::path_bases(&self.message_bases());
            for l in &mut result.lines {
                l.message = model::shorten_paths(&l.message, &bases);
            }
            if let Some(d) = &mut self.dialog {
                d.checks_mut().deliver(&args, result);
            }
        }

        // Mutating job → activity log + status bar.
        let mut action_done: Option<i32> = None;
        if let Some(job) = &mut self.action {
            while let Ok(ev) = job.rx.try_recv() {
                match ev {
                    BridgeEvent::Line(l) => {
                        crate::applog::info("action", &l.text);
                        job.lines.push(l.clone());
                        self.log.push(l);
                    }
                    BridgeEvent::Finished { exit_code } => {
                        crate::applog::info("action", &format!("exit {exit_code}"));
                        action_done = Some(exit_code);
                    }
                }
            }
            if self.log.len() > 2000 {
                let drain = self.log.len() - 1500;
                self.log.drain(0..drain);
            }
        }
        if let Some(exit_code) = action_done {
            let job = self.action.take().expect("action job present");
            if exit_code == 0 {
                self.dialog = None;
                self.set_status(StatusTone::Ok, job.success_label);
            } else {
                let bases = model::path_bases(&self.message_bases());
                let problems: Vec<_> = job
                    .lines
                    .iter()
                    .filter_map(|l| parse_check_line(&l.text))
                    .map(|mut c| {
                        c.message = model::shorten_paths(&c.message, &bases);
                        c
                    })
                    .filter(|c| {
                        matches!(
                            c.level,
                            model::CheckLevel::Block | model::CheckLevel::Error
                        )
                    })
                    .collect();
                let first = problems
                    .first()
                    .map(|c| c.message.clone())
                    .unwrap_or_else(|| format!("exit code {exit_code}"));
                self.set_status(StatusTone::Err, format!("Failed: {first}"));
                match &mut self.dialog {
                    Some(d) => d.set_failure(problems),
                    None => self.log_open = true,
                }
            }
            self.trigger_scan(ctx, ScanMode::Incremental);
        }
    }

    /// Directories whose prefix is hidden in script messages (worktree base and
    /// the parent of every task folder).
    fn message_bases(&self) -> Vec<PathBuf> {
        let mut dirs: Vec<PathBuf> = Vec::new();
        if let Some(cfg) = self.config_state.config() {
            dirs.push(cfg.expanded_worktree_base());
        }
        for t in &self.tasks {
            if let Some(parent) = t.folder.as_deref().and_then(|f| f.parent()) {
                dirs.push(parent.to_path_buf());
            }
        }
        dirs
    }

    fn launch_preflight(&mut self, ctx: &egui::Context) {
        if self.preflight.is_some() {
            return;
        }
        let now = ctx.input(|i| i.time);
        let Some(d) = &mut self.dialog else { return };
        let checks = d.checks_mut();
        match checks.wants_launch(now) {
            Some(args) => {
                checks.in_flight = Some(args.clone());
                let ctx_clone = ctx.clone();
                let rx = spawn_script(args.clone(), move || ctx_clone.request_repaint());
                self.preflight = Some(PreflightJob {
                    rx,
                    args,
                    lines: Vec::new(),
                });
            }
            None => {
                if checks.is_pending() {
                    ctx.request_repaint_after(Duration::from_millis(120));
                }
            }
        }
    }

    fn launch_action(&mut self, ctx: &egui::Context, args: Vec<String>, running: String, success: String) {
        if self.action.is_some() {
            return;
        }
        crate::applog::info("action", &format!("$ twigly-wt.sh {}", args.join(" ")));
        let ctx_clone = ctx.clone();
        let rx = spawn_script(args, move || ctx_clone.request_repaint());
        self.status = None;
        self.action = Some(ActionJob {
            rx,
            running_label: running,
            success_label: success,
            lines: Vec::new(),
        });
    }

    fn handle_shortcuts(&mut self, ctx: &egui::Context) -> Vec<Intent> {
        let mut out = Vec::new();
        ctx.input_mut(|i| {
            if i.consume_key(Modifiers::COMMAND, Key::W) {
                out.push(Intent::Hide);
            }
            if i.consume_key(Modifiers::COMMAND, Key::Q) {
                out.push(Intent::Quit);
            }
            if i.consume_key(Modifiers::COMMAND, Key::R) {
                out.push(Intent::Refresh);
            }
            if i.consume_key(Modifiers::COMMAND, Key::N) {
                out.push(Intent::NewTask);
            }
            if i.consume_key(Modifiers::COMMAND, Key::F) {
                self.focus_search = true;
            }
            if i.consume_key(Modifiers::COMMAND, Key::L) {
                self.log_open = !self.log_open;
            }
        });

        let popup_open = ctx.memory(|m| m.any_popup_open());
        if !popup_open && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            if self.dialog.is_some() {
                self.dialog = None;
            } else if !self.search.is_empty() {
                self.search.clear();
            } else {
                out.push(Intent::Hide);
            }
        }
        out
    }

    fn apply(&mut self, ctx: &egui::Context, intent: Intent) {
        match intent {
            Intent::NewTask => {
                if self.dialog.is_none() {
                    if let Some(cfg) = self.config_state.config() {
                        if !cfg.repos.is_empty() {
                            let mut d = CreateDlg::new(cfg);
                            d.existing = self.tasks.iter().map(|t| t.name.clone()).collect();
                            self.dialog = Some(Dialog::Create(d));
                        }
                    }
                }
            }
            Intent::AddToTask { name, repo, folder } => {
                if let Some(cfg) = self.config_state.config() {
                    self.dialog = Some(Dialog::Create(CreateDlg::add_to_task(cfg, name, repo, folder)));
                }
            }
            Intent::Rename(task) => self.dialog = Some(Dialog::Rename(RenameDlg::new(task))),
            Intent::RenameSelected(task) => {
                let dlg = RenameDlg::for_selected(task, &self.selected);
                self.dialog = Some(Dialog::Rename(dlg));
            }
            Intent::ToggleSelect(p) => {
                if !self.selected.remove(&p) {
                    self.selected.insert(p);
                }
            }
            Intent::SelectAll(paths) => self.selected.extend(paths),
            Intent::ClearSelection(paths) => {
                for p in paths {
                    self.selected.remove(&p);
                }
            }
            Intent::Delete { task, only } => {
                self.dialog = Some(Dialog::Delete(DeleteDlg::new(task, only)))
            }
            Intent::Reset(wt) => {
                self.dialog = Some(Dialog::Reset(ResetDlg::new(wt, ctx)))
            }
            Intent::Reveal(p) => macos::reveal_in_finder(&p),
            Intent::Terminal(p) => macos::open_in_terminal(&p),
            Intent::Copy(text) => {
                macos::copy_to_clipboard(&text);
                self.set_status(StatusTone::Info, format!("Copied {text}"));
            }
            Intent::OpenConfig => macos::open_in_default_editor(self.config_state.path()),
            Intent::RevealConfig => macos::reveal_in_finder(self.config_state.path()),
            Intent::CopyConfigPath => {
                let p = self.config_state.path().to_string_lossy().to_string();
                macos::copy_to_clipboard(&p);
                self.set_status(StatusTone::Info, format!("Copied {p}"));
            }
            Intent::ReloadConfig => self.reload_config(ctx, true),
            Intent::CreateStarterConfig => {
                let path = self.config_state.path().to_path_buf();
                match write_starter_config(&path) {
                    Ok(()) => {
                        macos::open_in_default_editor(&path);
                        self.reload_config(ctx, false);
                        self.set_status(StatusTone::Ok, format!("Created {}", pretty_path(&path)));
                    }
                    Err(e) => self.set_status(StatusTone::Err, format!("{e}")),
                }
            }
            Intent::AddRepo => {
                let Some(folder) = rfd::FileDialog::new()
                    .set_title("Choose a Git repository to add to Twigly")
                    .pick_folder()
                else {
                    return;
                };
                let path = self.config_state.path().to_path_buf();
                if !path.exists() {
                    if let Err(e) = write_starter_config(&path) {
                        self.set_status(StatusTone::Err, format!("{e}"));
                        return;
                    }
                }
                match add_repo_to_config(&path, &folder) {
                    Ok(name) => {
                        self.reload_config(ctx, false);
                        self.set_status(
                            StatusTone::Ok,
                            format!("Added {name} to {}", pretty_path(&path)),
                        );
                    }
                    Err(e) => self.set_status(StatusTone::Err, format!("{e}")),
                }
            }
            Intent::Refresh => self.trigger_scan(ctx, ScanMode::Full),
            Intent::RefreshTask(task) => self.trigger_task_refresh(ctx, task),
            Intent::Hide => self.set_visible(ctx, false),
            Intent::Quit => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            Intent::ClearSearch => self.search.clear(),
        }
    }

    // -----------------------------------------------------------------------
    // Views
    // -----------------------------------------------------------------------

    fn header(&self, ui: &mut Ui, out: &mut Vec<Intent>) {
        // The whole header strip drags the window; widgets added afterwards sit
        // on top of it and receive their own clicks.
        let strip = ui.max_rect();
        let drag = ui.interact(strip, ui.id().with("window_drag"), Sense::click_and_drag());
        if drag.drag_started() {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
        }

        ui.horizontal(|ui| {
            ui.set_min_height(30.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if icon_button(ui, Icon::Close, "Hide window (Esc)").clicked() {
                    out.push(Intent::Hide);
                }
                more_menu(ui, "app_menu", "More", |ui| {
                    if menu_item(ui, "Add repository…", TEXT) {
                        out.push(Intent::AddRepo);
                    }
                    menu_separator(ui);
                    if menu_item(ui, "Open config file", TEXT) {
                        out.push(Intent::OpenConfig);
                    }
                    if menu_item(ui, "Show config in Finder", TEXT) {
                        out.push(Intent::RevealConfig);
                    }
                    if menu_item(ui, "Copy config path", TEXT) {
                        out.push(Intent::CopyConfigPath);
                    }
                    if menu_item(ui, "Reload config", TEXT) {
                        out.push(Intent::ReloadConfig);
                    }
                    menu_separator(ui);
                    if menu_item(ui, "Quit Twigly", TEXT) {
                        out.push(Intent::Quit);
                    }
                });
                if self.is_scanning {
                    let (rect, resp) = ui.allocate_exact_size(vec2(26.0, 26.0), Sense::hover());
                    egui::Spinner::new()
                        .size(13.0)
                        .color(TEXT_DIM)
                        .paint_at(ui, Rect::from_center_size(rect.center(), vec2(13.0, 13.0)));
                    resp.on_hover_text("Refreshing…");
                } else if icon_button(ui, Icon::Refresh, "Refresh all (⌘R)").clicked() {
                    out.push(Intent::Refresh);
                }
                ui.add_space(4.0);
                let can_create = matches!(self.config_state, ConfigState::Loaded { .. });
                if ui
                    .add(Btn::new("New task", Tone::Primary).icon(Icon::Plus).enabled(can_create))
                    .on_hover_text("Create a worktree in each repo (⌘N)")
                    .clicked()
                {
                    out.push(Intent::NewTask);
                }
                ui.add_space(8.0);

                // Title + summary take whatever room is left, truncating if needed.
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    paint_logo(ui);
                    ui.add(egui::Label::new(RichText::new("Twigly").size(16.0).color(TEXT).strong()).selectable(false));
                    if let Some(cfg) = self.config_state.config() {
                        let summary = format!(
                            "{} {} · {} {} · {}",
                            self.tasks.len(),
                            plural(self.tasks.len(), "task", "tasks"),
                            cfg.repos.len(),
                            plural(cfg.repos.len(), "repo", "repos"),
                            pretty_path(&cfg.expanded_worktree_base())
                        );
                        ui.add(egui::Label::new(faint(summary)).truncate().selectable(false));
                    }
                });
            });
        });
    }

    fn toolbar(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            let controls_w = 250.0;
            let search_w = (ui.available_width() - controls_w).max(160.0);
            egui::Frame::NONE
                .fill(theme::SURFACE_LO)
                .stroke(Stroke::new(1.0, theme::BORDER))
                .corner_radius(CornerRadius::same(RADIUS_ROW))
                .inner_margin(Margin::symmetric(12, 4))
                .show(ui, |ui| {
                    ui.set_width(search_w - 18.0);
                    ui.horizontal(|ui| {
                        let (r, _) = ui.allocate_exact_size(vec2(14.0, 20.0), Sense::hover());
                        paint_icon(ui.painter(), Icon::Search, r.center(), 12.0, TEXT_FAINT);
                        let clear_w = if self.search.is_empty() { 0.0 } else { 22.0 };
                        let resp = ui.add(
                            egui::TextEdit::singleline(&mut self.search)
                                .frame(false)
                                .hint_text(RichText::new("Search tasks, repos, commits").color(TEXT_FAINT))
                                .font(FontId::proportional(SIZE_BODY))
                                .desired_width(ui.available_width() - clear_w)
                                .margin(Margin::symmetric(2, 2)),
                        );
                        if self.focus_search {
                            resp.request_focus();
                            self.focus_search = false;
                        }
                        if !self.search.is_empty()
                            && theme::icon_button_sized(ui, Icon::Close, "Clear", 18.0, true).clicked()
                        {
                            self.search.clear();
                        }
                    });
                });

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if chip(ui, "With changes", self.changes_only)
                    .on_hover_text("Only show tasks with uncommitted changes")
                    .clicked()
                {
                    self.changes_only = !self.changes_only;
                }
                egui::ComboBox::from_id_salt("sort_order")
                    .selected_text(RichText::new(self.sort_order.label()).color(TEXT_DIM))
                    .width(118.0)
                    .show_ui(ui, |ui| {
                        for order in [SortOrder::LastCommitDesc, SortOrder::LastCommitAsc, SortOrder::NameAsc] {
                            ui.selectable_value(&mut self.sort_order, order, order.label());
                        }
                    });
            });
        });
    }

    fn task_list(&mut self, ui: &mut Ui, out: &mut Vec<Intent>) {
        let query = self.search.trim().to_lowercase();
        let mut visible: Vec<TaskGroup> = self
            .tasks
            .iter()
            .filter(|t| t.matches(&query))
            .filter(|t| !self.changes_only || t.has_changes())
            .cloned()
            .collect();
        sort_tasks(&mut visible, self.sort_order);

        let broken: Vec<RepoSnapshot> = self
            .snapshots
            .iter()
            .filter(|s| s.error.is_some())
            .cloned()
            .collect();

        let col = repo_col_width(ui, &self.snapshots);
        // Repositories are pinned above the (scrolling) task list.
        if !self.snapshots.is_empty() {
            self.repos_section(ui, out);
            ui.add_space(10.0);
        }
        egui::ScrollArea::vertical()
            .id_salt("task_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add_space(2.0);
                if !broken.is_empty() {
                    banner(ui, WARN, |ui| {
                        ui.label(
                            RichText::new(format!(
                                "{} {} could not be read",
                                broken.len(),
                                plural(broken.len(), "repository", "repositories")
                            ))
                            .color(WARN),
                        );
                        for s in &broken {
                            ui.label(dim(format!(
                                "{} — {}",
                                s.repo_name,
                                s.error.clone().unwrap_or_default()
                            )));
                        }
                    });
                    ui.add_space(10.0);
                }

                if !self.has_scanned {
                    ui.add_space(40.0);
                    ui.vertical_centered(|ui| {
                        ui.add(egui::Spinner::new().size(18.0).color(TEXT_DIM));
                        ui.label(dim("Reading worktrees…"));
                    });
                } else if self.tasks.is_empty() {
                    self.empty_state(ui, out);
                } else if visible.is_empty() {
                    ui.add_space(30.0);
                    ui.vertical_centered(|ui| {
                        let msg = if query.is_empty() {
                            "No tasks have uncommitted changes".to_string()
                        } else {
                            format!("Nothing matches “{}”", self.search.trim())
                        };
                        ui.label(RichText::new(msg).color(TEXT_DIM));
                        ui.add_space(6.0);
                        if ui.add(Btn::new("Show all tasks", Tone::Secondary)).clicked() {
                            out.push(Intent::ClearSearch);
                            self.changes_only = false;
                        }
                    });
                } else {
                    for task in &visible {
                        let refreshing = self.refreshing_tasks.contains(&task.name);
                        task_card(ui, task, col, &self.selected, refreshing, out);
                        ui.add_space(10.0);
                    }
                }

                ui.add_space(12.0);
            });
    }

    fn empty_state(&self, ui: &mut Ui, out: &mut Vec<Intent>) {
        let base = self
            .config_state
            .config()
            .map(|c| pretty_path(&c.expanded_worktree_base()))
            .unwrap_or_else(|| "~/jira".into());
        ui.add_space(24.0);
        glass_card(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.vertical_centered(|ui| {
                ui.add_space(10.0);
                ui.label(RichText::new("No tasks yet").size(SIZE_TASK).color(TEXT));
                ui.add_space(4.0);
                ui.label(dim(format!(
                    "A task is one branch name (like PAY-1234) checked out as a worktree in each of your repos, side by side in {base}/PAY-1234/."
                )));
                ui.add_space(12.0);
                if ui.add(Btn::new("Create your first task", Tone::Primary).icon(Icon::Plus)).clicked() {
                    out.push(Intent::NewTask);
                }
                ui.add_space(10.0);
            });
        });
    }

    fn repos_section(&mut self, ui: &mut Ui, out: &mut Vec<Intent>) {
        if self.snapshots.is_empty() {
            return;
        }
        let header = ui
            .horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(14.0, 18.0), Sense::hover());
                let icon = if self.show_repos { Icon::ChevronDown } else { Icon::ChevronRight };
                paint_icon(ui.painter(), icon, r.center(), 11.0, TEXT_DIM);
                ui.label(RichText::new("Repositories").color(TEXT_DIM).size(SIZE_SMALL).strong());
                ui.label(faint(format!("{} · main checkouts", self.snapshots.len())));
            })
            .response
            .interact(Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        if header.clicked() {
            self.show_repos = !self.show_repos;
        }
        if !self.show_repos {
            return;
        }
        ui.add_space(4.0);
        let col = repo_col_width(ui, &self.snapshots);
        glass_card(ui, |ui| {
            ui.set_width(ui.available_width());
            for (i, snap) in self.snapshots.iter().enumerate() {
                if i > 0 {
                    hairline(ui);
                }
                let main = snap.worktrees.iter().find(|w| w.is_main);
                row(ui, |ui| {
                    let color = match (&snap.error, main) {
                        (Some(_), _) => DANGER,
                        (_, Some(m)) if m.is_dirty() => WARN,
                        _ => TEXT_FAINT,
                    };
                    status_dot(ui, color, false);
                    fixed_col(ui, col, |ui| {
                        ui.add(egui::Label::new(RichText::new(&snap.repo_name).color(TEXT)).truncate());
                    });
                    if let Some(err) = &snap.error {
                        ui.label(RichText::new(err).color(DANGER).size(SIZE_SMALL));
                        return;
                    }
                    if let Some(m) = main {
                        let branch = m.branch.clone().unwrap_or_else(|| format!("detached {}", m.head_sha));
                        ui.label(RichText::new(branch).monospace().color(TEXT_DIM));
                        match status_phrase(m) {
                            Some(s) => ui.label(RichText::new(s).color(WARN).size(SIZE_SMALL)),
                            None => ui.label(faint("clean")),
                        };
                    }
                    let path = snap.repo_root.clone();
                    let w = ui.available_width() - MENU_W;
                    fixed_col(ui, w.max(0.0), |ui| {
                        ui.add(egui::Label::new(faint(pretty_path(&path))).truncate());
                    });
                    more_menu(ui, ("repo_menu", &snap.repo_name), "Actions", |ui| {
                        if menu_item(ui, "Remove from Twigly… (edit config)", TEXT_DIM) {
                            out.push(Intent::OpenConfig);
                        }
                        menu_separator(ui);
                        if menu_item(ui, "Show in Finder", TEXT) {
                            out.push(Intent::Reveal(path.clone()));
                        }
                        if menu_item(ui, "Open in Terminal", TEXT) {
                            out.push(Intent::Terminal(path.clone()));
                        }
                        if menu_item(ui, "Copy path", TEXT) {
                            out.push(Intent::Copy(path.to_string_lossy().to_string()));
                        }
                    });
                });
            }
            ui.add_space(4.0);
            if ui.add(Btn::new("Add repository…", Tone::Ghost).icon(Icon::Plus)).clicked() {
                out.push(Intent::AddRepo);
            }
        });
    }

    fn config_onboarding(&self, ui: &mut Ui, out: &mut Vec<Intent>) -> bool {
        let (title, body, tone): (&str, String, Color32) = match &self.config_state {
            ConfigState::Loaded { .. } => return false,
            ConfigState::Missing { path } => (
                "Set up Twigly",
                format!(
                    "Twigly keeps its per-machine settings in {} — next to your other ~/external files, so nothing machine-specific lives in Git. It doesn't exist yet.",
                    pretty_path(path)
                ),
                ACCENT,
            ),
            ConfigState::EmptyRepos { path, .. } => (
                "Add your repositories",
                format!(
                    "Pick the Git repositories you work in. Each one is added to {} — you can also edit that file by hand; Twigly reloads when you save.",
                    pretty_path(path)
                ),
                ACCENT,
            ),
            ConfigState::Invalid { path, error } => (
                "Your config file has an error",
                format!("{}\n\n{}", pretty_path(path), error),
                DANGER,
            ),
        };
        ui.add_space(24.0);
        glass_card(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(title).size(SIZE_TASK).color(tone));
            ui.add_space(6.0);
            ui.label(RichText::new(body).color(TEXT_DIM));
            ui.add_space(14.0);
            ui.horizontal(|ui| match &self.config_state {
                ConfigState::Missing { .. } => {
                    if ui.add(Btn::new("Add repository…", Tone::Primary).icon(Icon::Plus)).clicked() {
                        out.push(Intent::AddRepo);
                    }
                    if ui.add(Btn::new("Create empty config", Tone::Secondary)).clicked() {
                        out.push(Intent::CreateStarterConfig);
                    }
                }
                ConfigState::EmptyRepos { .. } => {
                    if ui.add(Btn::new("Add repository…", Tone::Primary).icon(Icon::Plus)).clicked() {
                        out.push(Intent::AddRepo);
                    }
                    if ui.add(Btn::new("Open config file", Tone::Secondary)).clicked() {
                        out.push(Intent::OpenConfig);
                    }
                }
                _ => {
                    if ui.add(Btn::new("Open config file", Tone::Primary)).clicked() {
                        out.push(Intent::OpenConfig);
                    }
                }
            });
        });
        true
    }

    fn status_bar(&self, ui: &mut Ui) -> bool {
        let mut toggle_log = false;
        ui.horizontal(|ui| {
            ui.set_min_height(24.0);
            if let Some(job) = &self.action {
                ui.add(egui::Spinner::new().size(12.0).color(ACCENT));
                ui.label(RichText::new(format!("{}…", job.running_label)).color(TEXT).size(SIZE_SMALL));
            } else if let Some(s) = &self.status {
                let (icon, color) = match s.tone {
                    StatusTone::Ok => (Icon::Check, ACCENT),
                    StatusTone::Err => (Icon::Warn, DANGER),
                    StatusTone::Info => (Icon::Check, TEXT_DIM),
                };
                let (r, _) = ui.allocate_exact_size(vec2(14.0, 16.0), Sense::hover());
                paint_icon(ui.painter(), icon, r.center(), 12.0, color);
                let w = ui.available_width() - 190.0;
                fixed_col(ui, w.max(40.0), |ui| {
                    ui.add(egui::Label::new(RichText::new(&s.text).color(color).size(SIZE_SMALL)).truncate());
                });
            } else {
                ui.label(faint("⌘N new task   ⌘F search   ⌘R refresh   Esc hide"));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let label = if self.log_open { "Hide log" } else { "Show log" };
                let icon = if self.log_open { Icon::ChevronDown } else { Icon::ChevronRight };
                if ui
                    .add(Btn::new(label, Tone::Ghost).icon(icon))
                    .on_hover_text("Output from twigly-wt.sh (⌘L)")
                    .clicked()
                {
                    toggle_log = true;
                }
            });
        });
        toggle_log
    }

    fn log_panel(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Activity log").color(TEXT_DIM).size(SIZE_SMALL).strong());
            ui.label(faint("commands run by twigly-wt.sh"));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add(Btn::new("Clear", Tone::Ghost)).clicked() {
                    self.log.clear();
                }
                if ui.add(Btn::new("Copy", Tone::Ghost)).clicked() {
                    let all = self.log.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join("\n");
                    macos::copy_to_clipboard(&all);
                }
            });
        });
        egui::Frame::NONE
            .fill(theme::SURFACE_LO)
            .stroke(Stroke::new(1.0, theme::BORDER))
            .corner_radius(CornerRadius::same(RADIUS_ROW))
            .inner_margin(Margin::same(10))
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("log_scroll")
                    .auto_shrink([false, false])
                    .stick_to_bottom(true)
                    .show(ui, |ui| {
                        if self.log.is_empty() {
                            ui.label(faint("Nothing yet. When you create, rename or delete a task, the exact git commands and their output appear here."));
                        }
                        for line in &self.log {
                            ui.label(RichText::new(&line.text).monospace().color(log_color(line)));
                        }
                    });
            });
    }

    fn run_screenshot_scene(&mut self, ctx: &egui::Context) {
        if self.snap.is_none() || self.snap_scene_done || !self.has_scanned {
            return;
        }
        self.snap_scene_done = true;
        let target = std::env::var("TWIGLY_SCREENSHOT_TASK").unwrap_or_default();
        let first = self
            .tasks
            .iter()
            .find(|t| t.name == target)
            .or(self.tasks.first())
            .cloned();
        match snapshot::Snapshotter::scene().trim_end_matches("-run") {
            "create" => {
                if let Some(cfg) = self.config_state.config() {
                    let mut d = CreateDlg::new(cfg);
                    d.name = "PAY-1500".into();
                    self.dialog = Some(Dialog::Create(d));
                }
            }
            "create-dup" => {
                if let (Some(cfg), Some(t)) = (self.config_state.config(), &first) {
                    let mut d = CreateDlg::new(cfg);
                    d.existing = self.tasks.iter().map(|t| t.name.clone()).collect();
                    d.name = t.name.clone();
                    self.dialog = Some(Dialog::Create(d));
                }
            }
            "delete" => {
                if let Some(t) = first {
                    self.dialog = Some(Dialog::Delete(DeleteDlg::new(t, None)));
                }
            }
            "rename" => {
                if let Some(t) = first {
                    let mut d = RenameDlg::new(t);
                    d.new_name.push_str("-v2");
                    self.dialog = Some(Dialog::Rename(d));
                }
            }
            "reset" => {
                if let Some(m) = first.and_then(|t| t.members.into_iter().next()) {
                    let mut d = ResetDlg::new(m, ctx);
                    d.target = std::env::var("TWIGLY_SCREENSHOT_TARGET").unwrap_or_else(|_| "origin/main".into());
                    self.dialog = Some(Dialog::Reset(d));
                }
            }
            "add" => {
                if let (Some(cfg), Some(t)) = (self.config_state.config(), first) {
                    if let Some(repo) = t.missing_repos.first().cloned() {
                        self.dialog = Some(Dialog::Create(CreateDlg::add_to_task(
                            cfg, t.name, repo, t.folder,
                        )));
                    }
                }
            }
            "repos" => self.show_repos = true,
            // Tick the first two rows of the task; `rename-selected` also opens the dialog.
            "select" | "rename-selected" => {
                if let Some(t) = first {
                    self.selected.extend(t.members.iter().take(2).map(|m| m.path.clone()));
                    if snapshot::Snapshotter::scene().starts_with("rename") {
                        let mut d = RenameDlg::for_selected(t, &self.selected);
                        d.new_name.push_str("-v2");
                        self.dialog = Some(Dialog::Rename(d));
                    }
                }
            }
            "log" => {
                self.log_open = true;
                self.status = Some(Status {
                    text: "Created PAY-1500 in 3 repos".into(),
                    tone: StatusTone::Ok,
                });
                self.log.push(OutputLine {
                    stream: LogStream::Command,
                    text: "$ twigly-wt.sh create --name=PAY-1500 --dest=~/jira/PAY-1500".into(),
                });
                self.log.push(OutputLine {
                    stream: LogStream::Stdout,
                    text: "[ok]    [api] Worktree created at ~/jira/PAY-1500/api".into(),
                });
            }
            _ => {}
        }
    }
}

impl eframe::App for TwiglyApp {
    /// Screenshot harness only: `*-run` scenes press Enter in the open dialog so
    /// the real create/rename/delete path runs end to end.
    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        if self.snap.is_some()
            && snapshot::Snapshotter::scene().ends_with("-run")
            && self.dialog.is_some()
            && self.action.is_none()
            && self.preflight.is_none()
        {
            raw_input.events.push(egui::Event::Key {
                key: Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            });
        }
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0, 0.0, 0.0, 0.0]
    }

    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        // Behind-window blur under the (transparent) GL surface. Retried each frame until the NSWindow exists.
        if !self.glass_installed && self.frame_count < 120 {
            match macos::install_glass(frame, WINDOW_RADIUS as f64) {
                Ok(()) => self.glass_installed = true,
                Err(e) if self.frame_count == 119 => eprintln!("[twigly] glass blur not installed: {e}"),
                Err(_) => {}
            }
        }
        // eframe always shows the window after painting the first frame,
        // ignoring `with_visible(false)`; re-hide it when we start in the menu bar.
        self.frame_count += 1;
        if self.frame_count == 2 && !self.window_visible {
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        }
        if self.frame_count <= 2 {
            ctx.request_repaint();
        }

        self.poll_background(ctx);
        self.run_screenshot_scene(ctx);
        let mut intents = self.handle_shortcuts(ctx);

        // Glass panel: the native window is transparent with a behind-window blur (macos::install_glass);
        // here: violet-navy tint, today's photo (faint), then border + specular top edge.
        let screen = ctx.screen_rect();
        let bg = ctx.layer_painter(egui::LayerId::background());
        theme::panel_fill(&bg, screen);
        self.photo.paint(ctx, &bg, screen, WINDOW_RADIUS);
        theme::panel_edges(&bg, screen);

        egui::TopBottomPanel::top("header")
            .frame(egui::Frame::NONE.inner_margin(Margin {
                left: 16,
                right: 12,
                top: 12,
                bottom: 8,
            }))
            .show_separator_line(false)
            .show(ctx, |ui| self.header(ui, &mut intents));

        egui::TopBottomPanel::bottom("status")
            .frame(egui::Frame::NONE.inner_margin(Margin {
                left: 16,
                right: 10,
                top: 6,
                bottom: 8,
            }))
            .show_separator_line(true)
            .show(ctx, |ui| {
                if self.status_bar(ui) {
                    self.log_open = !self.log_open;
                }
            });

        if self.log_open {
            egui::TopBottomPanel::bottom("log")
                .resizable(true)
                .default_height(180.0)
                .height_range(100.0..=420.0)
                .frame(egui::Frame::NONE.inner_margin(Margin {
                    left: 16,
                    right: 16,
                    top: 8,
                    bottom: 4,
                }))
                .show_separator_line(true)
                .show(ctx, |ui| self.log_panel(ui));
        }

        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.inner_margin(Margin {
                left: 16,
                right: 16,
                top: 4,
                bottom: 0,
            }))
            .show(ctx, |ui| {
                if !self.config_onboarding(ui, &mut intents) {
                    self.toolbar(ui);
                    ui.add_space(10.0);
                    self.task_list(ui, &mut intents);
                }
            });

        // Dialogs
        if let Some(cfg) = self.config_state.config().cloned() {
            let busy = self.action.is_some();
            let mut outcome = DialogOutcome::None;
            if let Some(d) = &mut self.dialog {
                outcome = d.show(ctx, &cfg, busy);
            }
            match outcome {
                DialogOutcome::None => {}
                DialogOutcome::Close => self.dialog = None,
                DialogOutcome::Run { args, running, success } => {
                    if let Some(d) = &mut self.dialog {
                        d.clear_failure();
                    }
                    self.launch_action(ctx, args, running, success);
                }
            }
            self.launch_preflight(ctx);
        } else {
            self.dialog = None;
        }

        for intent in intents {
            self.apply(ctx, intent);
        }

        // Keep relative times ("5 min ago") fresh while visible.
        ctx.request_repaint_after(Duration::from_secs(30));

        let ready = self.has_scanned
            && !self.is_scanning
            && self.refreshing_tasks.is_empty()
            && self.preflight.is_none()
            && self.action.is_none()
            && !self.dialog.as_mut().is_some_and(|d| d.checks_mut().is_pending())
            && !(snapshot::Snapshotter::scene().ends_with("-run") && self.dialog.is_some());
        if let Some(s) = &mut self.snap {
            s.tick(ctx, ready);
        }
    }
}

// ---------------------------------------------------------------------------
// Task card
// ---------------------------------------------------------------------------

fn task_card(
    ui: &mut Ui,
    task: &TaskGroup,
    col: f32,
    selected: &HashSet<PathBuf>,
    refreshing: bool,
    out: &mut Vec<Intent>,
) {
    // Ticking rows only makes sense when the task spans several repos.
    let selectable = task.members.len() > 1;
    let ticked: Vec<&WorktreeEntry> = task
        .members
        .iter()
        .filter(|m| selectable && selected.contains(&m.path))
        .collect();
    let partial = !ticked.is_empty() && ticked.len() < task.members.len();
    glass_card(ui, |ui| {
        ui.set_width(ui.available_width());

        // Title row
        ui.horizontal(|ui| {
            if selectable {
                let all = ticked.len() == task.members.len();
                let tip = if all { "Untick all" } else { "Tick all repos" };
                if tick_box(ui, all, tip) {
                    let paths = task.members.iter().map(|m| m.path.clone()).collect();
                    out.push(if all { Intent::ClearSelection(paths) } else { Intent::SelectAll(paths) });
                }
            }
            let title = ui
                .add(
                    egui::Label::new(RichText::new(&task.name).size(SIZE_TASK).color(TEXT).strong())
                        .sense(Sense::click())
                        .selectable(false),
                )
                .on_hover_text("Double-click to rename");
            if title.double_clicked() {
                out.push(Intent::Rename(task.clone()));
            }
            ui.add_space(2.0);
            let changed = task.changed_files();
            let ahead = task.commits_ahead();
            if changed > 0 {
                pill(ui, &format!("{changed} uncommitted"), WARN);
            }
            if ahead > 0 {
                pill(ui, &format!("{ahead} {}", plural(ahead, "commit", "commits")), ACCENT);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                more_menu(ui, ("task_menu", &task.name), "Task actions", |ui| {
                    if let Some(folder) = &task.folder {
                        if menu_item(ui, "Show in Finder", TEXT) {
                            out.push(Intent::Reveal(folder.clone()));
                        }
                        if menu_item(ui, "Open in Terminal", TEXT) {
                            out.push(Intent::Terminal(folder.clone()));
                        }
                        if menu_item(ui, "Copy folder path", TEXT) {
                            out.push(Intent::Copy(folder.to_string_lossy().to_string()));
                        }
                        menu_separator(ui);
                    }
                    if menu_item(ui, "Rename…", TEXT) {
                        out.push(Intent::Rename(task.clone()));
                    }
                    if menu_item(ui, "Delete…", DANGER) {
                        out.push(Intent::Delete {
                            task: task.clone(),
                            only: None,
                        });
                    }
                });
                if refreshing {
                    let (rect, resp) = ui.allocate_exact_size(vec2(26.0, 26.0), Sense::hover());
                    egui::Spinner::new()
                        .size(12.0)
                        .color(TEXT_DIM)
                        .paint_at(ui, Rect::from_center_size(rect.center(), vec2(12.0, 12.0)));
                    resp.on_hover_text(format!("Refreshing {}…", task.name));
                } else if icon_button(
                    ui,
                    Icon::Refresh,
                    &format!("Refresh {}", task.name),
                )
                .clicked()
                {
                    out.push(Intent::RefreshTask(task.clone()));
                }
                if partial {
                    let names: Vec<&str> = ticked.iter().map(|m| m.repo_name.as_str()).collect();
                    if ui
                        .add(Btn::new("Clear", Tone::Ghost))
                        .on_hover_text("Untick all rows")
                        .clicked()
                    {
                        out.push(Intent::ClearSelection(
                            ticked.iter().map(|m| m.path.clone()).collect(),
                        ));
                    }
                    if ui
                        .add(Btn::new(format!("Rename {} selected", ticked.len()), Tone::Secondary))
                        .on_hover_text(format!("Rename {} in {} only", task.name, names.join(", ")))
                        .clicked()
                    {
                        out.push(Intent::RenameSelected(task.clone()));
                    }
                } else if ui
                    .add(Btn::new("Rename", Tone::Ghost))
                    .on_hover_text(format!(
                        "Rename {} (branch and folder) in every repo",
                        task.name
                    ))
                    .clicked()
                {
                    out.push(Intent::Rename(task.clone()));
                }
                if let Some(folder) = &task.folder {
                    if ui
                        .add(Btn::new("Open", Tone::Ghost).icon(Icon::Folder))
                        .on_hover_text(format!("Show {} in Finder", pretty_path(folder)))
                        .clicked()
                    {
                        out.push(Intent::Reveal(folder.clone()));
                    }
                }
                let when = if task.commits_ahead() > 0 { "updated" } else { "created" };
                ui.label(faint(format!("{when} {}", relative_time(task.last_commit_ts))))
                    .on_hover_text("Newest commit on this task, or when it was created if there are none yet");
            });
        });
        if let Some(folder) = &task.folder {
            ui.add(egui::Label::new(faint(pretty_path(folder))).truncate());
        }
        ui.add_space(6.0);

        for m in &task.members {
            let tick = selectable.then(|| selected.contains(&m.path));
            member_row(ui, task, m, col, tick, out);
        }
        for repo in &task.missing_repos {
            row(ui, |ui| {
                if selectable {
                    ui.add_space(CHECK_W);
                }
                status_dot(ui, TEXT_FAINT, true);
                fixed_col(ui, col, |ui| {
                    ui.add(egui::Label::new(RichText::new(repo).color(TEXT_DIM)).truncate());
                });
                ui.label(faint("no worktree for this task"));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.add_space(MENU_W - 8.0);
                    if ui
                        .add(Btn::new(format!("Add to {repo}"), Tone::Ghost).icon(Icon::Plus))
                        .on_hover_text(format!("Create {} in {repo} too", task.name))
                        .clicked()
                    {
                        out.push(Intent::AddToTask {
                            name: task.name.clone(),
                            repo: repo.clone(),
                            folder: task.folder.clone(),
                        });
                    }
                });
            });
        }
    });
}

const CHECK_W: f32 = 22.0;

/// A small themed checkbox; returns true when clicked.
fn tick_box(ui: &mut Ui, on: bool, tooltip: &str) -> bool {
    let (rect, resp) = ui.allocate_exact_size(vec2(CHECK_W - 6.0, 16.0), Sense::click());
    let resp = resp.on_hover_text(tooltip).on_hover_cursor(egui::CursorIcon::PointingHand);
    let r = Rect::from_center_size(rect.center(), vec2(14.0, 14.0));
    let p = ui.painter();
    if on {
        p.rect_filled(r, CornerRadius::same(5), ACCENT);
        let ink = Stroke::new(1.8, theme::ACCENT_INK);
        p.line_segment([r.left_center() + vec2(3.0, 0.5), r.center_bottom() + vec2(-1.0, -3.5)], ink);
        p.line_segment([r.center_bottom() + vec2(-1.0, -3.5), r.right_top() + vec2(-3.0, 3.5)], ink);
    } else {
        let color = if resp.hovered() { TEXT_DIM } else { CONTROL_EDGE };
        p.rect_stroke(r, CornerRadius::same(5), Stroke::new(1.2, color), egui::StrokeKind::Inside);
    }
    resp.clicked()
}

fn member_row(
    ui: &mut Ui,
    task: &TaskGroup,
    m: &WorktreeEntry,
    col: f32,
    tick: Option<bool>,
    out: &mut Vec<Intent>,
) {
    row_sel(ui, tick == Some(true), |ui| {
        if let Some(on) = tick {
            let tip = if on { "Untick" } else { "Tick to rename only some repos" };
            if tick_box(ui, on, tip) {
                out.push(Intent::ToggleSelect(m.path.clone()));
            }
        }
        let dot = if m.is_prunable {
            DANGER
        } else if m.is_dirty() {
            WARN
        } else if m.ahead_count.unwrap_or(0) > 0 {
            ACCENT
        } else {
            TEXT_FAINT
        };
        status_dot(ui, dot, false);
        fixed_col(ui, col, |ui| {
            ui.add(egui::Label::new(RichText::new(&m.repo_name).color(TEXT)).truncate())
                .on_hover_text(worktree_tooltip(m));
        });

        // What's in it: commits ahead, then working-tree changes.
        let ahead = m.ahead_count.unwrap_or(0);
        let changes = status_phrase(m);
        if ahead > 0 {
            ui.label(RichText::new(ahead_phrase(m)).size(SIZE_SMALL).color(TEXT));
        }
        if ahead > 0 && changes.is_some() {
            ui.label(dim("·"));
        }
        match &changes {
            Some(s) => {
                ui.label(RichText::new(s).size(SIZE_SMALL).color(WARN));
            }
            None if ahead == 0 => {
                let text = if m.ahead_count.is_none() { "clean" } else { "no changes yet" };
                ui.label(dim(text));
            }
            None => {}
        }
        if m.is_prunable {
            pill(ui, "folder missing", DANGER);
        }
        if m.is_locked {
            pill(ui, "locked", DANGER);
        }
        if m.is_detached {
            pill(ui, &format!("detached at {}", m.head_sha), WARN);
        }
        if let Some(b) = m.branch.as_deref().filter(|b| *b != task.name) {
            pill(ui, &format!("branch {b}"), INFO);
        }

        let w = ui.available_width() - MENU_W;
        fixed_col(ui, w.max(0.0), |ui| {
            if ahead > 0 {
                ui.add(egui::Label::new(dim(&m.last_commit_msg)).truncate())
                    .on_hover_text(format!("Last commit, {}", m.relative_time()));
            }
        });

        let path = m.path.clone();
        more_menu(ui, ("wt_menu", &m.path), "Worktree actions", |ui| {
            if menu_item(ui, "Show in Finder", TEXT) {
                out.push(Intent::Reveal(path.clone()));
            }
            if menu_item(ui, "Open in Terminal", TEXT) {
                out.push(Intent::Terminal(path.clone()));
            }
            if menu_item(ui, "Copy path", TEXT) {
                out.push(Intent::Copy(path.to_string_lossy().to_string()));
            }
            menu_separator(ui);
            if menu_item(ui, &format!("Rename {}…", task.name), TEXT) {
                out.push(Intent::Rename(task.clone()));
            }
            if menu_item(ui, "Reset hard…", TEXT) {
                out.push(Intent::Reset(m.clone()));
            }
            let label = if task.members.len() > 1 {
                format!("Delete from {} only…", m.repo_name)
            } else {
                "Delete…".to_string()
            };
            if menu_item(ui, &label, DANGER) {
                out.push(Intent::Delete {
                    task: task.clone(),
                    only: Some(m.clone()),
                });
            }
        });
    });
}

/// Width of the repo-name column: fits the longest configured name.
fn repo_col_width(ui: &Ui, snaps: &[RepoSnapshot]) -> f32 {
    let widest = snaps
        .iter()
        .map(|s| {
            ui.painter()
                .layout_no_wrap(s.repo_name.clone(), FontId::proportional(SIZE_BODY), TEXT)
                .size()
                .x
        })
        .fold(0.0, f32::max);
    (widest + 14.0).clamp(56.0, 170.0)
}

fn worktree_tooltip(m: &WorktreeEntry) -> String {
    let mut s = pretty_path(&m.path);
    if let Some(b) = &m.branch {
        s.push_str(&format!("\nbranch {b}"));
    }
    if !m.base_ref.is_empty() {
        s.push_str(&format!("\ncompared with {}", m.base_ref));
    }
    s.push_str(&format!("\nlast commit {}: {}", m.relative_time(), m.last_commit_msg));
    s
}

// ---------------------------------------------------------------------------
// Layout helpers
// ---------------------------------------------------------------------------

/// A white-alpha glass card (radius 20): translucent fill, hairline border, faint top catch-light.
fn glass_card<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> egui::InnerResponse<R> {
    let out = egui::Frame::NONE
        .fill(theme::SURFACE)
        .stroke(Stroke::new(1.0, theme::BORDER))
        .corner_radius(CornerRadius::same(theme::RADIUS_CARD))
        .inner_margin(Margin {
            left: 18,
            right: 14,
            top: 14,
            bottom: 12,
        })
        .show(ui, add);
    theme::card_catchlight(ui.painter(), out.response.rect);
    out
}

fn banner(ui: &mut Ui, color: Color32, add: impl FnOnce(&mut Ui)) {
    egui::Frame::NONE
        .fill(wash(color, 22))
        .stroke(Stroke::new(1.0, wash(color, 90)))
        .corner_radius(CornerRadius::same(RADIUS_ROW))
        .inner_margin(Margin::same(10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        });
}

/// A full-width row with a hover highlight.
fn row(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    row_sel(ui, false, add)
}

/// A row; `selected` paints the glass selected-row look (white 16 % fill, inner ring, top highlight).
fn row_sel(ui: &mut Ui, selected: bool, add: impl FnOnce(&mut Ui)) {
    let bg = ui.painter().add(Shape::Noop);
    let resp = ui.horizontal(|ui| {
        ui.set_min_height(28.0);
        add(ui);
    });
    let rect = resp.response.rect.expand2(vec2(6.0, 0.0));
    if selected {
        ui.painter().set(bg, Shape::Vec(theme::selected_row_shapes(rect)));
    } else if ui.rect_contains_pointer(rect) {
        ui.painter()
            .set(bg, Shape::rect_filled(rect, CornerRadius::same(RADIUS_BADGE + 2), HOVER));
    }
}

/// Lays out `add` in a column of exactly `width` points.
fn fixed_col(ui: &mut Ui, width: f32, add: impl FnOnce(&mut Ui)) {
    ui.allocate_ui_with_layout(vec2(width, 20.0), Layout::left_to_right(Align::Center), |ui| {
        ui.set_min_width(width);
        ui.set_max_width(width);
        add(ui);
    });
}

fn more_menu(ui: &mut Ui, id_src: impl std::hash::Hash, tooltip: &str, add: impl FnOnce(&mut Ui)) {
    let resp = icon_button(ui, Icon::More, tooltip);
    let id = ui.make_persistent_id(id_src);
    if resp.clicked() {
        ui.memory_mut(|m| m.toggle_popup(id));
    }
    egui::popup::popup_below_widget(ui, id, &resp, PopupCloseBehavior::CloseOnClick, |ui| {
        ui.set_min_width(200.0);
        ui.with_layout(Layout::top_down_justified(Align::LEFT), |ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            add(ui);
        });
    });
}

fn menu_item(ui: &mut Ui, text: &str, color: Color32) -> bool {
    ui.add(
        egui::Button::new(RichText::new(text).color(color).size(SIZE_BODY))
            .frame(false)
            .min_size(vec2(0.0, 26.0)),
    )
    .clicked()
}

fn menu_separator(ui: &mut Ui) {
    ui.add_space(3.0);
    hairline(ui);
    ui.add_space(3.0);
}

/// A toggle pill: the glass capsule (white 8 % + border) when off, the bright active pill when on.
pub(crate) fn chip(ui: &mut Ui, text: &str, on: bool) -> egui::Response {
    let galley = ui.painter().layout_no_wrap(
        text.to_string(),
        FontId::proportional(SIZE_SMALL + 0.5),
        Color32::PLACEHOLDER,
    );
    let size = vec2(galley.size().x + 26.0, 28.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let hovered = resp.hovered();
    let p = ui.painter();
    let color = if on {
        p.extend(theme::pill_on_shapes(rect));
        TEXT
    } else {
        p.rect(
            rect,
            CornerRadius::same(255),
            if hovered { HOVER } else { theme::PILL_TRACK },
            Stroke::new(1.0, theme::PILL_BORDER),
            egui::StrokeKind::Inside,
        );
        if hovered { TEXT } else { TEXT_DIM }
    };
    p.galley(rect.center() - galley.size() / 2.0, galley, color);
    resp
}

fn paint_logo(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(22.0, 22.0), Sense::hover());
    let p = ui.painter();
    p.rect_filled(
        rect,
        CornerRadius::same(RADIUS_BADGE),
        wash(ACCENT, 30),
    );
    let c = rect.center();
    let s = Stroke::new(1.6, ACCENT);
    let base = pos2(c.x - 1.0, c.y + 6.0);
    let top = pos2(c.x - 1.0, c.y - 6.0);
    p.line_segment([base, top], s);
    p.line_segment([pos2(c.x - 1.0, c.y + 1.0), pos2(c.x + 5.0, c.y - 4.0)], s);
    p.circle_filled(top, 2.0, ACCENT);
    p.circle_filled(pos2(c.x + 5.0, c.y - 4.0), 2.0, theme::ACCENT2);
}

fn log_color(line: &OutputLine) -> Color32 {
    match line.stream {
        LogStream::Command => INFO,
        LogStream::System => TEXT_FAINT,
        _ => {
            let t = line.text.trim_start();
            if t.starts_with("[ok]") {
                ACCENT
            } else if t.starts_with("[warn]") {
                WARN
            } else if t.starts_with("[block]") || t.starts_with("[err]") {
                DANGER
            } else if t.starts_with('$') {
                INFO
            } else {
                TEXT_DIM
            }
        }
    }
}
