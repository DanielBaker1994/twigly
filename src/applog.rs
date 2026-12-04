//! Twigly's log file (~/.dotfiles/CONVENTIONS.md): `~/Library/Logs/twigly/twigly.log`, one line per event as
//! `2026-12-03T21:14:02 INFO component: message`; past 1 MB it moves to `twigly.log.1` (about a week of use).
//! Best effort: a log failure never reaches the user.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;

const MAX_BYTES: u64 = 1_000_000;

pub fn path() -> PathBuf {
    crate::config::expand_path("~/Library/Logs/twigly/twigly.log")
}

pub fn info(component: &str, msg: &str) {
    write("INFO", component, msg);
}

pub fn error(component: &str, msg: &str) {
    write("ERROR", component, msg);
}

fn write(level: &str, component: &str, msg: &str) {
    let p = path();
    if let Some(dir) = p.parent() {
        let _ = fs::create_dir_all(dir);
    }
    if fs::metadata(&p).is_ok_and(|m| m.len() > MAX_BYTES) {
        let _ = fs::rename(&p, p.with_extension("log.1"));
    }
    let stamp = chrono::Local::now().format("%Y-%m-%dT%H:%M:%S");
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&p) {
        for line in msg.lines() {
            let _ = writeln!(f, "{stamp} {level} {component}: {line}");
        }
    }
}
