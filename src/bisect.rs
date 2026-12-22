//! Find the mod that causes a crash by testing half of the suspects at a time.

use crate::mods::app_state_path;
use crate::profiles::{apply_load_order, enabled_ids};
use crate::BetterRuncherApp;
use eframe::egui;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Bisect {
    /// The load order to restore afterwards.
    pub original: Vec<String>,
    /// Mods already shown not to cause the crash. They stay on so dependencies still work.
    cleared: Vec<String>,
    pub suspects: Vec<String>,
}

impl Bisect {
    pub fn new(original: Vec<String>) -> Option<Self> {
        (original.len() > 1).then(|| Self {
            suspects: original.clone(),
            cleared: Vec::new(),
            original,
        })
    }

    fn testing(&self) -> &[String] {
        &self.suspects[..self.suspects.len().div_ceil(2)]
    }

    pub fn culprit(&self) -> Option<&str> {
        match self.suspects.as_slice() {
            [only] => Some(only),
            _ => None,
        }
    }

    /// The mods to enable for the next test run, in their original order.
    pub fn load_order(&self) -> Vec<String> {
        let on: HashSet<&String> = self.cleared.iter().chain(self.testing()).collect();
        self.original
            .iter()
            .filter(|id| on.contains(id))
            .cloned()
            .collect()
    }

    pub fn record(&mut self, crashed: bool) {
        let half = self.testing().len();
        if crashed {
            self.suspects.truncate(half);
        } else {
            self.cleared.extend(self.suspects.drain(..half));
        }
    }
}

fn path() -> PathBuf {
    app_state_path().with_file_name("bisect.json")
}

/// A search survives restarting the app, which matters when the game takes the PC down.
pub fn load() -> Option<Bisect> {
    serde_json::from_str(&fs::read_to_string(path()).ok()?).ok()
}

fn store(search: Option<&Bisect>) -> Result<(), String> {
    let Some(search) = search else {
        let _ = fs::remove_file(path());
        return Ok(());
    };
    if let Some(parent) = path().parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let json = serde_json::to_string_pretty(search).map_err(|e| e.to_string())?;
    fs::write(path(), json).map_err(|e| format!("Failed to save crash search: {e}"))
}

enum Action {
    Start,
    Result(bool),
    Stop,
}

impl BetterRuncherApp {
    pub(crate) fn render_bisect_ui(&mut self, ctx: &egui::Context) {
        let mut action = None;
        egui::TopBottomPanel::top("bisect_panel").show(ctx, |ui| {
            ui.add_space(4.0);
            ui.label(egui::RichText::new("Find the crashing mod").strong());
            match &self.bisect {
                None => {
                    ui.label(
                        "Turns off half of your enabled mods at a time until one is left. \
                         Your load order is restored afterwards.",
                    );
                    if ui.button("Start search").clicked() {
                        action = Some(Action::Start);
                    }
                }
                Some(search) => {
                    if let Some(id) = search.culprit() {
                        let name = self
                            .mods
                            .iter()
                            .find(|m| m.steam_id == id)
                            .map_or(id, |m| m.title.as_str());
                        ui.colored_label(
                            egui::Color32::KHAKI,
                            format!("Most likely cause: {name}"),
                        );
                        ui.label(
                            "This assumes one mod is at fault and that the crash happens every time.",
                        );
                        if ui.button("Restore my load order").clicked() {
                            action = Some(Action::Stop);
                        }
                    } else {
                        ui.label(format!(
                            "{} suspects left. {} mods are now ticked. Launch the game, do what \
                             made it crash, then say what happened.",
                            search.suspects.len(),
                            search.load_order().len()
                        ));
                        ui.horizontal(|ui| {
                            if ui.button("It crashed").clicked() {
                                action = Some(Action::Result(true));
                            }
                            if ui.button("It worked").clicked() {
                                action = Some(Action::Result(false));
                            }
                            if ui.button("Stop and restore").clicked() {
                                action = Some(Action::Stop);
                            }
                        });
                    }
                }
            }
            ui.add_space(4.0);
        });

        match action {
            Some(Action::Start) => match Bisect::new(enabled_ids(&self.mods)) {
                Some(search) => {
                    // Without a stored copy of the original order, do not touch the mods.
                    if let Err(e) = store(Some(&search)) {
                        self.status_msg = e;
                        return;
                    }
                    apply_load_order(&mut self.mods, &search.load_order());
                    self.bisect = Some(search);
                    self.dirty = true;
                }
                None => self.status_msg = "Enable at least two mods first.".to_string(),
            },
            Some(Action::Result(crashed)) => {
                if let Some(search) = &mut self.bisect {
                    search.record(crashed);
                    apply_load_order(&mut self.mods, &search.load_order());
                    self.dirty = true;
                    if let Err(e) = store(Some(search)) {
                        self.status_msg = e;
                    }
                }
            }
            Some(Action::Stop) => {
                if let Some(search) = self.bisect.take() {
                    apply_load_order(&mut self.mods, &search.original);
                    let _ = store(None);
                    self.save_all();
                }
            }
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_every_possible_culprit() {
        for count in 2..=20 {
            let ids: Vec<String> = (0..count).map(|i| i.to_string()).collect();
            for bad in &ids {
                let mut search = Bisect::new(ids.clone()).unwrap();
                let mut runs = 0;
                while search.culprit().is_none() {
                    let crashed = search.load_order().contains(bad);
                    search.record(crashed);
                    runs += 1;
                    assert!(runs <= 5);
                }
                assert_eq!(search.culprit(), Some(bad.as_str()));
            }
        }
        assert!(Bisect::new(vec!["a".into()]).is_none());
    }
}
