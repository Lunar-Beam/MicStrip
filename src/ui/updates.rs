//! The line about updates in the settings.

use super::{theme::*, warning, widgets::dim};
use crate::update::{self, Update};
use eframe::egui::{Align, Button, Layout, Ui};
use std::{io, thread, thread::JoinHandle};

#[derive(Default)]
pub enum Updates {
    #[default]
    Unknown,
    Checking(JoinHandle<io::Result<Option<Update>>>),
    Latest,
    Found(Update),
    Installing(JoinHandle<io::Result<()>>),
    /// The new program is in place and waits for a restart.
    Installed,
    Failed(String),
}

impl Updates {
    /// Takes the results of what runs in the background. True as soon as an update is in place.
    pub fn poll(&mut self) -> bool {
        const LOST: &str = "It stopped unexpectedly.";
        *self = match std::mem::take(self) {
            Self::Checking(task) if task.is_finished() => match task.join().unwrap_or_else(|_| Err(io::Error::other(LOST))) {
                Ok(None) => Self::Latest,
                Ok(Some(update)) => Self::Found(update),
                Err(e) => Self::Failed(format!("Can't check for updates: {e}")),
            },
            Self::Installing(task) if task.is_finished() => match task.join().unwrap_or_else(|_| Err(io::Error::other(LOST))) {
                Ok(()) => Self::Installed,
                Err(e) => Self::Failed(format!("Can't update: {e}")),
            },
            same => same,
        };
        matches!(self, Self::Installed)
    }

    pub fn show(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            dim(ui, concat!("Version ", env!("CARGO_PKG_VERSION")));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| match self {
                Self::Checking(_) => _ = dim(ui, "Checking…"),
                Self::Installing(_) | Self::Installed => _ = dim(ui, "Updating…"),
                Self::Found(_) => {
                    if ui.add(Button::new("Update and restart").fill(ACCENT)).clicked()
                        && let Self::Found(update) = std::mem::take(self)
                    {
                        *self = Self::Installing(thread::spawn(move || update::install(&update)));
                    }
                }
                Self::Unknown | Self::Latest | Self::Failed(_) => {
                    if ui.add(Button::new("Check for updates").fill(CONTROL_HOVER)).clicked() {
                        *self = Self::Checking(thread::spawn(update::check));
                    }
                }
            });
        });
        match self {
            Self::Latest => _ = ui.label("You have the latest version."),
            Self::Found(update) => _ = ui.label(format!("MicStrip {} is available.", update.version)),
            Self::Failed(problem) => {
                warning(ui, problem);
                ui.hyperlink_to("Open the download page", update::PAGE);
            }
            _ => {}
        }
    }
}
