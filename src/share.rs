//! Load orders as a short text code that can be pasted to a friend.

use crate::launcher;
use crate::profiles::{apply_load_order, enabled_ids};
use crate::BetterRuncherApp;
use eframe::egui;

// '|' cannot appear in a Windows filename, so it is safe around local pack names.
const PREFIX: &str = "BR1|";

pub fn encode(ids: &[String]) -> String {
    format!("{PREFIX}{}", ids.join("|"))
}

/// Codes come from other people, so anything that is not a Workshop number or a plain
/// local pack name is rejected.
pub fn decode(code: &str) -> Result<Vec<String>, String> {
    let body = code
        .trim()
        .strip_prefix(PREFIX)
        .ok_or("That is not a Better Runcher load-order code.")?;
    let ids: Vec<String> = body
        .split('|')
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    let valid = |id: &String| match id.strip_prefix("local:") {
        Some(name) => !name.contains(['/', '\\', ':', '"']) && name.ends_with(".pack"),
        None => id.chars().all(|c| c.is_ascii_digit()),
    };
    if ids.is_empty() || !ids.iter().all(valid) {
        return Err("The load-order code is damaged.".to_string());
    }
    Ok(ids)
}

#[derive(Default)]
pub struct ShareUi {
    open: bool,
    input: String,
    error: String,
    missing: Vec<String>,
}

impl BetterRuncherApp {
    pub(crate) fn share_controls(&mut self, ui: &mut egui::Ui) {
        if ui.button("Copy load order").clicked() {
            let ids = enabled_ids(&self.mods);
            self.status_msg = format!("Copied a code for {} mods", ids.len());
            ui.ctx().copy_text(encode(&ids));
        }
        if ui.button("Paste load order...").clicked() {
            self.share = ShareUi {
                open: true,
                ..Default::default()
            };
        }
    }

    pub(crate) fn share_window(&mut self, ctx: &egui::Context) {
        if !self.share.open {
            return;
        }
        let mut open = true;
        let mut apply = false;
        egui::Window::new("Paste load order")
            .open(&mut open)
            .collapsible(false)
            .default_width(420.0)
            .show(ctx, |ui| {
                ui.label("Paste a code a friend copied from Better Runcher:");
                ui.add(
                    egui::TextEdit::multiline(&mut self.share.input)
                        .desired_rows(4)
                        .desired_width(f32::INFINITY),
                );
                apply = ui.button("Apply").clicked();
                if !self.share.error.is_empty() {
                    ui.colored_label(egui::Color32::LIGHT_RED, &self.share.error);
                }
                if !self.share.missing.is_empty() {
                    ui.separator();
                    ui.label("Applied, but you do not have these:");
                    egui::ScrollArea::vertical()
                        .max_height(200.0)
                        .show(ui, |ui| {
                            for id in &self.share.missing {
                                if let Some(name) = id.strip_prefix("local:") {
                                    ui.label(format!("{name} (local pack, ask your friend)"));
                                } else if ui.button(format!("Open Workshop item {id}")).clicked() {
                                    launcher::open_workshop_page(id);
                                }
                            }
                        });
                }
            });
        self.share.open = open;
        if apply {
            match decode(&self.share.input) {
                Ok(ids) => {
                    self.share.error.clear();
                    self.share.missing = apply_load_order(&mut self.mods, &ids);
                    self.profiles.active = None;
                    self.dirty = true;
                    let found = ids.len() - self.share.missing.len();
                    self.status_msg = format!("Applied {found} of {} mods", ids.len());
                }
                Err(e) => self.share.error = e,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_and_rejects_bad_input() {
        let ids = vec!["123".to_string(), "local:my mod, v2.pack".to_string()];
        assert_eq!(decode(&encode(&ids)).unwrap(), ids);
        assert!(decode("hello").is_err());
        assert!(decode("BR1|12&calc").is_err());
        assert!(decode(r"BR1|local:..\x.pack").is_err());
        assert!(decode("BR1|").is_err());
    }
}
