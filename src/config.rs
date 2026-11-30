use anyhow::{Context, Result};
use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};

pub const CONFIG_ENV_VAR: &str = "TWIGLY_CONFIG";

/// Starter TOML template written when the user creates a new config from the GUI.
/// Includes richly commented-out examples for every supported setting so digging
/// through the file makes all options immediately discoverable.
pub const STARTER_TOML_TEMPLATE: &str = r#"# =============================================================================
# Twigly Configuration (twigly.toml)
# =============================================================================
# Per-machine config: keep it in ~/external/ (like ~/external/.bashrc) so the
# same Twigly build works on every computer — nothing machine-specific is
# committed anywhere. Twigly reloads automatically when you save this file.
#
# Resolution order:
#   1. $TWIGLY_CONFIG environment variable
#   2. ~/.config/twigly/config_path (set via "Use a different config file…")
#   3. ~/external/twigly.toml (default)
#   4. ~/.config/twigly/config.toml (legacy)
# =============================================================================

# Base directory where new multi-repo worktree ticket folders are created.
# Multi-repo layout: <worktree_base>/<WORKNAME-1234>/<repo_name>
worktree_base = "~/jira"

# Default Git remote name (can be overridden per repo below).
# default_remote = "origin"

# Base branch to branch off. Leave unset to auto-detect per repo (remote HEAD,
# then main, then master) — so main and master repos both just work. If you set
# main or master and a repo only has the other, Twigly uses the other.
# default_branch = "main"

# Whether to fetch origin/<default_branch> before creating a worktree (default: true).
# Note: fetching origin/main never disturbs uncommitted changes in your root repo.
# fetch_on_create = true

[zoxide]
# Register created/moved worktrees with `zoxide` automatically (default: true).
# Twigly always checks whether `zoxide` exists on PATH first — if not installed,
# it skips cleanly without blocking any operation.
enabled = true

# Only the task folder (e.g. ~/jira/WORKNAME-1234) is registered, never the
# repo worktrees inside it.

# =============================================================================
# Repositories (add at least one [[repos]] entry below)
# =============================================================================
# Use "Add repository…" in Twigly to append entries here, or uncomment and edit
# the examples below. Changes show up in Twigly as soon as you save.

# [[repos]]
# name = "repo1"
# path = "~/code/repo1"
# default_branch = "main"
# remote = "origin"
# # Optional untracked files to copy from the repo root into every new worktree:
# copy_files = [".env", ".env.local"]

# [[repos]]
# name = "repo2"
# path = "~/code/repo2"
# default_branch = "main"
# remote = "origin"
# copy_files = [".env"]

# [[repos]]
# name = "repo3"
# path = "~/code/repo3"
# default_branch = "develop"
# remote = "origin"
# copy_files = []
"#;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TwiglyConfig {
    #[serde(default = "default_worktree_base")]
    pub worktree_base: String,
    #[serde(default = "default_remote")]
    pub default_remote: String,
    /// Base branch for new worktrees. Unset (the default) means "detect per
    /// repo": remote HEAD, then main, then master.
    #[serde(default)]
    pub default_branch: Option<String>,
    #[serde(default = "default_true")]
    pub fetch_on_create: bool,
    #[serde(default)]
    pub zoxide: ZoxideConfig,
    #[serde(default)]
    pub repos: Vec<RepoConfig>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ZoxideConfig {
    /// Enabled by default; twigly-wt.sh gracefully skips if zoxide is not installed.
    #[serde(default = "default_true")]
    pub enabled: bool,
}

