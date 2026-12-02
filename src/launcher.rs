use crate::mods::{
    extract_raw_map_archive, find_legacy_bin, map_folder_name, read_legacy_payload, read_pack_type,
    shogun2_maps_dir, PackType, WorkshopMod, VANILLA_PACKS,
};
use crate::steam::SHOGUN2_APP_ID;
use std::collections::HashSet;
use std::fs;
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

fn managed_maps_path() -> PathBuf {
    let appdata = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    appdata.join("BetterRuncher").join("managed_maps.json")
}

fn load_managed_set(path: &Path) -> HashSet<String> {
    let Ok(content) = fs::read_to_string(path) else {
        return HashSet::new();
    };
    serde_json::from_str(&content).unwrap_or_default()
}

fn save_managed_set(path: &Path, items: &HashSet<String>) {
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string_pretty(items) {
        let _ = fs::write(path, json);
    }
}

fn load_managed_packs() -> HashSet<String> {
    load_managed_set(&managed_packs_path())
}

fn save_managed_packs(packs: &HashSet<String>) {
    save_managed_set(&managed_packs_path(), packs);
}

pub fn build_user_script(mods: &[WorkshopMod]) -> (String, usize, usize) {
    build_user_script_with_maps(mods, &HashSet::new())
}

fn build_user_script_with_maps(
    mods: &[WorkshopMod],
    native_map_ids: &HashSet<String>,
) -> (String, usize, usize) {
    let mut lines = Vec::new();
    lines.push("-- Better Runcher (Total War: SHOGUN 2)".to_string());

    let mut active_count = 0usize;
    let mut skipped_legacy = 0usize;

    for m in mods.iter().filter(|m| m.enabled) {
        if native_map_ids.contains(&m.steam_id) {
            active_count += 1;
            continue;
        }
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
fn sync_workshop_packs_to_data(mods: &[WorkshopMod], game_dir: &Path) -> Result<(), String> {
    let data_dir = game_dir.join("data");
    if !data_dir.is_dir() {
        return Err(format!(
            "Shogun 2 data directory not found: {}",
            data_dir.display()
        ));
    }

    let prev_managed = load_managed_packs();
    let mut next_managed = HashSet::new();

    // Restore any Movie packs temporarily parked during Vanilla launch
    let parked_dir = data_dir.join("_disabled_movies");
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
        if !src.is_file() {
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
                let _ = fs::remove_file(&dst);
            }
            if fs::hard_link(src, &dst).is_err() {
                fs::copy(src, &dst)
                    .map_err(|e| format!("Failed to copy {} to data/: {e}", m.pack_name))?;
            }
        }

        next_managed.insert(m.pack_name.clone());
    }

    // Remove workshop packs we previously placed in data/ if they are now disabled
    for old_pack in prev_managed.difference(&next_managed) {
        let target = data_dir.join(old_pack);
        if target.is_file() {
            let _ = fs::remove_file(target);
        }
    }

    save_managed_packs(&next_managed);
    Ok(())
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

/// Extract enabled legacy raw map archives into `%APPDATA%/The Creative Assembly/Shogun2/maps/<name>/`
/// so Shogun 2 loads them natively in Custom Battle, and remove disabled ones.
/// Returns the `steam_id`s of mods handled as native maps.
fn sync_legacy_maps_to_appdata(mods: &[WorkshopMod]) -> HashSet<String> {
    let maps_root = shogun2_maps_dir();
    let maps_manifest = managed_maps_path();
    let prev_managed = load_managed_set(&maps_manifest);
    let mut next_managed = HashSet::new();
    let mut native_map_ids = HashSet::new();

    for m in mods.iter().filter(|m| m.enabled && m.is_legacy) {
        let Some(legacy_bin) = find_legacy_bin(&m.workshop_dir) else {
            continue;
        };
        let Ok(payload) = read_legacy_payload(&legacy_bin) else {
            continue;
        };
        if payload.starts_with(b"PFH") {
            continue;
        }

        let folder = map_folder_name(m);
        let dst_dir = maps_root.join(&folder);
        let already_extracted = dst_dir.is_dir()
            && fs::read_dir(&dst_dir)
                .map(|mut d| d.next().is_some())
                .unwrap_or(false);

        if already_extracted || extract_raw_map_archive(&payload, &dst_dir).is_ok() {
            next_managed.insert(folder);
            native_map_ids.insert(m.steam_id.clone());
        }
    }

    for old_folder in prev_managed.difference(&next_managed) {
        let target = maps_root.join(old_folder);
        if target.is_dir() {
            let _ = fs::remove_dir_all(target);
        }
    }

    save_managed_set(&maps_manifest, &next_managed);
    native_map_ids
}

pub fn write_user_script(
    mods: &[WorkshopMod],
    game_dir: Option<&Path>,
) -> Result<(PathBuf, usize, usize), String> {
    let native_map_ids = sync_legacy_maps_to_appdata(mods);

    if let Some(dir) = game_dir {
        sync_workshop_packs_to_data(mods, dir)?;
    }

    let path = user_script_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create scripts directory: {e}"))?;
    }
    let (content, active_count, skipped_legacy) =
        build_user_script_with_maps(mods, &native_map_ids);
    let encoded = encode_utf16le_with_bom(&content);
    fs::write(&path, encoded).map_err(|e| format!("Failed to write user.script.txt: {e}"))?;
    Ok((path, active_count, skipped_legacy))
}

