//! Create / Rename / Delete dialogs.
//!
//! Each dialog re-runs `twigly-wt.sh preflight …` automatically (debounced)
//! whenever its inputs change, shows the result as a readable checklist, and
//! only enables its primary button once the checks pass.

use crate::bash_bridge::{build_create_args, build_delete_args, build_rename_args, build_reset_args};
use crate::config::{RepoConfig, TwiglyConfig};
use crate::discovery::{list_branches, BranchRef, WorktreeEntry};
use crate::gui::model::{
    ahead_phrase, group_checks, path_bases, plural, pretty_path, shorten_paths, status_phrase,
    CheckLevel, CheckLine, TaskGroup,
};
use crate::gui::theme::{
    self,
    faint, paint_icon, status_dot, wash, Btn, Icon, Tone, ACCENT, BORDER, BORDER_HI, DANGER, HOVER,
    INFO, POPUP_FILL, RADIUS_BADGE, RADIUS_CARD, RADIUS_ROW, SCRIM, SIZE_BODY, SIZE_SMALL,
    SURFACE_LO, TEXT, TEXT_DIM, TEXT_FAINT, WARN,
};
use eframe::egui::{
    self, vec2, Align, Color32, CornerRadius, FontId, Id, Key, Layout, Margin, RichText, Sense,
    Stroke, Ui,
};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::thread;

const DEBOUNCE_SECS: f64 = 0.25;

// ---------------------------------------------------------------------------
// Live preflight state
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct CheckResult {
    pub lines: Vec<CheckLine>,
    pub exit: i32,
}

impl CheckResult {
    fn warnings(&self) -> usize {
        self.lines.iter().filter(|l| l.level == CheckLevel::Warn).count()
    }
}

#[derive(Default)]
pub struct Checks {
    /// Preflight args for the current inputs (`None` = inputs incomplete).
    args: Option<Vec<String>>,
    changed_at: f64,
    /// Args of the preflight currently running, if any.
    pub in_flight: Option<Vec<String>>,
    /// Result for exactly `args`.
    result: Option<CheckResult>,
    /// Last result shown (may be for older inputs while re-checking).
    shown: Option<CheckResult>,
}

impl Checks {
    fn update(&mut self, args: Option<Vec<String>>, now: f64) {
        if args != self.args {
            if args.is_none() {
                self.shown = None;
            }
            self.args = args;
            self.changed_at = now;
            self.result = None;
        }
    }

    pub fn wants_launch(&self, now: f64) -> Option<Vec<String>> {
        if self.result.is_none()
            && self.in_flight.is_none()
            && now - self.changed_at >= DEBOUNCE_SECS
        {
            self.args.clone()
        } else {
            None
        }
    }

    pub fn is_pending(&self) -> bool {
        self.args.is_some() && self.result.is_none()
    }

    pub fn deliver(&mut self, args: &[String], result: CheckResult) {
        if self.in_flight.as_deref() == Some(args) {
            self.in_flight = None;
        }
        if self.args.as_deref() == Some(args) {
            self.shown = Some(result.clone());
            self.result = Some(result);
        }
    }

    fn passed(&self) -> bool {
        self.result.as_ref().is_some_and(|r| r.exit == 0)
    }
}

// ---------------------------------------------------------------------------
// Dialog enum
// ---------------------------------------------------------------------------

pub enum Dialog {
    Create(CreateDlg),
    Rename(RenameDlg),
    Delete(DeleteDlg),
    Reset(ResetDlg),
}

pub enum DialogOutcome {
    None,
    Close,
    Run {
        args: Vec<String>,
        running: String,
        success: String,
    },
}

impl Dialog {
    pub fn checks_mut(&mut self) -> &mut Checks {
        match self {
            Dialog::Create(d) => &mut d.checks,
            Dialog::Rename(d) => &mut d.checks,
            Dialog::Delete(d) => &mut d.checks,
            Dialog::Reset(d) => &mut d.checks,
        }
    }

    fn failure_mut(&mut self) -> &mut Option<Vec<CheckLine>> {
        match self {
            Dialog::Create(d) => &mut d.failure,
            Dialog::Rename(d) => &mut d.failure,
            Dialog::Delete(d) => &mut d.failure,
            Dialog::Reset(d) => &mut d.failure,
        }
    }

    pub fn set_failure(&mut self, lines: Vec<CheckLine>) {
        *self.failure_mut() = Some(lines);
        // Force a fresh preflight so the checklist reflects the new state.
        let c = self.checks_mut();
        c.result = None;
        c.args = None;
    }

    pub fn clear_failure(&mut self) {
        *self.failure_mut() = None;
    }

    pub fn show(&mut self, ctx: &egui::Context, cfg: &TwiglyConfig, busy: bool) -> DialogOutcome {
        let now = ctx.input(|i| i.time);
        match self {
            Dialog::Create(d) => d.show(ctx, cfg, busy, now),
            Dialog::Rename(d) => d.show(ctx, cfg, busy, now),
            Dialog::Delete(d) => d.show(ctx, cfg, busy, now),
            Dialog::Reset(d) => d.show(ctx, cfg, busy, now),
        }
    }
}

