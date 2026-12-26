//! Copies of saved campaigns and preferences, taken before the game is launched, and
//! putting them back.

use crate::crash::shogun2_appdata_dir;
use crate::details::format_date;
use crate::launcher;
use crate::mods::{app_state_path, save_settings};
use crate::BetterRuncherApp;
use eframe::egui;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const KEEP: usize = 10;
const PREFIX: &str = "backup-";
const SAVE_FOLDERS: [&str; 2] = ["save_games", "save_games_multiplayer"];
const PREFERENCES: &str = "preferences.script.txt";

pub fn backups_dir() -> PathBuf {
    app_state_path().with_file_name("backups")
}

/// Back up into a new folder labelled with the active profile. `Ok(None)` means
/// there was nothing to copy.
pub fn backup_now(label: Option<&str>) -> Result<Option<PathBuf>, String> {
    let created = create(&shogun2_appdata_dir(), &backups_dir(), now_ms(), label)?;
    if created.is_some() {
        prune(&backups_dir());
    }
    Ok(created)
}

fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

pub struct BackupInfo {
    path: PathBuf,
    /// Unix time in milliseconds.
    time: u128,
    label: String,
    files: usize,
}

fn count_files(dir: &Path) -> usize {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    entries
        .flatten()
        .map(|e| e.path())
        .map(|p| if p.is_dir() { count_files(&p) } else { 1 })
        .sum()
}

/// Existing backups, newest first.
fn list(root: &Path) -> Vec<BackupInfo> {
    let Ok(entries) = fs::read_dir(root) else {
        return Vec::new();
    };
    let mut backups: Vec<BackupInfo> = entries
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().to_string();
            let (time, label) = name.strip_prefix(PREFIX)?.split_once('-')?;
            Some(BackupInfo {
                time: time.parse().ok()?,
                label: label.replace('_', " "),
                files: count_files(&e.path()),
                path: e.path(),
            })
        })
        .collect();
    backups.sort_by_key(|b| std::cmp::Reverse(b.time));
    backups
}

/// Copy a backup over the current files. What is there now is backed up first, and saves
/// that are not in the backup are left alone. Returns how many files were restored.
fn restore(game: &Path, root: &Path, now: u128, source: &Path) -> Result<usize, String> {
    if count_files(source) == 0 {
        return Err("That backup is missing or empty.".to_string());
    }
    // Not pruned here: that could delete the very backup being restored.
    let safety = create(game, root, now, Some("before restore"))?;
    let copy = || -> Result<usize, String> {
        let mut count = 0;
        for folder in SAVE_FOLDERS {
            count += copy_files(&source.join(folder), &game.join(folder))?;
        }
        let preferences = source.join(PREFERENCES);
        if preferences.is_file() {
            let scripts = game.join("scripts");
            fs::create_dir_all(&scripts).map_err(|e| e.to_string())?;
            fs::copy(preferences, scripts.join(PREFERENCES)).map_err(|e| e.to_string())?;
            count += 1;
        }
        Ok(count)
    };
    copy().map_err(|e| match safety {
        Some(dir) => format!(
            "Restore stopped: {e}. Your earlier files are in {}",
            dir.display()
        ),
        None => format!("Restore stopped: {e}"),
    })
}

fn age(now: u128, then: u128) -> String {
    let minutes = now.saturating_sub(then) / 60_000;
    match minutes {
        0 => "just now".to_string(),
        1..=59 => format!("{minutes} min ago"),
        60..=1439 => format!("{} h ago", minutes / 60),
        _ => format_date((then / 1000) as u64),
    }
}

#[derive(Default)]
pub struct BackupUi {
    /// `None` until the list is read, and again whenever it may have changed.
    pub list: Option<Vec<BackupInfo>>,
    confirm: Option<PathBuf>,
}

