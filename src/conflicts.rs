//! Which enabled packs contain the same files, shown before the game is launched.

use crate::crash::read_pack_internal_paths;
use crate::BetterRuncherApp;
use eframe::egui;
use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;

/// Files shared by exactly the same set of packs.
pub struct ConflictGroup {
    /// Pack names in load-order list order, top first.
    pub packs: Vec<String>,
    pub paths: Vec<String>,
}

fn group_conflicts(packs: &[(String, Vec<String>)]) -> Vec<ConflictGroup> {
    let mut owners: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for (i, (_, paths)) in packs.iter().enumerate() {
        for path in paths {
            // RPFM writes its own notes into every pack; they are not game files.
            if path.ends_with(".rpfm_reserved") {
                continue;
            }
            let list = owners.entry(path).or_default();
            if list.last() != Some(&i) {
                list.push(i);
            }
        }
    }
    let mut groups: BTreeMap<Vec<usize>, Vec<String>> = BTreeMap::new();
    for (path, list) in owners {
        if list.len() > 1 {
            groups.entry(list).or_default().push(path.to_string());
        }
    }
    groups
        .into_iter()
        .map(|(list, paths)| ConflictGroup {
            packs: list.iter().map(|&i| packs[i].0.clone()).collect(),
            paths,
        })
        .collect()
}

#[derive(Default)]
pub struct ConflictUi {
    /// The enabled packs the cached result was computed from.
    key: Option<Vec<(String, PathBuf)>>,
    groups: Vec<ConflictGroup>,
}

impl BetterRuncherApp {
    /// Re-read pack indexes only when the enabled set or its order changes.
    pub(crate) fn update_conflicts(&mut self) {
        let mut seen = HashSet::new();
        let key: Vec<(String, PathBuf)> = self
            .mods
            .iter()
            .filter(|m| m.enabled && seen.insert(m.pack_name.to_ascii_lowercase()))
            .filter_map(|m| Some((m.pack_name.clone(), m.pack_path.clone()?)))
            .collect();
        if self.conflicts.key.as_ref() == Some(&key) {
            return;
        }
        let packs: Vec<(String, Vec<String>)> = key
            .iter()
            .map(|(name, path)| (name.clone(), read_pack_internal_paths(path)))
            .collect();
        self.conflicts.groups = group_conflicts(&packs);
        self.conflicts.key = Some(key);
    }

    pub(crate) fn conflict_tab_label(&self) -> String {
        match self.conflicts.groups.len() {
            0 => "Conflicts".to_string(),
            n => format!("Conflicts ({n})"),
        }
    }

    pub(crate) fn render_conflicts_ui(&mut self, ctx: &egui::Context) {
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.heading("Mod Conflicts");
            ui.label(
                "Enabled packs that contain the same files. Packs are listed in your load order, \
                 top first. It has not been confirmed which one Shogun 2 uses, so check in game.",
            );
            ui.separator();
            if self.conflicts.groups.is_empty() {
                ui.label("No enabled packs share a file.");
                return;
            }
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    for (i, group) in self.conflicts.groups.iter().enumerate() {
                        egui::CollapsingHeader::new(format!(
                            "{}  ({} file(s))",
                            group.packs.join("  |  "),
                            group.paths.len()
                        ))
                        .id_salt(i)
                        .show(ui, |ui| {
                            for path in group.paths.iter().take(200) {
                                ui.label(egui::RichText::new(path).monospace());
                            }
                            if group.paths.len() > 200 {
                                ui.label(format!("... and {} more", group.paths.len() - 200));
                            }
                        });
                    }
                });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_shared_files_in_load_order() {
        let pack = |n: &str, p: &[&str]| {
            (
                n.to_string(),
                p.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
            )
        };
        let groups = group_conflicts(&[
            pack("top", &["db\\a", "db\\b", "notes.rpfm_reserved"]),
            pack("mid", &["db\\a", "db\\b", "db\\c"]),
            pack("low", &["db\\c", "notes.rpfm_reserved"]),
        ]);
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].packs, ["top", "mid"]);
        assert_eq!(groups[0].paths, ["db\\a", "db\\b"]);
        assert_eq!(groups[1].packs, ["mid", "low"]);
    }
}
