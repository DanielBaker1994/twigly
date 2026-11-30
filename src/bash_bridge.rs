use crate::config::{RepoConfig, TwiglyConfig};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogStream {
    Command,
    Stdout,
    Stderr,
    System,
}

#[derive(Debug, Clone)]
pub struct OutputLine {
    pub stream: LogStream,
    pub text: String,
}

#[derive(Debug, Clone)]
pub enum BridgeEvent {
    Line(OutputLine),
    Finished { exit_code: i32, refresh_needed: bool },
}

/// Locates `twigly-wt.sh` in priority order:
/// 1. Inside macOS `.app` bundle: `<exe_dir>/../Resources/twigly-wt.sh`
/// 2. Relative to current working dir (dev): `./scripts/twigly-wt.sh`
/// 3. Compile-time manifest dir (dev): `<CARGO_MANIFEST_DIR>/scripts/twigly-wt.sh`
/// 4. On PATH: `twigly-wt.sh` or `twigly`
pub fn locate_bash_script() -> Option<PathBuf> {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(macos_dir) = exe.parent() {
            let bundled = macos_dir.join("../Resources/twigly-wt.sh");
            if bundled.exists() {
                return Some(bundled);
            }
        }
    }

    let cwd_script = PathBuf::from("scripts/twigly-wt.sh");
    if cwd_script.exists() {
        return Some(cwd_script);
    }

    let manifest_script = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("scripts/twigly-wt.sh");
    if manifest_script.exists() {
        return Some(manifest_script);
    }

    for candidate in ["twigly-wt.sh", "twigly"] {
        if let Ok(out) = Command::new("which").arg(candidate).output() {
            if out.status.success() {
                let p = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if !p.is_empty() {
                    return Some(PathBuf::from(p));
                }
            }
        }
    }

    None
}

/// Spawns `twigly-wt.sh` with the given arguments on a background thread and
/// streams every stdout/stderr line as `BridgeEvent`s.
pub fn spawn_script(
    args: Vec<String>,
    refresh_on_success: bool,
    on_update: impl Fn() + Send + Sync + 'static,
) -> Receiver<BridgeEvent> {
    let (tx, rx) = mpsc::channel();
    let on_update = std::sync::Arc::new(on_update);

    thread::spawn(move || {
        let script = match locate_bash_script() {
            Some(p) => p,
            None => {
                let _ = tx.send(BridgeEvent::Line(OutputLine {
                    stream: LogStream::Stderr,
                    text: "[err] Could not locate scripts/twigly-wt.sh".to_string(),
                }));
                let _ = tx.send(BridgeEvent::Finished {
                    exit_code: 1,
                    refresh_needed: false,
                });
                on_update();
                return;
            }
        };

        let preview = format!(
            "$ {} {}",
            script.file_name().unwrap_or_default().to_string_lossy(),
            args.join(" ")
        );
        let _ = tx.send(BridgeEvent::Line(OutputLine {
            stream: LogStream::Command,
            text: preview,
        }));
        on_update();

        let mut cmd = Command::new("bash");
        cmd.arg(&script)
            .args(&args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        // Ensure Homebrew paths are present when launched from macOS Finder/Spotlight
        let current_path = std::env::var("PATH").unwrap_or_default();
        let enriched_path = if current_path.contains("/opt/homebrew/bin") {
            current_path
        } else {
            format!("/opt/homebrew/bin:/usr/local/bin:{current_path}")
        };
        cmd.env("PATH", enriched_path);

        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                let _ = tx.send(BridgeEvent::Line(OutputLine {
                    stream: LogStream::Stderr,
                    text: format!("[err] Failed to launch bash: {e}"),
                }));
                let _ = tx.send(BridgeEvent::Finished {
                    exit_code: 1,
                    refresh_needed: false,
                });
                on_update();
                return;
            }
        };

        let stdout = child.stdout.take();
        let stderr = child.stderr.take();

        let tx_out = tx.clone();
        let upd_out = on_update.clone();
        let out_handle = thread::spawn(move || {
            if let Some(out) = stdout {
                for line in BufReader::new(out).lines().map_while(Result::ok) {
                    let _ = tx_out.send(BridgeEvent::Line(OutputLine {
                        stream: LogStream::Stdout,
                        text: line,
                    }));
                    upd_out();
                }
            }
        });

        let tx_err = tx.clone();
        let upd_err = on_update.clone();
        let err_handle = thread::spawn(move || {
            if let Some(err) = stderr {
                for line in BufReader::new(err).lines().map_while(Result::ok) {
                    let _ = tx_err.send(BridgeEvent::Line(OutputLine {
                        stream: LogStream::Stderr,
                        text: line,
                    }));
                    upd_err();
                }
            }
        });

        let _ = out_handle.join();
        let _ = err_handle.join();

        let exit_code = child
            .wait()
            .ok()
            .and_then(|s| s.code())
            .unwrap_or(1);

        let _ = tx.send(BridgeEvent::Line(OutputLine {
            stream: LogStream::System,
            text: format!("--- exited with code {exit_code} ---"),
        }));
        let _ = tx.send(BridgeEvent::Finished {
            exit_code,
            refresh_needed: refresh_on_success && exit_code == 0,
        });
        on_update();
    });

    rx
}