impl BetterRuncherApp {
    pub(crate) fn backup_settings(&mut self, ui: &mut egui::Ui) {
        if ui
            .checkbox(
                &mut self.settings.backup_before_launch,
                "Back up saved games and preferences before each launch (keeps the last 10)",
            )
            .changed()
        {
            if let Err(e) = save_settings(&self.settings) {
                self.status_msg = format!("Settings save error: {e}");
            }
        }
        ui.horizontal(|ui| {
            if ui.button("Back up now").clicked() {
                self.status_msg = match backup_now(self.profiles.active.as_deref()) {
                    Ok(Some(dir)) => format!("Backed up to {}", dir.display()),
                    Ok(None) => "Nothing to back up yet.".to_string(),
                    Err(e) => e,
                };
                self.backups.list = None;
            }
            if backups_dir().is_dir() && ui.button("Open backups folder").clicked() {
                launcher::open_in_explorer(&backups_dir());
            }
        });

        ui.add_space(8.0);
        ui.label(egui::RichText::new("Restore a backup").strong());
        ui.label(
            egui::RichText::new(
                "Replaces saves and preferences with the backed up versions. Your current files \
                 are backed up first, and newer saves with other names are kept.",
            )
            .small()
            .weak(),
        );
        let backups = self
            .backups
            .list
            .get_or_insert_with(|| list(&backups_dir()));
        if backups.is_empty() {
            ui.label("No backups yet.");
            return;
        }

        let now = now_ms();
        let mut chosen = None;
        egui::ScrollArea::vertical()
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for b in backups.iter() {
                    ui.horizontal(|ui| {
                        if self.backups.confirm.as_ref() == Some(&b.path) {
                            if ui.button("Restore and overwrite").clicked() {
                                chosen = Some(b.path.clone());
                            }
                            if ui.button("Cancel").clicked() {
                                self.backups.confirm = None;
                            }
                        } else if ui.button("Restore...").clicked() {
                            self.backups.confirm = Some(b.path.clone());
                        }
                        ui.label(age(now, b.time));
                        ui.label(
                            egui::RichText::new(format!("{}, {} file(s)", b.label, b.files)).weak(),
                        );
                    });
                }
            });

        if let Some(source) = chosen {
            self.backups.confirm = None;
            if self.game_running || launcher::shogun2_is_running() {
                self.status_msg = "Close Shogun 2 before restoring a backup.".to_string();
                return;
            }
            self.status_msg = match restore(&shogun2_appdata_dir(), &backups_dir(), now, &source) {
                Ok(count) => format!("Restored {count} file(s) from the backup."),
                Err(e) => e,
            };
            self.backups.list = None;
        }
    }
}

fn copy_files(from: &Path, to: &Path) -> Result<usize, String> {
    let Ok(entries) = fs::read_dir(from) else {
        return Ok(0);
    };
    let mut count = 0;
    for entry in entries.flatten() {
        let source = entry.path();
        let target = to.join(entry.file_name());
        if source.is_dir() {
            count += copy_files(&source, &target)?;
        } else {
            fs::create_dir_all(to).map_err(|e| e.to_string())?;
            fs::copy(&source, &target).map_err(|e| format!("{}: {e}", source.display()))?;
            count += 1;
        }
    }
    Ok(count)
}

/// Copy the current files into a new backup folder. A failed attempt leaves nothing behind,
/// so it cannot be mistaken for a complete backup later.
fn create(
    game: &Path,
    root: &Path,
    now: u128,
    label: Option<&str>,
) -> Result<Option<PathBuf>, String> {
    let label: String = label
        .unwrap_or("no-profile")
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '_' })
        .take(40)
        .collect();
    let target = root.join(format!("{PREFIX}{now:015}-{label}"));

    let copy = || -> Result<usize, String> {
        let mut count = 0;
        for folder in SAVE_FOLDERS {
            count += copy_files(&game.join(folder), &target.join(folder))?;
        }
        let preferences = game.join("scripts").join(PREFERENCES);
        if preferences.is_file() {
            fs::create_dir_all(&target).map_err(|e| e.to_string())?;
            fs::copy(preferences, target.join(PREFERENCES)).map_err(|e| e.to_string())?;
            count += 1;
        }
        Ok(count)
    };
    match copy() {
        Ok(0) => Ok(None),
        Ok(_) => Ok(Some(target)),
        Err(e) => {
            let _ = fs::remove_dir_all(&target);
            Err(format!("Backup failed: {e}"))
        }
    }
}

