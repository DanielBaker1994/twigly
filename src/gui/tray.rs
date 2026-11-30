use anyhow::{Context, Result};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

const TRAY_ICON_PNG: &[u8] = include_bytes!("../../assets/tray_icon.png");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    ToggleWindow,
    ShowWindow,
    ReloadConfig,
    OpenConfig,
    Quit,
}

pub struct TrayHandle {
    _tray: TrayIcon,
    pub rx: Receiver<TrayAction>,
}

impl TrayHandle {
    pub fn init(egui_ctx: egui::Context) -> Result<Self> {
        let img = image::load_from_memory(TRAY_ICON_PNG)
            .context("Failed to decode embedded tray_icon.png")?
            .into_rgba8();
        let (width, height) = img.dimensions();
        let icon = Icon::from_rgba(img.into_raw(), width, height)
            .context("Failed to create tray icon from RGBA")?;

        let item_open = MenuItem::new("Open Twigly", true, None);
        let item_reload = MenuItem::new("Reload Config", true, None);
        let item_config = MenuItem::new("Open twigly.toml", true, None);
        let item_quit = MenuItem::new("Quit Twigly", true, None);

        let id_open = item_open.id().clone();
        let id_reload = item_reload.id().clone();
        let id_config = item_config.id().clone();
        let id_quit = item_quit.id().clone();

        let menu = Menu::new();
        menu.append(&item_open)?;
        menu.append(&PredefinedMenuItem::separator())?;
        menu.append(&item_reload)?;
        menu.append(&item_config)?;
        menu.append(&PredefinedMenuItem::separator())?;
        menu.append(&item_quit)?;

        let tray = TrayIconBuilder::new()
            .with_icon(icon)
            .with_icon_as_template(true)
            .with_tooltip("Twigly — Multi-Repo Git Worktrees")
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .build()
            .context("Failed to build macOS menu bar tray icon")?;

        let (tx, rx) = mpsc::channel();

        // Forward left-click on menu bar icon to ToggleWindow
        let tx_click = tx.clone();
        let ctx_click = egui_ctx.clone();
        thread::spawn(move || {
            let receiver = TrayIconEvent::receiver();
            while let Ok(event) = receiver.recv() {
                if let TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } = event
                {
                    let _ = tx_click.send(TrayAction::ToggleWindow);
                    ctx_click.request_repaint();
                }
            }
        });

        // Forward right-click menu selections
        thread::spawn(move || {
            let receiver = MenuEvent::receiver();
            while let Ok(event) = receiver.recv() {
                let action = if event.id == id_open {
                    Some(TrayAction::ShowWindow)
                } else if event.id == id_reload {
                    Some(TrayAction::ReloadConfig)
                } else if event.id == id_config {
                    Some(TrayAction::OpenConfig)
                } else if event.id == id_quit {
                    Some(TrayAction::Quit)
                } else {
                    None
                };
                if let Some(a) = action {
                    let _ = tx.send(a);
                    egui_ctx.request_repaint();
                }
            }
        });

        Ok(Self { _tray: tray, rx })
    }
}
