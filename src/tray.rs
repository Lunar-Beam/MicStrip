//! The icon next to the clock. MicStrip can hide its window there and keep working.

use eframe::egui;

pub enum Click {
    Open,
    Quit,
}

#[cfg(windows)]
pub struct Tray {
    clicks: std::sync::mpsc::Receiver<Click>,
    _icon: tray_icon::TrayIcon,
}

#[cfg(windows)]
impl Tray {
    /// If the taskbar isn't there yet, the icon appears together with it. `None` if Windows refuses:
    /// then the window must not hide, nothing could bring it back.
    pub fn new(ctx: &egui::Context) -> Option<Self> {
        use std::sync::Arc;
        use tray_icon::menu::{Menu, MenuEvent, MenuItem};
        use tray_icon::{Icon, MouseButton::Left, MouseButtonState::Up, TrayIconBuilder, TrayIconEvent};

        let menu = Menu::new();
        menu.append(&MenuItem::with_id("open", "Open MicStrip", true, None)).ok()?;
        menu.append(&MenuItem::with_id("quit", "Quit", true, None)).ok()?;
        let icon = crate::ui::theme::icon();
        let icon = Icon::from_rgba(icon.rgba, icon.width, icon.height).ok()?;
        let icon = TrayIconBuilder::new().with_tooltip("MicStrip").with_icon(icon).with_menu(Box::new(menu));
        let icon = icon.with_menu_on_left_click(false).build().ok()?;

        let (sender, clicks) = std::sync::mpsc::channel();
        let ctx = ctx.clone();
        let send = move |click| {
            let _ = sender.send(click);
            ctx.request_repaint(); // wakes the hidden window
        };
        let from_menu = send.clone();
        MenuEvent::set_event_handler(Some(Arc::new(move |e: MenuEvent| from_menu(if e.id == "quit" { Click::Quit } else { Click::Open }))));
        TrayIconEvent::set_event_handler(Some(move |e| {
            if let TrayIconEvent::Click { button: Left, button_state: Up, .. } = e {
                send(Click::Open);
            }
        }));
        Some(Self { clicks, _icon: icon })
    }

    pub fn clicked(&self) -> Option<Click> {
        self.clicks.try_recv().ok()
    }
}

#[cfg(not(windows))]
pub struct Tray;

#[cfg(not(windows))]
impl Tray {
    pub fn new(_: &egui::Context) -> Option<Self> {
        None
    }

    pub fn clicked(&self) -> Option<Click> {
        None
    }
}
