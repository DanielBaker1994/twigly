use std::path::Path;
use std::process::Command;

/// Brings Twigly to the front with keyboard focus, even though it's a menu bar
/// app (LSUIElement). `activateIgnoringOtherApps` alone is ignored on recent
/// macOS, so also use `activate` (macOS 14+) and make the panel the key window.
#[cfg(target_os = "macos")]
pub fn activate_app() {
    use objc2::runtime::{AnyObject, Bool};
    use objc2::{msg_send, sel, MainThreadMarker};
    use objc2_app_kit::NSApplication;

    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let app = NSApplication::sharedApplication(mtm);
    #[allow(deprecated)]
    app.activateIgnoringOtherApps(true);
    let obj: &AnyObject = &app;
    let has_activate: Bool = unsafe { msg_send![obj, respondsToSelector: sel!(activate)] };
    if has_activate.as_bool() {
        app.activate();
    }
    for w in app.windows().iter() {
        if w.canBecomeKeyWindow() {
            w.makeKeyAndOrderFront(None);
            w.orderFrontRegardless();
        }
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

// ---------------------------------------------------------------------------
// Reopen (clicking Twigly in Spotlight / Finder while it's already running)
// ---------------------------------------------------------------------------

static REOPEN_REQUESTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static REOPEN_CTX: std::sync::OnceLock<eframe::egui::Context> = std::sync::OnceLock::new();

/// True once after macOS asked the running app to reopen.
pub fn take_reopen_request() -> bool {
    REOPEN_REQUESTED.swap(false, std::sync::atomic::Ordering::SeqCst)
}

/// winit's application delegate doesn't implement
/// `applicationShouldHandleReopen:hasVisibleWindows:`, so relaunching a hidden
/// menu bar app from Spotlight does nothing. Add that method to the delegate's
/// class at runtime and turn it into a "show window" request.
#[cfg(target_os = "macos")]
pub fn install_reopen_handler(ctx: eframe::egui::Context) {
    use objc2::runtime::{AnyClass, AnyObject, Bool, Imp, Sel};
    use objc2::{msg_send, sel, MainThreadMarker};
    use objc2_app_kit::NSApplication;

    unsafe extern "C-unwind" fn should_handle_reopen(
        _this: *mut AnyObject,
        _cmd: Sel,
        _app: *mut AnyObject,
        _has_visible_windows: Bool,
    ) -> Bool {
        REOPEN_REQUESTED.store(true, std::sync::atomic::Ordering::SeqCst);
        if let Some(ctx) = REOPEN_CTX.get() {
            ctx.request_repaint();
        }
        Bool::YES
    }

    let _ = REOPEN_CTX.set(ctx);
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let app = NSApplication::sharedApplication(mtm);
    let delegate: Option<objc2::rc::Retained<AnyObject>> = unsafe { msg_send![&app, delegate] };
    let Some(delegate) = delegate else {
        eprintln!("[twigly] no NSApplication delegate; Spotlight reopen not hooked");
        return;
    };
    let cls: &AnyClass = delegate.class();
    let sel = sel!(applicationShouldHandleReopen:hasVisibleWindows:);
    if cls.instance_method(sel).is_some() {
        return; // Already handled (e.g. a future winit version).
    }
    unsafe {
        let imp: Imp = std::mem::transmute(
            should_handle_reopen
                as unsafe extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject, Bool) -> Bool,
        );
        let added = objc2::ffi::class_addMethod(
            cls as *const AnyClass as *mut AnyClass,
            sel,
            imp,
            c"c@:@c".as_ptr(),
        );
        if !added.as_bool() {
            eprintln!("[twigly] could not add reopen handler");
        }
    }
}

#[cfg(not(target_os = "macos"))]
pub fn install_reopen_handler(_ctx: eframe::egui::Context) {}

/// Liquid Glass: puts a behind-window blur (`NSVisualEffectView`, `.hudWindow`, `.behindWindow`, active, dark)
/// under winit's content view, masked to the panel's rounded corners, and makes the window non-opaque with a clear
/// background so the blur shows through the transparent GL surface. Returns false if the window isn't ready yet.
/// Call once; `Ok(())` means installed.
#[cfg(target_os = "macos")]
pub fn install_glass(handle: &impl raw_window_handle::HasWindowHandle, radius: f64) -> Result<(), String> {
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2::{msg_send, MainThreadMarker};
    use objc2_app_kit::{
        NSAppearance, NSAppearanceCustomization, NSAppearanceNameDarkAqua, NSAutoresizingMaskOptions, NSColor, NSView,
        NSVisualEffectBlendingMode, NSVisualEffectMaterial, NSVisualEffectState, NSVisualEffectView,
        NSWindowOrderingMode,
    };
    use raw_window_handle::RawWindowHandle;

    let mtm = MainThreadMarker::new().ok_or("not on the main thread")?;
    let raw = handle.window_handle().map_err(|e| e.to_string())?.as_raw();
    let RawWindowHandle::AppKit(h) = raw else {
        return Err("not an AppKit window".into());
    };
    let content: &NSView = unsafe { h.ns_view.cast::<NSView>().as_ref() };
    let window = content.window().ok_or("content view has no window yet")?;
    let host = unsafe { content.superview() }.ok_or("content view has no superview")?;

    window.setOpaque(false);
    window.setBackgroundColor(Some(&NSColor::clearColor()));

    let fx = NSVisualEffectView::new(mtm);
    fx.setMaterial(NSVisualEffectMaterial::HUDWindow);
    fx.setBlendingMode(NSVisualEffectBlendingMode::BehindWindow);
    fx.setState(NSVisualEffectState::Active);
    unsafe {
        fx.setAppearance(NSAppearance::appearanceNamed(NSAppearanceNameDarkAqua).as_deref());
    }
    fx.setFrame(content.frame());
    fx.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable);
    // Rounded corners: the layer clips the blur to the panel shape.
    fx.setWantsLayer(true);
    unsafe {
        let layer: Option<Retained<AnyObject>> = msg_send![&*fx, layer];
        if let Some(layer) = layer {
            let _: () = msg_send![&*layer, setCornerRadius: radius];
            let _: () = msg_send![&*layer, setMasksToBounds: true];
        }
    }
    host.addSubview_positioned_relativeTo(&fx, NSWindowOrderingMode::Below, Some(content));
    window.invalidateShadow();
    Ok(())
}

#[cfg(not(target_os = "macos"))]
pub fn install_glass(_handle: &impl raw_window_handle::HasWindowHandle, _radius: f64) -> Result<(), String> {
    Ok(())
}
