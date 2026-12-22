use serde::Deserialize;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use winreg::enums::HKEY_CURRENT_USER;
use winreg::RegKey;

pub const SHOGUN2_APP_ID: &str = "34330";

#[derive(Debug, Clone)]
pub struct SteamPaths {
    pub game_dir: Option<PathBuf>,
    pub workshop_content_dir: Option<PathBuf>,
    pub workshop_acf_path: Option<PathBuf>,
}

#[derive(Debug, Clone)]
pub struct AcfWorkshopItem {
    pub size: u64,
    pub time_updated: u64,
}

#[derive(Debug, Clone)]
pub struct RemoteWorkshopMeta {
    pub steam_id: String,
    pub title: String,
    pub description: String,
    pub file_size: u64,
    pub time_updated: u64,
    pub preview_url: String,
}

/// Locate Steam installation and Shogun 2 (34330) game + workshop directories.
pub fn discover_steam_paths() -> SteamPaths {
    let steam_root =
        find_steam_root().unwrap_or_else(|| PathBuf::from(r"C:\Program Files (x86)\Steam"));
    let libraries = parse_library_folders(&steam_root);

    let mut game_dir = None;
    let mut workshop_content_dir = None;
    let mut workshop_acf_path = None;

    for lib in &libraries {
        if game_dir.is_none() {
            let manifest = lib
                .join("steamapps")
                .join(format!("appmanifest_{SHOGUN2_APP_ID}.acf"));
            if manifest.is_file() {
                if let Some(install_dir) = extract_vdf_value(&manifest, "installdir") {
                    let candidate = lib.join("steamapps").join("common").join(install_dir);
                    if candidate.is_dir() {
                        game_dir = Some(candidate);
                    }
                }
            }
        }

        if workshop_content_dir.is_none() {
            let ws_dir = lib
                .join("steamapps")
                .join("workshop")
                .join("content")
                .join(SHOGUN2_APP_ID);
            if ws_dir.is_dir() {
                workshop_content_dir = Some(ws_dir);
            }
        }

        if workshop_acf_path.is_none() {
            let acf = lib
                .join("steamapps")
                .join("workshop")
                .join(format!("appworkshop_{SHOGUN2_APP_ID}.acf"));
            if acf.is_file() {
                workshop_acf_path = Some(acf);
            }
        }
    }

    SteamPaths {
        game_dir,
        workshop_content_dir,
        workshop_acf_path,
    }
}

fn find_steam_root() -> Option<PathBuf> {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let steam_key = hkcu.open_subkey(r"Software\Valve\Steam").ok()?;
    let path_str: String = steam_key.get_value("SteamPath").ok()?;
    let path = PathBuf::from(path_str.replace('/', "\\"));
    if path.is_dir() {
        Some(path)
    } else {
        None
    }
}

fn parse_library_folders(steam_root: &Path) -> Vec<PathBuf> {
    let mut libs = vec![steam_root.to_path_buf()];
    let vdf_path = steam_root.join("steamapps").join("libraryfolders.vdf");
    let Ok(content) = fs::read_to_string(&vdf_path) else {
        return libs;
    };

    for line in content.lines() {
        let tokens = parse_vdf_tokens(line);
        if tokens.len() >= 2 && tokens[0].eq_ignore_ascii_case("path") {
            let p = PathBuf::from(tokens[1].replace("\\\\", "\\"));
            if p.is_dir()
                && !libs
                    .iter()
                    .any(|existing| existing.eq_ignore_ascii_case_path(&p))
            {
                libs.push(p);
            }
        }
    }
    libs
}

trait PathEqIgnoreCase {
    fn eq_ignore_ascii_case_path(&self, other: &Path) -> bool;
}

impl PathEqIgnoreCase for PathBuf {
    fn eq_ignore_ascii_case_path(&self, other: &Path) -> bool {
        self.to_string_lossy()
            .eq_ignore_ascii_case(&other.to_string_lossy())
    }
}

fn extract_vdf_value(path: &Path, key: &str) -> Option<String> {
    let content = fs::read_to_string(path).ok()?;
    for line in content.lines() {
        let tokens = parse_vdf_tokens(line);
        if tokens.len() >= 2 && tokens[0].eq_ignore_ascii_case(key) {
            return Some(tokens[1].clone());
        }
    }
    None
}