// ---------------------------------------------------------------------------
// Create
// ---------------------------------------------------------------------------

pub struct CreateDlg {
    pub name: String,
    /// Names of tasks that already exist (for an early, friendly warning).
    pub existing: Vec<String>,
    selected: HashSet<String>,
    base_override: String,
    fetch_first: bool,
    show_options: bool,
    /// Set when adding an existing task to another repo: name + folder are fixed.
    fixed: Option<(String, Option<PathBuf>)>,
    focus_pending: bool,
    checks: Checks,
    failure: Option<Vec<CheckLine>>,
}

impl CreateDlg {
    pub fn new(cfg: &TwiglyConfig) -> Self {
        Self {
            name: String::new(),
            existing: Vec::new(),
            selected: cfg.repos.iter().map(|r| r.name.clone()).collect(),
            base_override: String::new(),
            fetch_first: cfg.fetch_on_create,
            show_options: false,
            fixed: None,
            focus_pending: true,
            checks: Checks::default(),
            failure: None,
        }
    }

    pub fn add_to_task(cfg: &TwiglyConfig, name: String, repo: String, folder: Option<PathBuf>) -> Self {
        let mut d = Self::new(cfg);
        d.name = name.clone();
        d.selected = [repo].into_iter().collect();
        d.fixed = Some((name, folder));
        d.focus_pending = false;
        d
    }

    fn selected_repos<'a>(&self, cfg: &'a TwiglyConfig) -> Vec<&'a RepoConfig> {
        cfg.repos
            .iter()
            .filter(|r| self.selected.contains(&r.name))
            .collect()
    }

    fn dest(&self, cfg: &TwiglyConfig) -> PathBuf {
        match &self.fixed {
            Some((_, Some(folder))) => folder.clone(),
            _ => cfg.expanded_worktree_base().join(self.name.trim()),
        }
    }

    fn build_args(&self, cfg: &TwiglyConfig, preflight: bool) -> Option<Vec<String>> {
        let name = self.name.trim();
        let repos = self.selected_repos(cfg);
        if name.is_empty() || repos.is_empty() {
            return None;
        }
        let base = Some(self.base_override.trim()).filter(|b| !b.is_empty());
        Some(build_create_args(
            preflight,
            cfg,
            &repos,
            name,
            &self.dest(cfg),
            base,
            self.fetch_first,
        ))
    }

    fn show(&mut self, ctx: &egui::Context, cfg: &TwiglyConfig, busy: bool, now: f64) -> DialogOutcome {
        let mut outcome = DialogOutcome::None;
        modal(ctx, "create_dialog", |ui| {
            let n = self.selected.len();
            match &self.fixed {
                Some((name, _)) => {
                    let repo = self.selected.iter().next().cloned().unwrap_or_default();
                    title(ui, &format!("Add {name} to {repo}"));
                    subtitle(ui, &format!("Creates branch {name} in {repo} and checks it out next to the task's other worktrees."));
                }
                None => {
                    title(ui, "New task");
                    subtitle(ui, "Creates the same branch in each selected repo, each checked out as its own worktree folder.");
                }
            }
            ui.add_space(14.0);

            if self.fixed.is_none() {
                field_label(ui, "Task name");
                let resp = ui.add(
                    egui::TextEdit::singleline(&mut self.name)
                        .hint_text(RichText::new("e.g. PAY-1234").color(TEXT_FAINT))
                        .font(FontId::proportional(14.0))
                        .desired_width(f32::INFINITY)
                        .margin(Margin::symmetric(10, 7)),
                );
                if self.focus_pending {
                    // Re-request until it sticks: the modal's first (sizing) pass drops it.
                    if resp.has_focus() {
                        self.focus_pending = false;
                    } else {
                        resp.request_focus();
                    }
                }
                let typed = self.name.trim();
                if !typed.is_empty() && self.existing.iter().any(|e| e == typed) {
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(format!(
                            "{typed} already exists. Pick another name, or use “Add to …” on its card to add another repo."
                        ))
                        .color(WARN)
                        .size(SIZE_SMALL),
                    );
                }
                ui.add_space(12.0);

                field_label(ui, "Repositories");
                ui.horizontal_wrapped(|ui| {
                    for repo in &cfg.repos {
                        let on = self.selected.contains(&repo.name);
                        if super::chip(ui, &repo.name, on).clicked() {
                            if on {
                                self.selected.remove(&repo.name);
                            } else {
                                self.selected.insert(repo.name.clone());
                            }
                        }
                    }
                });
                ui.add_space(12.0);
            }

            // Where it will go.
            let repos = self.selected_repos(cfg);
            if !repos.is_empty() {
                let dest = pretty_path(&self.dest(cfg));
                let shown = if self.name.trim().is_empty() && self.fixed.is_none() {
                    dest.trim_end_matches('/').to_string() + "<name>"
                } else {
                    dest
                };
                let folders: Vec<String> = repos
                    .iter()
                    .map(|r| {
                        r.expanded_path()
                            .file_name()
                            .map(|f| f.to_string_lossy().to_string())
                            .unwrap_or_else(|| r.name.clone())
                    })
                    .collect();
                let target = if folders.len() == 1 {
                    format!("{shown}/{}", folders[0])
                } else {
                    format!("{shown}/{{{}}}", folders.join(", "))
                };
                ui.horizontal(|ui| {
                    ui.label(faint("Folder"));
                    ui.add(egui::Label::new(RichText::new(target).monospace().color(TEXT_DIM)).truncate());
                });
                ui.add_space(8.0);
            }

            // Options (collapsed by default, with a summary of the defaults).
            let base_desc = if self.base_override.trim().is_empty() {
                match repos.as_slice() {
                    [one] => one
                        .effective_branch(cfg)
                        .map(str::to_string)
                        .unwrap_or_else(|| "its default branch (main or master)".to_string()),
                    _ => "each repo's default branch (main or master)".to_string(),
                }
            } else {
                self.base_override.trim().to_string()
            };
            let fetch_desc = if self.fetch_first { "fetch latest first" } else { "no fetch" };
            if disclosure(ui, self.show_options, "Options", &format!("from {base_desc} · {fetch_desc}")) {
                self.show_options = !self.show_options;
            }
            if self.show_options {
                indent(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Start from branch").color(TEXT_DIM));
                        ui.add(
                            egui::TextEdit::singleline(&mut self.base_override)
                                .hint_text(RichText::new("auto: main or master").color(TEXT_FAINT))
                                .desired_width(160.0),
                        );
                    });
                    ui.checkbox(
                        &mut self.fetch_first,
                        RichText::new("Fetch the latest base branch from the remote first").color(TEXT_DIM),
                    );
                });
            }
            ui.add_space(12.0);

            self.checks.update(self.build_args(cfg, true), now);
            checks_box(
                ui,
                &self.checks,
                "Type a task name to check it",
                "Ready to create",
                "Can't create yet",
            );
            failure_box(ui, &self.failure);

            let label = if busy {
                "Creating…".to_string()
            } else if n == 1 {
                "Create worktree".to_string()
            } else {
                format!("Create {n} worktrees")
            };
            let enabled = self.checks.passed() && !busy;
            match footer(ui, &label, Tone::Primary, enabled) {
                Some(true) => {
                    if let Some(args) = self.build_args(cfg, false) {
                        let name = self.name.trim().to_string();
                        outcome = DialogOutcome::Run {
                            args,
                            running: format!("Creating {name}"),
                            success: format!("Created {name} in {n} {}", plural(n, "repo", "repos")),
                        };
                    }
                }
                Some(false) => outcome = DialogOutcome::Close,
                None => {}
            }
        });
        outcome
    }
}

