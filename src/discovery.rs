use crate::config::{RepoConfig, TwiglyConfig};
use chrono::{DateTime, Local, TimeZone, Utc};
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone)]
pub struct WorktreeEntry {
    pub repo_name: String,
    pub repo_root: PathBuf,
    pub path: PathBuf,
    pub folder_label: String,
    pub branch: Option<String>,
    pub head_sha: String,
    pub is_main: bool,
    pub is_detached: bool,
    pub is_locked: bool,
    pub is_prunable: bool,
    pub last_commit_ts: i64,
    pub last_commit_msg: String,
    pub staged_count: usize,
    pub unstaged_count: usize,
    pub untracked_count: usize,
}

impl WorktreeEntry {
    pub fn is_dirty(&self) -> bool {
        self.staged_count > 0 || self.unstaged_count > 0 || self.untracked_count > 0
    }

    pub fn display_name(&self) -> &str {
        self.branch.as_deref().unwrap_or(&self.folder_label)
    }

    pub fn relative_time(&self) -> String {
        if self.last_commit_ts <= 0 {
            return "unknown".to_string();
        }
        let now = Utc::now().timestamp();
        let diff = (now - self.last_commit_ts).max(0);
        if diff < 60 {
            format!("{diff}s ago")
        } else if diff < 3600 {
            format!("{}m ago", diff / 60)
        } else if diff < 86400 {
            format!("{}h ago", diff / 3600)
        } else if diff < 86400 * 30 {
            format!("{}d ago", diff / 86400)
        } else {
            let dt: Option<DateTime<Local>> = Local.timestamp_opt(self.last_commit_ts, 0).single();
            dt.map(|d| d.format("%Y-%m-%d").to_string())
                .unwrap_or_else(|| "old".to_string())
        }
    }
}

#[derive(Debug, Clone)]
pub struct RepoSnapshot {
    pub repo_name: String,
    pub repo_root: PathBuf,
    pub valid: bool,
    pub error: Option<String>,
    pub worktrees: Vec<WorktreeEntry>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortOrder {
    LastCommitDesc,
    LastCommitAsc,
    NameAsc,
}

impl SortOrder {
    pub fn label(self) -> &'static str {
        match self {
            SortOrder::LastCommitDesc => "Last Commit (Newest)",
            SortOrder::LastCommitAsc => "Last Commit (Oldest)",
            SortOrder::NameAsc => "Name (A-Z)",
        }
    }
}

/// Scans all configured repos in parallel using OS threads for fast refreshes.
pub fn scan_all_repos(config: &TwiglyConfig) -> Vec<RepoSnapshot> {
    std::thread::scope(|s| {
        let handles: Vec<_> = config
            .repos
            .iter()
            .map(|repo| s.spawn(move || scan_repo(repo)))
            .collect();

        handles
            .into_iter()
            .map(|h| {
                h.join().unwrap_or_else(|_| RepoSnapshot {
                    repo_name: "unknown".to_string(),
                    repo_root: PathBuf::new(),
                    valid: false,
                    error: Some("Scanner thread panicked".to_string()),
                    worktrees: Vec::new(),
                })
            })
            .collect()
    })
}

