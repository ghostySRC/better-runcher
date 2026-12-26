//! Undo and redo for changes to which mods are enabled and in what order.

use crate::mods::{sort_enabled_first, WorkshopMod};
use crate::{ActiveTab, BetterRuncherApp};
use eframe::egui;
use std::collections::{HashMap, HashSet};

const LIMIT: usize = 100;

#[derive(Clone)]
struct Snapshot {
    mods: Vec<(String, bool)>,
    profile: Option<String>,
}

impl Snapshot {
    fn take(mods: &[WorkshopMod], profile: Option<&str>) -> Self {
        Self {
            mods: mods
                .iter()
                .map(|m| (m.steam_id.clone(), m.enabled))
                .collect(),
            profile: profile.map(str::to_string),
        }
    }

    fn matches(&self, mods: &[WorkshopMod]) -> bool {
        self.mods.len() == mods.len()
            && self
                .mods
                .iter()
                .zip(mods)
                .all(|((id, on), m)| *on == m.enabled && *id == m.steam_id)
    }

    fn same_mods(&self, mods: &[WorkshopMod]) -> bool {
        let ids: HashSet<&str> = self.mods.iter().map(|(id, _)| id.as_str()).collect();
        self.mods.len() == mods.len() && mods.iter().all(|m| ids.contains(m.steam_id.as_str()))
    }

    /// Mods installed since the snapshot keep their state and go last in their group.
    fn apply(&self, mods: &mut [WorkshopMod]) {
        let known: HashMap<&str, (usize, bool)> = self
            .mods
            .iter()
            .enumerate()
            .map(|(i, (id, on))| (id.as_str(), (i, *on)))
            .collect();
        for m in mods.iter_mut() {
            if let Some((_, on)) = known.get(m.steam_id.as_str()) {
                m.enabled = *on;
            }
        }
        mods.sort_by_key(|m| {
            known
                .get(m.steam_id.as_str())
                .map_or(usize::MAX, |(i, _)| *i)
        });
        sort_enabled_first(mods);
    }
}

#[derive(Default)]
pub struct History {
    current: Option<Snapshot>,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
}

impl History {
    /// Compare the list with the last known one and record a step if the user changed it.
    /// Mods appearing or disappearing on refresh is not a step.
    fn observe(&mut self, mods: &[WorkshopMod], profile: Option<&str>) {
        if let Some(current) = &mut self.current {
            if current.matches(mods) {
                if current.profile.as_deref() != profile {
                    current.profile = profile.map(str::to_string);
                }
                return;
            }
        }
        let next = Snapshot::take(mods, profile);
        if let Some(previous) = self.current.replace(next) {
            if previous.same_mods(mods) {
                self.undo.push(previous);
                if self.undo.len() > LIMIT {
                    self.undo.remove(0);
                }
                self.redo.clear();
            }
        }
    }

    /// Step back, or forward. Returns the profile that was active then.
    fn step(&mut self, mods: &mut [WorkshopMod], forward: bool) -> Option<Option<String>> {
        let (from, to) = if forward {
            (&mut self.redo, &mut self.undo)
        } else {
            (&mut self.undo, &mut self.redo)
        };
        let target = from.pop()?;
        to.extend(self.current.take());
        target.apply(mods);
        let profile = target.profile;
        self.current = Some(Snapshot::take(mods, profile.as_deref()));
        Some(profile)
    }
}

impl BetterRuncherApp {
    pub(crate) fn track_changes(&mut self, ctx: &egui::Context) {
        if self.bisect.is_some() {
            // The crash finder changes the list itself and restores it when it ends.
            self.history.current = None;
            return;
        }
        self.history
            .observe(&self.mods, self.profiles.active.as_deref());

        if self.active_tab != ActiveTab::Mods || ctx.wants_keyboard_input() {
            return;
        }
        use egui::{Key, Modifiers};
        // Ctrl+Shift+Z also matches Ctrl+Z, so it has to be checked first.
        let (redo, undo) = ctx.input_mut(|i| {
            (
                i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z)
                    || i.consume_key(Modifiers::COMMAND, Key::Y),
                i.consume_key(Modifiers::COMMAND, Key::Z),
            )
        });
        if redo || undo {
            self.step_history(redo);
        }
    }

    fn step_history(&mut self, forward: bool) {
        if let Some(profile) = self.history.step(&mut self.mods, forward) {
            self.profiles.set_active(profile);
            self.dirty = true;
            self.status_msg = if forward {
                "Redid the last undone change to the mod list."
            } else {
                "Undid the last change to the mod list."
            }
            .to_string();
        }
    }

    pub(crate) fn undo_controls(&mut self, ui: &mut egui::Ui) {
        let ready = self.bisect.is_none();
        if ui
            .add_enabled(
                ready && !self.history.undo.is_empty(),
                egui::Button::new("Undo"),
            )
            .on_hover_text("Ctrl+Z")
            .clicked()
        {
            self.step_history(false);
        }
        if ui
            .add_enabled(
                ready && !self.history.redo.is_empty(),
                egui::Button::new("Redo"),
            )
            .on_hover_text("Ctrl+Y")
            .clicked()
        {
            self.step_history(true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profiles::tests::dummy;

    fn show(mods: &[WorkshopMod]) -> String {
        mods.iter()
            .map(|m| {
                if m.enabled {
                    m.steam_id.to_uppercase()
                } else {
                    m.steam_id.clone()
                }
            })
            .collect()
    }

    #[test]
    fn undoes_and_redoes_enabled_state_order_and_profile() {
        let mut mods = vec![dummy("b", true), dummy("a", true), dummy("c", false)];
        let mut history = History::default();
        history.observe(&mods, Some("FotS"));
        assert!(history.step(&mut mods, false).is_none());

        for m in &mut mods {
            m.enabled = false;
        }
        history.observe(&mods, None);
        history.observe(&mods, None);
        mods.swap(0, 2);
        history.observe(&mods, None);
        assert_eq!(show(&mods), "cab");

        assert_eq!(history.step(&mut mods, false), Some(None));
        assert_eq!(show(&mods), "bac");
        assert_eq!(history.step(&mut mods, false), Some(Some("FotS".into())));
        assert_eq!(show(&mods), "BAc");
        assert!(history.step(&mut mods, false).is_none());

        history.step(&mut mods, true);
        history.step(&mut mods, true);
        assert_eq!(show(&mods), "cab");
        assert!(history.step(&mut mods, true).is_none());

        // A new change after an undo drops the redo steps.
        history.step(&mut mods, false);
        mods[2].enabled = true;
        sort_enabled_first(&mut mods);
        history.observe(&mods, None);
        assert!(history.step(&mut mods, true).is_none());
    }

    #[test]
    fn newly_installed_mods_are_not_a_step_and_survive_undo() {
        let mut mods = vec![dummy("a", true), dummy("b", false)];
        let mut history = History::default();
        history.observe(&mods, None);
        mods[0].enabled = false;
        history.observe(&mods, None);
        mods.insert(0, dummy("n", true));
        history.observe(&mods, None);
        assert_eq!(history.undo.len(), 1);

        history.step(&mut mods, false);
        assert_eq!(show(&mods), "ANb");
    }
}