impl Default for ZoxideConfig {
    fn default() -> Self {
        Self {
            enabled: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RepoConfig {
    pub name: String,
    pub path: String,
    pub default_branch: Option<String>,
    pub remote: Option<String>,
    #[serde(default)]
    pub copy_files: Vec<String>,
}

impl RepoConfig {
    pub fn expanded_path(&self) -> PathBuf {
        expand_path(&self.path)
    }

    /// Configured base branch, if any (repo setting, else global). `None`
    /// means auto-detect, which handles both `main` and `master`.
    pub fn effective_branch<'a>(&'a self, global: &'a TwiglyConfig) -> Option<&'a str> {
        self.default_branch
            .as_deref()
            .or(global.default_branch.as_deref())
    }

    pub fn effective_remote<'a>(&'a self, global: &'a TwiglyConfig) -> &'a str {
        self.remote
            .as_deref()
            .unwrap_or(global.default_remote.as_str())
    }
}

impl TwiglyConfig {
    pub fn expanded_worktree_base(&self) -> PathBuf {
        expand_path(&self.worktree_base)
    }
}

fn default_worktree_base() -> String {
    "~/jira".to_string()
}

fn default_remote() -> String {
    "origin".to_string()
}

fn default_true() -> bool {
    true
}

pub fn expand_path(raw: &str) -> PathBuf {
    let expanded = shellexpand::tilde(raw);
    PathBuf::from(expanded.as_ref())
}

pub fn pointer_file_path() -> PathBuf {
    expand_path("~/.config/twigly/config_path")
}

/// Default config location: `~/external/twigly.toml`, next to the other
/// per-machine files (e.g. `~/external/.bashrc`) so the same Twigly build works
/// on every computer without committing machine paths anywhere.
pub fn default_config_path() -> PathBuf {
    expand_path("~/external/twigly.toml")
}

/// Where older builds kept the config; still read if `~/external/twigly.toml`
/// doesn't exist yet.
pub fn legacy_config_path() -> PathBuf {
    expand_path("~/.config/twigly/config.toml")
}

/// Resolves which TOML config path Twigly should load.
/// Priority:
///   1. $TWIGLY_CONFIG
///   2. ~/.config/twigly/config_path (pointer set via "Use a different config file…")
///   3. ~/external/twigly.toml
///   4. ~/.config/twigly/config.toml (legacy, only if 3 doesn't exist)
pub fn resolve_config_path() -> PathBuf {
    if let Ok(env_path) = std::env::var(CONFIG_ENV_VAR) {
        let trimmed = env_path.trim();
        if !trimmed.is_empty() {
            return expand_path(trimmed);
        }
    }

    let pointer = pointer_file_path();
    if let Ok(contents) = fs::read_to_string(&pointer) {
        let trimmed = contents.trim();
        if !trimmed.is_empty() {
            return expand_path(trimmed);
        }
    }

    let default = default_config_path();
    let legacy = legacy_config_path();
    if !default.exists() && legacy.exists() {
        return legacy;
    }
    default
}

/// Saves an external TOML path into ~/.config/twigly/config_path so Twigly
/// remembers it across launches.
pub fn save_config_pointer(target: &Path) -> Result<()> {
    let pointer = pointer_file_path();
    if let Some(parent) = pointer.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("Failed to create {}", parent.display()))?;
    }
    fs::write(&pointer, format!("{}\n", target.display()))
        .with_context(|| format!("Failed to write {}", pointer.display()))?;
    Ok(())
}

/// Writes the richly commented starter TOML file to `target` (creating parent dirs).
pub fn write_starter_config(target: &Path) -> Result<()> {
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("Failed to create {}", parent.display()))?;
    }
    fs::write(target, STARTER_TOML_TEMPLATE)
        .with_context(|| format!("Failed to write starter config to {}", target.display()))?;
    Ok(())
}

