use crate::config::{expand_path, RepoConfig, TwiglyConfig};
use chrono::{DateTime, Local, TimeZone, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::UNIX_EPOCH;

/// Worktrees older than this (with no HEAD, index, or directory mtime changes
/// and clean on last scan) skip `git status` during incremental refreshes.
const OLD_WORKTREE_SECS: i64 = 86_400;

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
    /// Commits on this worktree's HEAD that are not on the repo's base branch
    /// (`<remote>/<default_branch>`, falling back to the local branch). `None`
    /// when the base ref can't be resolved.
    pub ahead_count: Option<usize>,
    /// Human name of the base ref used for `ahead_count` (e.g. `origin/main`).
    pub base_ref: String,
    /// When the worktree was created (mtime of its `.git` link file), unix secs.
    pub created_ts: i64,
}

impl WorktreeEntry {
    pub fn is_dirty(&self) -> bool {
        self.staged_count > 0 || self.unstaged_count > 0 || self.untracked_count > 0
    }

    pub fn relative_time(&self) -> String {
        relative_time(self.last_commit_ts)
    }

    pub fn changed_files(&self) -> usize {
        self.staged_count + self.unstaged_count + self.untracked_count
    }
}

/// Formats a unix timestamp as a short, human relative time ("5 min ago").
pub fn relative_time(ts: i64) -> String {
    if ts <= 0 {
        return "no commits".to_string();
    }
    let now = Utc::now().timestamp();
    let diff = (now - ts).max(0);
    if diff < 60 {
        "just now".to_string()
    } else if diff < 3600 {
        format!("{} min ago", diff / 60)
    } else if diff < 86400 {
        format!("{} h ago", diff / 3600)
    } else if diff < 86400 * 2 {
        "yesterday".to_string()
    } else if diff < 86400 * 30 {
        format!("{} days ago", diff / 86400)
    } else {
        let dt: Option<DateTime<Local>> = Local.timestamp_opt(ts, 0).single();
        dt.map(|d| d.format("%-d %b %Y").to_string())
            .unwrap_or_else(|| "long ago".to_string())
    }
}

#[derive(Debug, Clone)]
pub struct RepoSnapshot {
    pub repo_name: String,
    pub repo_root: PathBuf,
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
            SortOrder::LastCommitDesc => "Recent first",
            SortOrder::LastCommitAsc => "Oldest first",
            SortOrder::NameAsc => "Name A–Z",
        }
    }
}

/// Controls how aggressively a scan re-checks working trees.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanMode {
    /// Fast refresh: always runs `git worktree list` and updates changed commits,
    /// but skips `git status` on old, clean, untouched worktrees whose HEAD,
    /// git index mtime, and top-level directory mtime have not changed.
    Incremental,
    /// Full refresh (explicit Refresh / ⌘R): re-runs `git status` on all
    /// worktrees (still parallel and lock-free, and still reuses immutable
    /// commit/ahead metadata when SHAs match).
    Full,
}

/// In-memory + on-disk cache of worktree scan metadata to avoid redundant
/// `git log`, `git rev-list`, and `git status` calls across refreshes and launches.
#[derive(Debug, Clone, Default)]
pub struct ScanCache {
    pub entries: HashMap<PathBuf, CachedWorktree>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CachedWorktree {
    pub full_head_sha: String,
    pub base_sha: String,
    pub last_commit_ts: i64,
    pub last_commit_msg: String,
    pub ahead_count: Option<usize>,
    pub staged_count: usize,
    pub unstaged_count: usize,
    pub untracked_count: usize,
    pub index_mtime: Option<(i64, u32)>,
    pub dir_mtime: Option<(i64, u32)>,
}

#[derive(Serialize, Deserialize)]
struct DiskCache {
    entries: Vec<(PathBuf, CachedWorktree)>,
}

impl ScanCache {
    fn cache_path() -> PathBuf {
        expand_path("~/Library/Caches/twigly/scan_cache.toml")
    }

    pub fn load() -> Self {
        let path = Self::cache_path();
        let Ok(raw) = std::fs::read_to_string(&path) else {
            return Self::default();
        };
        let Ok(disk) = toml::from_str::<DiskCache>(&raw) else {
            return Self::default();
        };
        Self {
            entries: disk.entries.into_iter().collect(),
        }
    }

