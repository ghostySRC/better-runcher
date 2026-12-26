use crate::mods::{
    read_pack_type, set_aside, PackType, WorkshopMod, PARKED_MOVIES_DIR, REPLACED_PACKS_DIR,
    VANILLA_PACKS,
};
use crate::steam::SHOGUN2_APP_ID;
use std::collections::HashSet;
use std::fs;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

pub fn user_script_path() -> PathBuf {
    let appdata = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    appdata
        .join("The Creative Assembly")
        .join("Shogun2")
        .join("scripts")
        .join("user.script.txt")
}

fn managed_packs_path() -> PathBuf {
    let appdata = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    appdata.join("BetterRuncher").join("managed_packs.json")
}

fn load_managed_packs() -> HashSet<String> {
    let Ok(content) = fs::read_to_string(managed_packs_path()) else {
        return HashSet::new();
    };
    serde_json::from_str(&content).unwrap_or_default()
}

fn save_managed_packs(packs: &HashSet<String>) {
    let path = managed_packs_path();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string_pretty(packs) {
        let _ = fs::write(path, json);
    }
}

pub fn build_user_script(mods: &[WorkshopMod]) -> (String, usize, usize) {
    let mut lines = Vec::new();
    lines.push("-- Better Runcher (Total War: SHOGUN 2)".to_string());

    let mut active_count = 0usize;
    let mut skipped_legacy = 0usize;

    for m in mods.iter().filter(|m| m.enabled) {
        if m.pack_path.is_none() {
            skipped_legacy += 1;
            continue;
        }

        // Movie packs are auto-loaded by Shogun 2 when present in data/; Mod packs use `mod "..."`
        if m.pack_type != PackType::Movie {
            lines.push(format!("mod \"{}\";", m.pack_name));
            active_count += 1;
        }
    }

    let mut out = lines.join("\r\n");
    out.push_str("\r\n");
    (out, active_count, skipped_legacy)
}

/// Sync enabled workshop `.pack` files into `<game_dir>/data/` (hardlink with copy fallback)
/// because Shogun 2 ignores `add_working_directory` and only reads packs from `data/`.
/// Returns how many existing files were backed up to make room.
fn sync_workshop_packs_to_data(mods: &mut [WorkshopMod], game_dir: &Path) -> Result<usize, String> {
    let data_dir = game_dir.join("data");
    if !data_dir.is_dir() {
        return Err(format!(
            "Shogun 2 data directory not found: {}",
            data_dir.display()
        ));
    }

    let prev_managed = load_managed_packs();
    let mut next_managed = HashSet::new();
    let result = sync_packs(mods, &data_dir, &prev_managed, &mut next_managed);
    if result.is_err() {
        // Keep tracking earlier packs so a later save can still clean them up.
        next_managed.extend(prev_managed);
    }
    save_managed_packs(&next_managed);
    result
}

fn contains_name(packs: &HashSet<String>, name: &str) -> bool {
    packs.iter().any(|p| p.eq_ignore_ascii_case(name))
}

/// Put back a file that was set aside for a synced pack. Movie packs stay in the
/// backup folder, because in `data/` they would load with their mod unticked.
fn restore_replaced(data_dir: &Path, name: &str) {
    let backup = data_dir.join(REPLACED_PACKS_DIR).join(name);
    let target = data_dir.join(name);
    if backup.is_file() && !target.exists() && read_pack_type(&backup) != PackType::Movie {
        let _ = fs::rename(backup, target);
    }
}

