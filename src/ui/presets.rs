//! Choosing, saving and deleting presets. The same for full presets and EQ presets.

use super::{theme::*, widgets::dropdown};
use crate::settings::{Preset, delete_preset, file_name, folder, load_presets, save_preset};
use eframe::egui::{Button, Key, Popup, PopupCloseBehavior, RichText, Role, TextEdit, Ui, WidgetInfo, style::StyleModifier, vec2};

pub struct Presets<P> {
    saved: Vec<(String, P)>,
    /// What is typed in the save field
    typed: String,
    problem: Option<String>,
}

impl<P: Preset> Presets<P> {
    pub fn new() -> Self {
        Self { saved: load_presets(), typed: String::new(), problem: None }
    }

    fn find(&self, name: &str) -> Option<P> {
        let saved = self.saved.iter().find(|p| p.0 == name).map(|p| p.1);
        saved.or_else(|| P::built_in().iter().find(|p| p.0 == name).map(|p| p.1))
    }

    /// Saves a preset, over one that has the same name, and makes it the chosen one.
    pub fn store(&mut self, file: String, name: &mut String, value: &P) {
        match save_preset(&file, value) {
            Ok(()) => (*name, self.problem) = (file, None),
            Err(e) => self.problem = Some(format!("Not saved: {e}")),
        }
        self.saved = load_presets();
    }

    /// Shows the controls, for a layout that goes from right to left. `name` is the chosen preset
    /// and `value` what it sets.
    pub fn show(&mut self, ui: &mut Ui, label: &str, name: &mut String, value: &mut P) {
        let is_saved = self.saved.iter().any(|p| p.0 == *name);
        let named = |response: &eframe::egui::Response, name: &str| response.widget_info(|| WidgetInfo::labeled(Role::Button, true, name));
        let more = ui.button("•••").on_hover_text(format!("More for {label}s"));
        named(&more, &format!("More for {label}s"));
        Popup::menu(&more).style(StyleModifier::default()).show(|ui| {
            if ui.add_enabled(is_saved, Button::new(format!("Delete “{name}”"))).clicked() {
                self.problem = delete_preset::<P>(name).err().map(|e| format!("Not deleted: {e}"));
                self.saved = load_presets();
                if self.problem.is_none() {
                    name.clear();
                }
            }
            if ui.button("Open the presets folder").on_hover_text("Copy files here to add presets, or out of it to share yours.").clicked()
            {
                let path = folder().join(P::FOLDER);
                let _ = std::fs::create_dir_all(&path);
                self.problem = super::open(path).err().map(|e| e.to_string());
            }
            if ui.button("Read the folder again").clicked() {
                self.saved = load_presets();
            }
        });

        let save = ui.button("Save").on_hover_text(format!("Save the current settings as {label}"));
        named(&save, &format!("Save {label}"));
        if save.clicked() {
            self.typed = if is_saved { name.clone() } else { String::new() };
        }
        Popup::menu(&save).style(StyleModifier::default()).close_behavior(PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
            ui.set_width(220.0);
            let field = ui.add(TextEdit::singleline(&mut self.typed).hint_text("Name").margin(vec2(8.0, 5.0)).desired_width(f32::INFINITY));
            if save.clicked() {
                field.request_focus();
            }
            let entered = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            let file = file_name(&self.typed);
            let built_in = P::built_in().iter().any(|p| file.as_deref().is_some_and(|f| f.eq_ignore_ascii_case(p.0)));
            let exists = self.saved.iter().any(|p| Some(&p.0) == file.as_ref());
            let text = if exists { "Replace" } else { "Save" };
            let clicked = ui.add_enabled(file.is_some() && !built_in, Button::new(text).fill(ACCENT)).clicked();
            if built_in {
                ui.label(RichText::new("A built-in preset has this name.").color(HELD));
            }
            if let Some(file) = file.filter(|_| !built_in && (clicked || entered)) {
                self.store(file, name, value);
                ui.close();
            }
        });

        let current = self.find(name);
        let shown = match current {
            Some(preset) if preset == *value => name.clone(),
            Some(_) => format!("{name} (changed)"),
            None => "Custom".to_owned(),
        };
        let mut choose = |ui: &mut Ui, option: &str, preset: P| {
            if ui.selectable_label(option == name, option).clicked() {
                *name = option.to_owned();
                *value = preset;
            }
        };
        dropdown(ui, label, 190.0, &shown, |ui| {
            for (option, preset) in P::built_in() {
                choose(ui, option, preset);
            }
            if !self.saved.is_empty() {
                ui.separator();
            }
            for (option, preset) in &self.saved {
                choose(ui, option, *preset);
            }
        });
        if let Some(problem) = &self.problem {
            ui.label(RichText::new(problem).color(CLIP));
        }
    }
}
