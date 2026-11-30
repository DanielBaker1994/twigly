pub mod macos;
pub mod tray;

use crate::bash_bridge::{
    build_create_args, build_delete_args, build_rename_args, spawn_script, BridgeEvent, LogStream,
    OutputLine,
};
use crate::config::{
    load_config, resolve_config_path, save_config_pointer, write_starter_config, ConfigState,
    ConfigWatcher,
};
use crate::discovery::{scan_all_repos, sort_worktrees, RepoSnapshot, SortOrder, WorktreeEntry};
use crate::gui::tray::{TrayAction, TrayHandle};
use eframe::egui::{self, Color32, CornerRadius, Key, Modifiers, RichText, Stroke, Vec2};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::mpsc::Receiver;
use std::thread;

// Ghostty-inspired dark minimal palette
const BG_PANEL: Color32 = Color32::from_rgb(20, 22, 28);
const BG_CARD: Color32 = Color32::from_rgb(28, 31, 40);
const BG_DRAWER: Color32 = Color32::from_rgb(14, 16, 21);
const BORDER_SUBTLE: Color32 = Color32::from_rgb(48, 53, 66);
const ACCENT_MINT: Color32 = Color32::from_rgb(110, 231, 183);
const TEXT_PRIMARY: Color32 = Color32::from_rgb(232, 236, 244);
const TEXT_MUTED: Color32 = Color32::from_rgb(142, 150, 168);
const BADGE_AMBER: Color32 = Color32::from_rgb(251, 191, 36);
const BADGE_ORANGE: Color32 = Color32::from_rgb(251, 146, 60);
const BADGE_BLUE: Color32 = Color32::from_rgb(96, 165, 250);
const BADGE_RED: Color32 = Color32::from_rgb(248, 113, 113);

pub fn run_gui(start_visible: bool) -> eframe::Result<()> {
    let viewport = egui::ViewportBuilder::default()
        .with_title("Twigly")
        .with_decorations(false)
        .with_visible(start_visible)
        .with_inner_size([900.0, 640.0])
        .with_min_inner_size([680.0, 460.0])
        .with_resizable(true);

    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    eframe::run_native(
        "Twigly",
        options,
        Box::new(move |cc| {
            configure_style(&cc.egui_ctx);
            Ok(Box::new(TwiglyApp::new(cc.egui_ctx.clone(), start_visible)))
        }),
    )
}

fn configure_style(ctx: &egui::Context) {
    let mut style = (*ctx.style()).clone();
    style.visuals = egui::Visuals::dark();
    style.visuals.panel_fill = BG_PANEL;
    style.visuals.window_fill = BG_CARD;
    style.visuals.window_stroke = Stroke::new(1.0, BORDER_SUBTLE);
    style.visuals.window_corner_radius = CornerRadius::same(8);
    style.visuals.widgets.noninteractive.bg_fill = BG_CARD;
    style.visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT_PRIMARY);
    style.visuals.widgets.inactive.bg_fill = Color32::from_rgb(36, 40, 52);
    style.visuals.widgets.hovered.bg_fill = Color32::from_rgb(48, 54, 70);
    style.visuals.widgets.active.bg_fill = Color32::from_rgb(58, 66, 86);
    style.visuals.selection.bg_fill = Color32::from_rgba_unmultiplied(110, 231, 183, 45);
    style.visuals.selection.stroke = Stroke::new(1.0, ACCENT_MINT);
    ctx.set_style(style);
}

#[derive(Debug, Clone)]
struct CreateModal {
    name: String,
    base_override: String,
    fetch_first: bool,
    selected_repos: HashSet<String>,
    preflight_lines: Vec<OutputLine>,
    preflight_exit: Option<i32>,
}

#[derive(Debug, Clone)]
struct RenameModal {
    entry: WorktreeEntry,
    new_name: String,
    mode: String, // "sync" | "branch-only" | "folder-only"
    apply_all_matching: bool,
    preflight_lines: Vec<OutputLine>,
    preflight_exit: Option<i32>,
}

#[derive(Debug, Clone)]
struct DeleteModal {
    entry: WorktreeEntry,
    apply_all_matching: bool,
    use_stash: bool,
    stash_msg: String,
    delete_branch: bool,
    force: bool,
    preflight_lines: Vec<OutputLine>,
    preflight_exit: Option<i32>,
}

enum ActiveModal {
    Create(CreateModal),
    Rename(RenameModal),
    Delete(DeleteModal),
}

struct RunningJob {
    rx: Receiver<BridgeEvent>,
    is_preflight: bool,
}

struct TwiglyApp {
    window_visible: bool,
    tray: Option<TrayHandle>,
    config_state: ConfigState,
    config_watcher: Option<ConfigWatcher>,
    snapshots: Vec<RepoSnapshot>,
    scan_rx: Option<Receiver<Vec<RepoSnapshot>>>,
    is_scanning: bool,

    // Filters & sorting
    search_query: String,
    sort_order: SortOrder,
    dirty_only: bool,
    repo_filter: HashSet<String>,

    // Active modal & bash execution
    modal: Option<ActiveModal>,
    running_job: Option<RunningJob>,
    bash_log: Vec<OutputLine>,
    drawer_open: bool,
    status_toast: Option<String>,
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