fn sync_packs(
    mods: &mut [WorkshopMod],
    data_dir: &Path,
    prev_managed: &HashSet<String>,
    next_managed: &mut HashSet<String>,
) -> Result<usize, String> {
    let mut set_aside_count = 0usize;

    // Restore any Movie packs parked by an earlier save or Vanilla launch
    let parked_dir = data_dir.join(PARKED_MOVIES_DIR);
    if parked_dir.is_dir() {
        if let Ok(entries) = fs::read_dir(&parked_dir) {
            for entry in entries.flatten() {
                let src = entry.path();
                if src.is_file() {
                    if let Some(fname) = src.file_name() {
                        let dst = data_dir.join(fname);
                        if !dst.exists() {
                            let _ = fs::rename(&src, &dst);
                        }
                    }
                }
            }
        }
        let _ = fs::remove_dir(&parked_dir);
    }

    for m in mods.iter().filter(|m| m.enabled && !m.in_game_data) {
        let Some(src) = &m.pack_path else {
            continue;
        };
        // With two mods sharing a filename, the one higher in the list wins.
        if !src.is_file() || contains_name(next_managed, &m.pack_name) {
            continue;
        }

        let dst = data_dir.join(&m.pack_name);
        let needs_sync = match (fs::metadata(src), fs::metadata(&dst)) {
            (Ok(s_meta), Ok(d_meta)) => {
                s_meta.len() != d_meta.len() || s_meta.modified().ok() != d_meta.modified().ok()
            }
            (Ok(_), Err(_)) => true,
            _ => false,
        };

        if needs_sync {
            if dst.exists() {
                if contains_name(prev_managed, &m.pack_name) {
                    let _ = fs::remove_file(&dst);
                } else {
                    set_aside(data_dir, &dst)?;
                    set_aside_count += 1;
                }
            }
            if fs::hard_link(src, &dst).is_err() {
                fs::copy(src, &dst)
                    .map_err(|e| format!("Failed to copy {} to data/: {e}", m.pack_name))?;
            }
        }

        next_managed.insert(m.pack_name.clone());
    }

    // Remove workshop packs we previously placed in data/ if they are now disabled
    for old_pack in prev_managed {
        if contains_name(next_managed, old_pack) {
            continue;
        }
        let target = data_dir.join(old_pack);
        if target.is_file() {
            let _ = fs::remove_file(target);
        }
        restore_replaced(data_dir, old_pack);
    }

    // Movie packs load just by being in data/, so unticked ones have to be moved out
    for m in mods.iter_mut() {
        if !m.in_game_data || m.pack_path.is_none() {
            continue;
        }
        let live = data_dir.join(&m.pack_name);
        if !live.is_file() {
            continue;
        }
        if m.enabled || m.pack_type != PackType::Movie {
            m.pack_path = Some(live);
            continue;
        }
        fs::create_dir_all(&parked_dir)
            .map_err(|e| format!("Failed to create {PARKED_MOVIES_DIR}: {e}"))?;
        let parked = parked_dir.join(&m.pack_name);
        if parked.exists() {
            set_aside(data_dir, &parked)?;
        }
        fs::rename(&live, &parked)
            .map_err(|e| format!("Failed to disable {}: {e}", m.pack_name))?;
        m.pack_path = Some(parked);
    }

    Ok(set_aside_count)
}

pub fn encode_utf16le_with_bom(text: &str) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(2 + text.len() * 2);
    bytes.push(0xFF);
    bytes.push(0xFE);
    for unit in text.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    bytes
}

pub fn write_user_script(
    mods: &mut [WorkshopMod],
    game_dir: Option<&Path>,
) -> Result<(PathBuf, usize, usize, usize), String> {
    let mut set_aside_count = 0;
    if let Some(dir) = game_dir {
        set_aside_count = sync_workshop_packs_to_data(mods, dir)?;
    }

    let path = user_script_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create scripts directory: {e}"))?;
    }
    let (content, active_count, skipped_legacy) = build_user_script(mods);
    let encoded = encode_utf16le_with_bom(&content);
    fs::write(&path, encoded).map_err(|e| format!("Failed to write user.script.txt: {e}"))?;
    Ok((path, active_count, skipped_legacy, set_aside_count))
}