// ---------------------------------------------------------------------------
// Rename
// ---------------------------------------------------------------------------

const RENAME_MODES: [(&str, &str, &str); 3] = [
    ("sync", "Branch and folder", "Recommended — keeps the folder name matching the branch."),
    ("branch-only", "Branch only", "Folders stay where they are."),
    ("folder-only", "Folder only", "The branch keeps its current name."),
];

pub struct RenameDlg {
    task: TaskGroup,
    /// Repos of the task left out of this rename (unticked rows).
    skipped: Vec<String>,
    pub new_name: String,
    mode: &'static str,
    focus_pending: bool,
    checks: Checks,
    failure: Option<Vec<CheckLine>>,
}

impl RenameDlg {
    pub fn new(task: TaskGroup) -> Self {
        Self {
            new_name: task.name.clone(),
            task,
            skipped: Vec::new(),
            mode: "sync",
            focus_pending: true,
            checks: Checks::default(),
            failure: None,
        }
    }

    /// Rename only the members of `task` whose paths are in `selected`.
    pub fn for_selected(mut task: TaskGroup, selected: &HashSet<PathBuf>) -> Self {
        let (keep, skip): (Vec<_>, Vec<_>) =
            task.members.drain(..).partition(|m| selected.contains(&m.path));
        task.members = keep;
        let mut dlg = Self::new(task);
        dlg.skipped = skip.into_iter().map(|m| m.repo_name).collect();
        dlg
    }

    fn build_args(&self, cfg: &TwiglyConfig, preflight: bool) -> Option<Vec<String>> {
        let new = self.new_name.trim();
        if new.is_empty() || new == self.task.name {
            return None;
        }
        let exact = if self.task.members.len() == 1 {
            Some(self.task.members[0].path.as_path())
        } else {
            None
        };
        // Keep the task where it is: move within its current parent folder.
        let dest_base = self
            .task
            .folder
            .as_deref()
            .and_then(Path::parent)
            .map(Path::to_path_buf)
            .unwrap_or_else(|| cfg.expanded_worktree_base());
        Some(build_rename_args(
            preflight,
            cfg,
            &self.task.roots(),
            &self.task.name,
            new,
            self.mode,
            exact,
            &dest_base,
        ))
    }