/// Parse `WorkshopItemsInstalled` entries from `appworkshop_34330.acf`.
pub fn parse_workshop_acf(acf_path: &Path) -> HashMap<String, AcfWorkshopItem> {
    let mut items = HashMap::new();
    let Ok(content) = fs::read_to_string(acf_path) else {
        return items;
    };

    let mut in_installed = false;
    let mut depth_in_installed: i32 = 0;
    let mut current_id: Option<String> = None;
    let mut current_size: u64 = 0;
    let mut current_updated: u64 = 0;

    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }

        if !in_installed {
            let tokens = parse_vdf_tokens(line);
            if tokens.len() == 1 && tokens[0].eq_ignore_ascii_case("WorkshopItemsInstalled") {
                in_installed = true;
                depth_in_installed = 0;
            }
            continue;
        }

        if line == "{" {
            depth_in_installed += 1;
            continue;
        }

        if line == "}" {
            depth_in_installed -= 1;
            if depth_in_installed == 1 {
                if let Some(id) = current_id.take() {
                    items.insert(
                        id,
                        AcfWorkshopItem {
                            size: current_size,
                            time_updated: current_updated,
                        },
                    );
                }
            } else if depth_in_installed <= 0 {
                break;
            }
            continue;
        }

        let tokens = parse_vdf_tokens(line);
        if depth_in_installed == 1 && tokens.len() == 1 {
            current_id = Some(tokens[0].clone());
            current_size = 0;
            current_updated = 0;
        } else if depth_in_installed == 2 && tokens.len() >= 2 {
            match tokens[0].to_ascii_lowercase().as_str() {
                "size" => current_size = tokens[1].parse().unwrap_or(0),
                "timeupdated" => current_updated = tokens[1].parse().unwrap_or(0),
                _ => {}
            }
        }
    }

    items
}

fn parse_vdf_tokens(line: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '"' {
            let mut val = String::new();
            while let Some(nc) = chars.next() {
                if nc == '\\' {
                    if let Some(escaped) = chars.next() {
                        val.push(escaped);
                    }
                } else if nc == '"' {
                    break;
                } else {
                    val.push(nc);
                }
            }
            tokens.push(val);
        }
    }
    tokens
}

#[derive(Deserialize)]
struct SteamApiResponse {
    response: SteamApiBody,
}

#[derive(Deserialize)]
struct SteamApiBody {
    publishedfiledetails: Option<Vec<PublishedFileDetail>>,
}

#[derive(Deserialize)]
struct PublishedFileDetail {
    publishedfileid: Option<String>,
    result: Option<i32>,
    title: Option<String>,
    description: Option<String>,
    file_size: Option<serde_json::Value>,
    time_updated: Option<u64>,
    preview_url: Option<String>,
}

/// Batch-fetch Steam Workshop titles & descriptions for missing items.
pub fn fetch_workshop_details(ids: &[String]) -> Result<Vec<RemoteWorkshopMeta>, String> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }

    let mut results = Vec::new();
    for chunk in ids.chunks(50) {
        let mut form: Vec<(String, String)> = Vec::with_capacity(chunk.len() + 1);
        form.push(("itemcount".to_string(), chunk.len().to_string()));
        for (i, id) in chunk.iter().enumerate() {
            form.push((format!("publishedfileids[{i}]"), id.clone()));
        }

        let form_refs: Vec<(&str, &str)> =
            form.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();

        let resp: SteamApiResponse = ureq::post(
            "https://api.steampowered.com/ISteamRemoteStorage/GetPublishedFileDetails/v1/",
        )
        .send_form(&form_refs)
        .map_err(|e| format!("Steam API request failed: {e}"))?
        .into_json()
        .map_err(|e| format!("Steam API JSON parse failed: {e}"))?;

        if let Some(details) = resp.response.publishedfiledetails {
            for d in details {
                if d.result != Some(1) {
                    continue;
                }
                let Some(id) = d.publishedfileid else {
                    continue;
                };
                let title = d.title.unwrap_or_else(|| format!("Workshop Mod {id}"));
                let description = d.description.unwrap_or_default();
                let file_size = match d.file_size {
                    Some(serde_json::Value::Number(n)) => n.as_u64().unwrap_or(0),
                    Some(serde_json::Value::String(s)) => s.parse().unwrap_or(0),
                    _ => 0,
                };
                let time_updated = d.time_updated.unwrap_or(0);
                results.push(RemoteWorkshopMeta {
                    steam_id: id,
                    title,
                    description,
                    file_size,
                    time_updated,
                    preview_url: d.preview_url.unwrap_or_default(),
                });
            }
        }
    }

    Ok(results)
}