/// Delete the oldest backups beyond `KEEP`. Only folders this module named are touched.
fn prune(root: &Path) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    let mut backups: Vec<PathBuf> = entries
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with(PREFIX))
        .map(|e| e.path())
        .collect();
    backups.sort();
    let extra = backups.len().saturating_sub(KEEP);
    for old in backups.into_iter().take(extra) {
        let _ = fs::remove_dir_all(old);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_saves_and_keeps_only_the_newest() {
        let base = std::env::temp_dir().join("better_runcher_backup_test");
        let _ = fs::remove_dir_all(&base);
        let (game, root) = (base.join("game"), base.join("backups"));
        assert_eq!(create(&game, &root, 1, None).unwrap(), None);

        fs::create_dir_all(game.join("save_games")).unwrap();
        fs::write(game.join("save_games").join("a.save"), b"campaign").unwrap();
        fs::create_dir_all(root.join("my own folder")).unwrap();
        for now in 1..=12 {
            create(&game, &root, now, Some("FotS / test")).unwrap();
            prune(&root);
        }
        let newest = root.join("backup-000000000000012-FotS___test");
        assert_eq!(
            fs::read(newest.join("save_games").join("a.save")).unwrap(),
            b"campaign"
        );
        assert_eq!(fs::read_dir(&root).unwrap().count(), KEEP + 1);
        assert!(root.join("my own folder").is_dir());
    }

    #[test]
    fn restores_the_oldest_backup_and_keeps_current_files() {
        let base = std::env::temp_dir().join("better_runcher_restore_test");
        let _ = fs::remove_dir_all(&base);
        let (game, root) = (base.join("game"), base.join("backups"));
        let saves = game.join("save_games");
        let preferences = game.join("scripts").join(PREFERENCES);
        fs::create_dir_all(&saves).unwrap();
        fs::create_dir_all(game.join("scripts")).unwrap();
        fs::write(saves.join("a.save"), b"old").unwrap();
        fs::write(&preferences, b"old prefs").unwrap();
        for now in 1..=KEEP as u128 {
            create(&game, &root, now, None).unwrap();
        }
        fs::write(saves.join("a.save"), b"current").unwrap();
        fs::write(saves.join("later.save"), b"later").unwrap();
        fs::write(&preferences, b"new prefs").unwrap();

        let oldest = list(&root).pop().unwrap();
        assert_eq!((oldest.time, oldest.files), (1, 2));
        assert_eq!(restore(&game, &root, 99, &oldest.path).unwrap(), 2);
        assert_eq!(fs::read(saves.join("a.save")).unwrap(), b"old");
        assert_eq!(fs::read(saves.join("later.save")).unwrap(), b"later");
        assert_eq!(fs::read(&preferences).unwrap(), b"old prefs");

        // The replaced files can be brought back, and the source still exists.
        let safety = &list(&root)[0];
        assert_eq!(safety.label, "before restore");
        assert_eq!(
            fs::read(safety.path.join("save_games").join("a.save")).unwrap(),
            b"current"
        );
        assert!(oldest.path.is_dir());
        assert!(restore(&game, &root, 100, &root.join("gone")).is_err());
        assert_eq!(list(&root).len(), KEEP + 1);
    }

    #[test]
    fn describes_backup_age() {
        assert_eq!(age(30_000, 0), "just now");
        assert_eq!(age(300_000, 0), "5 min ago");
        assert_eq!(age(2 * 3_600_000, 0), "2 h ago");
        assert_eq!(age(3 * 86_400_000, 0), "1970-01-01");
    }
}
