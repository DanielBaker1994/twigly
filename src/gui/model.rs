//! View-model helpers: groups per-repo worktrees into "tasks" (one ticket name
//! spanning several repos) and turns `twigly-wt.sh` output into readable checks.

use crate::discovery::{RepoSnapshot, SortOrder, WorktreeEntry};
use std::path::{Path, PathBuf};

/// One ticket/branch name and the worktrees that carry it across repos.
#[derive(Debug, Clone)]
pub struct TaskGroup {
    pub name: String,
    /// Worktrees for this task, in configured repo order.
    pub members: Vec<WorktreeEntry>,
    /// Configured (and readable) repos that have no worktree for this task.
    pub missing_repos: Vec<String>,
    /// Shared parent folder (e.g. `~/jira/PAY-1421`) when every member lives in it.
    pub folder: Option<PathBuf>,
    /// Latest activity: newest commit made on the task, or when its worktrees
    /// were created if nothing has been committed yet.
    pub last_commit_ts: i64,
}

impl TaskGroup {
    pub fn changed_files(&self) -> usize {
        self.members.iter().map(|m| m.changed_files()).sum()
    }

    pub fn commits_ahead(&self) -> usize {
        self.members.iter().filter_map(|m| m.ahead_count).sum()
    }

    pub fn has_changes(&self) -> bool {
        self.members.iter().any(|m| m.is_dirty())
    }

    pub fn roots(&self) -> Vec<PathBuf> {
        self.members.iter().map(|m| m.repo_root.clone()).collect()
    }

    pub fn matches(&self, query: &str) -> bool {
        if query.is_empty() {
            return true;
        }
        self.name.to_lowercase().contains(query)
            || self.members.iter().any(|m| {
                m.repo_name.to_lowercase().contains(query)
                    || m.last_commit_msg.to_lowercase().contains(query)
                    || m.path.to_string_lossy().to_lowercase().contains(query)
            })
    }
}

/// The name a worktree is grouped under: its branch, or (detached) its ticket folder.
pub fn task_key(w: &WorktreeEntry) -> String {
    if let Some(b) = &w.branch {
        return b.clone();
    }
    match w.folder_label.split_once('/') {
        Some((ticket, _)) => ticket.to_string(),
        None => w.folder_label.clone(),
    }
}

/// Groups the non-main worktrees of all repos by task name.
pub fn group_tasks(snapshots: &[RepoSnapshot]) -> Vec<TaskGroup> {
    let mut groups: Vec<TaskGroup> = Vec::new();
    for snap in snapshots {
        for wt in snap.worktrees.iter().filter(|w| !w.is_main) {
            let key = task_key(wt);
            match groups.iter_mut().find(|g| g.name == key) {
                Some(g) => g.members.push(wt.clone()),
                None => groups.push(TaskGroup {
                    name: key,
                    members: vec![wt.clone()],
                    missing_repos: Vec::new(),
                    folder: None,
                    last_commit_ts: 0,
                }),
            }
        }
    }

    let readable: Vec<&str> = snapshots
        .iter()
        .filter(|s| s.error.is_none())
        .map(|s| s.repo_name.as_str())
        .collect();

    for g in &mut groups {
        g.last_commit_ts = g
            .members
            .iter()
            .map(|m| {
                let commit = if m.ahead_count.unwrap_or(0) > 0 { m.last_commit_ts } else { 0 };
                commit.max(m.created_ts)
            })
            .max()
            .unwrap_or(0);
        g.missing_repos = readable
            .iter()
            .filter(|r| !g.members.iter().any(|m| m.repo_name == **r))
            .map(|r| r.to_string())
            .collect();
        let parents: Vec<Option<&Path>> = g.members.iter().map(|m| m.path.parent()).collect();
        if let Some(Some(first)) = parents.first() {
            if parents.iter().all(|p| *p == Some(*first)) {
                g.folder = Some(first.to_path_buf());
            }
        }
    }
    groups
}