        let config_path = resolve_config_path();
        let config_state = load_config(&config_path);
        let config_watcher = ConfigWatcher::watch(&config_path).ok();

        let mut app = Self {
            window_visible: start_visible,
            tray,
            config_state,
            config_watcher,
            snapshots: Vec::new(),
            scan_rx: None,
            is_scanning: false,
            search_query: String::new(),
            sort_order: SortOrder::LastCommitDesc,
            dirty_only: false,
            repo_filter: HashSet::new(),
            modal: None,
            running_job: None,
            bash_log: Vec::new(),
            drawer_open: true,
            status_toast: None,
        };

        app.trigger_scan(&ctx);
        app
    }

    fn reload_config(&mut self, ctx: &egui::Context) {
        let path = resolve_config_path();
        self.config_state = load_config(&path);
        self.config_watcher = ConfigWatcher::watch(&path).ok();
        self.status_toast = Some(format!("Reloaded {}", path.display()));
        self.trigger_scan(ctx);
    }

    fn trigger_scan(&mut self, ctx: &egui::Context) {
        let Some(cfg) = self.config_state.config().cloned() else {
            self.snapshots.clear();
            return;
        };
        if cfg.repos.is_empty() {
            self.snapshots.clear();
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let ctx_clone = ctx.clone();
        self.is_scanning = true;
        self.scan_rx = Some(rx);
        thread::spawn(move || {
            let snaps = scan_all_repos(&cfg);
            let _ = tx.send(snaps);
            ctx_clone.request_repaint();
        });
    }

    fn set_visible(&mut self, ctx: &egui::Context, visible: bool) {
        self.window_visible = visible;
        if visible {
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            macos::activate_app();
        } else {
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            macos::hide_app();
        }
    }

    fn poll_background(&mut self, ctx: &egui::Context) {
        // 1. Tray icon & menu events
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
                TrayAction::ReloadConfig => self.reload_config(ctx),
                TrayAction::OpenConfig => macos::open_in_default_editor(self.config_state.path()),
                TrayAction::Quit => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            }
        }

        // 2. External TOML file watcher
        let mut config_changed = false;
        if let Some(watcher) = &self.config_watcher {
            while watcher.rx.try_recv().is_ok() {
                config_changed = true;
            }
        }
        if config_changed {
            self.reload_config(ctx);
        }

        // 3. Worktree scanner results
        if let Some(rx) = &self.scan_rx {
            if let Ok(snaps) = rx.try_recv() {
                self.snapshots = snaps;
                self.is_scanning = false;
                self.scan_rx = None;
            }
        }

        // 4. Streaming Bash job output
        let mut finished: Option<(i32, bool, bool)> = None;
        if let Some(job) = &self.running_job {
            while let Ok(ev) = job.rx.try_recv() {
                match ev {
                    BridgeEvent::Line(line) => {
                        if job.is_preflight {
                            match &mut self.modal {
                                Some(ActiveModal::Create(m)) => m.preflight_lines.push(line.clone()),
                                Some(ActiveModal::Rename(m)) => m.preflight_lines.push(line.clone()),
                                Some(ActiveModal::Delete(m)) => m.preflight_lines.push(line.clone()),
                                None => {}
                            }
                        }
                        self.bash_log.push(line);
                        if self.bash_log.len() > 1500 {
                            let drain = self.bash_log.len() - 1000;
                            self.bash_log.drain(0..drain);
                        }
                    }
                    BridgeEvent::Finished {
                        exit_code,
                        refresh_needed,
                    } => {
                        finished = Some((exit_code, refresh_needed, job.is_preflight));
                    }
                }
            }
        }
        if let Some((exit_code, refresh_needed, is_preflight)) = finished {
            self.running_job = None;
            if is_preflight {
                match &mut self.modal {
                    Some(ActiveModal::Create(m)) => m.preflight_exit = Some(exit_code),
                    Some(ActiveModal::Rename(m)) => m.preflight_exit = Some(exit_code),
                    Some(ActiveModal::Delete(m)) => m.preflight_exit = Some(exit_code),
                    None => {}
                }
            } else {
                if exit_code == 0 {
                    self.modal = None;
                    self.status_toast = Some("Operation completed successfully".to_string());
                } else {
                    self.status_toast = Some(format!("Command exited with code {exit_code}"));
                }
                if refresh_needed {
                    self.trigger_scan(ctx);
                }
            }
        }
    }

    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        let cmd_w = ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::W));
        if cmd_w {
            self.set_visible(ctx, false);
            return;
        }

        let cmd_r = ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::R));
        if cmd_r {
            self.trigger_scan(ctx);
        }

        let cmd_n = ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::N));
        if cmd_n && self.modal.is_none() && self.running_job.is_none() {
            self.open_create_modal();
        }

        let esc = ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
        if esc {
            if self.modal.is_some() {
                self.modal = None;
            } else {
                self.set_visible(ctx, false);
            }
        }
    }

    fn launch_bash(&mut self, ctx: &egui::Context, args: Vec<String>, is_preflight: bool) {
        if self.running_job.is_some() {
            return;
        }
        self.drawer_open = true;
        if is_preflight {
            match &mut self.modal {
                Some(ActiveModal::Create(m)) => {
                    m.preflight_lines.clear();
                    m.preflight_exit = None;
                }
                Some(ActiveModal::Rename(m)) => {
                    m.preflight_lines.clear();
                    m.preflight_exit = None;
                }
                Some(ActiveModal::Delete(m)) => {
                    m.preflight_lines.clear();
                    m.preflight_exit = None;
                }
                None => {}
            }
        }
        let ctx_clone = ctx.clone();
        let rx = spawn_script(args, !is_preflight, move || {
            ctx_clone.request_repaint();
        });
        self.running_job = Some(RunningJob { rx, is_preflight });
    }

    fn open_create_modal(&mut self) {
        let Some(cfg) = self.config_state.config() else {
            return;
        };
        let selected_repos: HashSet<String> = cfg.repos.iter().map(|r| r.name.clone()).collect();
        self.modal = Some(ActiveModal::Create(CreateModal {
            name: String::new(),
            base_override: String::new(),
            fetch_first: cfg.fetch_on_create,
            selected_repos,
            preflight_lines: Vec::new(),
            preflight_exit: None,
        }));
    }

    fn matching_roots_for_name(&self, branch_or_name: &str) -> Vec<PathBuf> {
        matching_roots_in_snapshots(&self.snapshots, branch_or_name)
    }

    fn render_header(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let title_resp = ui
                .add(
                    egui::Label::new(
                        RichText::new("Twigly")
                            .size(16.0)
                            .strong()
                            .color(ACCENT_MINT),
                    )
                    .sense(egui::Sense::drag()),
                );
            let sub_resp = ui
                .add(
                    egui::Label::new(
                        RichText::new("multi-repo worktrees")
                            .size(11.5)
                            .color(TEXT_MUTED),
                    )
                    .sense(egui::Sense::drag()),
                );
            if title_resp.drag_started() || sub_resp.drag_started() {
                ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
            }

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    RichText::new("Esc / ⌘W to hide")
                        .size(10.5)
                        .color(TEXT_MUTED),
                );
                ui.separator();

                let toml_path = self.config_state.path().to_path_buf();
                if ui
                    .button("Copy TOML Path")
                    .on_hover_text(format!("Copy {}", toml_path.display()))
                    .clicked()
                {
                    macos::copy_to_clipboard(&toml_path.to_string_lossy());
                    self.status_toast = Some(format!("Copied {}", toml_path.display()));
                }

                if ui
                    .button("Open TOML")
                    .on_hover_text(toml_path.to_string_lossy())
                    .clicked()
                {
                    macos::open_in_default_editor(&toml_path);
                    self.status_toast = Some(format!("Opened {}", toml_path.display()));
                }

                let refresh_label = if self.is_scanning { "Scanning..." } else { "Refresh" };
                if ui.add_enabled(!self.is_scanning, egui::Button::new(refresh_label)).clicked() {
                    self.trigger_scan(ctx);
                }

                let can_create = matches!(self.config_state, ConfigState::Loaded { .. });
                if ui
                    .add_enabled(
                        can_create && self.running_job.is_none(),
                        egui::Button::new(RichText::new("+ New Worktree").color(Color32::BLACK).strong())
                            .fill(ACCENT_MINT),
                    )
                    .clicked()
                {
                    self.open_create_modal();
                }

                // Only the remaining empty spacer between the title and buttons is draggable
                let spacer = ui.allocate_response(
                    Vec2::new(ui.available_width().max(0.0), 22.0),
                    egui::Sense::drag(),
                );
                if spacer.drag_started() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
                }
            });
        });
    }

    fn render_config_alert(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) -> bool {
        match &self.config_state {
            ConfigState::Loaded { .. } => return false,
            ConfigState::Missing { path } => {
                let path = path.clone();
                egui::Frame::NONE
                    .fill(Color32::from_rgb(45, 35, 22))
                    .stroke(Stroke::new(1.0, BADGE_AMBER))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(12.0)
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new("No twigly.toml found — let's set up your repositories")
                                .strong()
                                .color(BADGE_AMBER),
                        );
                        ui.label(
                            RichText::new(format!("Expected at: {}", path.display()))
                                .size(11.5)
                                .color(TEXT_MUTED),
                        );
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            if ui.button("Create Starter TOML (with commented examples)").clicked() {
                                if let Err(e) = write_starter_config(&path) {
                                    self.status_toast = Some(format!("Error: {e}"));
                                } else {
                                    macos::copy_to_clipboard(&path.to_string_lossy());
                                    macos::open_in_default_editor(&path);
                                    self.reload_config(ctx);
                                    self.status_toast = Some(format!(
                                        "Created & copied path: {}",
                                        path.display()
                                    ));
                                }
                            }
                            if ui.button("Copy Path").clicked() {
                                macos::copy_to_clipboard(&path.to_string_lossy());
                                self.status_toast = Some(format!("Copied {}", path.display()));
                            }
                            if ui.button("Link External TOML...").clicked() {
                                if let Some(picked) = rfd::FileDialog::new()
                                    .add_filter("TOML", &["toml"])
                                    .pick_file()
                                {
                                    if let Err(e) = save_config_pointer(&picked) {
                                        self.status_toast = Some(format!("Error: {e}"));
                                    } else {
                                        self.reload_config(ctx);
                                    }
                                }
                            }
                        });
                    });
                true
            }
            ConfigState::EmptyRepos { path, .. } => {
                let path = path.clone();
                egui::Frame::NONE
                    .fill(Color32::from_rgb(45, 35, 22))
                    .stroke(Stroke::new(1.0, BADGE_AMBER))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(12.0)
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new("No repositories configured yet")
                                .strong()
                                .color(BADGE_AMBER),
                        );
                        ui.label(
                            RichText::new(format!(
                                "Uncomment or add at least one [[repos]] block in {}. Twigly will reload automatically on save.",
                                path.display()
                            ))
                            .size(11.5)
                            .color(TEXT_MUTED),
                        );
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            if ui.button("Open twigly.toml").clicked() {
                                macos::open_in_default_editor(&path);
                            }
                            if ui.button("Copy Path").clicked() {
                                macos::copy_to_clipboard(&path.to_string_lossy());
                                self.status_toast = Some(format!("Copied {}", path.display()));
                            }
                            if ui.button("Link Different External TOML...").clicked() {
                                if let Some(picked) = rfd::FileDialog::new()
                                    .add_filter("TOML", &["toml"])
                                    .pick_file()
                                {
                                    if save_config_pointer(&picked).is_ok() {
                                        self.reload_config(ctx);
                                    }
                                }
                            }
                        });
                    });
                true
            }
            ConfigState::Invalid { path, error } => {
                let path = path.clone();
                let error = error.clone();
                egui::Frame::NONE
                    .fill(Color32::from_rgb(52, 24, 28))
                    .stroke(Stroke::new(1.0, BADGE_RED))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(12.0)
                    .show(ui, |ui| {
                        ui.label(RichText::new("Invalid twigly.toml").strong().color(BADGE_RED));
                        ui.label(RichText::new(error).monospace().size(11.0).color(TEXT_PRIMARY));
                        ui.add_space(4.0);
                        if ui.button("Open twigly.toml").clicked() {
                            macos::open_in_default_editor(&path);
                        }
                    });
                true
            }
        }
    }

    fn render_filters(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.search_query)
                    .hint_text("Filter worktrees, branches, commits...")
                    .desired_width(260.0),
            );

            egui::ComboBox::from_id_salt("sort_order")
                .selected_text(self.sort_order.label())
                .show_ui(ui, |ui| {
                    ui.selectable_value(
                        &mut self.sort_order,
                        SortOrder::LastCommitDesc,
                        SortOrder::LastCommitDesc.label(),
                    );
                    ui.selectable_value(
                        &mut self.sort_order,
                        SortOrder::LastCommitAsc,
                        SortOrder::LastCommitAsc.label(),
                    );
                    ui.selectable_value(
                        &mut self.sort_order,
                        SortOrder::NameAsc,
                        SortOrder::NameAsc.label(),
                    );
                });

            ui.toggle_value(&mut self.dirty_only, "Dirty / Staged only");

            if let Some(cfg) = self.config_state.config() {
                if cfg.repos.len() > 1 {
                    ui.separator();
                    for repo in &cfg.repos {
                        let mut active = self.repo_filter.contains(&repo.name);
                        if ui.toggle_value(&mut active, &repo.name).changed() {
                            if active {
                                self.repo_filter.insert(repo.name.clone());
                            } else {
                                self.repo_filter.remove(&repo.name);
                            }
                        }
                    }
                }
            }
        });
    }

    fn render_worktree_list(&mut self, ui: &mut egui::Ui) {
        let query = self.search_query.trim().to_lowercase();
        let mut rename_req: Option<WorktreeEntry> = None;
        let mut delete_req: Option<WorktreeEntry> = None;

        egui::ScrollArea::vertical()
            .id_salt("worktree_list_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for snap in &self.snapshots {
                    if !self.repo_filter.is_empty() && !self.repo_filter.contains(&snap.repo_name) {
                        continue;
                    }

                    let mut items: Vec<WorktreeEntry> = snap
                        .worktrees
                        .iter()
                        .filter(|w| {
                            if self.dirty_only && !w.is_dirty() {
                                return false;
                            }
                            if query.is_empty() {
                                return true;
                            }
                            w.display_name().to_lowercase().contains(&query)
                                || w.folder_label.to_lowercase().contains(&query)
                                || w.last_commit_msg.to_lowercase().contains(&query)
                                || w.repo_name.to_lowercase().contains(&query)
                        })
                        .cloned()
                        .collect();

                    sort_worktrees(&mut items, self.sort_order);

                    egui::Frame::NONE
                        .fill(BG_CARD)
                        .stroke(Stroke::new(1.0, BORDER_SUBTLE))
                        .corner_radius(CornerRadius::same(6))
                        .inner_margin(10.0)
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(&snap.repo_name)
                                        .strong()
                                        .size(13.5)
                                        .color(ACCENT_MINT),
                                );
                                ui.label(
                                    RichText::new(snap.repo_root.to_string_lossy().as_ref())
                                        .size(11.0)
                                        .color(TEXT_MUTED),
                                );
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        ui.label(
                                            RichText::new(format!("{} worktree(s)", items.len()))
                                                .size(11.0)
                                                .color(TEXT_MUTED),
                                        );
                                    },
                                );
                            });

                            if let Some(err) = &snap.error {
                                ui.label(RichText::new(err).color(BADGE_RED).size(11.5));
                            } else if items.is_empty() {
                                ui.label(
                                    RichText::new("No matching worktrees")
                                        .size(11.5)
                                        .color(TEXT_MUTED),
                                );
                            } else {
                                ui.add_space(4.0);
                                for wt in &items {
                                    ui.separator();
                                    ui.horizontal(|ui| {
                                        ui.vertical(|ui| {
                                            ui.horizontal(|ui| {
                                                let title = wt.display_name();
                                                ui.label(RichText::new(title).strong().size(13.0));
                                                if wt.is_main {
                                                    ui.label(
                                                        RichText::new("ROOT")
                                                            .size(10.0)
                                                            .color(TEXT_MUTED),
                                                    );
                                                }
                                                if wt.is_locked {
                                                    ui.label(
                                                        RichText::new("LOCKED")
                                                            .size(10.0)
                                                            .color(BADGE_RED),
                                                    );
                                                }
                                                if wt.is_detached {
                                                    ui.label(
                                                        RichText::new(format!("DETACHED {}", wt.head_sha))
                                                            .size(10.0)
                                                            .color(BADGE_AMBER),
                                                    );
                                                }
                                                if wt.is_prunable {
                                                    ui.label(
                                                        RichText::new("PRUNABLE")
                                                            .size(10.0)
                                                            .color(BADGE_ORANGE),
                                                    );
                                                }
                                                ui.label(
                                                    RichText::new(&wt.folder_label)
                                                        .monospace()
                                                        .size(11.0)
                                                        .color(TEXT_MUTED),
                                                );
                                            });
                                            ui.horizontal(|ui| {
                                                ui.label(
                                                    RichText::new(wt.relative_time())
                                                        .size(11.0)
                                                        .color(ACCENT_MINT),
                                                );
                                                let msg = if wt.last_commit_msg.len() > 72 {
                                                    format!("{}...", &wt.last_commit_msg[..72])
                                                } else {
                                                    wt.last_commit_msg.clone()
                                                };
                                                ui.label(
                                                    RichText::new(msg)
                                                        .size(11.5)
                                                        .color(TEXT_MUTED),
                                                );
                                            });
                                        });

                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                if !wt.is_main {
                                                    if ui
                                                        .add_enabled(
                                                            self.running_job.is_none(),
                                                            egui::Button::new(
                                                                RichText::new("Delete")
                                                                    .color(BADGE_RED)
                                                                    .size(11.5),
                                                            ),
                                                        )
                                                        .clicked()
                                                    {
                                                        delete_req = Some(wt.clone());
                                                    }
                                                    if ui
                                                        .add_enabled(
                                                            self.running_job.is_none(),
                                                            egui::Button::new(
                                                                RichText::new("Rename / Move")
                                                                    .size(11.5),
                                                            ),
                                                        )
                                                        .clicked()
                                                    {
                                                        rename_req = Some(wt.clone());
                                                    }
                                                }
                                                if ui
                                                    .small_button("Copy")
                                                    .on_hover_text("Copy path to clipboard")
                                                    .clicked()
                                                {
                                                    macos::copy_to_clipboard(
                                                        &wt.path.to_string_lossy(),
                                                    );
                                                    self.status_toast = Some(format!(
                                                        "Copied {}",
                                                        wt.path.display()
                                                    ));
                                                }

                                                // Status pills
                                                if wt.untracked_count > 0 {
                                                    ui.label(
                                                        RichText::new(format!(
                                                            "?{}",
                                                            wt.untracked_count
                                                        ))
                                                        .monospace()
                                                        .size(11.0)
                                                        .color(BADGE_BLUE),
                                                    );
                                                }
                                                if wt.unstaged_count > 0 {
                                                    ui.label(
                                                        RichText::new(format!(
                                                            "~{}",
                                                            wt.unstaged_count
                                                        ))
                                                        .monospace()
                                                        .size(11.0)
                                                        .color(BADGE_ORANGE),
                                                    );
                                                }
                                                if wt.staged_count > 0 {
                                                    ui.label(
                                                        RichText::new(format!(
                                                            "+{} staged",
                                                            wt.staged_count
                                                        ))
                                                        .monospace()
                                                        .size(11.0)
                                                        .color(BADGE_AMBER),
                                                    );
                                                } else if !wt.is_dirty() {
                                                    ui.label(
                                                        RichText::new("clean")
                                                            .monospace()
                                                            .size(10.5)
                                                            .color(ACCENT_MINT),
                                                    );
                                                }
                                            },
                                        );
                                    });
                                }
                            }
                        });
                    ui.add_space(8.0);
                }
            });

        if let Some(entry) = rename_req {
            let current = entry.display_name().to_string();
            let multi = self.matching_roots_for_name(&current).len() > 1;
            self.modal = Some(ActiveModal::Rename(RenameModal {
                entry,
                new_name: current,
                mode: "sync".to_string(),
                apply_all_matching: multi,
                preflight_lines: Vec::new(),
                preflight_exit: None,
            }));
        }
        if let Some(entry) = delete_req {
            let current = entry.display_name().to_string();
            let multi = self.matching_roots_for_name(&current).len() > 1;
            let dirty = entry.is_dirty();
            self.modal = Some(ActiveModal::Delete(DeleteModal {
                entry,
                apply_all_matching: multi,
                use_stash: dirty,
                stash_msg: format!("wip before removing {current}"),
                delete_branch: false,
                force: false,
                preflight_lines: Vec::new(),
                preflight_exit: None,
            }));
        }
    }

    fn render_bottom_drawer(&mut self, ui: &mut egui::Ui) {
        egui::Frame::NONE
            .fill(BG_DRAWER)
            .stroke(Stroke::new(1.0, BORDER_SUBTLE))
            .corner_radius(CornerRadius::same(6))
            .inner_margin(8.0)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let toggle_lbl = if self.drawer_open {
                        "▼ Bash Output"
                    } else {
                        "▶ Bash Output"
                    };
                    if ui.selectable_label(false, RichText::new(toggle_lbl).strong().size(11.5)).clicked() {
                        self.drawer_open = !self.drawer_open;
                    }
                    if self.running_job.is_some() {
                        ui.spinner();
                        ui.label(RichText::new("Running twigly-wt.sh...").size(11.0).color(ACCENT_MINT));
                    } else if let Some(toast) = &self.status_toast {
                        ui.label(RichText::new(toast).size(11.0).color(TEXT_MUTED));
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("Clear").clicked() {
                            self.bash_log.clear();
                        }
                        if ui.small_button("Copy Log").clicked() {
                            let all = self
                                .bash_log
                                .iter()
                                .map(|l| l.text.as_str())
                                .collect::<Vec<_>>()
                                .join("\n");
                            macos::copy_to_clipboard(&all);
                        }
                    });
                });

                if self.drawer_open {
                    ui.add_space(4.0);
                    egui::ScrollArea::vertical()
                        .id_salt("bash_output_scroll")
                        .max_height(145.0)
                        .min_scrolled_height(105.0)
                        .stick_to_bottom(true)
                        .show(ui, |ui| {
                            if self.bash_log.is_empty() {
                                ui.label(
                                    RichText::new("Ready. Commands executed via twigly-wt.sh will stream here.")
                                        .monospace()
                                        .size(11.0)
                                        .color(TEXT_MUTED),
                                );
                            } else {
                                for line in &self.bash_log {
                                    let color = line_color(line);
                                    ui.label(RichText::new(&line.text).monospace().size(11.0).color(color));
                                }
                            }
                        });
                }
            });
    }

    fn render_modals(&mut self, ctx: &egui::Context) {
        let Some(cfg) = self.config_state.config().cloned() else {
            return;
        };

        let mut close_modal = false;
        let mut launch_req: Option<(Vec<String>, bool)> = None;
        let busy = self.running_job.is_some();

        match &mut self.modal {
            Some(ActiveModal::Create(m)) => {
                egui::Window::new("Create Multi-Repo Worktree")
                    .collapsible(false)
                    .resizable(false)
                    .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                    .default_width(520.0)
                    .show(ctx, |ui| {
                        ui.label("Worktree / Branch Name (e.g. WORKNAME-1234):");
                        ui.add(
                            egui::TextEdit::singleline(&mut m.name)
                                .hint_text("WORKNAME-1234")
                                .desired_width(f32::INFINITY),
                        );

                        let dest_preview = cfg
                            .expanded_worktree_base()
                            .join(if m.name.trim().is_empty() { "<name>" } else { m.name.trim() });
                        ui.label(
                            RichText::new(format!("Destination: {}/<repo>", dest_preview.display()))
                                .monospace()
                                .size(11.0)
                                .color(TEXT_MUTED),
                        );

                        ui.add_space(6.0);
                        ui.label("Target Repositories:");
                        ui.horizontal_wrapped(|ui| {
                            for repo in &cfg.repos {
                                let mut checked = m.selected_repos.contains(&repo.name);
                                if ui.checkbox(&mut checked, &repo.name).changed() {
                                    if checked {
                                        m.selected_repos.insert(repo.name.clone());
                                    } else {
                                        m.selected_repos.remove(&repo.name);
                                    }
                                }
                            }
                        });

                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            ui.label("Base branch override (blank = repo default):");
                            ui.add(
                                egui::TextEdit::singleline(&mut m.base_override)
                                    .hint_text("main")
                                    .desired_width(130.0),
                            );
                        });
                        ui.checkbox(
                            &mut m.fetch_first,
                            "Fetch origin/<default_branch> first (leaves dirty root checkouts untouched)",
                        );

                        render_preflight_box(ui, &m.preflight_lines, m.preflight_exit);

                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            let valid_inputs =
                                !m.name.trim().is_empty() && !m.selected_repos.is_empty();
                            let selected_refs: Vec<&_> = cfg
                                .repos
                                .iter()
                                .filter(|r| m.selected_repos.contains(&r.name))
                                .collect();
                            let dest = cfg.expanded_worktree_base().join(m.name.trim());
                            let base_opt = if m.base_override.trim().is_empty() {
                                None
                            } else {
                                Some(m.base_override.as_str())
                            };

                            if ui
                                .add_enabled(valid_inputs && !busy, egui::Button::new("Run Preflight"))
                                .clicked()
                            {
                                launch_req = Some((
                                    build_create_args(
                                        true,
                                        &cfg,
                                        &selected_refs,
                                        m.name.trim(),
                                        &dest,
                                        base_opt,
                                        m.fetch_first,
                                    ),
                                    true,
                                ));
                            }
                            if ui
                                .add_enabled(
                                    valid_inputs && !busy,
                                    egui::Button::new(
                                        RichText::new("Create Worktree").color(Color32::BLACK).strong(),
                                    )
                                    .fill(ACCENT_MINT),
                                )
                                .clicked()
                            {
                                launch_req = Some((
                                    build_create_args(
                                        false,
                                        &cfg,
                                        &selected_refs,
                                        m.name.trim(),
                                        &dest,
                                        base_opt,
                                        m.fetch_first,
                                    ),
                                    false,
                                ));
                            }
                            if ui.button("Cancel").clicked() {
                                close_modal = true;
                            }
                        });
                    });
            }
            Some(ActiveModal::Rename(m)) => {
                let old_name = m.entry.display_name().to_string();
                let matching_roots = if m.apply_all_matching {
                    matching_roots_in_snapshots(&self.snapshots, &old_name)
                } else {
                    vec![m.entry.repo_root.clone()]
                };
                let exact_from = if m.apply_all_matching {
                    None
                } else {
                    Some(m.entry.path.as_path())
                };

                egui::Window::new(format!("Rename / Move — {old_name}"))
                    .collapsible(false)
                    .resizable(false)
                    .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                    .default_width(500.0)
                    .show(ctx, |ui| {
                        ui.label("New Name:");
                        ui.add(
                            egui::TextEdit::singleline(&mut m.new_name)
                                .desired_width(f32::INFINITY),
                        );
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            ui.label("Mode:");
                            ui.radio_value(&mut m.mode, "sync".to_string(), "Sync (Branch + Folder)");
                            ui.radio_value(&mut m.mode, "branch-only".to_string(), "Branch Only");
                            ui.radio_value(&mut m.mode, "folder-only".to_string(), "Folder Only");
                        });
                        ui.checkbox(
                            &mut m.apply_all_matching,
                            "Apply across all repos sharing this worktree name",
                        );

                        render_preflight_box(ui, &m.preflight_lines, m.preflight_exit);

                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            let valid = !m.new_name.trim().is_empty() && m.new_name.trim() != old_name;
                            if ui
                                .add_enabled(valid && !busy, egui::Button::new("Run Preflight"))
                                .clicked()
                            {
                                launch_req = Some((
                                    build_rename_args(
                                        true,
                                        &cfg,
                                        &matching_roots,
                                        &old_name,
                                        m.new_name.trim(),
                                        &m.mode,
                                        exact_from,
                                    ),
                                    true,
                                ));
                            }
                            if ui
                                .add_enabled(
                                    valid && !busy,
                                    egui::Button::new(
                                        RichText::new("Apply Rename / Move")
                                            .color(Color32::BLACK)
                                            .strong(),
                                    )
                                    .fill(ACCENT_MINT),
                                )
                                .clicked()
                            {
                                launch_req = Some((
                                    build_rename_args(
                                        false,
                                        &cfg,
                                        &matching_roots,
                                        &old_name,
                                        m.new_name.trim(),
                                        &m.mode,
                                        exact_from,
                                    ),
                                    false,
                                ));
                            }
                            if ui.button("Cancel").clicked() {
                                close_modal = true;
                            }
                        });
                    });
            }
            Some(ActiveModal::Delete(m)) => {
                let target_name = m.entry.display_name().to_string();
                let matching_roots = if m.apply_all_matching {
                    matching_roots_in_snapshots(&self.snapshots, &target_name)
                } else {
                    vec![m.entry.repo_root.clone()]
                };
                let exact_path = if m.apply_all_matching {
                    None
                } else {
                    Some(m.entry.path.as_path())
                };

                egui::Window::new(format!("Delete Worktree — {target_name}"))
                    .collapsible(false)
                    .resizable(false)
                    .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                    .default_width(500.0)
                    .show(ctx, |ui| {
                        ui.checkbox(
                            &mut m.apply_all_matching,
                            "Delete across all repos sharing this worktree name",
                        );
                        ui.checkbox(
                            &mut m.use_stash,
                            "Stash dirty changes with descriptive name before deleting",
                        );
                        if m.use_stash {
                            ui.add(
                                egui::TextEdit::singleline(&mut m.stash_msg)
                                    .hint_text("Descriptive stash message")
                                    .desired_width(f32::INFINITY),
                            );
                        }
                        ui.checkbox(&mut m.delete_branch, "Also delete local Git branch");
                        ui.checkbox(
                            &mut m.force,
                            RichText::new("Force delete (discard dirty files / unmerged branch)")
                                .color(BADGE_ORANGE),
                        );

                        render_preflight_box(ui, &m.preflight_lines, m.preflight_exit);

                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            let stash_opt = if m.use_stash {
                                Some(m.stash_msg.as_str())
                            } else {
                                None
                            };
                            if ui
                                .add_enabled(!busy, egui::Button::new("Run Preflight"))
                                .clicked()
                            {
                                launch_req = Some((
                                    build_delete_args(
                                        true,
                                        &cfg,
                                        &matching_roots,
                                        &target_name,
                                        exact_path,
                                        stash_opt,
                                        m.delete_branch,
                                        m.force,
                                    ),
                                    true,
                                ));
                            }
                            if ui
                                .add_enabled(
                                    !busy,
                                    egui::Button::new(
                                        RichText::new("Delete Worktree").color(Color32::WHITE).strong(),
                                    )
                                    .fill(Color32::from_rgb(185, 45, 55)),
                                )
                                .clicked()
                            {
                                launch_req = Some((
                                    build_delete_args(
                                        false,
                                        &cfg,
                                        &matching_roots,
                                        &target_name,
                                        exact_path,
                                        stash_opt,
                                        m.delete_branch,
                                        m.force,
                                    ),
                                    false,
                                ));
                            }
                            if ui.button("Cancel").clicked() {
                                close_modal = true;
                            }
                        });
                    });
            }
            None => {}
        }

        if close_modal {
            self.modal = None;
        }
        if let Some((args, is_preflight)) = launch_req {
            self.launch_bash(ctx, args, is_preflight);
        }
    }
}