// ---------------------------------------------------------------------------
// Argument builders (TOML -> explicit twigly-wt.sh CLI args)
// ---------------------------------------------------------------------------

pub fn build_create_args(
    preflight_only: bool,
    config: &TwiglyConfig,
    repos: &[&RepoConfig],
    name: &str,
    dest_dir: &Path,
    base_override: Option<&str>,
    fetch: bool,
) -> Vec<String> {
    let mut args = Vec::new();
    if preflight_only {
        args.push("preflight".to_string());
    }
    args.push("create".to_string());
    args.push("--name".to_string());
    args.push(name.to_string());
    args.push("--dest".to_string());
    args.push(dest_dir.to_string_lossy().to_string());

    for repo in repos {
        args.push("--root".to_string());
        args.push(repo.expanded_path().to_string_lossy().to_string());
    }

    if let Some(base) = base_override {
        if !base.trim().is_empty() {
            args.push("--base".to_string());
            args.push(base.trim().to_string());
        }
    } else if repos.len() == 1 {
        args.push("--base".to_string());
        args.push(repos[0].effective_branch(config).to_string());
        args.push("--remote".to_string());
        args.push(repos[0].effective_remote(config).to_string());
    }

    if !fetch {
        args.push("--no-fetch".to_string());
    }

    // Collect union of configured copy_files across selected repos
    let mut seen = std::collections::HashSet::new();
    for repo in repos {
        for f in &repo.copy_files {
            if seen.insert(f.clone()) {
                args.push("--copy-file".to_string());
                args.push(f.clone());
            }
        }
    }

    if !config.zoxide.enabled {
        args.push("--no-zoxide".to_string());
    } else if config.zoxide.add_ticket_root {
        args.push("--zoxide-add-parent".to_string());
    }

    args
}

pub fn build_rename_args(
    preflight_only: bool,
    config: &TwiglyConfig,
    roots: &[PathBuf],
    old_name: &str,
    new_name: &str,
    mode: &str,
    exact_from: Option<&Path>,
) -> Vec<String> {
    let mut args = Vec::new();
    if preflight_only {
        args.push("preflight".to_string());
    }
    args.push("rename".to_string());
    args.push("--old-name".to_string());
    args.push(old_name.to_string());
    args.push("--new-name".to_string());
    args.push(new_name.to_string());
    args.push("--dest-base".to_string());
    args.push(config.expanded_worktree_base().to_string_lossy().to_string());
    args.push("--mode".to_string());
    args.push(mode.to_string());

    if let Some(p) = exact_from {
        args.push("--from".to_string());
        args.push(p.to_string_lossy().to_string());
    }

    for root in roots {
        args.push("--root".to_string());
        args.push(root.to_string_lossy().to_string());
    }

    if !config.zoxide.enabled {
        args.push("--no-zoxide".to_string());
    }

    args
}

pub fn build_delete_args(
    preflight_only: bool,
    config: &TwiglyConfig,
    roots: &[PathBuf],
    name: &str,
    exact_path: Option<&Path>,
    stash_msg: Option<&str>,
    delete_branch: bool,
    force: bool,
) -> Vec<String> {
    let mut args = Vec::new();
    if preflight_only {
        args.push("preflight".to_string());
    }
    args.push("delete".to_string());
    if let Some(p) = exact_path {
        args.push("--path".to_string());
        args.push(p.to_string_lossy().to_string());
    } else {
        args.push("--name".to_string());
        args.push(name.to_string());
    }

    for root in roots {
        args.push("--root".to_string());
        args.push(root.to_string_lossy().to_string());
    }

    if let Some(msg) = stash_msg {
        if !msg.trim().is_empty() {
            args.push("--stash".to_string());
            args.push(msg.trim().to_string());
        }
    }

    if delete_branch {
        args.push("--delete-branch".to_string());
    }
    if force {
        args.push("--force".to_string());
    }
    if !config.zoxide.enabled {
        args.push("--no-zoxide".to_string());
    }

    args
}