/// Appends a `[[repos]]` entry for the Git repository containing `dir` to the
/// config at `config_path` (comments and formatting are left untouched).
/// Returns the repo name used.
pub fn add_repo_to_config(config_path: &Path, dir: &Path) -> Result<String> {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["rev-parse", "--show-toplevel"])
        .output()
        .context("Failed to run git")?;
    if !out.status.success() {
        anyhow::bail!("{} is not inside a Git repository", dir.display());
    }
    let root = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    let canon_root = root.canonicalize().unwrap_or_else(|_| root.clone());

    let raw = fs::read_to_string(config_path).unwrap_or_default();
    let existing: Vec<RepoConfig> = toml::from_str::<TwiglyConfig>(&raw)
        .map(|c| c.repos)
        .unwrap_or_default();
    if existing.iter().any(|r| {
        let p = r.expanded_path();
        p.canonicalize().unwrap_or(p) == canon_root
    }) {
        anyhow::bail!("{} is already in your config", root.display());
    }

    let base = root
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "repo".to_string());
    let mut name = base.clone();
    let mut n = 2;
    while existing.iter().any(|r| r.name == name) {
        name = format!("{base}-{n}");
        n += 1;
    }

    let mut path_str = root.to_string_lossy().to_string();
    if let Some(home) = std::env::var_os("HOME") {
        let home = home.to_string_lossy().to_string();
        if !home.is_empty() && path_str.starts_with(&format!("{home}/")) {
            path_str = format!("~{}", &path_str[home.len()..]);
        }
    }

    let mut block = String::new();
    if !raw.is_empty() && !raw.ends_with('\n') {
        block.push('\n');
    }
    block.push_str(&format!(
        "\n[[repos]]\nname = {}\npath = {}\n# copy_files = [\".env\"]\n",
        toml_string(&name),
        toml_string(&path_str)
    ));
    if let Some(parent) = config_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut f = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(config_path)
        .with_context(|| format!("Failed to open {}", config_path.display()))?;
    std::io::Write::write_all(&mut f, block.as_bytes())?;
    Ok(name)
}

fn toml_string(s: &str) -> String {
    toml::Value::String(s.to_string()).to_string()
}

#[derive(Debug, Clone)]
pub enum ConfigState {
    Missing { path: PathBuf },
    EmptyRepos { path: PathBuf, config: TwiglyConfig },
    Invalid { path: PathBuf, error: String },
    Loaded { path: PathBuf, config: TwiglyConfig },
}

impl ConfigState {
    pub fn path(&self) -> &Path {
        match self {
            ConfigState::Missing { path }
            | ConfigState::EmptyRepos { path, .. }
            | ConfigState::Invalid { path, .. }
            | ConfigState::Loaded { path, .. } => path,
        }
    }

    pub fn config(&self) -> Option<&TwiglyConfig> {
        match self {
            ConfigState::EmptyRepos { config, .. } | ConfigState::Loaded { config, .. } => {
                Some(config)
            }
            _ => None,
        }
    }
}

pub fn load_config(path: &Path) -> ConfigState {
    if !path.exists() {
        return ConfigState::Missing {
            path: path.to_path_buf(),
        };
    }

    let raw = match fs::read_to_string(path) {
        Ok(s) => s,
        Err(e) => {
            return ConfigState::Invalid {
                path: path.to_path_buf(),
                error: format!("Unable to read file: {e}"),
            };
        }
    };

    match toml::from_str::<TwiglyConfig>(&raw) {
        Ok(cfg) => {
            if cfg.repos.is_empty() {
                ConfigState::EmptyRepos {
                    path: path.to_path_buf(),
                    config: cfg,
                }
            } else {
                ConfigState::Loaded {
                    path: path.to_path_buf(),
                    config: cfg,
                }
            }
        }
        Err(e) => ConfigState::Invalid {
            path: path.to_path_buf(),
            error: format!("TOML parse error: {e}"),
        },
    }
}

/// Watches the parent directory of the configured TOML file so atomic editor
/// saves (write-temp-then-rename) trigger a live reload.
pub struct ConfigWatcher {
    _watcher: RecommendedWatcher,
    pub rx: Receiver<()>,
}