pub fn scan_repo(repo: &RepoConfig) -> RepoSnapshot {
    let root = repo.expanded_path();
    if !root.exists() {
        return RepoSnapshot {
            repo_name: repo.name.clone(),
            repo_root: root,
            valid: false,
            error: Some("Directory does not exist".to_string()),
            worktrees: Vec::new(),
        };
    }

    let output = Command::new("git")
        .args(["-C", &root.to_string_lossy(), "worktree", "list", "--porcelain"])
        .output();

    let output = match output {
        Ok(o) if o.status.success() => o,
        Ok(o) => {
            let err = String::from_utf8_lossy(&o.stderr).trim().to_string();
            return RepoSnapshot {
                repo_name: repo.name.clone(),
                repo_root: root,
                valid: false,
                error: Some(if err.is_empty() {
                    "Not a valid Git repository".to_string()
                } else {
                    err
                }),
                worktrees: Vec::new(),
            };
        }
        Err(e) => {
            return RepoSnapshot {
                repo_name: repo.name.clone(),
                repo_root: root,
                valid: false,
                error: Some(format!("Failed to invoke git: {e}")),
                worktrees: Vec::new(),
            };
        }
    };

    let stdout = String::from_utf8_lossy(&output.stdout);
    let raw_entries = parse_porcelain(&stdout);
    let canon_root = root.canonicalize().unwrap_or_else(|_| root.clone());

    let worktrees = raw_entries
        .into_iter()
        .enumerate()
        .map(|(idx, raw)| {
            let wt_path = PathBuf::from(&raw.path);
            let canon_wt = wt_path.canonicalize().unwrap_or_else(|_| wt_path.clone());
            let is_main = idx == 0 || canon_wt == canon_root;
            let (last_commit_ts, last_commit_msg) = read_last_commit(&wt_path);
            let (staged_count, unstaged_count, untracked_count) = read_status_counts(&wt_path);
            let folder_label = compute_folder_label(&wt_path, &repo.name);

            WorktreeEntry {
                repo_name: repo.name.clone(),
                repo_root: root.clone(),
                path: wt_path,
                folder_label,
                branch: raw.branch,
                head_sha: raw.head_sha,
                is_main,
                is_detached: raw.detached,
                is_locked: raw.locked,
                is_prunable: raw.prunable,
                last_commit_ts,
                last_commit_msg,
                staged_count,
                unstaged_count,
                untracked_count,
            }
        })
        .collect();

    RepoSnapshot {
        repo_name: repo.name.clone(),
        repo_root: root,
        valid: true,
        error: None,
        worktrees,
    }
}

pub fn sort_worktrees(entries: &mut [WorktreeEntry], order: SortOrder) {
    match order {
        SortOrder::LastCommitDesc => entries.sort_by(|a, b| {
            b.last_commit_ts
                .cmp(&a.last_commit_ts)
                .then_with(|| a.display_name().cmp(b.display_name()))
        }),
        SortOrder::LastCommitAsc => entries.sort_by(|a, b| {
            a.last_commit_ts
                .cmp(&b.last_commit_ts)
                .then_with(|| a.display_name().cmp(b.display_name()))
        }),
        SortOrder::NameAsc => entries.sort_by(|a, b| {
            a.display_name()
                .to_lowercase()
                .cmp(&b.display_name().to_lowercase())
        }),
    }
}

#[derive(Default)]
struct RawWorktree {
    path: String,
    head_sha: String,
    branch: Option<String>,
    detached: bool,
    locked: bool,
    prunable: bool,
}

fn parse_porcelain(input: &str) -> Vec<RawWorktree> {
    let mut results = Vec::new();
    let mut current: Option<RawWorktree> = None;

    for line in input.lines() {
        if line.trim().is_empty() {
            if let Some(item) = current.take() {
                if !item.path.is_empty() {
                    results.push(item);
                }
            }
            continue;
        }
        let item = current.get_or_insert_with(RawWorktree::default);
        if let Some(p) = line.strip_prefix("worktree ") {
            item.path = p.to_string();
        } else if let Some(h) = line.strip_prefix("HEAD ") {
            item.head_sha = h.chars().take(7).collect();
        } else if let Some(b) = line.strip_prefix("branch refs/heads/") {
            item.branch = Some(b.to_string());
        } else if line == "detached" {
            item.detached = true;
        } else if line.starts_with("locked") {
            item.locked = true;
        } else if line.starts_with("prunable") {
            item.prunable = true;
        }
    }

    if let Some(item) = current {
        if !item.path.is_empty() {
            results.push(item);
        }
    }

    results
}

fn compute_folder_label(wt_path: &Path, repo_name: &str) -> String {
    let base = wt_path
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    if base == repo_name {
        if let Some(parent) = wt_path.parent().and_then(|p| p.file_name()) {
            return format!("{}/{}", parent.to_string_lossy(), base);
        }
    }
    base
}