fn matching_roots_in_snapshots(snapshots: &[RepoSnapshot], branch_or_name: &str) -> Vec<PathBuf> {
    snapshots
        .iter()
        .filter(|s| {
            s.worktrees.iter().any(|w| {
                !w.is_main
                    && (w.branch.as_deref() == Some(branch_or_name)
                        || w.folder_label.starts_with(&format!("{branch_or_name}/"))
                        || w.folder_label == branch_or_name)
            })
        })
        .map(|s| s.repo_root.clone())
        .collect()
}

fn render_preflight_box(ui: &mut egui::Ui, lines: &[OutputLine], exit_code: Option<i32>) {
    if lines.is_empty() && exit_code.is_none() {
        return;
    }
    ui.add_space(6.0);
    let border = match exit_code {
        Some(0) => ACCENT_MINT,
        Some(_) => BADGE_RED,
        None => BORDER_SUBTLE,
    };
    egui::Frame::NONE
        .fill(BG_DRAWER)
        .stroke(Stroke::new(1.0, border))
        .corner_radius(CornerRadius::same(5))
        .inner_margin(8.0)
        .show(ui, |ui| {
            let header = match exit_code {
                Some(0) => RichText::new("Preflight Passed — Safe to proceed").color(ACCENT_MINT).strong(),
                Some(2) => RichText::new("Preflight Blocked — Resolve issues below").color(BADGE_RED).strong(),
                Some(c) => RichText::new(format!("Preflight Error (exit {c})")).color(BADGE_RED).strong(),
                None => RichText::new("Running preflight checks...").color(TEXT_MUTED),
            };
            ui.label(header);
            egui::ScrollArea::vertical()
                .max_height(110.0)
                .show(ui, |ui| {
                    for line in lines {
                        if line.stream == LogStream::Command || line.stream == LogStream::System {
                            continue;
                        }
                        ui.label(
                            RichText::new(&line.text)
                                .monospace()
                                .size(11.0)
                                .color(line_color(line)),
                        );
                    }
                });
        });
}

