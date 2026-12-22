//! Drag-and-drop reordering and multi-selection in the mod list.

use crate::mods::{sort_enabled_first, WorkshopMod};
use crate::BetterRuncherApp;
use eframe::egui;
use std::collections::HashSet;

/// What is being dragged: the id of the row the drag started on.
pub struct DragMod(pub String);

/// Move the `moving` mods, keeping their relative order, next to `target`.
/// Enabled mods stay above disabled ones. Returns whether anything changed.
pub fn move_mods(
    mods: &mut Vec<WorkshopMod>,
    moving: &HashSet<String>,
    target: &str,
    after: bool,
) -> bool {
    if moving.contains(target) {
        return false;
    }
    let before: Vec<String> = mods.iter().map(|m| m.steam_id.clone()).collect();
    let (taken, mut rest): (Vec<_>, Vec<_>) = std::mem::take(mods)
        .into_iter()
        .partition(|m| moving.contains(&m.steam_id));
    let at = rest
        .iter()
        .position(|m| m.steam_id == target)
        .map_or(rest.len(), |i| i + usize::from(after));
    rest.splice(at..at, taken);
    *mods = rest;
    sort_enabled_first(mods);
    before.iter().ne(mods.iter().map(|m| &m.steam_id))
}

#[derive(Default)]
pub struct Selection {
    pub ids: HashSet<String>,
}

impl BetterRuncherApp {
    /// Plain click selects one mod, Ctrl adds or removes, Shift selects a range.
    pub(crate) fn click_mod(&mut self, idx: usize, visible: &[usize], modifiers: egui::Modifiers) {
        let id = self.mods[idx].steam_id.clone();
        self.details.mark_seen(&self.mods[idx]);
        if modifiers.shift {
            let anchor = visible
                .iter()
                .position(|&i| Some(&self.mods[i].steam_id) == self.selected_id.as_ref());
            let here = visible.iter().position(|&i| i == idx);
            if let (Some(a), Some(b)) = (anchor, here) {
                for &i in &visible[a.min(b)..=a.max(b)] {
                    self.selection.ids.insert(self.mods[i].steam_id.clone());
                }
                return;
            }
        }
        if modifiers.command {
            if self.selection.ids.is_empty() {
                self.selection.ids.extend(self.selected_id.clone());
            }
            if !self.selection.ids.remove(&id) {
                self.selection.ids.insert(id.clone());
            }
        } else {
            self.selection.ids = HashSet::from([id.clone()]);
        }
        self.selected_id = Some(id);
    }

    /// Ids that move when a drag starts on `id`.
    fn dragged_ids(&self, id: &str) -> HashSet<String> {
        if self.selection.ids.contains(id) {
            self.selection.ids.clone()
        } else {
            HashSet::from([id.to_string()])
        }
    }

    /// Show the insertion line on a hovered row and perform the move on release.
    pub(crate) fn drop_on_row(&mut self, ui: &egui::Ui, row: &egui::Response, target: &str) {
        let Some(pointer) = ui.input(|i| i.pointer.interact_pos()) else {
            return;
        };
        let after = pointer.y > row.rect.center().y;
        if row.dnd_hover_payload::<DragMod>().is_some() {
            let y = if after {
                row.rect.bottom()
            } else {
                row.rect.top()
            };
            ui.painter().hline(
                row.rect.x_range(),
                y,
                egui::Stroke::new(2.0, egui::Color32::LIGHT_BLUE),
            );
        }
        if let Some(payload) = row.dnd_release_payload::<DragMod>() {
            let moving = self.dragged_ids(&payload.0);
            if move_mods(&mut self.mods, &moving, target, after) {
                self.dirty = true;
            }
        }
    }

    pub(crate) fn selection_controls(&mut self, ui: &mut egui::Ui) {
        if self.selection.ids.len() < 2 {
            ui.label(
                egui::RichText::new("Drag to reorder. Ctrl or Shift-click selects several.")
                    .small()
                    .weak(),
            );
            return;
        }
        ui.label(format!("{} selected:", self.selection.ids.len()));
        let mut set = None;
        if ui.button("Enable").clicked() {
            set = Some(true);
        }
        if ui.button("Disable").clicked() {
            set = Some(false);
        }
        if let Some(enabled) = set {
            for m in &mut self.mods {
                if self.selection.ids.contains(&m.steam_id) {
                    m.enabled = enabled;
                }
            }
            sort_enabled_first(&mut self.mods);
            self.dirty = true;
        }
        if ui.button("Move to top").clicked() {
            let first = self
                .mods
                .iter()
                .find(|m| !self.selection.ids.contains(&m.steam_id))
                .map(|m| m.steam_id.clone());
            if let Some(first) = first {
                if move_mods(&mut self.mods, &self.selection.ids, &first, false) {
                    self.dirty = true;
                }
            }
        }
        if ui.button("Clear selection").clicked() {
            self.selection.ids.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profiles::tests::dummy;

    fn ids(mods: &[WorkshopMod]) -> String {
        mods.iter().map(|m| m.steam_id.as_str()).collect()
    }

    fn set(s: &[&str]) -> HashSet<String> {
        s.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn moves_a_group_and_keeps_enabled_on_top() {
        let mut mods = vec![
            dummy("a", true),
            dummy("b", true),
            dummy("c", true),
            dummy("d", true),
            dummy("x", false),
        ];
        assert!(move_mods(&mut mods, &set(&["a", "c"]), "d", true));
        assert_eq!(ids(&mods), "bdacx");
        assert!(move_mods(&mut mods, &set(&["c"]), "b", false));
        assert_eq!(ids(&mods), "cbdax");
        assert!(!move_mods(&mut mods, &set(&["x"]), "c", false));
        assert!(!move_mods(&mut mods, &set(&["b"]), "b", true));
    }
}