fn read_last_commit(wt_path: &Path) -> (i64, String) {
    if !wt_path.exists() {
        return (0, "(missing directory)".to_string());
    }
    let output = Command::new("git")
        .args([
            "-C",
            &wt_path.to_string_lossy(),
            "log",
            "-1",
            "--format=%ct%x00%s",
        ])
        .output();

    match output {
        Ok(o) if o.status.success() => {
            let text = String::from_utf8_lossy(&o.stdout);
            let trimmed = text.trim_end_matches(&['\n', '\r'][..]);
            if let Some((ts_str, msg)) = trimmed.split_once('\0') {
                let ts = ts_str.parse::<i64>().unwrap_or(0);
                return (ts, msg.to_string());
            }
            (0, "(no commits)".to_string())
        }
        _ => (0, "(no commits)".to_string()),
    }
}

fn read_status_counts(wt_path: &Path) -> (usize, usize, usize) {
    if !wt_path.exists() {
        return (0, 0, 0);
    }
    let output = Command::new("git")
        .args(["-C", &wt_path.to_string_lossy(), "status", "--porcelain=v1"])
        .output();

    let mut staged = 0;
    let mut unstaged = 0;
    let mut untracked = 0;

    if let Ok(o) = output {
        if o.status.success() {
            let stdout = String::from_utf8_lossy(&o.stdout);
            for line in stdout.lines() {
                if line.len() < 2 {
                    continue;
                }
                let bytes = line.as_bytes();
                if bytes[0] == b'?' && bytes[1] == b'?' {
                    untracked += 1;
                } else {
                    if bytes[0] != b' ' {
                        staged += 1;
                    }
                    if bytes[1] != b' ' {
                        unstaged += 1;
                    }
                }
            }
        }
    }

    (staged, unstaged, untracked)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn parses_worktree_porcelain_and_sorts_by_commit_time() {
        let dir = tempdir().unwrap();
        let repo_dir = dir.path().join("repo1");
        std::fs::create_dir_all(&repo_dir).unwrap();

        Command::new("git")
            .args(["init", "-b", "main", &repo_dir.to_string_lossy()])
            .output()
            .unwrap();
        Command::new("git")
            .args(["-C", &repo_dir.to_string_lossy(), "config", "user.email", "t@t.dev"])
            .output()
            .unwrap();
        Command::new("git")
            .args(["-C", &repo_dir.to_string_lossy(), "config", "user.name", "Test"])
            .output()
            .unwrap();

        std::fs::write(repo_dir.join("a.txt"), "one").unwrap();
        Command::new("git")
            .args(["-C", &repo_dir.to_string_lossy(), "add", "a.txt"])
            .output()
            .unwrap();
        Command::new("git")
            .args(["-C", &repo_dir.to_string_lossy(), "commit", "-m", "first commit"])
            .output()
            .unwrap();

        // Create a second worktree with a staged change
        let wt_dir = dir.path().join("WORK-99").join("repo1");
        std::fs::create_dir_all(wt_dir.parent().unwrap()).unwrap();
        Command::new("git")
            .args([
                "-C",
                &repo_dir.to_string_lossy(),
                "worktree",
                "add",
                "-b",
                "WORK-99",
                &wt_dir.to_string_lossy(),
            ])
            .output()
            .unwrap();
        std::fs::write(wt_dir.join("staged.txt"), "hello").unwrap();
        Command::new("git")
            .args(["-C", &wt_dir.to_string_lossy(), "add", "staged.txt"])
            .output()
            .unwrap();

        let repo_cfg = RepoConfig {
            name: "repo1".to_string(),
            path: repo_dir.to_string_lossy().to_string(),
            default_branch: Some("main".to_string()),
            remote: Some("origin".to_string()),
            copy_files: vec![],
        };

        let snap = scan_repo(&repo_cfg);
        assert!(snap.valid);
        assert_eq!(snap.worktrees.len(), 2);

        let wt = snap
            .worktrees
            .iter()
            .find(|w| w.branch.as_deref() == Some("WORK-99"))
            .unwrap();
        assert!(!wt.is_main);
        assert_eq!(wt.staged_count, 1);
        assert_eq!(wt.last_commit_msg, "first commit");
        assert_eq!(wt.folder_label, "WORK-99/repo1");
    }
}
