use std::path::Path;
use std::process::Command;

/// Activates the macOS application so the chromeless floating window comes to
/// the front even when launched from the menu bar (LSUIElement = true).
#[cfg(target_os = "macos")]
pub fn activate_app() {
    use objc2::MainThreadMarker;
    use objc2_app_kit::NSApplication;

    if let Some(mtm) = MainThreadMarker::new() {
        let app = NSApplication::sharedApplication(mtm);
        #[allow(deprecated)]
        app.activateIgnoringOtherApps(true);
    }
}

#[cfg(not(target_os = "macos"))]
pub fn activate_app() {}

/// Hides the macOS application cleanly, returning focus to the previous app
/// while keeping the menu bar tray icon alive.
#[cfg(target_os = "macos")]
pub fn hide_app() {
    use objc2::MainThreadMarker;
    use objc2_app_kit::NSApplication;

    if let Some(mtm) = MainThreadMarker::new() {
        let app = NSApplication::sharedApplication(mtm);
        app.hide(None);
    }
}

#[cfg(not(target_os = "macos"))]
pub fn hide_app() {}

/// Opens a file (like `twigly.toml`) in the user's default editor on macOS.
pub fn open_in_default_editor(path: &Path) {
    let _ = Command::new("open").arg("-t").arg(path).spawn();
}

/// Copies a string to the macOS clipboard via `pbcopy`.
pub fn copy_to_clipboard(text: &str) {
    use std::io::Write;
    use std::process::Stdio;
    if let Ok(mut child) = Command::new("pbcopy").stdin(Stdio::piped()).spawn() {
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(text.as_bytes());
        }
        let _ = child.wait();
    }
}

/// Opens a folder in Finder (or reveals a file).
pub fn reveal_in_finder(path: &Path) {
    if path.is_dir() {
        let _ = Command::new("open").arg(path).spawn();
    } else {
        let _ = Command::new("open").arg("-R").arg(path).spawn();
    }
}

/// Opens a new Terminal window at `path`.
pub fn open_in_terminal(path: &Path) {
    let _ = Command::new("open").args(["-a", "Terminal"]).arg(path).spawn();
}
