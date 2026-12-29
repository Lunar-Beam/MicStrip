//! The window.

mod eq_graph;
mod presets;
pub mod theme;
mod updates;
mod voice_setup;
mod widgets;

use crate::dsp::{LEAST, MOST, compressor_curve};
use crate::engine::{Endpoint, Engine, INPUT, MONITOR, OUTPUT, SPEAKERS, Status, cable, take_cable};
use crate::settings::{Bands, Settings, State, asked_to_show, make_room};
use crate::tray::{Click, Tray};
use crate::{autostart, cable};
use eframe::egui::{
    self, Align, Button, CentralPanel, Frame, Label, Layout, Popup, PopupCloseBehavior, RichText, ScrollArea, Sense, Stroke, TextureHandle,
    Ui, ViewportCommand, pos2, remap, style::StyleModifier, vec2,
};
use presets::Presets;
use std::path::PathBuf;
use std::sync::atomic::Ordering::Relaxed;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use theme::*;
use updates::Updates;
use voice_setup::{Choice, VoiceSetup};
use widgets::*;

const GAP: f32 = 12.0;
const LEFT: f32 = 360.0;
/// How many frames the noise cancellation's history shows
const HISTORY: usize = 110;

pub struct App {
    engine: Engine,
    state: State,
    saved: State,
    changed: Instant,
    save_problem: Option<String>,
    tray: Option<Tray>,
    /// The window is hidden, only the tray icon is there
    hidden: bool,
    quitting: bool,
    updates: Updates,
    /// The download of the cable's setup
    fetching: Option<JoinHandle<std::io::Result<PathBuf>>>,
    /// How starting the cable's setup went, if it was started since MicStrip runs
    setup: Option<Result<(), String>>,
    voice_setup: Option<VoiceSetup>,
    presets: Presets<Settings>,
    eq_presets: Presets<Bands>,
    band: usize,
    spectrum: eq_graph::Spectrum,
    /// Level before and after the noise cancellation, in dB
    history: Vec<(f32, f32)>,
    logo: TextureHandle,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, hidden: bool) -> Self {
        theme::install(&cc.egui_ctx);
        let icon = theme::icon();
        let image = egui::ColorImage::from_rgba_unmultiplied([icon.width as usize, icon.height as usize], &icon.rgba);
        let state = State::load().unwrap_or_else(|| State { preset: "Default".into(), eq_preset: "Flat".into(), ..State::default() });
        let tray = Tray::new(&cc.egui_ctx);
        let hidden = hidden && tray.is_some();
        if hidden && let Some(window) = cc.winit_window() {
            window.set_minimized(true); // eframe shows the window with its first frame, and draws none while minimized
        }
        Self {
            engine: Engine::start(&state.settings, &state.routing),
            saved: state.clone(),
            state,
            changed: Instant::now(),
            save_problem: None,
            tray,
            hidden,
            quitting: false,
            updates: Updates::default(),
            fetching: None,
            setup: None,
            voice_setup: None,
            presets: Presets::new(),
            eq_presets: Presets::new(),
            band: 1,
            spectrum: eq_graph::Spectrum::new(),
            history: vec![(-100.0, -100.0); HISTORY],
            logo: cc.egui_ctx.load_texture("logo", image, Default::default()),
        }
    }

    fn save(&mut self) {
        let learned = self.engine.shared.meters.mic_gain.get();
        if self.state.routing.auto_gain && learned != 0.0 {
            self.state.routing.gain = Some(learned);
        }
        let mut state = self.state.clone();
        if let Some(setup) = &self.voice_setup {
            state.settings = setup.before(state.settings); // until the new ones are kept
        }
        self.save_problem = state.save().err().map(|e| format!("Settings can't be saved: {e}"));
        self.saved = self.state.clone();
    }

    /// Minimized as well, because eframe goes on drawing a window that is only hidden.
    fn hide(&mut self, ctx: &egui::Context) {
        self.hidden = true;
        ctx.send_viewport_cmd(ViewportCommand::Visible(false));
        ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
        self.save(); // Windows may shut down without another chance.
    }

    fn top_line(&mut self, ui: &mut Ui, status: &Status) {
        ui.horizontal(|ui| {
            ui.add(egui::Image::new((self.logo.id(), vec2(28.0, 28.0))));
            ui.label(RichText::new("MicStrip").font(egui::FontId::new(18.0, strong())));
            ui.add_space(8.0);
            self.health(ui, status);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                app_settings(ui, &mut self.state, self.tray.is_some(), &mut self.updates, &mut self.save_problem);
                ui.add_space(8.0);
                self.presets.show(ui, "preset", &mut self.state.preset, &mut self.state.settings);
                dim(ui, "Preset");
                ui.add_space(8.0);
                let help = "Listens to your room for 3 seconds and to your voice for about 10, then sets the EQ, gate, \
                            compressor and warmth for you. It doesn't record anything.";
                let ready = status.running[INPUT] && self.voice_setup.is_none();
                if ui.add_enabled(ready, Button::new("Set up my voice")).on_hover_text(help).clicked() {
                    self.voice_setup = Some(VoiceSetup::new());
                }
            });
        });
    }

    fn voice_setup(&mut self, ui: &mut Ui, status: &Status) {
        let Some(setup) = &mut self.voice_setup else { return };
        if setup.listening() && !status.running[INPUT] {
            self.voice_setup = None;
            return;
        }
        let settings = &mut self.state.settings;
        setup.listen(&self.spectrum, &self.engine.shared.meters, settings);
        let choice = setup.show(ui, settings, self.state.routing.monitor_on);
        ui.add_space(GAP);
        if let Some(Choice::Keep) = choice {
            self.presets.store(voice_setup::NAME.into(), &mut self.state.preset, settings);
            self.state.eq_preset.clear();
        }
        if choice.is_some() {
            self.voice_setup = None;
        }
    }

    fn listening(&self) -> bool {
        self.voice_setup.as_ref().is_some_and(VoiceSetup::listening)
    }

    fn health(&self, ui: &mut Ui, status: &Status) {
        let shared = &self.engine.shared;
        let (color, text) = if !status.ready {
            (HELD, "Loading the noise model…".to_owned())
        } else if !status.running[INPUT] {
            (CLIP, "No microphone".to_owned())
        } else {
            (SIGNAL, format!("Live   ·   CPU {:.1} %", shared.meters.load.get() * 100.0))
        };
        let (rect, _) = ui.allocate_exact_size(vec2(8.0, 8.0), Sense::hover());
        ui.painter().circle_filled(rect.center(), 4.0, color);
        dim(ui, text).on_hover_text(format!(
            "CPU is the share of one core that the effects need.\nThe effects add {:.0} ms. Dropouts since the start: {}",
            shared.meters.latency.get(),
            shared.gaps.load(Relaxed),
        ));
        if let Some(problem) = &self.save_problem {
            ui.label(RichText::new(problem).color(CLIP));
        }
    }

    /// The delay from the microphone to an output. The devices' own buffers are assumed to be 10 ms.
    fn delay(&self, which: usize) -> f32 {
        let waiting = if self.engine.shared.status.lock().unwrap().running[SPEAKERS] { 10.0 } else { 0.0 };
        20.0 + waiting + self.engine.shared.meters.latency.get() + self.engine.shared.buffered[which - 1].get()
    }

    fn microphone(&mut self, ui: &mut Ui, status: &Status) {
        let meters = &self.engine.shared.meters;
        let routing = &mut self.state.routing;
        ui.horizontal(|ui| {
            ui.heading("Microphone");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if status.channels > 1 {
                    let name = |n| if n == 0 { "All channels".to_owned() } else { format!("Channel {n}") };
                    dropdown(ui, "Channel", 110.0, &name(routing.channel), |ui| {
                        for n in 0..=status.channels {
                            ui.selectable_value(&mut routing.channel, n, name(n));
                        }
                    });
                }
                let before = routing.input.clone();
                devices(ui, "Microphone", &mut routing.input, &status.inputs, "System default");
                if routing.input != before && routing.auto_gain {
                    routing.gain = None; // learn the new one
                }
            });
        });
        level_meter(ui, "Input level", meters.input.get(), None);
        if let Some(problem) = &status.problems[INPUT] {
            warning(ui, problem);
            return;
        }
        ui.horizontal(|ui| {
            readout(ui, meters.input.get());
            let mut gain = meters.mic_gain.get();
            let automatic = ui.checkbox(&mut routing.auto_gain, "Automatic level").on_hover_text(
                "Brings your voice to the right level. It learns from your voice only, never from noise.\n\
                 With a new microphone, talk for a few seconds. To learn again, switch it off and on.",
            );
            if automatic.changed() {
                routing.gain = (!routing.auto_gain).then(|| gain.round()); // go on from where it was
            }
            ui.add_enabled_ui(!routing.auto_gain, |ui| {
                let value = if routing.auto_gain { &mut gain } else { routing.gain.get_or_insert(0.0) };
                slider(ui, "Microphone gain", value, linear(LEAST, MOST, " dB", 0));
            });
        });
    }

    fn output(&mut self, ui: &mut Ui, status: &Status) {
        let level = self.engine.shared.meters.output.get();
        ui.horizontal(|ui| {
            ui.heading("Send to");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                devices(ui, "Send to", &mut self.state.routing.output, &status.outputs, "Nowhere");
            });
        });
        level_meter(ui, "Output level", level, None);
        if let Some(problem) = &status.problems[OUTPUT] {
            warning(ui, problem);
            return;
        }
        let chosen = status.outputs.iter().find(|e| Some(&e.id) == self.state.routing.output.as_ref());
        ui.horizontal(|ui| {
            readout(ui, level);
            if let Some(cable) = chosen.filter(|e| e.is_virtual_cable()) {
                let text = format!("In other apps, pick “{}”.", cable.microphone_name());
                ui.add(Label::new(RichText::new(text).color(TEXT)).truncate())
                    .on_hover_text(format!(
                        "A game without a microphone setting uses the default one of Windows. Choose it there.\nYour voice gets there about {:.0} ms late.",
                        self.delay(OUTPUT)
                    ));
            }
        });
    }

    /// Without a virtual cable, no other app can use the result. Says what to do about it.
    fn cable_notice(&mut self, ui: &mut Ui, status: &Status) {
        let routing = &mut self.state.routing;
        if let Some(download) = self.fetching.take_if(|download| download.is_finished()) {
            let opened = download.join().unwrap_or_else(|_| Err(std::io::Error::other("It stopped unexpectedly."))).and_then(open);
            if opened.is_ok() {
                // Windows may make the cable its default for everything. Stay with today's devices.
                let default = |list: &[Endpoint]| list.iter().find(|e| e.default).map(|e| e.id.clone());
                routing.input = routing.input.take().or_else(|| default(&status.inputs));
                routing.monitor = routing.monitor.take().or_else(|| default(&status.outputs));
                routing.take_cable = true;
            }
            self.setup = Some(opened.map_err(|e| format!("VB-CABLE can't be set up: {e}")));
        }
        let cable = cable(&status.outputs);
        let swallowed = routing.output.is_some() && status.outputs.iter().any(Endpoint::swallows_sound);
        let started = matches!(self.setup, Some(Ok(())));
        if !status.ready || (routing.output.is_some() && !swallowed && !started) {
            return;
        }
        Frame::new().fill(HELD.gamma_multiply(0.12)).corner_radius(8).inner_margin(egui::Margin::symmetric(16, 8)).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.set_width(ui.available_width());
                if swallowed {
                    ui.label("Windows plays all sound into the cable now, so you can't hear it. Choose your headphones again.");
                    if ui.button("Open sound settings").clicked() {
                        let _ = open("ms-settings:sound");
                    }
                    return;
                }
                if self.fetching.is_some() {
                    ui.label("Downloading VB-CABLE from VB-Audio…");
                    return;
                }
                match (&self.setup, cable) {
                    (Some(Ok(())), _) => {
                        ui.label("Press “Install Driver” in VB-Audio's window, then restart the computer.");
                    }
                    (_, Some(cable)) => {
                        ui.label("Other apps don't get the processed microphone yet.");
                        if ui.add(Button::new(format!("Send it to {}", cable.name)).fill(ACCENT)).clicked() {
                            routing.output = Some(cable.id.clone());
                        }
                    }
                    (Some(Err(problem)), None) => warning(ui, problem),
                    (None, None) => {
                        ui.label("Discord, OBS and games need a virtual cable to pick up the processed microphone.");
                    }
                }
                if cable.is_some() {
                    return;
                }
                let help =
                    "Downloads VB-Audio's setup and opens it. Windows asks for permission.\nThe computer has to restart afterwards.\nWindows then lists one more speaker and one more microphone.";
                let name = if started { "Open it again" } else { "Set up VB-CABLE" };
                if cfg!(windows) && ui.add(Button::new(name).fill(ACCENT)).on_hover_text(help).clicked() {
                    self.fetching = Some(thread::spawn(cable::fetch));
                }
                ui.hyperlink_to("Donationware by VB-Audio: www.vb-cable.com", "https://www.vb-cable.com")
                    .on_hover_text("VB-CABLE is free to use and not open source. All participations are welcome.");
            });
        });
        ui.add_space(GAP);
    }

    fn noise_cancellation(&mut self, ui: &mut Ui, status: &Status) {
        let ai = &mut self.state.settings.ai;
        let cut = if ai.on { self.engine.shared.meters.ai_cut.get() } else { 0.0 };
        let help = "Three AI models work together: DeepFilterNet3 takes the noise out, RNNoise keeps held words whole,\n\
                    and Earshot checks that a voice is left. They run on this computer only, on the processor. Adds 30 ms of delay.\n\
                    Lower strengths leave some of the room in, which sounds more natural.";
        header(ui, "AI noise cancellation", help, Some(&mut ai.on), |ui| cut_label(ui, cut));

        let level = self.engine.shared.meters.input.get();
        self.history.remove(0);
        self.history.push((level, level - cut));
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::hover());
        let step = rect.width() / HISTORY as f32;
        for (i, (before, after)) in self.history.iter().enumerate() {
            let x = rect.left() + (i as f32 + 0.5) * step;
            for (db, color) in [(before, HELD.gamma_multiply(0.4)), (after, SIGNAL)] {
                let half = (remap(*db, -65.0..=-5.0, 0.0..=1.0).clamp(0.0, 1.0) * rect.height() / 2.0).max(0.75);
                ui.painter().vline(x, rect.center().y - half..=rect.center().y + half, Stroke::new(step * 0.55, color));
            }
        }
        ui.add_enabled_ui(ai.on, |ui| setting(ui, "Strength", &mut ai.strength, linear(0.0, 100.0, " %", 0)));

        if cfg!(windows) {
            let help = "Takes what your PC plays out of your microphone: friends, music and games. Works without the AI.\n\
                        It listens to every device your apps play on and learns your room, which takes a few seconds of sound.\n\
                        Adds 10 ms of delay. Leave it off with headphones.";
            ui.horizontal(|ui| {
                toggle(ui, &mut self.state.routing.remove_speakers, "Echo cancellation").on_hover_text(help);
                ui.label("Echo cancellation").on_hover_text(help);
                if let Some(problem) = &status.problems[SPEAKERS] {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(RichText::new("Not working").color(HELD)).on_hover_text(problem);
                    });
                }
            });
        }
    }

    fn noise_reduction(&mut self, ui: &mut Ui) {
        let set = &mut self.state.settings.reduction;
        let cut = if set.background_on || set.impact_on { self.engine.shared.meters.reduction_cut.get() } else { 0.0 };
        let help = "Works without AI, alone or after the noise cancellation. Adds 10 ms of delay.\n\
                    Background learns steady noise, such as fans, and turns it down by up to this much.\n\
                    Impact softens key presses and mouse clicks while you don't speak.";
        header(ui, "Noise reduction", help, None, |ui| cut_label(ui, cut));
        for (name, on, value, scale) in [
            ("Background", &mut set.background_on, &mut set.background, linear(0.0, 30.0, " dB", 0)),
            ("Impact", &mut set.impact_on, &mut set.impact, linear(0.0, 100.0, " %", 0)),
        ] {
            ui.horizontal(|ui| {
                toggle(ui, on, name);
                ui.add_enabled_ui(*on, |ui| setting(ui, name, value, scale));
            });
        }
    }

    fn gate(&mut self, ui: &mut Ui) {
        let set = &mut self.state.settings.gate;
        let meters = &self.engine.shared.meters;
        let help = "Silence while the level stays below the threshold.\nHold keeps it open between words. It closes 4 dB below the level it opens at.";
        let (state, color) = match set.on {
            false => ("", DIM),
            true if meters.gate_open.get() > 0.5 => ("Open", SIGNAL),
            true => ("Closed", HELD),
        };
        header(ui, "Noise gate", help, Some(&mut set.on), |ui| _ = ui.label(RichText::new(state).color(color)));
        ui.add_enabled_ui(set.on, |ui| {
            let threshold = if set.auto { meters.gate_threshold.get() } else { set.threshold };
            let level = if set.on { meters.gate_level.get() } else { -100.0 };
            level_meter(ui, "Gate level", level, set.on.then_some(threshold));
            if ui.checkbox(&mut set.auto, "Find the threshold automatically").changed() && !set.auto {
                set.threshold = threshold.clamp(-80.0, 0.0).round(); // go on from where it was
            }
            ui.add_enabled_ui(!set.auto, |ui| {
                let mut shown = threshold;
                setting(ui, "Threshold", if set.auto { &mut shown } else { &mut set.threshold }, linear(-80.0, 0.0, " dB", 0));
            });
            setting(ui, "Attack", &mut set.attack, logarithmic(0.1, 100.0, " ms", 1));
            setting(ui, "Hold", &mut set.hold, linear(0.0, 1000.0, " ms", 0));
            setting(ui, "Release", &mut set.release, logarithmic(5.0, 1000.0, " ms", 0));
        });
    }

    fn equalizer(&mut self, ui: &mut Ui) {
        let eq = &mut self.state.settings.eq;
        let help = "Drag a point to change its frequency and gain. Scroll on it to make it wider or narrower. Double-click sets it to 0 dB.\n\
                    The green area is what is sent right now.";
        header(ui, "Equalizer", help, Some(&mut eq.on), |ui| {
            self.eq_presets.show(ui, "EQ preset", &mut self.state.eq_preset, &mut eq.bands);
        });
        let height = ui.available_height() - 2.0 * (26.0 + ui.spacing().item_spacing.y);
        let meters = &self.engine.shared.meters;
        let loud = std::array::from_fn(|i| if eq.on { meters.eq_loud[i].get() } else { 0.0 });
        ui.add_enabled_ui(eq.on, |ui| {
            eq_graph::graph(ui, &mut eq.bands, loud, &mut self.band, &self.spectrum, height);
            eq_graph::editor(ui, eq, &mut self.band);
        });
    }

    fn compressor(&mut self, ui: &mut Ui) {
        let set = &mut self.state.settings.compressor;
        let cut = if set.on { self.engine.shared.meters.compressor_cut.get() } else { 0.0 };
        let help = "Evens out loud and quiet speech: turns down what is above the threshold, then makeup gain lifts everything.\n\
                    A limiter after it always keeps the signal from clipping.";
        header(ui, "Compressor", help, Some(&mut set.on), |ui| cut_label(ui, cut));
        cut_meter(ui, "Compressor reduction", cut, 24.0);
        ui.add_enabled_ui(set.on, |ui| {
            ui.horizontal_top(|ui| {
                let (rect, _) = ui.allocate_exact_size(vec2(130.0, 130.0), Sense::hover());
                let p = ui.painter().with_clip_rect(rect);
                p.rect_filled(rect, 4.0, WELL);
                let at = |input: f32, output: f32| {
                    pos2(remap(input, -60.0..=0.0, rect.x_range()), remap(output, -60.0..=0.0, rect.bottom()..=rect.top()))
                };
                let output = |input| compressor_curve(input, set.threshold, set.ratio) + set.makeup;
                p.line_segment([at(-60.0, -60.0), at(0.0, 0.0)], Stroke::new(1.0, LINE));
                p.vline(at(set.threshold, 0.0).x, rect.y_range(), Stroke::new(1.0, LINE));
                p.line((-30..=0).map(|i| at(i as f32 * 2.0, output(i as f32 * 2.0))).collect(), Stroke::new(2.0, ACCENT));
                let level = self.engine.shared.meters.compressor_level.get().min(0.0);
                if set.on && level > -60.0 {
                    p.circle_filled(at(level, output(level)), 4.0, SIGNAL);
                }
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    setting(ui, "Threshold", &mut set.threshold, linear(-60.0, 0.0, " dB", 0));
                    setting(ui, "Ratio", &mut set.ratio, logarithmic(1.0, 20.0, " : 1", 1));
                    setting(ui, "Attack", &mut set.attack, logarithmic(0.1, 100.0, " ms", 1));
                    setting(ui, "Release", &mut set.release, logarithmic(5.0, 1000.0, " ms", 0));
                    setting(ui, "Makeup", &mut set.makeup, linear(0.0, 24.0, " dB", 1));
                });
            });
        });
    }

    fn monitoring(&mut self, ui: &mut Ui, status: &Status) {
        let help = "Plays the processed microphone to you, to check the settings.\nIt starts switched off, so a microphone near speakers can't howl by surprise.";
        header(ui, "Mic monitoring", help, Some(&mut self.state.routing.monitor_on), |_| {});
        let routing = &mut self.state.routing;
        devices(ui, "Monitor device", &mut routing.monitor, &status.outputs, "System default");
        setting(ui, "Volume", &mut routing.monitor_volume, linear(0.0, 100.0, " %", 0));
        if let Some(problem) = &status.problems[MONITOR] {
            warning(ui, problem);
        } else if status.running[MONITOR] {
            dim(ui, format!("You hear yourself about {:.0} ms late.", self.delay(MONITOR)));
        }
    }
}