    pub fn save(&self) {
        let path = Self::cache_path();
        if let Some(parent) = path.parent() {
            if std::fs::create_dir_all(parent).is_err() {
                return;
            }
        }
        let disk = DiskCache {
            entries: self
                .entries
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
        };
        let Ok(raw) = toml::to_string(&disk) else {
            return;
        };
        let tmp = path.with_extension("toml.tmp");
        if std::fs::write(&tmp, raw).is_ok() {
            let _ = std::fs::rename(&tmp, &path);
        }
    }
}

impl CachedWorktree {
    fn is_clean(&self) -> bool {
        self.staged_count == 0 && self.unstaged_count == 0 && self.untracked_count == 0
    }
}

/// Builds a read-only `git` command with `GIT_OPTIONAL_LOCKS=0` so scanning
/// never acquires `.git/index.lock` or rewrites/re-indexes `.git/index`.
fn git_cmd(dir: &Path) -> Command {
    let mut cmd = Command::new("git");
    cmd.env("GIT_OPTIONAL_LOCKS", "0").arg("-C").arg(dir);
    cmd
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchRef {
    pub name: String,
    pub is_remote: bool,
}

/// Lists all local (`refs/heads/*`) and remote (`refs/remotes/*`, excluding `*/HEAD`)
/// branches in `repo_root`, most recently committed first.
pub fn list_branches(repo_root: &Path) -> Vec<BranchRef> {
    let mut cmd = git_cmd(repo_root);
    cmd.args([
        "for-each-ref",
        "--sort=-committerdate",
        "--format=%(refname)",
        "refs/heads",
        "refs/remotes",
    ]);
    let Ok(out) = cmd.output() else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut branches = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if let Some(name) = line.strip_prefix("refs/heads/") {
            if !name.is_empty() {
                branches.push(BranchRef {
                    name: name.to_string(),
                    is_remote: false,
                });
            }
        } else if let Some(name) = line.strip_prefix("refs/remotes/") {
            if !name.is_empty() && !name.ends_with("/HEAD") {
                branches.push(BranchRef {
                    name: name.to_string(),
                    is_remote: true,
                });
            }
        }
    }
    branches
}

/// Two-phase parallel scan across all configured repos:
///
/// 1. **Phase 1 (fast, parallel per repo):** runs `git worktree list --porcelain`,
///    resolves base refs in one `for-each-ref` call, and batch-fetches commit
///    subjects/timestamps in one `git log --no-walk` call per repo. Calls
///    `on_partial` with the initial snapshots so the UI can paint immediately.
/// 2. **Phase 2 (parallel across worktrees, bounded worker pool):** runs
///    `git status --porcelain=v1 --no-renames` and (when `head_sha != base_sha`)
///    `git rev-list --count` only for worktrees that need updating.
pub fn scan_all_repos_cached<F>(
    config: &TwiglyConfig,
    prev_cache: &ScanCache,
    mode: ScanMode,
    mut on_partial: F,
) -> (Vec<RepoSnapshot>, ScanCache)
where
    F: FnMut(Vec<RepoSnapshot>),
{
    let now = Utc::now().timestamp();

    // Phase 1: fast repo discovery in parallel (1 thread per repo).
    let phase1: Vec<Phase1Repo> = std::thread::scope(|s| {
        let handles: Vec<_> = config
            .repos
            .iter()
            .map(|repo| s.spawn(move || scan_repo_phase1(repo, config, prev_cache, mode, now)))
            .collect();

        handles
            .into_iter()
            .map(|h| {
                h.join().unwrap_or_else(|_| Phase1Repo {
                    snapshot: RepoSnapshot {
                        repo_name: "unknown".to_string(),
                        repo_root: PathBuf::new(),
                        error: Some("Scanner thread panicked".to_string()),
                        worktrees: Vec::new(),
                    },
                    meta: Vec::new(),
                    jobs: Vec::new(),
                })
            })
            .collect()
    });

    let mut snapshots: Vec<RepoSnapshot> = Vec::with_capacity(phase1.len());
    let mut all_meta: Vec<Vec<WorktreeMeta>> = Vec::with_capacity(phase1.len());
    let mut jobs: Vec<WorktreeJob> = Vec::new();

    for (repo_idx, p1) in phase1.into_iter().enumerate() {
        snapshots.push(p1.snapshot);
        all_meta.push(p1.meta);
        for mut job in p1.jobs {
            job.repo_idx = repo_idx;
            jobs.push(job);
        }
    }

    // Prioritize most recently active worktrees first.
    jobs.sort_by(|a, b| b.activity_ts.cmp(&a.activity_ts));

    // Deliver the fast Phase 1 snapshot if there is still Phase 2 work to do.
    if !jobs.is_empty() {
        on_partial(snapshots.clone());
    }

    // Phase 2: run status & ahead_count across a bounded worker pool.
    let results: Vec<Option<JobResult>> = if jobs.is_empty() {
        Vec::new()
    } else {
        let num_workers = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4)
            .clamp(2, 8)
            .min(jobs.len());
        let next_idx = AtomicUsize::new(0);
        let out: Mutex<Vec<Option<JobResult>>> = Mutex::new(vec![None; jobs.len()]);

        std::thread::scope(|s| {
            for _ in 0..num_workers {
                let next_idx = &next_idx;
                let jobs = &jobs;
                let out = &out;
                s.spawn(move || loop {
                    let idx = next_idx.fetch_add(1, Ordering::Relaxed);
                    if idx >= jobs.len() {
                        break;
                    }
                    let job = &jobs[idx];
                    let status = if job.need_status {
                        Some(read_status_counts(&job.wt_path))
                    } else {
                        None
                    };
                    let ahead = if job.need_ahead {
                        job.base_sha
                            .as_deref()
                            .map(|base| read_ahead_count(&job.wt_path, base))
                    } else {
                        None
                    };
                    let mut guard = out.lock().unwrap();
                    guard[idx] = Some(JobResult { status, ahead });
                });
            }
        });

        out.into_inner().unwrap()
    };

