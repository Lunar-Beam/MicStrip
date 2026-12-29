#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")] // no console window

mod autostart;
mod cable;
mod download;
mod dsp;
mod engine;
#[cfg(windows)]
mod raw_input;
mod settings;
mod tray;
mod ui;
mod update;

use eframe::egui::ViewportBuilder;

fn main() -> eframe::Result {
    let hidden = std::env::args().any(|a| a == autostart::HIDDEN);
    if settings::is_second_copy(hidden) {
        return Ok(());
    }
    update::clean_up();
    let viewport = ViewportBuilder::default()
        .with_title("MicStrip")
        .with_icon(ui::theme::icon())
        .with_inner_size([1200.0, 834.0])
        .with_min_inner_size([1060.0, 560.0]);
    let options = eframe::NativeOptions { viewport, centered: true, ..Default::default() };
    eframe::run_native("MicStrip", options, Box::new(|cc| Ok(Box::new(ui::App::new(cc, hidden)))))
}