fn line_color(line: &OutputLine) -> Color32 {
    if line.stream == LogStream::Command {
        return BADGE_BLUE;
    }
    if line.stream == LogStream::System {
        return TEXT_MUTED;
    }
    if line.text.starts_with("[ok]") {
        return ACCENT_MINT;
    }
    if line.text.starts_with("[warn]") {
        return BADGE_AMBER;
    }
    if line.text.starts_with("[block]") || line.text.starts_with("[err]") || line.stream == LogStream::Stderr {
        return BADGE_RED;
    }
    TEXT_PRIMARY
}

impl eframe::App for TwiglyApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_background(ctx);
        self.handle_shortcuts(ctx);

        // Bottom Bash output drawer
        egui::TopBottomPanel::bottom("bash_drawer")
            .resizable(false)
            .frame(egui::Frame::NONE.fill(BG_PANEL).inner_margin(egui::Margin::symmetric(10, 8)))
            .show(ctx, |ui| {
                self.render_bottom_drawer(ui);
            });

        // Main panel
        egui::CentralPanel::default()
            .frame(
                egui::Frame::NONE
                    .fill(BG_PANEL)
                    .stroke(Stroke::new(1.0, BORDER_SUBTLE))
                    .inner_margin(12.0),
            )
            .show(ctx, |ui| {
                self.render_header(ctx, ui);
                ui.add_space(6.0);
                ui.separator();
                ui.add_space(6.0);

                if !self.render_config_alert(ctx, ui) {
                    self.render_filters(ui);
                    ui.add_space(8.0);
                    self.render_worktree_list(ui);
                }
            });

        self.render_modals(ctx);
    }
}