    // Merge Phase 2 results back into snapshots.
    for (job, res) in jobs.into_iter().zip(results.into_iter()) {
        if let Some(res) = res {
            let wt = &mut snapshots[job.repo_idx].worktrees[job.wt_idx];
            if let Some((st, un, ut)) = res.status {
                wt.staged_count = st;
                wt.unstaged_count = un;
                wt.untracked_count = ut;
            }
            if let Some(ahead) = res.ahead {
                wt.ahead_count = ahead;
            }
        }
    }

    // Build updated cache from the completed snapshots.
    let mut new_cache = ScanCache::default();
    for (snap, metas) in snapshots.iter().zip(all_meta.into_iter()) {
        for (wt, meta) in snap.worktrees.iter().zip(metas.into_iter()) {
            new_cache.entries.insert(
                wt.path.clone(),
                CachedWorktree {
                    full_head_sha: meta.full_head_sha,
                    base_sha: meta.base_sha,
                    last_commit_ts: wt.last_commit_ts,
                    last_commit_msg: wt.last_commit_msg.clone(),
                    ahead_count: wt.ahead_count,
                    staged_count: wt.staged_count,
                    unstaged_count: wt.unstaged_count,
                    untracked_count: wt.untracked_count,
                    index_mtime: meta.index_mtime,
                    dir_mtime: meta.dir_mtime,
                },
            );
        }
    }

    (snapshots, new_cache)
}

/// Refreshes a specific set of worktrees (e.g. a single task card's members)
/// in parallel, without touching any other worktrees or repos.
pub fn refresh_worktrees(
    entries: &[WorktreeEntry],
    config: &TwiglyConfig,
) -> Vec<(WorktreeEntry, CachedWorktree)> {
    // Resolve base ref once per distinct repo_root represented in `entries`.
    let mut base_by_root: HashMap<PathBuf, Option<(String, String)>> = HashMap::new();
    for entry in entries {
        if base_by_root.contains_key(&entry.repo_root) {
            continue;
        }
        let repo_cfg = config
            .repos
            .iter()
            .find(|r| r.name == entry.repo_name || r.expanded_path() == entry.repo_root);
        let remote = repo_cfg
            .map(|r| r.effective_remote(config))
            .unwrap_or(config.default_remote.as_str());
        let configured = repo_cfg
            .and_then(|r| r.effective_branch(config))
            .or(config.default_branch.as_deref());
        base_by_root.insert(
            entry.repo_root.clone(),
            resolve_base_ref_with_sha(&entry.repo_root, remote, configured),
        );
    }

    std::thread::scope(|s| {
        let handles: Vec<_> = entries
            .iter()
            .map(|entry| {
                let base_info = base_by_root.get(&entry.repo_root).cloned().flatten();
                s.spawn(move || refresh_single_worktree(entry, base_info.as_ref()))
            })
            .collect();

        handles
            .into_iter()
            .zip(entries.iter())
            .map(|(h, orig)| {
                h.join().unwrap_or_else(|_| {
                    let cached = CachedWorktree {
                        full_head_sha: String::new(),
                        base_sha: String::new(),
                        last_commit_ts: orig.last_commit_ts,
                        last_commit_msg: orig.last_commit_msg.clone(),
                        ahead_count: orig.ahead_count,
                        staged_count: orig.staged_count,
                        unstaged_count: orig.unstaged_count,
                        untracked_count: orig.untracked_count,
                        index_mtime: None,
                        dir_mtime: None,
                    };
                    (orig.clone(), cached)
                })
            })
            .collect()
    })
}

