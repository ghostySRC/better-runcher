//! Named sets of enabled mods, in load order.

use crate::mods::{app_state_path, WorkshopMod};
use crate::BetterRuncherApp;
use eframe::egui;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Profile {
    pub name: String,
    pub ids: Vec<String>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct ProfileStore {
    pub profiles: Vec<Profile>,
}

impl ProfileStore {
    /// Add a profile, or replace the one with the same name.
    pub fn upsert(&mut self, name: &str, ids: Vec<String>) {
        match self
            .profiles
            .iter_mut()
            .find(|p| p.name.eq_ignore_ascii_case(name))
        {
            Some(p) => p.ids = ids,
            None => self.profiles.push(Profile {
                name: name.to_string(),
                ids,
            }),
        }
    }
}

pub fn enabled_ids(mods: &[WorkshopMod]) -> Vec<String> {
    mods.iter()
        .filter(|m| m.enabled)
        .map(|m| m.steam_id.clone())
        .collect()
}

/// Enable exactly `ids`, in that order. Returns the ids that are not installed.
pub fn apply_load_order(mods: &mut [WorkshopMod], ids: &[String]) -> Vec<String> {
    let order: HashMap<&str, usize> = ids
        .iter()
        .enumerate()
        .map(|(i, id)| (id.as_str(), i))
        .collect();
    for m in mods.iter_mut() {
        m.enabled = order.contains_key(m.steam_id.as_str());
    }
    mods.sort_by_key(|m| {
        order
            .get(m.steam_id.as_str())
            .copied()
            .unwrap_or(usize::MAX)
    });
    ids.iter()
        .filter(|id| !mods.iter().any(|m| &m.steam_id == *id))
        .cloned()
        .collect()
}

#[derive(Default)]
pub struct ProfileUi {
    store: ProfileStore,
    pub active: Option<String>,
    name_input: String,
}

impl ProfileUi {
    pub fn load() -> Self {
        let store = fs::read_to_string(app_state_path().with_file_name("profiles.json"))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        Self {
            store,
            ..Default::default()
        }
    }

    /// Follow an undo or redo. A profile deleted since then is not brought back.
    pub fn set_active(&mut self, name: Option<String>) {
        let name = name.filter(|n| self.store.profiles.iter().any(|p| &p.name == n));
        if name != self.active {
            // Otherwise "Save profile" would overwrite the profile just left.
            self.name_input = name.clone().unwrap_or_default();
            self.active = name;
        }
    }

    fn save(&self) -> Result<(), String> {
        let path = app_state_path().with_file_name("profiles.json");
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let json = serde_json::to_string_pretty(&self.store).map_err(|e| e.to_string())?;
        fs::write(path, json).map_err(|e| format!("Failed to write profiles: {e}"))
    }
}

impl BetterRuncherApp {
    pub(crate) fn profile_controls(&mut self, ui: &mut egui::Ui) {
        let mut pick = None;
        ui.label("Profile:");
        egui::ComboBox::from_id_salt("profile_combo")
            .selected_text(self.profiles.active.as_deref().unwrap_or("(none)"))
            .show_ui(ui, |ui| {
                for p in &self.profiles.store.profiles {
                    let selected = self.profiles.active.as_deref() == Some(p.name.as_str());
                    if ui.selectable_label(selected, &p.name).clicked() {
                        pick = Some(p.clone());
                    }
                }
            });
        if let Some(p) = pick {
            let missing = apply_load_order(&mut self.mods, &p.ids);
            self.dirty = true;
            self.status_msg = format!("Loaded profile \"{}\"", p.name);
            if !missing.is_empty() {
                self.status_msg
                    .push_str(&format!(" ({} mod(s) not installed)", missing.len()));
            }
            self.profiles.name_input = p.name.clone();
            self.profiles.active = Some(p.name);
        }

        ui.add(
            egui::TextEdit::singleline(&mut self.profiles.name_input)
                .hint_text("Profile name")
                .desired_width(140.0),
        );
        let name = self.profiles.name_input.trim().to_string();
        if ui
            .add_enabled(!name.is_empty(), egui::Button::new("Save profile"))
            .clicked()
        {
            self.profiles.store.upsert(&name, enabled_ids(&self.mods));
            self.status_msg = match self.profiles.save() {
                Ok(()) => format!("Saved profile \"{name}\""),
                Err(e) => e,
            };
            self.profiles.active = Some(name);
        }
        if let Some(active) = self.profiles.active.clone() {
            if ui.button("Delete profile").clicked() {
                self.profiles.store.profiles.retain(|p| p.name != active);
                self.status_msg = match self.profiles.save() {
                    Ok(()) => format!("Deleted profile \"{active}\""),
                    Err(e) => e,
                };
                self.profiles.active = None;
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::mods::PackType;

    pub(crate) fn dummy(id: &str, enabled: bool) -> WorkshopMod {
        WorkshopMod {
            steam_id: id.into(),
            title: id.into(),
            pack_name: format!("{id}.pack"),
            pack_path: None,
            workshop_dir: Default::default(),
            is_legacy: false,
            pack_type: PackType::Mod,
            enabled,
            file_size: 0,
            time_updated: 0,
            description: String::new(),
            in_game_data: false,
        }
    }

    #[test]
    fn apply_load_order_sets_order_and_reports_missing() {
        let mut mods = vec![dummy("a", true), dummy("b", false), dummy("c", false)];
        let ids = ["c".to_string(), "gone".to_string(), "b".to_string()];
        assert_eq!(apply_load_order(&mut mods, &ids), vec!["gone"]);
        assert_eq!(enabled_ids(&mods), vec!["c", "b"]);
        assert!(!mods[2].enabled);
    }
}