/// Whether the app in front hides all of this window, which is in pixels of the screen.
#[cfg(windows)]
fn is_covered(window: egui::Rect) -> bool {
    use windows::Win32::{Foundation::RECT, UI::WindowsAndMessaging::*};
    let mut front = RECT::default();
    unsafe { GetWindowRect(GetForegroundWindow(), &mut front) }.is_ok()
        && egui::Rect::from_min_max(pos2(front.left as f32, front.top as f32), pos2(front.right as f32, front.bottom as f32))
            .contains_rect(window)
}

#[cfg(not(windows))]
fn is_covered(_: egui::Rect) -> bool {
    true
}

/// Opens a folder, a program or an address with the system.
fn open(target: impl AsRef<std::ffi::OsStr>) -> std::io::Result<()> {
    let opener = if cfg!(windows) {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    std::process::Command::new(opener).arg(target).spawn().map(drop)
}

fn readout(ui: &mut Ui, db: f32) {
    let text = if db <= -99.0 { "Silent".to_owned() } else { format!("{db:.0} dB").replace('-', "−") };
    ui.allocate_ui_with_layout(vec2(48.0, 24.0), Layout::left_to_right(Align::Center), |ui| {
        ui.set_min_width(48.0);
        dim(ui, text);
    });
}

fn warning(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).color(HELD));
}