fn refresh_single_worktree(
    orig: &WorktreeEntry,
    base_info: Option<&(String, String)>,
) -> (WorktreeEntry, CachedWorktree) {
    let mut updated = orig.clone();

    if !orig.path.exists() {
        updated.is_prunable = true;
        updated.staged_count = 0;
        updated.unstaged_count = 0;
        updated.untracked_count = 0;
        updated.ahead_count = None;
        updated.last_commit_ts = 0;
        updated.last_commit_msg = "(missing directory)".to_string();
        let cached = CachedWorktree {
            full_head_sha: String::new(),
            base_sha: String::new(),
            last_commit_ts: 0,
            last_commit_msg: updated.last_commit_msg.clone(),
            ahead_count: None,
            staged_count: 0,
            unstaged_count: 0,
            untracked_count: 0,
            index_mtime: None,
            dir_mtime: None,
        };
        return (updated, cached);
    }

    updated.is_prunable = false;

    // 1. HEAD sha + last commit ts & msg in one call.
    let (full_head_sha, last_commit_ts, last_commit_msg) = read_head_and_last_commit(&orig.path);
    if !full_head_sha.is_empty() {
        updated.head_sha = full_head_sha.chars().take(7).collect();
    }
    updated.last_commit_ts = last_commit_ts;
    updated.last_commit_msg = last_commit_msg;

    // 2. Branch name (or detached).
    match read_current_branch(&orig.path) {
        Some(b) => {
            updated.branch = Some(b);
            updated.is_detached = false;
        }
        None => {
            updated.branch = None;
            updated.is_detached = true;
        }
    }

    // 3. Working-tree status (lock-free).
    let (staged, unstaged, untracked) = read_status_counts(&orig.path);
    updated.staged_count = staged;
    updated.unstaged_count = unstaged;
    updated.untracked_count = untracked;

    // 4. Ahead count (skipping git rev-list if HEAD == base_sha).
    let (ahead_count, base_ref, base_sha) = match (base_info, updated.is_main) {
        (Some((bref, bsha)), false) => {
            let count = if !full_head_sha.is_empty() && full_head_sha == *bsha {
                Some(0)
            } else {
                read_ahead_count(&orig.path, bsha)
            };
            (count, bref.clone(), bsha.clone())
        }
        _ => (None, String::new(), String::new()),
    };
    updated.ahead_count = ahead_count;
    updated.base_ref = base_ref.clone();
    updated.created_ts = read_created_ts(&orig.path);

    let index_mtime = read_git_index_mtime(&orig.path);
    let dir_mtime = read_path_mtime(&orig.path);

    let cached = CachedWorktree {
        full_head_sha,
        base_sha,
        last_commit_ts: updated.last_commit_ts,
        last_commit_msg: updated.last_commit_msg.clone(),
        ahead_count: updated.ahead_count,
        staged_count: updated.staged_count,
        unstaged_count: updated.unstaged_count,
        untracked_count: updated.untracked_count,
        index_mtime,
        dir_mtime,
    };
    (updated, cached)
}

struct Phase1Repo {
    snapshot: RepoSnapshot,
    meta: Vec<WorktreeMeta>,
    jobs: Vec<WorktreeJob>,
}

struct WorktreeMeta {
    full_head_sha: String,
    base_sha: String,
    index_mtime: Option<(i64, u32)>,
    dir_mtime: Option<(i64, u32)>,
}

struct WorktreeJob {
    repo_idx: usize,
    wt_idx: usize,
    wt_path: PathBuf,
    base_sha: Option<String>,
    need_status: bool,
    need_ahead: bool,
    activity_ts: i64,
}

#[derive(Clone)]
struct JobResult {
    status: Option<(usize, usize, usize)>,
    ahead: Option<Option<usize>>,
}