    fn show(&mut self, ctx: &egui::Context, cfg: &TwiglyConfig, busy: bool, now: f64) -> DialogOutcome {
        let mut outcome = DialogOutcome::None;
        modal(ctx, "rename_dialog", |ui| {
            title(ui, &format!("Rename {}", self.task.name));
            let repos: Vec<&str> = self.task.members.iter().map(|m| m.repo_name.as_str()).collect();
            subtitle(ui, &format!("Applies to {}.", join_names(&repos)));
            if !self.skipped.is_empty() {
                let skipped: Vec<&str> = self.skipped.iter().map(String::as_str).collect();
                let verb = if skipped.len() == 1 { "stays" } else { "stay" };
                subtitle(ui, &format!("{} {verb} on {}.", join_names(&skipped), self.task.name));
            }
            ui.add_space(14.0);

            field_label(ui, "New name");
            let resp = ui.add(
                egui::TextEdit::singleline(&mut self.new_name)
                    .font(FontId::proportional(14.0))
                    .desired_width(f32::INFINITY)
                    .margin(Margin::symmetric(10, 7)),
            );
            if self.focus_pending {
                if resp.has_focus() {
                    self.focus_pending = false;
                } else {
                    resp.request_focus();
                }
            }
            ui.add_space(12.0);

            field_label(ui, "What to rename");
            for (value, label, help) in RENAME_MODES {
                ui.horizontal(|ui| {
                    ui.radio_value(&mut self.mode, value, RichText::new(label).color(TEXT));
                    ui.label(faint(help));
                });
            }
            ui.add_space(12.0);

            self.checks.update(self.build_args(cfg, true), now);
            checks_box(ui, &self.checks, "Type a new name to check it", "Ready to rename", "Can't rename yet");
            failure_box(ui, &self.failure);

            let enabled = self.checks.passed() && !busy;
            let label = if busy { "Renaming…" } else { "Rename" };
            match footer(ui, label, Tone::Primary, enabled) {
                Some(true) => {
                    if let Some(args) = self.build_args(cfg, false) {
                        let new = self.new_name.trim().to_string();
                        outcome = DialogOutcome::Run {
                            args,
                            running: format!("Renaming {} to {new}", self.task.name),
                            success: format!("Renamed {} to {new}", self.task.name),
                        };
                    }
                }
                Some(false) => outcome = DialogOutcome::Close,
                None => {}
            }
        });
        outcome
    }
}

// ---------------------------------------------------------------------------
// Delete
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum DirtyMode {
    Stash,
    Discard,
}

pub struct DeleteDlg {
    task: TaskGroup,
    only: Option<WorktreeEntry>,
    dirty_mode: DirtyMode,
    stash_msg: String,
    delete_branch: bool,
    checks: Checks,
    failure: Option<Vec<CheckLine>>,
}

impl DeleteDlg {
    pub fn new(task: TaskGroup, only: Option<WorktreeEntry>) -> Self {
        let stash_msg = "uncommitted work".to_string();
        Self {
            task,
            only,
            dirty_mode: DirtyMode::Stash,
            stash_msg,
            delete_branch: false,
            checks: Checks::default(),
            failure: None,
        }
    }

    fn targets(&self) -> Vec<&WorktreeEntry> {
        match &self.only {
            Some(m) => vec![m],
            None => self.task.members.iter().collect(),
        }
    }

    fn any_dirty(&self) -> bool {
        self.targets().iter().any(|m| m.is_dirty())
    }

    fn build_args(&self, cfg: &TwiglyConfig, preflight: bool) -> Option<Vec<String>> {
        let targets = self.targets();
        let roots: Vec<PathBuf> = targets.iter().map(|m| m.repo_root.clone()).collect();
        let exact = if targets.len() == 1 {
            Some(targets[0].path.as_path())
        } else {
            None
        };
        let dirty = self.any_dirty();
        let stash = (dirty && self.dirty_mode == DirtyMode::Stash).then_some(self.stash_msg.as_str());
        let force = dirty && self.dirty_mode == DirtyMode::Discard;
        Some(build_delete_args(
            preflight,
            cfg,
            &roots,
            &self.task.name,
            exact,
            stash,
            self.delete_branch,
            force,
        ))
    }