/// Prepare a clean unmodded launch (preserving saved state.json):
/// clears user.script.txt, removes managed workshop links, parks any local Movie packs,
/// and removes managed legacy map folders.
pub fn prepare_vanilla_launch(game_dir: Option<&Path>) -> Result<usize, String> {
    let mut parked_movies = 0usize;

    let maps_root = shogun2_maps_dir();
    let maps_manifest = managed_maps_path();
    for folder in load_managed_set(&maps_manifest) {
        let target = maps_root.join(&folder);
        if target.is_dir() {
            let _ = fs::remove_dir_all(target);
        }
    }
    save_managed_set(&maps_manifest, &HashSet::new());

    if let Some(dir) = game_dir {
        let data_dir = dir.join("data");
        if data_dir.is_dir() {
            for pack in load_managed_packs() {
                let target = data_dir.join(&pack);
                if target.is_file() {
                    let _ = fs::remove_file(target);
                }
            }
            save_managed_packs(&HashSet::new());

            let parked_dir = data_dir.join("_disabled_movies");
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
                        if fs::rename(&p, parked_dir.join(entry.file_name())).is_ok() {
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

    #[test]
    fn utf16le_bom_encoding_matches_shogun2_format() {
        let bytes = encode_utf16le_with_bom("mod \"a.pack\";\r\n");
        assert_eq!(&bytes[0..6], &[0xFF, 0xFE, b'm', 0x00, b'o', 0x00]);
    }

    #[test]
    fn build_user_script_with_maps_omits_native_maps_from_script() {
        let mods = vec![WorkshopMod {
            steam_id: "843602052".into(),
            title: "Epic Beach Landing".into(),
            pack_name: "2017_beach_deployment_test5430.pack".into(),
            pack_path: Some(PathBuf::from("2017_beach_deployment_test5430.pack")),
            workshop_dir: PathBuf::from("ws/843602052"),
            is_legacy: true,
            pack_type: PackType::Mod,
            enabled: true,
            file_size: 100,
            time_updated: 0,
            description: String::new(),
            in_game_data: true,
        }];
        let mut native_maps = HashSet::new();
        native_maps.insert("843602052".to_string());

        let (script, active, skipped) = build_user_script_with_maps(&mods, &native_maps);
        assert_eq!(active, 1);
        assert_eq!(skipped, 0);
        assert!(!script.contains("2017_beach_deployment_test5430.pack"));
    }
}