pub fn sort_tasks(tasks: &mut [TaskGroup], order: SortOrder) {
    match order {
        SortOrder::LastCommitDesc => tasks.sort_by(|a, b| {
            b.last_commit_ts
                .cmp(&a.last_commit_ts)
                .then_with(|| a.name.cmp(&b.name))
        }),
        SortOrder::LastCommitAsc => tasks.sort_by(|a, b| {
            a.last_commit_ts
                .cmp(&b.last_commit_ts)
                .then_with(|| a.name.cmp(&b.name))
        }),
        SortOrder::NameAsc => {
            tasks.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        }
    }
}

/// Plain-language working-tree status, e.g. "1 staged · 2 modified · 3 new files".
pub fn status_phrase(w: &WorktreeEntry) -> Option<String> {
    let mut parts = Vec::new();
    if w.staged_count > 0 {
        parts.push(format!("{} staged", w.staged_count));
    }
    if w.unstaged_count > 0 {
        parts.push(format!("{} modified", w.unstaged_count));
    }
    if w.untracked_count > 0 {
        parts.push(format!(
            "{} new {}",
            w.untracked_count,
            plural(w.untracked_count, "file", "files")
        ));
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(" · "))
    }
}

/// "2 commits ahead of origin/main" / "no commits yet".
pub fn ahead_phrase(w: &WorktreeEntry) -> String {
    match w.ahead_count {
        Some(0) => "no new commits".to_string(),
        Some(n) => format!("{n} {} ahead", plural(n, "commit", "commits")),
        None => "base branch unknown".to_string(),
    }
}

pub fn plural<'a>(n: usize, one: &'a str, many: &'a str) -> &'a str {
    if n == 1 {
        one
    } else {
        many
    }
}

/// Replaces the home directory prefix with `~`.
pub fn pretty_path(p: &Path) -> String {
    let s = p.to_string_lossy().to_string();
    if let Some(home) = std::env::var_os("HOME") {
        let home = home.to_string_lossy().to_string();
        if !home.is_empty() && s.starts_with(&home) {
            return format!("~{}", &s[home.len()..]);
        }
    }
    s
}