    fn show(&mut self, ctx: &egui::Context, cfg: &TwiglyConfig, busy: bool, now: f64) -> DialogOutcome {
        let mut outcome = DialogOutcome::None;
        let n = self.targets().len();
        let mut dirs = vec![cfg.expanded_worktree_base()];
        if let Some(parent) = self.task.folder.as_deref().and_then(Path::parent) {
            dirs.push(parent.to_path_buf());
        }
        let bases = path_bases(&dirs);
        modal(ctx, "delete_dialog", |ui| {
            match &self.only {
                Some(m) => title(ui, &format!("Delete {} from {}?", self.task.name, m.repo_name)),
                None => title(ui, &format!("Delete {}?", self.task.name)),
            }
            subtitle(
                ui,
                &format!(
                    "Removes {n} worktree {}. The branch and its commits stay in the repo unless you delete the branch too.",
                    plural(n, "folder", "folders")
                ),
            );
            ui.add_space(12.0);

            inset(ui, |ui| {
                for m in self.targets() {
                    ui.horizontal(|ui| {
                        status_dot(ui, if m.is_dirty() { WARN } else { TEXT_FAINT }, false);
                        ui.allocate_ui_with_layout(vec2(80.0, 18.0), Layout::left_to_right(Align::Center), |ui| {
                            ui.set_min_width(80.0);
                            ui.add(egui::Label::new(RichText::new(&m.repo_name).color(TEXT)).truncate());
                        });
                        let state = status_phrase(m).unwrap_or_else(|| ahead_phrase(m));
                        ui.label(RichText::new(state).size(SIZE_SMALL).color(if m.is_dirty() { WARN } else { TEXT_DIM }));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.add(egui::Label::new(faint(shorten_paths(&pretty_path(&m.path), &bases))).truncate())
                                .on_hover_text(pretty_path(&m.path));
                        });
                    });
                }
            });
            ui.add_space(12.0);

            if self.any_dirty() {
                field_label(ui, "Uncommitted changes");
                ui.radio_value(
                    &mut self.dirty_mode,
                    DirtyMode::Stash,
                    RichText::new("Stash them first (recover later with git stash list)").color(TEXT),
                );
                if self.dirty_mode == DirtyMode::Stash {
                    indent(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(faint("Stash name"));
                            ui.add(egui::TextEdit::singleline(&mut self.stash_msg).desired_width(f32::INFINITY));
                        });
                    });
                }
                ui.radio_value(
                    &mut self.dirty_mode,
                    DirtyMode::Discard,
                    RichText::new("Discard them").color(DANGER),
                );
                ui.add_space(8.0);
            }

            let branch_help = if self.any_dirty() && self.dirty_mode == DirtyMode::Discard {
                "also if it has unmerged commits"
            } else {
                "only if it's fully merged"
            };
            ui.horizontal(|ui| {
                ui.checkbox(
                    &mut self.delete_branch,
                    RichText::new(format!("Also delete branch {}", self.task.name)).color(TEXT),
                );
                ui.label(faint(branch_help));
            });
            ui.add_space(12.0);

            self.checks.update(self.build_args(cfg, true), now);
            checks_box(ui, &self.checks, "", "Safe to delete", "Can't delete yet");
            failure_box(ui, &self.failure);

            let label = if busy {
                "Deleting…".to_string()
            } else if n == 1 {
                "Delete worktree".to_string()
            } else {
                format!("Delete {n} worktrees")
            };
            let enabled = self.checks.passed() && !busy;
            match footer(ui, &label, Tone::Danger, enabled) {
                Some(true) => {
                    if let Some(args) = self.build_args(cfg, false) {
                        let what = match &self.only {
                            Some(m) => format!("{} from {}", self.task.name, m.repo_name),
                            None => self.task.name.clone(),
                        };
                        outcome = DialogOutcome::Run {
                            args,
                            running: format!("Deleting {what}"),
                            success: format!("Deleted {what}"),
                        };
                    }
                }
                Some(false) => outcome = DialogOutcome::Close,
                None => {}
            }
        });
        outcome
    }
}

// ---------------------------------------------------------------------------
// Reset --hard
// ---------------------------------------------------------------------------

pub struct ResetDlg {
    worktree: WorktreeEntry,
    pub target: String,
    fetch_first: bool,
    stash_first: bool,
    stash_msg: String,
    branches: Option<Vec<BranchRef>>,
    branches_rx: Option<Receiver<Vec<BranchRef>>>,
    focus_pending: bool,
    checks: Checks,
    failure: Option<Vec<CheckLine>>,
}

impl ResetDlg {
    pub fn new(worktree: WorktreeEntry, ctx: &egui::Context) -> Self {
        let (tx, rx) = mpsc::channel();
        let repo_root = worktree.repo_root.clone();
        let ctx_clone = ctx.clone();
        thread::spawn(move || {
            let list = list_branches(&repo_root);
            let _ = tx.send(list);
            ctx_clone.request_repaint();
        });
        Self {
            worktree,
            target: String::new(),
            fetch_first: true,
            stash_first: false,
            stash_msg: "before reset".to_string(),
            branches: None,
            branches_rx: Some(rx),
            focus_pending: true,
            checks: Checks::default(),
            failure: None,
        }
    }

