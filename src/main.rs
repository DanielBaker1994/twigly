mod bash_bridge;
mod config;
mod discovery;
mod gui;

fn main() -> eframe::Result<()> {
    // By default, Twigly launches silently into the macOS menu bar (hidden window).
    // Passing `--show` opens the floating window immediately (handy during development).
    let start_visible = std::env::args().any(|a| a == "--show");
    gui::run_gui(start_visible)
}