impl ConfigWatcher {
    pub fn watch(config_path: &Path) -> Result<Self> {
        let (tx, rx) = mpsc::channel();
        let target_name = config_path
            .file_name()
            .map(|s| s.to_os_string());
        let watch_dir = config_path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf();

        let mut watcher = notify::recommended_watcher(move |res: notify::Result<Event>| {
            if let Ok(event) = res {
                let is_mutation = matches!(
                    event.kind,
                    notify::EventKind::Create(_)
                        | notify::EventKind::Modify(_)
                        | notify::EventKind::Remove(_)
                );
                let matches = is_mutation
                    && target_name.as_ref().is_none_or(|name| {
                        event.paths.is_empty()
                            || event
                                .paths
                                .iter()
                                .any(|p| p.file_name() == Some(name.as_os_str()))
                    });
                if matches {
                    let _ = tx.send(());
                }
            }
        })?;

        if watch_dir.exists() {
            watcher.watch(&watch_dir, RecursiveMode::NonRecursive)?;
        }

        Ok(Self {
            _watcher: watcher,
            rx,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn starter_template_parses_as_empty_repos_with_zoxide_enabled() {
        let dir = tempdir().unwrap();
        let cfg_path = dir.path().join("twigly.toml");
        write_starter_config(&cfg_path).unwrap();

        match load_config(&cfg_path) {
            ConfigState::EmptyRepos { config, .. } => {
                assert_eq!(config.worktree_base, "~/jira");
                assert!(config.zoxide.enabled, "zoxide should default to true");
                assert!(config.fetch_on_create);
                assert!(config.repos.is_empty());
            }
            other => panic!("expected EmptyRepos, got {other:?}"),
        }
    }

    #[test]
    fn loads_multiple_repos_and_defaults() {
        let dir = tempdir().unwrap();
        let cfg_path = dir.path().join("twigly.toml");
        fs::write(
            &cfg_path,
            r#"
worktree_base = "~/jira"

[[repos]]
name = "repo1"
path = "/tmp/repo1"
copy_files = [".env"]

[[repos]]
name = "repo2"
path = "/tmp/repo2"
default_branch = "develop"
"#,
        )
        .unwrap();

        match load_config(&cfg_path) {
            ConfigState::Loaded { config, .. } => {
                assert_eq!(config.repos.len(), 2);
                assert!(config.zoxide.enabled);
                assert_eq!(config.repos[0].effective_branch(&config), None);
                assert_eq!(config.repos[1].effective_branch(&config), Some("develop"));
                assert_eq!(config.repos[0].copy_files, vec![".env"]);
            }
            other => panic!("expected Loaded, got {other:?}"),
        }
    }

    #[test]
    fn add_repo_appends_entry_and_rejects_duplicates() {
        let dir = tempdir().unwrap();
        let repo = dir.path().join("my-repo");
        fs::create_dir_all(&repo).unwrap();
        std::process::Command::new("git")
            .args(["init", "-q"])
            .arg(&repo)
            .output()
            .unwrap();
        let cfg_path = dir.path().join("external").join("twigly.toml");
        write_starter_config(&cfg_path).unwrap();

        let name = add_repo_to_config(&cfg_path, &repo).unwrap();
        assert_eq!(name, "my-repo");
        match load_config(&cfg_path) {
            ConfigState::Loaded { config, .. } => {
                assert_eq!(config.repos.len(), 1);
                assert_eq!(config.repos[0].name, "my-repo");
                assert_eq!(
                    config.repos[0].expanded_path().canonicalize().unwrap(),
                    repo.canonicalize().unwrap()
                );
            }
            other => panic!("expected Loaded, got {other:?}"),
        }
        assert!(add_repo_to_config(&cfg_path, &repo).is_err());
        assert!(add_repo_to_config(&cfg_path, dir.path()).is_err());
    }

    #[test]
    fn missing_config_reports_missing_state() {
        let dir = tempdir().unwrap();
        let cfg_path = dir.path().join("does-not-exist.toml");
        assert!(matches!(load_config(&cfg_path), ConfigState::Missing { .. }));
    }
}
