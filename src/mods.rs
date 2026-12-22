use crate::steam::{parse_workshop_acf, RemoteWorkshopMeta, SteamPaths};
use flate2::read::ZlibDecoder;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

pub const VANILLA_PACKS: &[&str] = &[
    "boot.pack",
    "data.pack",
    "data_fots.pack",
    "local_en.pack",
    "models.pack",
    "models2.pack",
    "movies.pack",
    "movies2.pack",
    "movies_fots.pack",
    "shaders.pack",
    "sound.pack",
    "terrain.pack",
];

/// Subfolder of `data/` holding Movie packs that must not auto-load right now.
pub const PARKED_MOVIES_DIR: &str = "_disabled_movies";
/// Subfolder of `data/` holding files that a synced or extracted pack would have overwritten.
pub const REPLACED_PACKS_DIR: &str = "_replaced_packs";

/// Move a file out of the way instead of overwriting it.
pub fn set_aside(data_dir: &Path, path: &Path) -> Result<(), String> {
    let dir = data_dir.join(REPLACED_PACKS_DIR);
    fs::create_dir_all(&dir).map_err(|e| format!("Failed to create backup dir: {e}"))?;
    let name = path
        .file_name()
        .ok_or_else(|| "Invalid pack filename".to_string())?
        .to_string_lossy()
        .to_string();
    let mut dst = dir.join(&name);
    let mut n = 1;
    while dst.exists() {
        dst = dir.join(format!("{name}.{n}"));
        n += 1;
    }
    fs::rename(path, dst).map_err(|e| format!("Failed to back up {name}: {e}"))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PackType {
    Boot,
    Release,
    Patch,
    Mod,
    Movie,
    Unknown,
}

impl PackType {
    pub fn label(self) -> &'static str {
        match self {
            PackType::Boot => "Boot",
            PackType::Release => "Release",
            PackType::Patch => "Patch",
            PackType::Mod => "Mod",
            PackType::Movie => "Movie",
            PackType::Unknown => "Legacy/Unknown",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkshopMod {
    pub steam_id: String,
    pub title: String,
    pub pack_name: String,
    pub pack_path: Option<PathBuf>,
    pub workshop_dir: PathBuf,
    pub is_legacy: bool,
    pub pack_type: PackType,
    pub enabled: bool,
    pub file_size: u64,
    pub time_updated: u64,
    pub description: String,
    pub in_game_data: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SavedState {
    pub mods: Vec<SavedModEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedModEntry {
    pub steam_id: String,
    pub enabled: bool,
    pub title: String,
    pub description: String,
    pub pack_name: String,
    pub pack_path: Option<PathBuf>,
    pub file_size: u64,
    pub time_updated: u64,
}

#[derive(Deserialize)]
struct RuncherGameConfig {
    mods: Option<HashMap<String, RuncherModEntry>>,
}

#[derive(Deserialize)]
struct RuncherModEntry {
    name: Option<String>,
    steam_id: Option<String>,
    enabled: Option<bool>,
    pack_type: Option<String>,
    paths: Option<Vec<String>>,
    file_size: Option<u64>,
    description: Option<String>,
    time_updated: Option<u64>,
}

#[derive(Deserialize)]
struct RuncherLastLoadOrder {
    mods: Option<Vec<String>>,
}

pub fn app_state_path() -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("BetterRuncher").join("state.json")
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppSettings {
    pub auto_check_updates: bool,
    #[serde(default = "enabled_by_default")]
    pub backup_before_launch: bool,
}

fn enabled_by_default() -> bool {
    true
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            auto_check_updates: true,
            backup_before_launch: true,
        }
    }
}

fn settings_path() -> PathBuf {
    app_state_path().with_file_name("settings.json")
}

pub fn load_settings() -> AppSettings {
    fs::read_to_string(settings_path())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn save_settings(settings: &AppSettings) -> Result<(), String> {
    let path = settings_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Failed to create config dir: {e}"))?;
    }
    let json =
        serde_json::to_string_pretty(settings).map_err(|e| format!("Serialize error: {e}"))?;
    fs::write(&path, json).map_err(|e| format!("Failed to write settings: {e}"))
}

pub fn load_saved_state() -> Option<SavedState> {
    let path = app_state_path();
    let content = fs::read_to_string(path).ok()?;
    serde_json::from_str(&content).ok()
}

pub fn save_state(mods: &[WorkshopMod]) -> Result<(), String> {
    let path = app_state_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Failed to create config dir: {e}"))?;
    }
    let state = SavedState {
        mods: mods
            .iter()
            .map(|m| SavedModEntry {
                steam_id: m.steam_id.clone(),
                enabled: m.enabled,
                title: m.title.clone(),
                description: m.description.clone(),
                pack_name: m.pack_name.clone(),
                pack_path: m.pack_path.clone(),
                file_size: m.file_size,
                time_updated: m.time_updated,
            })
            .collect(),
    };
    let json = serde_json::to_string_pretty(&state).map_err(|e| format!("Serialize error: {e}"))?;
    fs::write(&path, json).map_err(|e| format!("Failed to write state: {e}"))
}

/// Fast 12-byte PFH header check for Total War .pack files.
pub fn read_pack_type(path: &Path) -> PackType {
    let Ok(mut file) = File::open(path) else {
        return PackType::Unknown;
    };
    let mut header = [0u8; 8];
    if file.read_exact(&mut header).is_err() {
        return PackType::Unknown;
    }
    if &header[0..3] != b"PFH" {
        return PackType::Unknown;
    }
    let flags = u32::from_le_bytes([header[4], header[5], header[6], header[7]]);
    match flags & 0x0F {
        0 => PackType::Boot,
        1 => PackType::Release,
        2 => PackType::Patch,
        3 => PackType::Mod,
        4 => PackType::Movie,
        _ => PackType::Unknown,
    }
}

/// Discover all subscribed Steam Workshop mods for Shogun 2, enriched with local cache or Runcher's existing metadata.
pub fn discover_workshop_mods(paths: &SteamPaths) -> (Vec<WorkshopMod>, Vec<String>) {
    let acf_items = paths
        .workshop_acf_path
        .as_deref()
        .map(parse_workshop_acf)
        .unwrap_or_default();

    let saved = load_saved_state();
    let runcher_seed = if saved.is_none() {
        load_runcher_seed()
    } else {
        HashMap::new()
    };
    let runcher_order = if saved.is_none() {
        load_runcher_order()
    } else {
        Vec::new()
    };

    let saved_map: HashMap<String, (usize, SavedModEntry)> = saved
        .map(|s| {
            s.mods
                .into_iter()
                .enumerate()
                .map(|(idx, e)| (e.steam_id.clone(), (idx, e)))
                .collect()
        })
        .unwrap_or_default();

    let game_data_dir = paths.game_dir.as_ref().map(|g| g.join("data"));

    let mut discovered: Vec<(usize, WorkshopMod)> = Vec::new();
    let mut seen_ids = HashSet::new();
    let mut missing_meta_ids = Vec::new();

    if let Some(ws_root) = &paths.workshop_content_dir {
        if let Ok(entries) = fs::read_dir(ws_root) {
            for entry in entries.flatten() {
                let ws_dir = entry.path();
                if !ws_dir.is_dir() {
                    continue;
                }
                let steam_id = entry.file_name().to_string_lossy().to_string();
                if !steam_id.chars().all(|c| c.is_ascii_digit()) {
                    continue;
                }
                seen_ids.insert(steam_id.clone());

                let mut pack_file: Option<PathBuf> = None;
                let mut legacy_file: Option<PathBuf> = None;

                if let Ok(files) = fs::read_dir(&ws_dir) {
                    for f in files.flatten() {
                        let p = f.path();
                        if !p.is_file() {
                            continue;
                        }
                        let name_lower = f.file_name().to_string_lossy().to_ascii_lowercase();
                        if name_lower.ends_with(".pack") && pack_file.is_none() {
                            if read_pack_type(&p) != PackType::Unknown {
                                pack_file = Some(p);
                            }
                        } else if name_lower.ends_with("_legacy.bin") && legacy_file.is_none() {
                            legacy_file = Some(p);
                        }
                    }
                }

                // Skip completely empty workshop folders unless they are in ACF
                if pack_file.is_none()
                    && legacy_file.is_none()
                    && !acf_items.contains_key(&steam_id)
                {
                    continue;
                }

                let acf = acf_items.get(&steam_id);
                let saved_entry = saved_map.get(&steam_id);
                let seed_entry = runcher_seed.get(&steam_id);

                let is_legacy = pack_file.is_none() && legacy_file.is_some();
                let mut resolved_pack_path = pack_file.clone();
                let mut in_game_data = false;

                // For legacy mods, check if Runcher or saved state knows the extracted data/*.pack path
                if resolved_pack_path.is_none() {
                    if let Some((_, se)) = saved_entry {
                        if let Some(p) = &se.pack_path {
                            if let Some(p) = locate_pack(p, game_data_dir.as_deref()) {
                                in_game_data = is_in_data_dir(&p, game_data_dir.as_deref());
                                resolved_pack_path = Some(p);
                            }
                        }
                    } else if let Some(seed) = seed_entry {
                        if let Some(p) = &seed.data_pack_path {
                            if p.is_file() {
                                resolved_pack_path = Some(p.clone());
                                in_game_data = true;
                            }
                        }
                    }
                }

                let pack_name = resolved_pack_path
                    .as_ref()
                    .and_then(|p| p.file_name())
                    .map(|n| n.to_string_lossy().to_string())
                    .or_else(|| {
                        legacy_file
                            .as_ref()
                            .and_then(|p| p.file_name())
                            .map(|n| n.to_string_lossy().to_string())
                    })
                    .unwrap_or_else(|| format!("{steam_id}.pack"));

                let pack_type = resolved_pack_path
                    .as_deref()
                    .map(read_pack_type)
                    .unwrap_or(PackType::Mod);

                let file_size = resolved_pack_path
                    .as_ref()
                    .and_then(|p| fs::metadata(p).ok())
                    .map(|m| m.len())
                    .or_else(|| acf.map(|a| a.size))
                    .or_else(|| {
                        legacy_file
                            .as_ref()
                            .and_then(|p| fs::metadata(p).ok())
                            .map(|m| m.len())
                    })
                    .unwrap_or(0);

                let time_updated = acf
                    .map(|a| a.time_updated)
                    .filter(|&t| t > 0)
                    .or_else(|| saved_entry.map(|(_, s)| s.time_updated))
                    .or_else(|| seed_entry.map(|s| s.time_updated))
                    .unwrap_or(0);

                let (title, description, enabled, sort_idx) = if let Some((idx, se)) = saved_entry {
                    (se.title.clone(), se.description.clone(), se.enabled, *idx)
                } else if let Some(seed) = seed_entry {
                    let order_idx = runcher_order
                        .iter()
                        .position(|id| id == &seed.runcher_id)
                        .unwrap_or(usize::MAX / 2);
                    (
                        seed.title.clone(),
                        seed.description.clone(),
                        seed.enabled,
                        order_idx,
                    )
                } else {
                    let fallback_title = pack_name.trim_end_matches(".pack").replace('_', " ");
                    (fallback_title, String::new(), false, usize::MAX)
                };

                if title.is_empty()
                    || title.ends_with("_legacy.bin")
                    || (saved_entry.is_none() && seed_entry.is_none())
                {
                    missing_meta_ids.push(steam_id.clone());
                }

                discovered.push((
                    sort_idx,
                    WorkshopMod {
                        steam_id,
                        title,
                        pack_name,
                        pack_path: resolved_pack_path,
                        workshop_dir: ws_dir,
                        is_legacy,
                        pack_type,
                        enabled,
                        file_size,
                        time_updated,
                        description,
                        in_game_data,
                    },
                ));
            }
        }
    }

    // Also discover standalone local .pack files in <game_dir>/data/
    if let Some(data_dir) = &game_data_dir {
        let mut claimed: HashSet<String> = discovered
            .iter()
            .map(|(_, m)| m.pack_name.to_ascii_lowercase())
            .collect();

        for dir in [data_dir.clone(), data_dir.join(PARKED_MOVIES_DIR)] {
            let Ok(entries) = fs::read_dir(dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let p = entry.path();
                if !p.is_file() {
                    continue;
                }
                let pack_name = entry.file_name().to_string_lossy().to_string();
                let name_lower = pack_name.to_ascii_lowercase();
                if !name_lower.ends_with(".pack")
                    || VANILLA_PACKS.contains(&name_lower.as_str())
                    || claimed.contains(&name_lower)
                {
                    continue;
                }

                let pack_type = read_pack_type(&p);
                if pack_type != PackType::Mod && pack_type != PackType::Movie {
                    continue;
                }

                let local_id = format!("local:{pack_name}");
                let saved_entry = saved_map.get(&local_id);
                let (title, description, enabled, sort_idx) = if let Some((idx, se)) = saved_entry {
                    (se.title.clone(), se.description.clone(), se.enabled, *idx)
                } else {
                    // The game auto-loads Movie packs in data/, so a new one starts ticked.
                    (
                        pack_name.trim_end_matches(".pack").replace('_', " "),
                        String::new(),
                        pack_type == PackType::Movie,
                        usize::MAX,
                    )
                };

                claimed.insert(name_lower);
                let file_size = fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
                discovered.push((
                    sort_idx,
                    WorkshopMod {
                        steam_id: local_id,
                        title,
                        pack_name,
                        pack_path: Some(p),
                        workshop_dir: data_dir.clone(),
                        is_legacy: false,
                        pack_type,
                        enabled,
                        file_size,
                        time_updated: 0,
                        description,
                        in_game_data: true,
                    },
                ));
            }
        }
    }

    // Sort: enabled mods first (preserving saved order), then disabled mods by saved index / title
    discovered.sort_by(|a, b| {
        (!a.1.enabled)
            .cmp(&!b.1.enabled)
            .then_with(|| a.0.cmp(&b.0))
            .then_with(|| a.1.title.to_lowercase().cmp(&b.1.title.to_lowercase()))
    });

    let mods = discovered.into_iter().map(|(_, m)| m).collect();
    (mods, missing_meta_ids)
}

/// Stably move all enabled mods to the top while preserving relative load order within each group.
pub fn sort_enabled_first(mods: &mut [WorkshopMod]) {
    mods.sort_by_key(|m| !m.enabled);
}

pub fn apply_remote_metadata(mods: &mut [WorkshopMod], updates: &[RemoteWorkshopMeta]) {
    let map: HashMap<&str, &RemoteWorkshopMeta> =
        updates.iter().map(|u| (u.steam_id.as_str(), u)).collect();
    for m in mods.iter_mut() {
        if let Some(meta) = map.get(m.steam_id.as_str()) {
            if !meta.title.is_empty() {
                m.title = meta.title.clone();
            }
            if !meta.description.is_empty() {
                m.description = meta.description.clone();
            }
            if m.file_size == 0 && meta.file_size > 0 {
                m.file_size = meta.file_size;
            }
            if m.time_updated == 0 && meta.time_updated > 0 {
                m.time_updated = meta.time_updated;
            }
        }
    }
}

fn is_in_data_dir(path: &Path, data_dir: Option<&Path>) -> bool {
    let (Some(dd), Some(parent)) = (data_dir, path.parent()) else {
        return false;
    };
    [dd.to_path_buf(), dd.join(PARKED_MOVIES_DIR)]
        .iter()
        .any(|d| {
            parent
                .to_string_lossy()
                .eq_ignore_ascii_case(&d.to_string_lossy())
        })
}

/// Resolve a saved pack path, following a `data/` pack that has been parked or restored since.
fn locate_pack(saved: &Path, data_dir: Option<&Path>) -> Option<PathBuf> {
    if saved.is_file() {
        return Some(saved.to_path_buf());
    }
    let dd = data_dir.filter(|_| is_in_data_dir(saved, data_dir))?;
    let name = saved.file_name()?;
    [dd.join(name), dd.join(PARKED_MOVIES_DIR).join(name)]
        .into_iter()
        .find(|p| p.is_file())
}

struct SeedMeta {
    runcher_id: String,
    title: String,
    description: String,
    enabled: bool,
    data_pack_path: Option<PathBuf>,
    time_updated: u64,
}

fn load_runcher_seed() -> HashMap<String, SeedMeta> {
    let mut map = HashMap::new();
    let Some(appdata) = std::env::var_os("APPDATA") else {
        return map;
    };
    let path = PathBuf::from(appdata)
        .join("FrodoWazEre")
        .join("runcher")
        .join("config")
        .join("game_config")
        .join("game_config_shogun_2.json");

    let Ok(content) = fs::read_to_string(path) else {
        return map;
    };
    let Ok(cfg) = serde_json::from_str::<RuncherGameConfig>(&content) else {
        return map;
    };

    if let Some(mods) = cfg.mods {
        for (runcher_id, entry) in mods {
            let Some(steam_id) = entry.steam_id else {
                continue;
            };
            if steam_id.is_empty() {
                continue;
            }
            let _ = entry.pack_type;
            let _ = entry.file_size;

            let data_pack_path = entry.paths.as_ref().and_then(|paths| {
                paths.iter().find_map(|raw| {
                    let cleaned = raw.strip_prefix(r"\\?\").unwrap_or(raw);
                    let p = PathBuf::from(cleaned);
                    if cleaned.to_ascii_lowercase().ends_with(".pack")
                        && cleaned.to_ascii_lowercase().contains(r"\data\")
                        && p.is_file()
                    {
                        Some(p)
                    } else {
                        None
                    }
                })
            });

            map.insert(
                steam_id,
                SeedMeta {
                    runcher_id,
                    title: entry.name.unwrap_or_default(),
                    description: entry.description.unwrap_or_default(),
                    enabled: entry.enabled.unwrap_or(false),
                    data_pack_path,
                    time_updated: entry.time_updated.unwrap_or(0),
                },
            );
        }
    }

    map
}

fn sanitize_filename(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
            out.push(c);
        } else if c == ' ' && !out.ends_with('_') {
            out.push('_');
        }
    }
    let trimmed = out.trim_matches('_').to_string();
    if trimmed.is_empty() {
        "workshop_mod".to_string()
    } else {
        trimmed
    }
}

pub fn shogun2_maps_dir() -> PathBuf {
    std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("The Creative Assembly")
        .join("Shogun2")
        .join("maps")
}

pub fn map_folder_name(m: &WorkshopMod) -> String {
    sanitize_filename(&m.title)
}

pub fn find_legacy_bin(workshop_dir: &Path) -> Option<PathBuf> {
    fs::read_dir(workshop_dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .find(|p| {
            p.is_file()
                && p.file_name()
                    .map(|n| {
                        n.to_string_lossy()
                            .to_ascii_lowercase()
                            .ends_with("_legacy.bin")
                    })
                    .unwrap_or(false)
        })
}

pub fn read_legacy_payload(legacy_bin: &Path) -> Result<Vec<u8>, String> {
    let raw = fs::read(legacy_bin).map_err(|e| format!("Failed to read legacy.bin: {e}"))?;
    if raw.starts_with(b"PFH") {
        Ok(raw)
    } else if raw.len() >= 2 && raw[0] == 0x78 {
        let mut decoder = ZlibDecoder::new(&raw[..]);
        let mut out = Vec::new();
        decoder
            .read_to_end(&mut out)
            .map_err(|e| format!("Zlib decompression failed: {e}"))?;
        Ok(out)
    } else {
        Err("Unsupported legacy.bin format (neither PFH nor zlib).".to_string())
    }
}

/// Extract a raw Shogun 2 map archive:
/// repeated `[null-terminated UTF-16LE filename][u64 LE data_len][bytes]` (with trailing 4-byte 0x00000000).
pub fn extract_raw_map_archive(payload: &[u8], maps_dir: &Path) -> Result<usize, String> {
    fs::create_dir_all(maps_dir).map_err(|e| format!("Failed to create map dir: {e}"))?;

    let mut pos = 0usize;
    let mut file_count = 0usize;
    while pos + 2 <= payload.len() {
        let mut end = pos;
        while end + 1 < payload.len() && (payload[end] != 0 || payload[end + 1] != 0) {
            end += 2;
        }
        if end + 2 > payload.len() {
            break;
        }
        if end == pos {
            break;
        }

        let u16s: Vec<u16> = payload[pos..end]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        let rel_name = String::from_utf16_lossy(&u16s);
        pos = end + 2;

        if pos + 8 > payload.len() {
            break;
        }
        let data_len = u64::from_le_bytes(payload[pos..pos + 8].try_into().unwrap()) as usize;
        pos += 8;
        if pos + data_len > payload.len() {
            break;
        }
        let safe_rel = Path::new(&rel_name)
            .file_name()
            .ok_or_else(|| "Invalid map entry name".to_string())?;
        fs::write(maps_dir.join(safe_rel), &payload[pos..pos + data_len])
            .map_err(|e| format!("Failed to write map file: {e}"))?;
        pos += data_len;
        file_count += 1;
    }

    if file_count == 0 {
        return Err("Decompressed legacy.bin did not contain a PFH pack or map files.".to_string());
    }
    Ok(file_count)
}

/// Extract a legacy `*_legacy.bin` Workshop item into `<game_dir>/data/` (for PFH packs)
/// or `%APPDATA%/The Creative Assembly/Shogun2/maps/<name>/` (for raw map archives).
pub fn extract_legacy_mod(m: &mut WorkshopMod, game_dir: Option<&Path>) -> Result<String, String> {
    let legacy_file = find_legacy_bin(&m.workshop_dir)
        .ok_or_else(|| "No _legacy.bin file found in workshop folder.".to_string())?;

    let payload = read_legacy_payload(&legacy_file)?;
    let base_name = map_folder_name(m);

    if payload.starts_with(b"PFH") {
        let dir = game_dir.ok_or_else(|| "Shogun 2 install directory not found.".to_string())?;
        let data_dir = dir.join("data");
        fs::create_dir_all(&data_dir).map_err(|e| format!("Failed to access data/: {e}"))?;
        let pack_name = format!("{base_name}.pack");
        let dst = data_dir.join(&pack_name);
        if fs::read(&dst).is_ok_and(|existing| existing != payload) {
            set_aside(&data_dir, &dst)?;
        }
        fs::write(&dst, &payload).map_err(|e| format!("Failed to write {}: {e}", dst.display()))?;
        m.pack_type = read_pack_type(&dst);
        m.pack_name = pack_name.clone();
        m.pack_path = Some(dst);
        m.in_game_data = true;
        return Ok(format!("Extracted pack to data/{pack_name}"));
    }

    let maps_dir = shogun2_maps_dir().join(&base_name);
    let file_count = extract_raw_map_archive(&payload, &maps_dir)?;
    Ok(format!(
        "Extracted {file_count} map files to Shogun2/maps/{base_name}"
    ))
}

fn load_runcher_order() -> Vec<String> {
    let Some(appdata) = std::env::var_os("APPDATA") else {
        return Vec::new();
    };
    let path = PathBuf::from(appdata)
        .join("FrodoWazEre")
        .join("runcher")
        .join("config")
        .join("game_config")
        .join("last_load_order_shogun_2.json");

    let Ok(content) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(cfg) = serde_json::from_str::<RuncherLastLoadOrder>(&content) else {
        return Vec::new();
    };
    cfg.mods.unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dummy_mod(id: &str, enabled: bool) -> WorkshopMod {
        WorkshopMod {
            steam_id: id.to_string(),
            title: id.to_string(),
            pack_name: format!("{id}.pack"),
            pack_path: None,
            workshop_dir: PathBuf::new(),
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
    fn sort_enabled_first_preserves_relative_order() {
        let mut mods = vec![
            dummy_mod("a", false),
            dummy_mod("b", true),
            dummy_mod("c", false),
            dummy_mod("d", true),
        ];
        sort_enabled_first(&mut mods);
        let ids: Vec<&str> = mods.iter().map(|m| m.steam_id.as_str()).collect();
        assert_eq!(ids, vec!["b", "d", "a", "c"]);
    }

    #[test]
    fn extract_raw_map_archive_parses_null_terminated_utf16_and_u64_len() {
        let mut payload = Vec::new();
        for (name, data) in [
            ("map_info.xml", b"<map/>".as_slice()),
            ("icon.tga", b"\x01\x02\x03".as_slice()),
        ] {
            for unit in name.encode_utf16() {
                payload.extend_from_slice(&unit.to_le_bytes());
            }
            payload.extend_from_slice(&0u16.to_le_bytes());
            payload.extend_from_slice(&(data.len() as u64).to_le_bytes());
            payload.extend_from_slice(data);
        }
        payload.extend_from_slice(&0u32.to_le_bytes());

        let tmp = std::env::temp_dir().join("better_runcher_test_raw_map");
        let _ = fs::remove_dir_all(&tmp);
        let count = extract_raw_map_archive(&payload, &tmp).expect("extract should succeed");
        assert_eq!(count, 2);
        assert_eq!(fs::read(tmp.join("map_info.xml")).unwrap(), b"<map/>");
        assert_eq!(fs::read(tmp.join("icon.tga")).unwrap(), b"\x01\x02\x03");
        let _ = fs::remove_dir_all(&tmp);
    }
}