fn scan_repo_phase1(
    repo: &RepoConfig,
    global: &TwiglyConfig,
    prev_cache: &ScanCache,
    mode: ScanMode,
    now: i64,
) -> Phase1Repo {
    let root = repo.expanded_path();
    if !root.exists() {
        return Phase1Repo {
            snapshot: RepoSnapshot {
                repo_name: repo.name.clone(),
                repo_root: root,
                error: Some("Directory does not exist".to_string()),
                worktrees: Vec::new(),
            },
            meta: Vec::new(),
            jobs: Vec::new(),
        };
    }

    let remote = repo.effective_remote(global);
    let configured = repo.effective_branch(global);
    let base_info = resolve_base_ref_with_sha(&root, remote, configured);

    let output = git_cmd(&root)
        .args(["worktree", "list", "--porcelain"])
        .output();

    let output = match output {
        Ok(o) if o.status.success() => o,
        Ok(o) => {
            let err = String::from_utf8_lossy(&o.stderr).trim().to_string();
            return Phase1Repo {
                snapshot: RepoSnapshot {
                    repo_name: repo.name.clone(),
                    repo_root: root,
                    error: Some(if err.is_empty() {
                        "Not a valid Git repository".to_string()
                    } else {
                        err
                    }),
                    worktrees: Vec::new(),
                },
                meta: Vec::new(),
                jobs: Vec::new(),
            };
        }
        Err(e) => {
            return Phase1Repo {
                snapshot: RepoSnapshot {
                    repo_name: repo.name.clone(),
                    repo_root: root,
                    error: Some(format!("Failed to invoke git: {e}")),
                    worktrees: Vec::new(),
                },
                meta: Vec::new(),
                jobs: Vec::new(),
            };
        }
    };

    let stdout = String::from_utf8_lossy(&output.stdout);
    let raw_entries = parse_porcelain(&stdout);
    let canon_root = root.canonicalize().unwrap_or_else(|_| root.clone());

    // Collect unique HEAD SHAs that are not already in cache so we can fetch
    // their commit timestamp & subject in ONE `git log --no-walk` call.
    let mut uncached_shas: Vec<String> = Vec::new();
    let mut seen_shas: HashSet<String> = HashSet::new();
    for raw in &raw_entries {
        if raw.full_head_sha.is_empty() || raw.full_head_sha.bytes().all(|b| b == b'0') {
            continue;
        }
        let wt_path = PathBuf::from(&raw.path);
        if !wt_path.exists() {
            continue;
        }
        let hit = prev_cache
            .entries
            .get(&wt_path)
            .is_some_and(|c| c.full_head_sha == raw.full_head_sha && c.last_commit_ts > 0);
        if !hit && seen_shas.insert(raw.full_head_sha.clone()) {
            uncached_shas.push(raw.full_head_sha.clone());
        }
    }
    let commit_map = batch_read_commits(&root, &uncached_shas);

    let mut worktrees = Vec::with_capacity(raw_entries.len());
    let mut meta = Vec::with_capacity(raw_entries.len());
    let mut jobs = Vec::new();

    for (idx, raw) in raw_entries.into_iter().enumerate() {
        let wt_path = PathBuf::from(&raw.path);
        let exists = wt_path.exists();
        let canon_wt = if exists {
            wt_path.canonicalize().unwrap_or_else(|_| wt_path.clone())
        } else {
            wt_path.clone()
        };
        let is_main = idx == 0 || canon_wt == canon_root;
        let folder_label = compute_folder_label(&wt_path, &repo.name);
        let created_ts = if exists { read_created_ts(&wt_path) } else { 0 };
        let index_mtime = if exists { read_git_index_mtime(&wt_path) } else { None };
        let dir_mtime = if exists { read_path_mtime(&wt_path) } else { None };
        let cached = prev_cache.entries.get(&wt_path);

        // Commit timestamp & subject: from cache (if SHA matches), else from batch lookup.
        let (last_commit_ts, last_commit_msg) = if !exists {
            (0, "(missing directory)".to_string())
        } else if let Some(c) = cached.filter(|c| c.full_head_sha == raw.full_head_sha && c.last_commit_ts > 0) {
            (c.last_commit_ts, c.last_commit_msg.clone())
        } else if let Some((ts, msg)) = commit_map.get(&raw.full_head_sha) {
            (*ts, msg.clone())
        } else {
            (0, "(no commits)".to_string())
        };

        // Ahead count: shortcut if HEAD == base_sha, reuse cache if (HEAD, base_sha) match,
        // otherwise schedule for Phase 2.
        let (ahead_count, base_ref, base_sha, need_ahead) = match (&base_info, is_main, exists) {
            (Some((bref, bsha)), false, true) => {
                if !raw.full_head_sha.is_empty() && raw.full_head_sha == *bsha {
                    (Some(0), bref.clone(), bsha.clone(), false)
                } else if let Some(c) =
                    cached.filter(|c| c.full_head_sha == raw.full_head_sha && c.base_sha == *bsha)
                {
                    (c.ahead_count, bref.clone(), bsha.clone(), false)
                } else {
                    (None, bref.clone(), bsha.clone(), true)
                }
            }
            _ => (None, String::new(), String::new(), false),
        };

        // Status counts: reuse cached values initially, and decide whether Phase 2
        // needs to run `git status`.
        let (staged_count, unstaged_count, untracked_count) = match (exists, cached) {
            (true, Some(c)) => (c.staged_count, c.unstaged_count, c.untracked_count),
            _ => (0, 0, 0),
        };

        let activity_ts = last_commit_ts.max(created_ts);
        let need_status = if !exists || raw.prunable {
            false
        } else {
            match mode {
                ScanMode::Full => true,
                ScanMode::Incremental => match cached {
                    None => true,
                    Some(c) => {
                        let head_changed = c.full_head_sha != raw.full_head_sha;
                        let index_changed =
                            index_mtime.is_none() || c.index_mtime != index_mtime;
                        let dir_changed = dir_mtime.is_none() || c.dir_mtime != dir_mtime;
                        let was_dirty = !c.is_clean();
                        let is_recent = now - activity_ts <= OLD_WORKTREE_SECS;
                        head_changed || index_changed || dir_changed || was_dirty || is_recent
                    }
                },
            }
        };

        if need_status || need_ahead {
            jobs.push(WorktreeJob {
                repo_idx: 0,
                wt_idx: idx,
                wt_path: wt_path.clone(),
                base_sha: if base_sha.is_empty() {
                    None
                } else {
                    Some(base_sha.clone())
                },
                need_status,
                need_ahead,
                activity_ts,
            });
        }

        meta.push(WorktreeMeta {
            full_head_sha: raw.full_head_sha,
            base_sha,
            index_mtime,
            dir_mtime,
        });

        worktrees.push(WorktreeEntry {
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
            ahead_count,
            base_ref,
            created_ts,
        });
    }

    Phase1Repo {
        snapshot: RepoSnapshot {
            repo_name: repo.name.clone(),
            repo_root: root,
            error: None,
            worktrees,
        },
        meta,
        jobs,
    }
}

#[cfg(test)]
pub fn scan_repo(repo: &RepoConfig, global: &TwiglyConfig) -> RepoSnapshot {
    let mut cfg = global.clone();
    cfg.repos = vec![repo.clone()];
    let (mut snaps, _) = scan_all_repos_cached(&cfg, &ScanCache::default(), ScanMode::Full, |_| {});
    snaps.pop().unwrap_or_else(|| RepoSnapshot {
        repo_name: repo.name.clone(),
        repo_root: repo.expanded_path(),
        error: Some("Scan returned no snapshot".to_string()),
        worktrees: Vec::new(),
    })
}