// ---------------------------------------------------------------------------
// twigly-wt.sh output → checks
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckLevel {
    Ok,
    Info,
    Warn,
    Block,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckLine {
    pub level: CheckLevel,
    pub repo: Option<String>,
    pub message: String,
}

/// Parses `[ok]    [api] Ready -> /x (base: main)` style lines. Commands (`$ ...`)
/// and blank lines return `None`.
pub fn parse_check_line(text: &str) -> Option<CheckLine> {
    let t = text.trim();
    if t.is_empty() || t.starts_with('$') || t.starts_with("---") {
        return None;
    }
    let (level, rest) = [
        ("[ok]", CheckLevel::Ok),
        ("[info]", CheckLevel::Info),
        ("[warn]", CheckLevel::Warn),
        ("[block]", CheckLevel::Block),
        ("[err]", CheckLevel::Error),
    ]
    .iter()
    .find_map(|(tag, lvl)| t.strip_prefix(tag).map(|r| (*lvl, r.trim_start())))
    .unwrap_or((CheckLevel::Info, t));

    let (repo, message) = match rest.strip_prefix('[').and_then(|r| r.split_once(']')) {
        Some((repo, msg)) if !repo.contains(' ') => (Some(repo.to_string()), msg.trim()),
        _ => (None, rest),
    };
    Some(CheckLine {
        level,
        repo,
        message: tidy_message(message),
    })
}

/// Shortens paths inside a script message, turns `->` into an arrow and
/// rewrites `(staged:0, modified:1, untracked:2)` as plain words.
fn tidy_message(msg: &str) -> String {
    let mut out = msg.replace(" -> ", " → ").replace("Dirty worktree", "Uncommitted changes");
    if let (Some(start), Some(end)) = (out.find("(staged:"), out.find(')')) {
        if end > start {
            let inner = &out[start + 1..end];
            let num = |key: &str| -> usize {
                inner
                    .split(',')
                    .find_map(|kv| kv.trim().strip_prefix(key))
                    .and_then(|v| v.trim().parse().ok())
                    .unwrap_or(0)
            };
            let mut parts = Vec::new();
            let (st, md, ut) = (num("staged:"), num("modified:"), num("untracked:"));
            if st > 0 {
                parts.push(format!("{st} staged"));
            }
            if md > 0 {
                parts.push(format!("{md} modified"));
            }
            if ut > 0 {
                parts.push(format!("{ut} new {}", plural(ut, "file", "files")));
            }
            out = format!("{}({}){}", &out[..start], parts.join(", "), &out[end + 1..]);
        }
    }
    if let Some(home) = std::env::var_os("HOME") {
        let home = home.to_string_lossy().to_string();
        if !home.is_empty() {
            out = out.replace(&home, "~");
        }
    }
    out
}

/// Strips any of `bases` (absolute directory prefixes) from paths inside `msg`,
/// so "/Users/me/jira/PAY-1/api" reads as "PAY-1/api".
pub fn shorten_paths(msg: &str, bases: &[String]) -> String {
    let mut sorted: Vec<&String> = bases.iter().filter(|b| b.len() > 1).collect();
    sorted.sort_by_key(|b| std::cmp::Reverse(b.len()));
    let mut out = msg.to_string();
    for base in sorted {
        let prefix = format!("{}/", base.trim_end_matches('/'));
        out = out.replace(&prefix, "");
    }
    out
}

/// Directory prefixes worth hiding in messages: the given dirs, their
/// canonical forms (the script resolves symlinks like /tmp → /private/tmp)
/// and their `~` forms.
pub fn path_bases(dirs: &[PathBuf]) -> Vec<String> {
    let mut out = Vec::new();
    for d in dirs {
        out.push(d.to_string_lossy().to_string());
        out.push(pretty_path(d));
        if let Ok(c) = d.canonicalize() {
            out.push(c.to_string_lossy().to_string());
            out.push(pretty_path(&c));
        }
    }
    out.sort();
    out.dedup();
    out
}

/// Groups check lines by repo, keeping first-seen order. Lines without a repo
/// form their own group (keyed `None`).
pub fn group_checks(lines: &[CheckLine]) -> Vec<(Option<String>, CheckLevel, Vec<String>)> {
    let mut groups: Vec<(Option<String>, CheckLevel, Vec<String>)> = Vec::new();
    for l in lines {
        match groups.iter_mut().find(|g| g.0 == l.repo && l.repo.is_some()) {
            Some(g) => {
                g.1 = worst(g.1, l.level);
                g.2.push(l.message.clone());
            }
            None => groups.push((l.repo.clone(), l.level, vec![l.message.clone()])),
        }
    }
    // A repo with warnings/blockers doesn't also need its "Ready …" line.
    for g in &mut groups {
        if g.1 != CheckLevel::Ok && g.0.is_some() {
            let msgs: Vec<String> = lines
                .iter()
                .filter(|l| l.repo == g.0 && l.level != CheckLevel::Ok)
                .map(|l| l.message.clone())
                .collect();
            if !msgs.is_empty() {
                g.2 = msgs;
            }
        }
    }
    groups
}

fn worst(a: CheckLevel, b: CheckLevel) -> CheckLevel {
    let rank = |l: CheckLevel| match l {
        CheckLevel::Info => 0,
        CheckLevel::Ok => 1,
        CheckLevel::Warn => 2,
        CheckLevel::Block => 3,
        CheckLevel::Error => 4,
    };
    if rank(b) > rank(a) {
        b
    } else {
        a
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wt(repo: &str, branch: Option<&str>, path: &str, ts: i64) -> WorktreeEntry {
        WorktreeEntry {
            repo_name: repo.into(),
            repo_root: PathBuf::from(format!("/code/{repo}")),
            path: PathBuf::from(path),
            folder_label: crate::discovery::compute_folder_label(Path::new(path), repo),
            branch: branch.map(Into::into),
            head_sha: "abc1234".into(),
            is_main: false,
            is_detached: branch.is_none(),
            is_locked: false,
            is_prunable: false,
            last_commit_ts: ts,
            last_commit_msg: "msg".into(),
            staged_count: 0,
            unstaged_count: 0,
            untracked_count: 0,
            ahead_count: Some(0),
            base_ref: "origin/main".into(),
            created_ts: ts,
        }
    }

    fn snap(repo: &str, wts: Vec<WorktreeEntry>) -> RepoSnapshot {
        RepoSnapshot {
            repo_name: repo.into(),
            repo_root: PathBuf::from(format!("/code/{repo}")),
            error: None,
            worktrees: wts,
        }
    }

    #[test]
    fn groups_by_branch_across_repos_and_lists_missing() {
        let snaps = vec![
            snap(
                "api",
                vec![
                    wt("api", Some("PAY-1"), "/j/PAY-1/api", 10),
                    wt("api", Some("SEC-7"), "/j/SEC-7/api", 5),
                ],
            ),
            snap("web", vec![wt("web", Some("PAY-1"), "/j/PAY-1/web", 20)]),
            snap("infra", vec![]),
        ];
        let mut tasks = group_tasks(&snaps);
        sort_tasks(&mut tasks, SortOrder::LastCommitDesc);
        assert_eq!(tasks.len(), 2);
        assert_eq!(tasks[0].name, "PAY-1");
        assert_eq!(tasks[0].members.len(), 2);
        assert_eq!(tasks[0].last_commit_ts, 20);
        assert_eq!(tasks[0].missing_repos, vec!["infra".to_string()]);
        assert_eq!(tasks[0].folder.as_deref(), Some(Path::new("/j/PAY-1")));
        assert_eq!(tasks[1].missing_repos, vec!["web", "infra"]);
    }

    #[test]
    fn detached_worktree_groups_under_ticket_folder() {
        let snaps = vec![
            snap("api", vec![wt("api", None, "/j/PAY-1/api", 1)]),
            snap("web", vec![wt("web", Some("PAY-1"), "/j/PAY-1/web", 1)]),
        ];
        let tasks = group_tasks(&snaps);
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].members.len(), 2);
    }

    #[test]
    fn parses_script_lines() {
        let l = parse_check_line("[ok]    [api] Ready -> /x/PAY-1/api (base: main)").unwrap();
        assert_eq!(l.level, CheckLevel::Ok);
        assert_eq!(l.repo.as_deref(), Some("api"));
        assert_eq!(l.message, "Ready → /x/PAY-1/api (base: main)");

        let b = parse_check_line("[block] At least one repo root (--roots / -r) is required").unwrap();
        assert_eq!(b.level, CheckLevel::Block);
        assert_eq!(b.repo, None);

        let d = parse_check_line("[warn]  [api] Dirty worktree (staged:0, modified:2, untracked:1) — will stash").unwrap();
        assert_eq!(d.message, "Uncommitted changes (2 modified, 1 new file) — will stash");

        assert!(parse_check_line("$ git -C /x worktree add").is_none());
        assert!(parse_check_line("--- exited with code 0 ---").is_none());
        let plain = parse_check_line("Preparing worktree (new branch 'X')").unwrap();
        assert_eq!(plain.level, CheckLevel::Info);
    }

    #[test]
    fn shortens_paths_and_groups_checks() {
        let bases = vec!["/Users/me/jira".to_string(), "/private/tmp/x".to_string()];
        assert_eq!(
            shorten_paths("Target exists: /Users/me/jira/PAY-1/api", &bases),
            "Target exists: PAY-1/api"
        );
        let lines = vec![
            parse_check_line("[block] [api] Target directory already exists: /a").unwrap(),
            parse_check_line("[block] [api] Branch 'X' is already checked out at: /a").unwrap(),
            parse_check_line("[ok]    [web] Ready -> /b").unwrap(),
            parse_check_line("[info]  zoxide is not installed").unwrap(),
        ];
        let g = group_checks(&lines);
        assert_eq!(g.len(), 3);
        assert_eq!(g[0].0.as_deref(), Some("api"));
        assert_eq!(g[0].2.len(), 2);
        assert_eq!(g[1].1, CheckLevel::Ok);
        assert_eq!(g[2].0, None);
    }

    #[test]
    fn status_phrases_read_naturally() {
        let mut w = wt("api", Some("X"), "/j/X/api", 1);
        assert_eq!(status_phrase(&w), None);
        w.unstaged_count = 2;
        w.untracked_count = 1;
        assert_eq!(status_phrase(&w).unwrap(), "2 modified · 1 new file");
        w.ahead_count = Some(1);
        assert_eq!(ahead_phrase(&w), "1 commit ahead");
    }
}
