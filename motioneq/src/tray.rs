//! The tray icon. Left-click opens MotionEQ; right-click shows the menu:
//! EQ on/off, presets, output device, start with Windows, Settings, Quit.
//! The menu is rebuilt only when something it shows changes.

use std::collections::HashMap;
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, Mutex};

use eframe::egui;
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem, Submenu};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

use crate::commands::Command;

/// What the menu asks the app to do (picked up on its next frame).
#[derive(Clone, Debug, PartialEq)]
pub enum TrayAction {
    Cmd(Command),
    StartWithWindows(bool),
    Quit,
}

/// Everything the menu shows; the menu is rebuilt when this changes.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct TrayState {
    pub eq_on: bool,
    pub presets: Vec<String>,
    pub active_preset: Option<String>,
    /// (full device ID, name, is default)
    pub devices: Vec<(String, String, bool)>,
    pub start_with_windows: bool,
    pub tooltip: String,
}

pub struct Tray {
    icon: TrayIcon,
    actions: Receiver<TrayAction>,
    ids: Arc<Mutex<HashMap<MenuId, TrayAction>>>,
    shown: Option<TrayState>,
}

impl Tray {
    pub fn create(ctx: &egui::Context) -> Option<Self> {
        let icon = Icon::from_rgba(crate::brand::icon_rgba(32), 32, 32).ok()?;
        let tray_icon = TrayIconBuilder::new()
            .with_icon(icon)
            .with_tooltip("MotionEQ")
            .with_menu(Box::new(Menu::new()))
            .with_menu_on_left_click(false)
            .build()
            .ok()?;

        let (tx, rx) = channel();
        let ids: Arc<Mutex<HashMap<MenuId, TrayAction>>> = Arc::new(Mutex::new(HashMap::new()));
        {
            let ids = ids.clone();
            let ctx = ctx.clone();
            MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
                let action = ids.lock().unwrap_or_else(|e| e.into_inner()).get(&event.id).cloned();
                if let Some(a) = action {
                    if matches!(a, TrayAction::Cmd(Command::Show) | TrayAction::Cmd(Command::Settings)) {
                        crate::window::show(&ctx);
                    }
                    let _ = tx.send(a);
                    ctx.request_repaint();
                }
            })));
        }
        let click_ctx = ctx.clone();
        TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
                crate::window::show(&click_ctx);
            }
        }));

        Some(Tray { icon: tray_icon, actions: rx, ids, shown: None })
    }

    pub fn next_action(&self) -> Option<TrayAction> {
        self.actions.try_recv().ok()
    }

    /// Rebuilds the menu if anything on it changed.
    pub fn update(&mut self, state: TrayState) {
        if self.shown.as_ref() == Some(&state) {
            return;
        }
        let mut ids = HashMap::new();
        let menu = Menu::new();

        let item = |text: &str, action: TrayAction, ids: &mut HashMap<MenuId, TrayAction>| {
            let m = MenuItem::new(text, true, None);
            ids.insert(m.id().clone(), action);
            m
        };
        let check = |text: &str, on: bool, action: TrayAction, ids: &mut HashMap<MenuId, TrayAction>| {
            let m = CheckMenuItem::new(text, true, on, None);
            ids.insert(m.id().clone(), action);
            m
        };

        let open = item("Open MotionEQ", TrayAction::Cmd(Command::Show), &mut ids);
        let eq = check("EQ on", state.eq_on, TrayAction::Cmd(Command::Toggle), &mut ids);

        let presets = Submenu::new("Preset", true);
        for name in &state.presets {
            let on = state.active_preset.as_deref().is_some_and(|a| a.eq_ignore_ascii_case(name));
            let _ = presets.append(&check(name, on, TrayAction::Cmd(Command::Preset(name.clone())), &mut ids));
        }
        let devices = Submenu::new("Output device", !state.devices.is_empty());
        for (id, name, is_default) in &state.devices {
            let _ = devices.append(&check(name, *is_default, TrayAction::Cmd(Command::SetDevice(id.clone())), &mut ids));
        }

        let startup = check(
            "Start with Windows",
            state.start_with_windows,
            TrayAction::StartWithWindows(!state.start_with_windows),
            &mut ids,
        );
        let settings = item("Settings", TrayAction::Cmd(Command::Settings), &mut ids);
        let quit = item("Quit MotionEQ", TrayAction::Quit, &mut ids);

        let _ = menu.append_items(&[
            &open,
            &PredefinedMenuItem::separator(),
            &eq,
            &presets,
            &devices,
            &PredefinedMenuItem::separator(),
            &startup,
            &settings,
            &quit,
        ]);
        self.icon.set_menu(Some(Box::new(menu)));
        let _ = self.icon.set_tooltip(Some(state.tooltip.clone()));
        *self.ids.lock().unwrap_or_else(|e| e.into_inner()) = ids;
        self.shown = Some(state);
    }
}