/// Prepare a clean unmodded launch (preserving saved state.json):
/// clears user.script.txt, removes managed workshop links, and parks any local Movie packs.
pub fn prepare_vanilla_launch(game_dir: Option<&Path>) -> Result<usize, String> {
    let mut parked_movies = 0usize;

    if let Some(dir) = game_dir {
        let data_dir = dir.join("data");
        if data_dir.is_dir() {
            for pack in load_managed_packs() {
                let target = data_dir.join(&pack);
                if target.is_file() {
                    let _ = fs::remove_file(target);
                }
                restore_replaced(&data_dir, &pack);
            }
            save_managed_packs(&HashSet::new());

            let parked_dir = data_dir.join(PARKED_MOVIES_DIR);
            if let Ok(entries) = fs::read_dir(&data_dir) {
                for entry in entries.flatten() {
                    let p = entry.path();
                    if !p.is_file() {
                        continue;
                    }
                    let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
                    if !name.ends_with(".pack") || VANILLA_PACKS.contains(&name.as_str()) {
                        continue;
                    }
                    if read_pack_type(&p) == PackType::Movie {
                        let _ = fs::create_dir_all(&parked_dir);
                        let parked = parked_dir.join(entry.file_name());
                        if parked.exists() {
                            set_aside(&data_dir, &parked)?;
                        }
                        if fs::rename(&p, parked).is_ok() {
                            parked_movies += 1;
                        }
                    }
                }
            }
        }
    }

    let path = user_script_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create scripts directory: {e}"))?;
    }
    let encoded = encode_utf16le_with_bom("-- Better Runcher (Vanilla / Multiplayer Mode)\r\n");
    fs::write(&path, encoded).map_err(|e| format!("Failed to write user.script.txt: {e}"))?;
    Ok(parked_movies)
}

pub fn launch_shogun2(game_dir: Option<&Path>) -> Result<std::process::Child, String> {
    let dir = game_dir.ok_or_else(|| {
        "Total War: SHOGUN 2 install directory not found. Cannot launch shogun2.exe directly."
            .to_string()
    })?;
    let exe = dir.join("shogun2.exe");
    if !exe.is_file() {
        return Err(format!("Executable not found: {}", exe.display()));
    }
    Command::new(&exe)
        .current_dir(dir)
        .env("SteamAppId", SHOGUN2_APP_ID)
        .env("SteamGameId", SHOGUN2_APP_ID)
        .spawn()
        .map_err(|e| format!("Failed to launch shogun2.exe: {e}"))
}