    fn poll_branches(&mut self) {
        if let Some(rx) = &self.branches_rx {
            if let Ok(list) = rx.try_recv() {
                self.branches = Some(list);
                self.branches_rx = None;
            }
        }
    }

    fn build_args(&self, cfg: &TwiglyConfig, preflight: bool) -> Option<Vec<String>> {
        let target = self.target.trim();
        if target.is_empty() {
            return None;
        }
        let stash = (self.worktree.is_dirty() && self.stash_first).then_some(self.stash_msg.as_str());
        Some(build_reset_args(
            preflight,
            cfg,
            &self.worktree.repo_root,
            &self.worktree.path,
            target,
            self.fetch_first,
            stash,
        ))
    }

    fn show(&mut self, ctx: &egui::Context, cfg: &TwiglyConfig, busy: bool, now: f64) -> DialogOutcome {
        self.poll_branches();
        let mut outcome = DialogOutcome::None;
        let wt_label = self
            .worktree
            .branch
            .as_deref()
            .unwrap_or(&self.worktree.folder_label)
            .to_string();
        let repo_name = self.worktree.repo_name.clone();

        modal(ctx, "reset_dialog", |ui| {
            title(ui, &format!("Reset {wt_label} in {repo_name}"));
            subtitle(
                ui,
                "Runs git reset --hard on this worktree so it matches a local or remote branch.",
            );
            ui.add_space(12.0);

            field_label(ui, "Target branch or ref");
            let resp = ui.add(
                egui::TextEdit::singleline(&mut self.target)
                    .hint_text(
                        RichText::new("Type to filter, or paste e.g. origin/PAY-1234 or main")
                            .color(TEXT_FAINT),
                    )
                    .font(FontId::proportional(14.0))
                    .desired_width(f32::INFINITY)
                    .margin(Margin::symmetric(10, 7)),
            );
            if self.focus_pending {
                if resp.has_focus() {
                    self.focus_pending = false;
                } else {
                    resp.request_focus();
                }
            }
            ui.add_space(8.0);

            // Live-filtered branch picker (local & remote)
            inset(ui, |ui| {
                match &self.branches {
                    None => {
                        ui.horizontal(|ui| {
                            ui.add(egui::Spinner::new().size(12.0).color(TEXT_DIM));
                            ui.label(faint("Loading local and remote branches…"));
                        });
                    }
                    Some(all) => {
                        let raw_q = self.target.trim();
                        let norm_q = raw_q
                            .trim_start_matches("* ")
                            .trim_start_matches("+ ")
                            .trim()
                            .strip_prefix("remotes/")
                            .unwrap_or(raw_q.trim_start_matches("* ").trim_start_matches("+ ").trim())
                            .to_lowercase();
                        let current_branch = self.worktree.branch.as_deref();
                        let matches: Vec<&BranchRef> = all
                            .iter()
                            .filter(|b| b.is_remote || Some(b.name.as_str()) != current_branch)
                            .filter(|b| {
                                norm_q.is_empty() || b.name.to_lowercase().contains(&norm_q)
                            })
                            .collect();
                        if matches.is_empty() {
                            ui.label(faint("No matching local or remote branches found locally."));
                        } else {
                            let limit = 50usize;
                            let mut picked: Option<String> = None;
                            egui::ScrollArea::vertical()
                                .id_salt("reset_branches_scroll")
                                .max_height(140.0)
                                .auto_shrink([false, true])
                                .show(ui, |ui| {
                                    ui.spacing_mut().item_spacing.y = 2.0;
                                    for b in matches.iter().take(limit) {
                                        let is_exact = b.name.eq_ignore_ascii_case(&norm_q);
                                        let (rect, resp) = ui.allocate_exact_size(
                                            vec2(ui.available_width(), 24.0),
                                            Sense::click(),
                                        );
                                        let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                                        if is_exact || resp.hovered() {
                                            let fill = if is_exact {
                                                wash(ACCENT, 34)
                                            } else {
                                                HOVER
                                            };
                                            ui.painter().rect_filled(rect, CornerRadius::same(RADIUS_BADGE), fill);
                                        }
                                        let mut row_ui = ui.new_child(
                                            egui::UiBuilder::new()
                                                .max_rect(rect.shrink2(vec2(6.0, 0.0)))
                                                .layout(Layout::left_to_right(Align::Center)),
                                        );
                                        let badge = if b.is_remote { "remote" } else { "local" };
                                        let badge_color = if b.is_remote { INFO } else { TEXT_FAINT };
                                        row_ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(badge)
                                                        .size(SIZE_SMALL - 0.5)
                                                        .color(badge_color),
                                                )
                                                .selectable(false),
                                            );
                                            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                                let name_color = if is_exact { ACCENT } else { TEXT };
                                                ui.add(
                                                    egui::Label::new(
                                                        RichText::new(&b.name)
                                                            .monospace()
                                                            .size(SIZE_SMALL)
                                                            .color(name_color),
                                                    )
                                                    .truncate()
                                                    .selectable(false),
                                                );
                                            });
                                        });
                                        if resp.clicked() {
                                            picked = Some(b.name.clone());
                                        }
                                    }
                                    if matches.len() > limit {
                                        ui.add_space(4.0);
                                        ui.label(faint(format!(
                                            "Showing {limit} of {} branches — type to narrow",
                                            matches.len()
                                        )));
                                    }
                                });
                            if let Some(p) = picked {
                                self.target = p;
                            }
                        }
                    }
                }
            });
            ui.add_space(10.0);

            ui.horizontal(|ui| {
                ui.checkbox(
                    &mut self.fetch_first,
                    RichText::new("Fetch latest from remote first").color(TEXT),
                );
                ui.label(faint("when targeting a remote branch"));
            });

            if self.worktree.is_dirty() {
                ui.add_space(4.0);
                ui.checkbox(
                    &mut self.stash_first,
                    RichText::new("Stash uncommitted changes first").color(TEXT),
                );
                if self.stash_first {
                    indent(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(faint("Stash name"));
                            ui.add(
                                egui::TextEdit::singleline(&mut self.stash_msg)
                                    .desired_width(f32::INFINITY),
                            );
                        });
                    });
                }
            }
            ui.add_space(12.0);

            self.checks.update(self.build_args(cfg, true), now);
            checks_box(
                ui,
                &self.checks,
                "Choose or type a branch to check it",
                "Ready to reset --hard",
                "Can't reset yet",
            );
            failure_box(ui, &self.failure);

            let label = if busy { "Resetting…" } else { "Reset --hard" };
            let enabled = self.checks.passed() && !busy;
            match footer(ui, label, Tone::Danger, enabled) {
                Some(true) => {
                    if let Some(args) = self.build_args(cfg, false) {
                        let target = self.target.trim().to_string();
                        outcome = DialogOutcome::Run {
                            args,
                            running: format!("Resetting {wt_label} in {repo_name}"),
                            success: format!("Reset {wt_label} in {repo_name} to {target}"),
                        };
                    }
                }
                Some(false) => outcome = DialogOutcome::Close,
                None => {}
            }
        });
        outcome
    }
}