#[derive(Default)]
struct RawWorktree {
    path: String,
    head_sha: String,
    full_head_sha: String,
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
            let trimmed = h.trim();
            item.full_head_sha = trimmed.to_string();
            item.head_sha = trimmed.chars().take(7).collect();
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

pub(crate) fn compute_folder_label(wt_path: &Path, repo_name: &str) -> String {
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

/// Fetches `(timestamp, subject)` for many commit SHAs in a single `git log`
/// call (chunked to stay well under OS arg limits).
fn batch_read_commits(repo_root: &Path, shas: &[String]) -> HashMap<String, (i64, String)> {
    let mut map = HashMap::new();
    if shas.is_empty() {
        return map;
    }
    for chunk in shas.chunks(100) {
        let mut cmd = git_cmd(repo_root);
        cmd.args(["log", "--no-walk", "--format=%H%x00%ct%x00%s"]);
        for sha in chunk {
            cmd.arg(sha);
        }
        if let Ok(o) = cmd.output() {
            if o.status.success() {
                let text = String::from_utf8_lossy(&o.stdout);
                for line in text.lines() {
                    let mut parts = line.splitn(3, '\0');
                    if let (Some(sha), Some(ts_str), Some(msg)) =
                        (parts.next(), parts.next(), parts.next())
                    {
                        let ts = ts_str.parse::<i64>().unwrap_or(0);
                        map.insert(sha.to_string(), (ts, msg.to_string()));
                    }
                }
            }
        }
    }
    map
}

fn read_head_and_last_commit(wt_path: &Path) -> (String, i64, String) {
    let output = git_cmd(wt_path)
        .args(["log", "-1", "--format=%H%x00%ct%x00%s"])
        .output();

    match output {
        Ok(o) if o.status.success() => {
            let text = String::from_utf8_lossy(&o.stdout);
            let trimmed = text.trim_end_matches(&['\n', '\r'][..]);
            let mut parts = trimmed.splitn(3, '\0');
            if let (Some(sha), Some(ts_str), Some(msg)) = (parts.next(), parts.next(), parts.next())
            {
                let ts = ts_str.parse::<i64>().unwrap_or(0);
                return (sha.to_string(), ts, msg.to_string());
            }
            (String::new(), 0, "(no commits)".to_string())
        }
        _ => (String::new(), 0, "(no commits)".to_string()),
    }
}

fn read_current_branch(wt_path: &Path) -> Option<String> {
    let output = git_cmd(wt_path)
        .args(["symbolic-ref", "--short", "-q", "HEAD"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let name = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if name.is_empty() {
        None
    } else {
        Some(name)
    }
}

fn read_created_ts(wt_path: &Path) -> i64 {
    std::fs::symlink_metadata(wt_path.join(".git"))
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn read_path_mtime(path: &Path) -> Option<(i64, u32)> {
    let t = std::fs::metadata(path).and_then(|m| m.modified()).ok()?;
    let d = t.duration_since(UNIX_EPOCH).ok()?;
    Some((d.as_secs() as i64, d.subsec_nanos()))
}

/// Returns the mtime of the worktree's git index file without spawning `git`.
fn read_git_index_mtime(wt_path: &Path) -> Option<(i64, u32)> {
    let dot_git = wt_path.join(".git");
    let meta = std::fs::symlink_metadata(&dot_git).ok()?;
    let git_dir = if meta.is_dir() {
        dot_git
    } else {
        let content = std::fs::read_to_string(&dot_git).ok()?;
        let raw = content.trim().strip_prefix("gitdir:")?.trim();
        let p = PathBuf::from(raw);
        if p.is_absolute() {
            p
        } else {
            wt_path.join(p)
        }
    };
    read_path_mtime(&git_dir.join("index"))
}

/// Picks the base ref to compare worktrees against, tolerating main/master
/// differences: the configured branch (remote, then local) if it exists, then
/// `<remote>/HEAD`, then main and master (remote, then local).
#[cfg(test)]
pub fn resolve_base_ref(root: &Path, remote: &str, configured: Option<&str>) -> Option<String> {
    resolve_base_ref_with_sha(root, remote, configured).map(|(name, _)| name)
}

/// Like `resolve_base_ref`, also returning the resolved commit SHA, using a
/// single `git for-each-ref` call in the common case.
pub fn resolve_base_ref_with_sha(
    root: &Path,
    remote: &str,
    configured: Option<&str>,
) -> Option<(String, String)> {
    let mut patterns: Vec<String> = vec![
        format!("refs/remotes/{remote}/HEAD"),
        format!("refs/remotes/{remote}/main"),
        "refs/heads/main".to_string(),
        format!("refs/remotes/{remote}/master"),
        "refs/heads/master".to_string(),
    ];
    if let Some(b) = configured {
        patterns.push(format!("refs/remotes/{remote}/{b}"));
        patterns.push(format!("refs/heads/{b}"));
    }

    let mut refs: HashMap<String, (String, String)> = HashMap::new();
    let mut cmd = git_cmd(root);
    cmd.args([
        "for-each-ref",
        "--format=%(refname)%00%(objectname)%00%(symref:short)",
    ]);
    for p in &patterns {
        cmd.arg(p);
    }
    if let Ok(o) = cmd.output() {
        if o.status.success() {
            let text = String::from_utf8_lossy(&o.stdout);
            for line in text.lines() {
                let mut parts = line.splitn(3, '\0');
                if let (Some(name), Some(sha), Some(symref)) =
                    (parts.next(), parts.next(), parts.next())
                {
                    refs.insert(name.to_string(), (sha.to_string(), symref.to_string()));
                }
            }
        }
    }

    // Check candidates in priority order.
    let mut candidates: Vec<(String, String)> = Vec::new();
    if let Some(b) = configured {
        candidates.push((format!("refs/remotes/{remote}/{b}"), format!("{remote}/{b}")));
        candidates.push((format!("refs/heads/{b}"), b.to_string()));
    }
    let remote_head_ref = format!("refs/remotes/{remote}/HEAD");
    if let Some((sha, symref)) = refs.get(&remote_head_ref) {
        if !symref.is_empty() && !sha.is_empty() {
            candidates.push((remote_head_ref.clone(), symref.clone()));
        }
    }
    for b in ["main", "master"] {
        candidates.push((format!("refs/remotes/{remote}/{b}"), format!("{remote}/{b}")));
        candidates.push((format!("refs/heads/{b}"), b.to_string()));
    }

    for (full_ref, short_name) in candidates {
        if let Some((sha, _)) = refs.get(&full_ref) {
            if !sha.is_empty() {
                return Some((short_name, sha.clone()));
            }
        }
    }

    // Fallback for unusual configured refs (e.g. a tag or full ref name).
    if let Some(b) = configured {
        for cand in [format!("{remote}/{b}"), b.to_string()] {
            if let Ok(o) = git_cmd(root)
                .args(["rev-parse", "--verify", "--quiet"])
                .arg(format!("{cand}^{{commit}}"))
                .output()
            {
                if o.status.success() {
                    let sha = String::from_utf8_lossy(&o.stdout).trim().to_string();
                    if !sha.is_empty() {
                        return Some((cand, sha));
                    }
                }
            }
        }
    }

    None
}

/// Counts commits on HEAD not reachable from `base`.
fn read_ahead_count(wt_path: &Path, base: &str) -> Option<usize> {
    if !wt_path.exists() {
        return None;
    }
    let out = git_cmd(wt_path)
        .args(["rev-list", "--count"])
        .arg(format!("{base}..HEAD"))
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    String::from_utf8_lossy(&out.stdout).trim().parse().ok()
}

fn read_status_counts(wt_path: &Path) -> (usize, usize, usize) {
    if !wt_path.exists() {
        return (0, 0, 0);
    }
    let output = git_cmd(wt_path)
        .args(["status", "--porcelain=v1", "--no-renames"])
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

        let global: TwiglyConfig = toml::from_str("").unwrap();
        let snap = scan_repo(&repo_cfg, &global);
        assert!(snap.error.is_none());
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
        assert_eq!(wt.ahead_count, Some(0));
        assert_eq!(wt.base_ref, "main");

        // Configured "main" on a master-only repo still resolves (to master).
        let legacy = dir.path().join("legacy");
        Command::new("git")
            .args(["init", "-q", "-b", "master", &legacy.to_string_lossy()])
            .output()
            .unwrap();
        Command::new("git")
            .args(["-C", &legacy.to_string_lossy(), "-c", "user.email=t@t", "-c", "user.name=T", "commit", "-q", "--allow-empty", "-m", "i"])
            .output()
            .unwrap();
        assert_eq!(resolve_base_ref(&legacy, "origin", Some("main")).as_deref(), Some("master"));
        assert_eq!(resolve_base_ref(&legacy, "origin", None).as_deref(), Some("master"));
    }

    #[test]
    fn incremental_cache_and_single_task_refresh_detect_changes() {
        let dir = tempdir().unwrap();
        let repo_dir = dir.path().join("repo1");
        std::fs::create_dir_all(&repo_dir).unwrap();

        Command::new("git")
            .args(["init", "-q", "-b", "main", &repo_dir.to_string_lossy()])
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
            .args(["-C", &repo_dir.to_string_lossy(), "commit", "-q", "-m", "init"])
            .output()
            .unwrap();

        let wt_dir = dir.path().join("TASK-1").join("repo1");
        std::fs::create_dir_all(wt_dir.parent().unwrap()).unwrap();
        Command::new("git")
            .args([
                "-C",
                &repo_dir.to_string_lossy(),
                "worktree",
                "add",
                "-q",
                "-b",
                "TASK-1",
                &wt_dir.to_string_lossy(),
            ])
            .output()
            .unwrap();

        let mut cfg: TwiglyConfig = toml::from_str("").unwrap();
        cfg.repos.push(RepoConfig {
            name: "repo1".to_string(),
            path: repo_dir.to_string_lossy().to_string(),
            default_branch: Some("main".to_string()),
            remote: Some("origin".to_string()),
            copy_files: vec![],
        });

        let mut partial_seen = false;
        let (snaps, cache) =
            scan_all_repos_cached(&cfg, &ScanCache::default(), ScanMode::Incremental, |_| {
                partial_seen = true;
            });
        assert!(partial_seen);
        assert_eq!(cache.entries.len(), 2);

        let wt = snaps[0]
            .worktrees
            .iter()
            .find(|w| w.branch.as_deref() == Some("TASK-1"))
            .unwrap()
            .clone();
        assert_eq!(wt.ahead_count, Some(0));
        assert_eq!(wt.untracked_count, 0);

        // Make a new commit and an untracked file in the worktree, then refresh just this item.
        std::fs::write(wt_dir.join("b.txt"), "two").unwrap();
        Command::new("git")
            .args(["-C", &wt_dir.to_string_lossy(), "add", "b.txt"])
            .output()
            .unwrap();
        Command::new("git")
            .args(["-C", &wt_dir.to_string_lossy(), "commit", "-q", "-m", "second"])
            .output()
            .unwrap();
        std::fs::write(wt_dir.join("new.txt"), "untracked").unwrap();

        let refreshed = refresh_worktrees(&[wt], &cfg);
        assert_eq!(refreshed.len(), 1);
        let (updated, _) = &refreshed[0];
        assert_eq!(updated.ahead_count, Some(1));
        assert_eq!(updated.last_commit_msg, "second");
        assert_eq!(updated.untracked_count, 1);

        // Incremental scan with a pre-populated cache for an old, clean worktree
        // reuses cached status when HEAD, index mtime, and dir mtime are unchanged.
        let mut stale_cache = cache.clone();
        if let Some(entry) = stale_cache.entries.get_mut(&repo_dir) {
            // Pretend main repo commit & created_ts were old and clean.
            entry.last_commit_ts = 1;
        }
        let (snaps2, _) =
            scan_all_repos_cached(&cfg, &stale_cache, ScanMode::Incremental, |_| {});
        assert_eq!(snaps2.len(), 1);
        assert!(snaps2[0].error.is_none());

        // Refreshing a deleted worktree marks it prunable without failing.
        let mut missing = updated.clone();
        missing.path = dir.path().join("DOES-NOT-EXIST");
        let refreshed_missing = refresh_worktrees(&[missing], &cfg);
        assert!(refreshed_missing[0].0.is_prunable);
        assert_eq!(refreshed_missing[0].0.untracked_count, 0);
    }

    #[test]
    fn lists_local_and_remote_branches_excluding_remote_head() {
        let dir = tempfile::tempdir().unwrap();
        let bare = dir.path().join("remote.git");
        let repo = dir.path().join("repo");
        Command::new("git")
            .args(["init", "--bare", "-q", "-b", "main", &bare.to_string_lossy()])
            .output()
            .unwrap();
        Command::new("git")
            .args(["clone", "-q", &bare.to_string_lossy(), &repo.to_string_lossy()])
            .output()
            .unwrap();
        Command::new("git")
            .args(["-C", &repo.to_string_lossy(), "config", "user.email", "t@t.dev"])
            .output()
            .unwrap();
        Command::new("git")
            .args(["-C", &repo.to_string_lossy(), "config", "user.name", "Test"])
            .output()
            .unwrap();
        std::fs::write(repo.join("a.txt"), "one").unwrap();
        Command::new("git")
            .args(["-C", &repo.to_string_lossy(), "add", "a.txt"])
            .output()
            .unwrap();
        Command::new("git")
            .args(["-C", &repo.to_string_lossy(), "commit", "-q", "-m", "init"])
            .output()
            .unwrap();
        Command::new("git")
            .args(["-C", &repo.to_string_lossy(), "push", "-q", "-u", "origin", "main"])
            .output()
            .unwrap();
        Command::new("git")
            .args(["-C", &repo.to_string_lossy(), "checkout", "-q", "-b", "feat/1234"])
            .output()
            .unwrap();
        Command::new("git")
            .args(["-C", &repo.to_string_lossy(), "push", "-q", "-u", "origin", "feat/1234"])
            .output()
            .unwrap();

        let branches = list_branches(&repo);
        assert!(branches.contains(&BranchRef {
            name: "main".into(),
            is_remote: false,
        }));
        assert!(branches.contains(&BranchRef {
            name: "feat/1234".into(),
            is_remote: false,
        }));
        assert!(branches.contains(&BranchRef {
            name: "origin/feat/1234".into(),
            is_remote: true,
        }));
        assert!(!branches.iter().any(|b| b.name.ends_with("/HEAD")));
    }
}