/// Picks a device. `none` says what happens without a choice.
fn devices(ui: &mut Ui, name: &str, choice: &mut Option<String>, list: &[Endpoint], none: &str) {
    let current = match choice {
        None => none,
        Some(id) => list.iter().find(|e| e.id == *id).map_or("Disconnected device", |e| &e.name),
    };
    let width = ui.available_width().min(300.0);
    dropdown(ui, name, width, current, |ui| {
        ui.selectable_value(choice, None, none);
        for e in list {
            ui.selectable_value(choice, Some(e.id.clone()), &e.name);
        }
    });
}

/// The settings of the app itself. `tray` is whether there is a tray icon.
fn app_settings(ui: &mut Ui, state: &mut State, tray: bool, updates: &mut Updates, problem: &mut Option<String>) {
    fn line(ui: &mut Ui, enabled: bool, on: &mut bool, name: &str, help: &str) -> bool {
        let line = ui.add_enabled_ui(enabled, |ui| {
            ui.horizontal(|ui| {
                let changed = toggle(ui, on, name).changed();
                ui.label(name);
                changed
            })
        });
        line.response.on_hover_text(help);
        line.inner.inner
    }
    let button = ui.button("Settings");
    Popup::menu(&button).style(StyleModifier::default()).close_behavior(PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
        ui.set_width(270.0);
        ui.spacing_mut().item_spacing = vec2(8.0, 10.0);
        let start = autostart::get();
        let (mut on, mut hidden) = (start.is_some(), start == Some(true));
        let mut changed = line(ui, cfg!(windows), &mut on, "Start with Windows", "Opens MicStrip when you sign in.");
        hidden |= changed && tray; // the usual choice, right below to undo it
        changed |= line(ui, on && tray, &mut hidden, "Start in the tray", "When Windows starts MicStrip, its window stays hidden.");
        if changed {
            *problem = autostart::set(on.then_some(hidden)).err().map(|e| format!("Starting with Windows can't be changed: {e}"));
        }
        line(ui, tray, &mut state.close_to_tray, "Close to the tray", "The close button hides the window and MicStrip keeps working.");
        line(ui, tray, &mut state.minimize_to_tray, "Minimize to the tray", "The same for the minimize button.");
        ui.add_space(2.0);
        // Menus stretch text to both edges.
        ui.with_layout(Layout::top_down(Align::Min), |ui| {
            if cfg!(windows) {
                updates.show(ui);
            }
        });
    });
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        let mut show = asked_to_show();
        while let Some(click) = self.tray.as_ref().and_then(Tray::clicked) {
            match click {
                Click::Open => show = true,
                Click::Quit => {
                    self.quitting = true;
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                    ctx.request_repaint();
                }
            }
        }
        if !self.quitting && self.updates.poll() {
            self.quitting = true;
            ctx.send_viewport_cmd(ViewportCommand::Close);
            ctx.request_repaint();
        }
        let (closing, minimized) = ctx.input(|i| (i.viewport().close_requested(), i.viewport().minimized == Some(true)));
        if self.tray.is_some() && !self.quitting {
            if closing && self.state.close_to_tray {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                self.hide(ctx);
            } else if minimized && !self.hidden && self.state.minimize_to_tray {
                self.hide(ctx);
            }
        }
        if minimized && self.listening() {
            // Nothing is drawn now, so it couldn't go on, and the effects would stay off.
            self.voice_setup = None;
            self.engine.set_settings(&self.state.settings);
        }
        if show {
            self.hidden = false;
            ctx.send_viewport_cmd(ViewportCommand::Visible(true));
            ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(ViewportCommand::Focus);
        }

        // Here and not in the window, because after the cable's setup Windows may start MicStrip hidden.
        let before = self.state.routing.clone();
        if before.take_cable || before.hide_spare {
            let outputs = self.engine.shared.status.lock().unwrap().outputs.clone();
            if let Some(spare) = take_cable(&mut self.state.routing, &outputs) {
                let _ = cable::turn_off(&spare.id); // Without it, there is just one device too many.
            }
            if self.state.routing != before {
                self.engine.set_routing(&self.state.routing);
                self.save();
            }
        }
        ctx.request_repaint_after(Duration::from_secs(1)); // while minimized or hidden, only this runs
    }

    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        let (before, listened) = (self.state.clone(), self.listening());
        let status = self.engine.shared.status.lock().unwrap().clone();
        let seconds = ui.input(|i| i.stable_dt).min(0.1);
        self.spectrum.update(&self.engine.shared.meters, seconds);

        CentralPanel::default().frame(Frame::new().fill(BACKGROUND).inner_margin(16)).show(ui, |ui| {
            ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                let width = ui.available_width();
                let bottom = ui.max_rect().bottom();
                ui.spacing_mut().item_spacing.y = 0.0;
                self.top_line(ui, &status);
                ui.add_space(GAP);
                self.voice_setup(ui, &status);
                ui.spacing_mut().item_spacing.x = GAP;
                ui.horizontal_top(|ui| {
                    let size = vec2((width - GAP) / 2.0, 112.0);
                    card(ui, size, |ui| self.microphone(ui, &status));
                    card(ui, size, |ui| self.output(ui, &status));
                });
                ui.add_space(GAP);
                self.cable_notice(ui, &status);

                // From left to right in the order of the signal: clean up, then shape.
                let height = (bottom - ui.cursor().top()).max(576.0);
                let right = width - LEFT - GAP;
                ui.horizontal_top(|ui| {
                    ui.vertical(|ui| {
                        ui.set_width(LEFT);
                        let (first, second) = (174.0, 134.0);
                        card(ui, vec2(LEFT, first), |ui| self.noise_cancellation(ui, &status));
                        ui.add_space(GAP);
                        card(ui, vec2(LEFT, second), |ui| self.noise_reduction(ui));
                        ui.add_space(GAP);
                        card(ui, vec2(LEFT, height - first - second - 2.0 * GAP), |ui| self.gate(ui));
                    });
                    ui.vertical(|ui| {
                        ui.set_width(right);
                        let lower = 216.0;
                        card(ui, vec2(right, height - lower - GAP), |ui| self.equalizer(ui));
                        ui.add_space(GAP);
                        ui.horizontal_top(|ui| {
                            let monitor = 270.0;
                            card(ui, vec2(right - monitor - GAP, lower), |ui| self.compressor(ui));
                            card(ui, vec2(monitor, lower), |ui| self.monitoring(ui, &status));
                        });
                    });
                });
            });
        });

        let changed = self.state.settings != before.settings;
        if changed && self.listening() {
            self.voice_setup = None; // whoever changes something now doesn't want to wait for it
        }
        if changed || self.listening() != listened {
            let settings = self.state.settings;
            self.engine.set_settings(&if self.listening() { VoiceSetup::bare(&settings) } else { settings });
        }
        if self.state.routing != before.routing {
            self.engine.set_routing(&self.state.routing);
        }
        if self.state != before {
            self.changed = Instant::now();
        } else if self.state != self.saved && self.changed.elapsed() > Duration::from_secs(1) {
            self.save();
        }
        // Meters move at 30 frames per second, and at 5 while another app, such as a game, covers the window.
        // Nothing is drawn while minimized.
        let window = ui.input(|i| i.viewport().outer_rect.filter(|_| i.viewport().focused == Some(false)));
        let covered = window.is_some_and(|window| is_covered(window * ui.ctx().pixels_per_point()));
        ui.ctx().request_repaint_after(Duration::from_millis(if covered { 200 } else { 33 }));
    }

    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        self.save();
        if matches!(self.updates, Updates::Installed) {
            make_room();
            let _ = std::env::current_exe().and_then(|program| std::process::Command::new(program).spawn());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::Rect;
    use egui_kittest::{Harness, kittest::Queryable};

    #[test]
    fn presets_can_be_saved_chosen_and_deleted() {
        let folder = std::env::temp_dir().join(format!("micstrip-test-{}", std::process::id()));
        // SAFETY: no other test reads or writes the environment.
        unsafe { std::env::set_var("MICSTRIP_DIR", &folder) };

        let mut mine = Settings::default();
        mine.gate.hold = 321.0;
        let state = (Presets::<Settings>::new(), String::new(), mine);
        let mut h = Harness::new_ui_state(|ui, (presets, name, value)| presets.show(ui, "preset", name, value), state);
        h.run();

        h.get_by_label("Save preset").click();
        h.run();
        h.get_by_role(egui::Role::TextInput).type_text("Mine: loud/clear");
        h.run();
        h.get_by_label("Save").click();
        h.run();
        assert_eq!(h.state().1, "Mine loudclear");

        for (name, expected) in [("Broadcast", 150.0), ("Mine loudclear", 321.0)] {
            h.get_by_role(egui::Role::ComboBox).click();
            h.run();
            h.get_by_label(name).click();
            h.run();
            assert_eq!((h.state().1.as_str(), h.state().2.gate.hold), (name, expected));
        }

        h.get_by_label("More for presets").click();
        h.run();
        h.get_by_label("Delete “Mine loudclear”").click();
        h.run();
        assert_eq!(h.state().2, mine, "deleting a preset keeps the current settings");
        assert!(crate::settings::load_presets::<Settings>().is_empty());
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    #[cfg(windows)]
    fn the_app_settings_reach_windows_and_the_file() {
        const PLACE: &str = "Software\\MicStrip test"; // see autostart.rs
        let mut h = Harness::new_ui_state(
            |ui, (state, problem)| app_settings(ui, state, true, &mut Updates::default(), problem),
            (State::default(), None),
        );
        h.run();
        let click = |h: &mut Harness<'_, (State, Option<String>)>, name| {
            h.get_by_role_and_label(egui::Role::Switch, name).click();
            h.run();
            assert_eq!(h.state().1, None);
        };
        h.get_by_label("Settings").click();
        h.run();
        assert_eq!(autostart::get(), None);
        click(&mut h, "Start in the tray"); // greyed out until it starts at all
        assert_eq!(autostart::get(), None);
        click(&mut h, "Start with Windows");
        assert_eq!(autostart::get(), Some(true));
        click(&mut h, "Start in the tray");
        assert_eq!(autostart::get(), Some(false));

        // Switched off in the Task Manager, and on again here
        let task_manager = windows_registry::CURRENT_USER.create(format!("{PLACE}\\Approved")).unwrap();
        task_manager.set_bytes("MicStrip", windows_registry::Type::Bytes, &[3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]).unwrap();
        h.run();
        assert_eq!(autostart::get(), None);
        click(&mut h, "Start with Windows");
        assert_eq!(autostart::get(), Some(true));
        click(&mut h, "Start with Windows");
        assert_eq!(autostart::get(), None);
        windows_registry::CURRENT_USER.remove_tree(PLACE).unwrap();

        click(&mut h, "Close to the tray");
        assert_eq!(h.state().0, State { close_to_tray: true, ..State::default() });
    }

    #[test]
    fn eq_bands_follow_the_mouse() {
        let state = (Settings::default().eq.bands, 0, eq_graph::Spectrum::new());
        let mut h = Harness::builder()
            .with_size([800.0, 400.0])
            .build_ui_state(|ui, (bands, selected, spectrum)| eq_graph::graph(ui, bands, [0.0; 10], selected, spectrum, 380.0), state);
        h.run();
        let at = h.get_by_label("Band 6: 1 kHz, 0.0 dB").rect().center();
        h.drag_at(at);
        h.run();
        h.hover_at(at + vec2(100.0, -60.0));
        h.run();
        h.drop_at(at + vec2(100.0, -60.0));
        h.run();
        let (bands, selected, _) = h.state();
        assert_eq!(*selected, 5);
        assert!(bands[5].freq > 2000.0 && bands[5].gain > 4.0, "{:?}", bands[5]);

        // The handle is where the band is now, and scrolling on it changes its width.
        let place: Rect = h.get_by_label_contains("Band 6").rect();
        assert!(place.contains(at + vec2(100.0, -60.0)));
        h.hover_at(place.center());
        h.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: vec2(0.0, 100.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: Default::default(),
        });
        h.run();
        assert!(h.state().0[5].q > 0.9, "{:?}", h.state().0[5]);
    }
}