// ---------------------------------------------------------------------------
// Shared pieces
// ---------------------------------------------------------------------------

fn modal(ctx: &egui::Context, id: &str, add: impl FnOnce(&mut Ui)) {
    let width = (ctx.screen_rect().width() - 48.0).clamp(360.0, 520.0);
    let frame = egui::Frame::NONE
        .fill(POPUP_FILL)
        .stroke(Stroke::new(1.0, BORDER_HI))
        .corner_radius(CornerRadius::same(RADIUS_CARD))
        .inner_margin(Margin::same(22))
        .shadow(ctx.style().visuals.window_shadow);
    let max_h = (ctx.screen_rect().height() - 80.0).max(200.0);
    let shown = egui::Modal::new(Id::new(id))
        .backdrop_color(SCRIM)
        .frame(frame)
        .show(ctx, |ui| {
            ui.set_width(width);
            egui::ScrollArea::vertical()
                .id_salt((id, "scroll"))
                .max_height(max_h)
                .min_scrolled_height(max_h)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.set_width(width);
                    add(ui);
                });
        });
    // Specular top edge on the dialog frame, like the panel's.
    let r = shown.response.rect;
    theme::popup_edges(&ctx.layer_painter(shown.response.layer_id), r, RADIUS_CARD);
}

fn title(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).size(17.0).color(TEXT).strong());
}

fn subtitle(ui: &mut Ui, text: &str) {
    ui.add_space(2.0);
    ui.label(RichText::new(text).color(TEXT_DIM).size(SIZE_BODY));
}

fn field_label(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).color(TEXT_DIM).size(SIZE_SMALL).strong());
    ui.add_space(2.0);
}

fn indent(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.add_space(22.0);
        ui.vertical(add);
    });
}

fn inset(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    egui::Frame::NONE
        .fill(SURFACE_LO)
        .stroke(Stroke::new(1.0, BORDER))
        .corner_radius(CornerRadius::same(RADIUS_ROW))
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui);
        });
}

/// A clickable "▸ Options  summary" row. Returns true when clicked.
fn disclosure(ui: &mut Ui, open: bool, label: &str, summary: &str) -> bool {
    ui.horizontal(|ui| {
        let (r, _) = ui.allocate_exact_size(vec2(14.0, 18.0), Sense::hover());
        let icon = if open { Icon::ChevronDown } else { Icon::ChevronRight };
        paint_icon(ui.painter(), icon, r.center(), 11.0, TEXT_DIM);
        ui.label(RichText::new(label).color(TEXT_DIM).size(SIZE_SMALL).strong());
        ui.label(faint(summary));
    })
    .response
    .interact(Sense::click())
    .on_hover_cursor(egui::CursorIcon::PointingHand)
    .clicked()
}

