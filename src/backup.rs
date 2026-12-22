//! Copies of saved campaigns and preferences, taken before the game is launched.

use crate::crash::shogun2_appdata_dir;
use crate::mods::app_state_path;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const KEEP: usize = 10;
const PREFIX: &str = "backup-";

pub fn backups_dir() -> PathBuf {
    app_state_path().with_file_name("backups")
}

/// Back up into a new folder labelled with the active profile. `Ok(None)` means
/// there was nothing to copy.
pub fn backup_now(label: Option<&str>) -> Result<Option<PathBuf>, String> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    backup(&shogun2_appdata_dir(), &backups_dir(), now, label)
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
            fs::create_dir_all(to).map_err(|e| format!("Backup failed: {e}"))?;
            fs::copy(&source, &target).map_err(|e| format!("Backup failed: {e}"))?;
            count += 1;
        }
    }
    Ok(count)
}

fn backup(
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

    let mut count = 0;
    for folder in ["save_games", "save_games_multiplayer"] {
        count += copy_files(&game.join(folder), &target.join(folder))?;
    }
    let preferences = game.join("scripts").join("preferences.script.txt");
    if preferences.is_file() {
        fs::create_dir_all(&target).map_err(|e| format!("Backup failed: {e}"))?;
        fs::copy(preferences, target.join("preferences.script.txt"))
            .map_err(|e| format!("Backup failed: {e}"))?;
        count += 1;
    }
    if count == 0 {
        return Ok(None);
    }
    prune(root);
    Ok(Some(target))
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
        assert_eq!(backup(&game, &root, 1, None).unwrap(), None);

        fs::create_dir_all(game.join("save_games")).unwrap();
        fs::write(game.join("save_games").join("a.save"), b"campaign").unwrap();
        fs::create_dir_all(root.join("my own folder")).unwrap();
        for now in 1..=12 {
            backup(&game, &root, now, Some("FotS / test")).unwrap();
        }
        let newest = root.join("backup-000000000000012-FotS___test");
        assert_eq!(
            fs::read(newest.join("save_games").join("a.save")).unwrap(),
            b"campaign"
        );
        assert_eq!(fs::read_dir(&root).unwrap().count(), KEEP + 1);
        assert!(root.join("my own folder").is_dir());
    }
}