/// Whether the game is running, however it was started.
pub fn shogun2_is_running() -> bool {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    Command::new("tasklist")
        .args(["/FI", "IMAGENAME eq shogun2.exe", "/NH", "/FO", "CSV"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .is_ok_and(|out| {
            String::from_utf8_lossy(&out.stdout)
                .to_ascii_lowercase()
                .contains("\"shogun2.exe\"")
        })
}

pub fn open_in_explorer(path: &Path) {
    let _ = Command::new("explorer").arg(path).spawn();
}

pub fn open_workshop_page(steam_id: &str) {
    let url = format!("https://steamcommunity.com/sharedfiles/filedetails/?id={steam_id}");
    let _ = Command::new("cmd").args(["/C", "start", "", &url]).spawn();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_user_script_omits_add_working_dir_and_movies() {
        let mods = vec![
            WorkshopMod {
                steam_id: "1".into(),
                title: "Mod A".into(),
                pack_name: "mod_a.pack".into(),
                pack_path: Some(PathBuf::from("mod_a.pack")),
                workshop_dir: PathBuf::from("ws/1"),
                is_legacy: false,
                pack_type: PackType::Mod,
                enabled: true,
                file_size: 100,
                time_updated: 0,
                description: String::new(),
                in_game_data: false,
            },
            WorkshopMod {
                steam_id: "2".into(),
                title: "Movie B".into(),
                pack_name: "movie_b.pack".into(),
                pack_path: Some(PathBuf::from("movie_b.pack")),
                workshop_dir: PathBuf::from("ws/2"),
                is_legacy: false,
                pack_type: PackType::Movie,
                enabled: true,
                file_size: 100,
                time_updated: 0,
                description: String::new(),
                in_game_data: false,
            },
            WorkshopMod {
                steam_id: "3".into(),
                title: "Disabled C".into(),
                pack_name: "disabled_c.pack".into(),
                pack_path: Some(PathBuf::from("disabled_c.pack")),
                workshop_dir: PathBuf::from("ws/3"),
                is_legacy: false,
                pack_type: PackType::Mod,
                enabled: false,
                file_size: 100,
                time_updated: 0,
                description: String::new(),
                in_game_data: false,
            },
        ];

        let (script, active, skipped) = build_user_script(&mods);
        assert_eq!(active, 1);
        assert_eq!(skipped, 0);
        assert!(script.contains("mod \"mod_a.pack\";"));
        assert!(!script.contains("movie_b.pack"));
        assert!(!script.contains("disabled_c.pack"));
        assert!(!script.contains("add_working_directory"));
    }

    /// A fresh temp `data/` folder plus a separate workshop folder.
    fn temp_dirs(name: &str) -> (PathBuf, PathBuf) {
        let root = std::env::temp_dir().join(format!("better_runcher_{name}"));
        let _ = fs::remove_dir_all(&root);
        let (data, ws) = (root.join("data"), root.join("ws"));
        fs::create_dir_all(&data).unwrap();
        fs::create_dir_all(&ws).unwrap();
        (data, ws)
    }

    fn test_mod(path: PathBuf, pack_type: PackType, in_game_data: bool) -> WorkshopMod {
        WorkshopMod {
            steam_id: "1".into(),
            title: "Test".into(),
            pack_name: path.file_name().unwrap().to_string_lossy().to_string(),
            pack_path: Some(path),
            workshop_dir: PathBuf::new(),
            is_legacy: false,
            pack_type,
            enabled: true,
            file_size: 0,
            time_updated: 0,
            description: String::new(),
            in_game_data,
        }
    }

    #[test]
    fn unticked_movie_pack_in_data_is_parked_and_comes_back() {
        let (data, _) = temp_dirs("park_movie");
        fs::write(data.join("m.pack"), b"movie").unwrap();
        let mut mods = vec![test_mod(data.join("m.pack"), PackType::Movie, true)];
        let (prev, mut next) = (HashSet::new(), HashSet::new());

        mods[0].enabled = false;
        sync_packs(&mut mods, &data, &prev, &mut next).unwrap();
        assert!(!data.join("m.pack").exists());
        assert!(data.join(PARKED_MOVIES_DIR).join("m.pack").is_file());

        mods[0].enabled = true;
        sync_packs(&mut mods, &data, &prev, &mut next).unwrap();
        assert!(data.join("m.pack").is_file());
        assert_eq!(mods[0].pack_path, Some(data.join("m.pack")));
    }

    #[test]
    fn existing_pack_is_backed_up_and_restored() {
        let (data, ws) = temp_dirs("backup_pack");
        fs::write(data.join("a.pack"), b"my own work").unwrap();
        fs::write(ws.join("a.pack"), b"workshop version").unwrap();
        let mut mods = vec![test_mod(ws.join("a.pack"), PackType::Mod, false)];

        let mut managed = HashSet::new();
        let count = sync_packs(&mut mods, &data, &HashSet::new(), &mut managed).unwrap();
        assert_eq!(count, 1);
        assert_eq!(fs::read(data.join("a.pack")).unwrap(), b"workshop version");

        mods[0].enabled = false;
        sync_packs(&mut mods, &data, &managed, &mut HashSet::new()).unwrap();
        assert_eq!(fs::read(data.join("a.pack")).unwrap(), b"my own work");
        assert_eq!(fs::read(ws.join("a.pack")).unwrap(), b"workshop version");
    }

    #[test]
    fn utf16le_bom_encoding_matches_shogun2_format() {
        let bytes = encode_utf16le_with_bom("mod \"a.pack\";\r\n");
        assert_eq!(&bytes[0..6], &[0xFF, 0xFE, b'm', 0x00, b'o', 0x00]);
    }
}