fn checks_box(ui: &mut Ui, checks: &Checks, idle: &str, ok: &str, blocked: &str) {
    if checks.args.is_none() && idle.is_empty() {
        return;
    }
    inset(ui, |ui| {
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(vec2(16.0, 18.0), Sense::hover());
            let (text, color) = if checks.args.is_none() {
                paint_icon(ui.painter(), Icon::ChevronRight, r.center(), 11.0, TEXT_FAINT);
                (idle.to_string(), TEXT_FAINT)
            } else if let Some(res) = &checks.result {
                if res.exit == 0 {
                    paint_icon(ui.painter(), Icon::Check, r.center(), 13.0, ACCENT);
                    let w = res.warnings();
                    let t = if w > 0 {
                        format!("{ok}, with {w} {}", plural(w, "warning", "warnings"))
                    } else {
                        ok.to_string()
                    };
                    (t, ACCENT)
                } else {
                    paint_icon(ui.painter(), Icon::Cross, r.center(), 13.0, DANGER);
                    (blocked.to_string(), DANGER)
                }
            } else {
                egui::Spinner::new()
                    .size(12.0)
                    .color(TEXT_DIM)
                    .paint_at(ui, egui::Rect::from_center_size(r.center(), vec2(12.0, 12.0)));
                ("Checking…".to_string(), TEXT_DIM)
            };
            ui.label(RichText::new(text).color(color).size(SIZE_BODY));
        });

        let Some(shown) = &checks.shown else { return };
        let stale = checks.result.is_none();
        ui.add_space(4.0);
        egui::ScrollArea::vertical()
            .id_salt("checks_scroll")
            .max_height(170.0)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for (repo, level, messages) in group_checks(&shown.lines) {
                    check_row(ui, repo.as_deref(), level, &messages, stale);
                }
            });
    });
}

fn check_row(ui: &mut Ui, repo: Option<&str>, level: CheckLevel, messages: &[String], stale: bool) {
    let (icon, color) = match level {
        CheckLevel::Ok => (Icon::Check, ACCENT),
        CheckLevel::Warn => (Icon::Warn, WARN),
        CheckLevel::Block | CheckLevel::Error => (Icon::Cross, DANGER),
        CheckLevel::Info => (Icon::ChevronRight, TEXT_FAINT),
    };
    let fade = |c: Color32| if stale { c.gamma_multiply(0.45) } else { c };
    ui.horizontal_top(|ui| {
        let (r, _) = ui.allocate_exact_size(vec2(16.0, 17.0), Sense::hover());
        paint_icon(ui.painter(), icon, r.center(), 11.0, fade(color));
        if let Some(repo) = repo {
            ui.allocate_ui_with_layout(vec2(64.0, 17.0), Layout::left_to_right(Align::Min), |ui| {
                ui.set_min_width(64.0);
                ui.add(egui::Label::new(RichText::new(repo).color(fade(TEXT_DIM)).size(SIZE_SMALL)).truncate());
            });
        }
        let text_color = if level == CheckLevel::Info { TEXT_FAINT } else { TEXT };
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            for m in messages {
                ui.add(egui::Label::new(RichText::new(m).color(fade(text_color)).size(SIZE_SMALL)).wrap());
            }
        });
    });
}

fn failure_box(ui: &mut Ui, failure: &Option<Vec<CheckLine>>) {
    let Some(lines) = failure else { return };
    ui.add_space(8.0);
    egui::Frame::NONE
        .fill(wash(DANGER, 24))
        .stroke(Stroke::new(1.0, wash(DANGER, 90)))
        .corner_radius(CornerRadius::same(RADIUS_ROW))
        .inner_margin(Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("The last attempt failed").color(DANGER));
            if lines.is_empty() {
                ui.label(faint("See the activity log for details."));
            }
            for (repo, level, messages) in group_checks(lines) {
                check_row(ui, repo.as_deref(), level, &messages, false);
            }
        });
}

/// Cancel + primary button, right aligned. Returns Some(true) for primary,
/// Some(false) for cancel. Enter triggers the primary button when enabled.
fn footer(ui: &mut Ui, label: &str, tone: Tone, enabled: bool) -> Option<bool> {
    ui.add_space(16.0);
    let mut result = None;
    // The outer horizontal row bounds the height; a bare right-to-left layout
    // would centre itself in all remaining vertical space.
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui.add(Btn::new(label, tone).enabled(enabled).min_width(120.0)).clicked() {
                result = Some(true);
            }
            if ui.add(Btn::new("Cancel", Tone::Secondary)).clicked() {
                result = Some(false);
            }
        });
    });
    if result.is_none() && enabled && ui.input(|i| i.key_pressed(Key::Enter)) {
        result = Some(true);
    }
    result
}

fn join_names(names: &[&str]) -> String {
    match names {
        [] => String::new(),
        [one] => one.to_string(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}
