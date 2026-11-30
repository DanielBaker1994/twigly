//! Developer-only screenshot harness.
//!
//! `TWIGLY_SCREENSHOT=/path/out.png twigly --show` renders the window, waits for
//! the first worktree scan to land, saves one frame as PNG and exits. Used to
//! review UI changes without screen-recording permissions.

use eframe::egui;
use std::path::PathBuf;

pub struct Snapshotter {
    out: PathBuf,
    frames_ready: u32,
    requested: bool,
}

impl Snapshotter {
    pub fn from_env() -> Option<Self> {
        let out = std::env::var_os("TWIGLY_SCREENSHOT")?;
        Some(Self {
            out: PathBuf::from(out),
            frames_ready: 0,
            requested: false,
        })
    }

    /// The scene requested via `TWIGLY_SCREENSHOT_SCENE` (e.g. `create`, `delete`).
    pub fn scene() -> String {
        std::env::var("TWIGLY_SCREENSHOT_SCENE").unwrap_or_default()
    }

    /// Call once per frame. `ready` should be true once data has loaded.
    pub fn tick(&mut self, ctx: &egui::Context, ready: bool) {
        for event in ctx.input(|i| i.raw.events.clone()) {
            if let egui::Event::Screenshot { image, .. } = event {
                let [w, h] = image.size;
                let bytes: Vec<u8> = image.pixels.iter().flat_map(|c| c.to_array()).collect();
                if let Some(buf) = image::RgbaImage::from_raw(w as u32, h as u32, bytes) {
                    if let Err(e) = buf.save(&self.out) {
                        eprintln!("[twigly] screenshot save failed: {e}");
                    } else {
                        eprintln!("[twigly] screenshot saved to {}", self.out.display());
                    }
                }
                std::process::exit(0);
            }
        }
        if ready {
            self.frames_ready += 1;
        }
        // Give layout + fonts a few frames to settle (and preflight to run).
        let wait = std::env::var("TWIGLY_SCREENSHOT_FRAMES")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(12);
        if !self.requested && self.frames_ready > wait {
            self.requested = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::default()));
        }
        ctx.request_repaint();
    }
}
