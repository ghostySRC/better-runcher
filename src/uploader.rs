use crate::mods::{read_pack_type, PackType};
use crate::steam::SHOGUN2_APP_ID;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

const VANILLA_PACKS: &[&str] = &[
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum UploadVisibility {
    Public = 0,
    FriendsOnly = 1,
    Private = 2,
    Unlisted = 3,
}

impl UploadVisibility {
    pub fn label(self) -> &'static str {
        match self {
            UploadVisibility::Public => "Public",
            UploadVisibility::FriendsOnly => "Friends Only",
            UploadVisibility::Private => "Private",
            UploadVisibility::Unlisted => "Unlisted",
        }
    }

    pub fn as_vdf_value(self) -> &'static str {
        match self {
            UploadVisibility::Public => "0",
            UploadVisibility::FriendsOnly => "1",
            UploadVisibility::Private => "2",
            UploadVisibility::Unlisted => "3",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UploadPreset {
    pub id: String,
    pub published_file_id: String,
    pub title: String,
    pub description: String,
    pub change_note: String,
    pub pack_path: String,
    pub preview_path: String,
    pub visibility: UploadVisibility,
}

impl Default for UploadPreset {
    fn default() -> Self {
        Self {
            id: format!(
                "mod_{}",
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0)
            ),
            published_file_id: "0".to_string(),
            title: String::new(),
            description: String::new(),
            change_note: "Initial upload".to_string(),
            pack_path: String::new(),
            preview_path: String::new(),
            visibility: UploadVisibility::Public,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UploadConfig {
    pub steam_username: String,
    pub presets: Vec<UploadPreset>,
}

fn appdata_dir() -> PathBuf {
    std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("BetterRuncher")
}

pub fn upload_config_path() -> PathBuf {
    appdata_dir().join("upload_presets.json")
}

pub fn load_upload_config() -> UploadConfig {
    let Ok(content) = fs::read_to_string(upload_config_path()) else {
        return UploadConfig::default();
    };
    serde_json::from_str(&content).unwrap_or_default()
}

pub fn save_upload_config(cfg: &UploadConfig) -> Result<(), String> {
    let path = upload_config_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Failed to create config dir: {e}"))?;
    }
    let json = serde_json::to_string_pretty(cfg).map_err(|e| format!("Serialize error: {e}"))?;
    fs::write(path, json).map_err(|e| format!("Failed to write upload presets: {e}"))
}

pub fn steamcmd_dir() -> PathBuf {
    appdata_dir().join("steamcmd")
}

pub fn find_steamcmd() -> Option<PathBuf> {
    let candidates = [
        steamcmd_dir().join("steamcmd.exe"),
        PathBuf::from(r"C:\steamcmd\steamcmd.exe"),
        PathBuf::from(r"D:\steamcmd\steamcmd.exe"),
    ];
    for c in candidates {
        if c.is_file() {
            return Some(c);
        }
    }

    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let exe = dir.join("steamcmd.exe");
            if exe.is_file() {
                return Some(exe);
            }
        }
    }
    None
}

pub fn download_steamcmd() -> Result<PathBuf, String> {
    let dir = steamcmd_dir();
    fs::create_dir_all(&dir).map_err(|e| format!("Failed to create steamcmd dir: {e}"))?;
    let zip_path = dir.join("steamcmd.zip");

    let mut resp = ureq::get("https://steamcdn-a.akamaihd.net/client/installer/steamcmd.zip")
        .call()
        .map_err(|e| format!("Failed to download SteamCMD: {e}"))?
        .into_reader();

    let mut file =
        fs::File::create(&zip_path).map_err(|e| format!("Failed to create steamcmd.zip: {e}"))?;
    std::io::copy(&mut resp, &mut file).map_err(|e| format!("Failed to save steamcmd.zip: {e}"))?;
    file.flush()
        .map_err(|e| format!("Failed to flush steamcmd.zip: {e}"))?;
    drop(file);

    let status = Command::new("powershell")
        .args([
            "-NoProfile",
            "-Command",
            &format!(
                "Expand-Archive -LiteralPath '{}' -DestinationPath '{}' -Force",
                zip_path.display(),
                dir.display()
            ),
        ])
        .status()
        .map_err(|e| format!("Failed to extract steamcmd.zip: {e}"))?;

    let _ = fs::remove_file(&zip_path);
    if !status.success() {
        return Err("PowerShell Expand-Archive failed extracting steamcmd.zip".to_string());
    }

    let exe = dir.join("steamcmd.exe");
    if exe.is_file() {
        Ok(exe)
    } else {
        Err("steamcmd.exe not found after extraction".to_string())
    }
}

pub fn list_local_mod_packs(game_dir: Option<&Path>) -> Vec<PathBuf> {
    let Some(data_dir) = game_dir.map(|g| g.join("data")) else {
        return Vec::new();
    };
    let Ok(entries) = fs::read_dir(data_dir) else {
        return Vec::new();
    };

    let mut packs = Vec::new();
    for entry in entries.flatten() {
        let p = entry.path();
        if !p.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        if !name.ends_with(".pack") || VANILLA_PACKS.contains(&name.as_str()) {
            continue;
        }
        let pt = read_pack_type(&p);
        if pt == PackType::Mod || pt == PackType::Movie {
            packs.push(p);
        }
    }
    packs.sort();
    packs
}

fn escape_vdf(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\r', "")
}

pub fn build_vdf_content(
    preset: &UploadPreset,
    staging_dir: &Path,
    preview_path: Option<&Path>,
) -> String {
    let pub_id = preset.published_file_id.trim();
    let pub_id = if pub_id.is_empty() { "0" } else { pub_id };

    let mut out = String::new();
    out.push_str("\"workshopitem\"\n{\n");
    out.push_str(&format!("\t\"appid\"\t\t\"{SHOGUN2_APP_ID}\"\n"));
    out.push_str(&format!(
        "\t\"publishedfileid\"\t\t\"{}\"\n",
        escape_vdf(pub_id)
    ));
    out.push_str(&format!(
        "\t\"contentfolder\"\t\t\"{}\"\n",
        escape_vdf(&staging_dir.to_string_lossy())
    ));
    if let Some(prev) = preview_path {
        out.push_str(&format!(
            "\t\"previewfile\"\t\t\"{}\"\n",
            escape_vdf(&prev.to_string_lossy())
        ));
    }
    out.push_str(&format!(
        "\t\"visibility\"\t\t\"{}\"\n",
        preset.visibility.as_vdf_value()
    ));
    out.push_str(&format!(
        "\t\"title\"\t\t\"{}\"\n",
        escape_vdf(preset.title.trim())
    ));
    out.push_str(&format!(
        "\t\"description\"\t\t\"{}\"\n",
        escape_vdf(preset.description.trim())
    ));
    out.push_str(&format!(
        "\t\"changenote\"\t\t\"{}\"\n",
        escape_vdf(preset.change_note.trim())
    ));
    out.push_str("}\n");
    out
}

pub fn stage_and_build_vdf(preset: &UploadPreset) -> Result<(PathBuf, PathBuf), String> {
    let pack_src = PathBuf::from(preset.pack_path.trim());
    if !pack_src.is_file() {
        return Err(format!("Mod .pack file not found: {}", pack_src.display()));
    }
    let pt = read_pack_type(&pack_src);
    if pt == PackType::Unknown {
        return Err("Selected file is not a valid Total War PFH .pack file.".to_string());
    }
    if preset.title.trim().is_empty() {
        return Err("Mod title cannot be empty.".to_string());
    }

    let preview_path = if preset.preview_path.trim().is_empty() {
        None
    } else {
        let p = PathBuf::from(preset.preview_path.trim());
        if !p.is_file() {
            return Err(format!("Preview image not found: {}", p.display()));
        }
        Some(p)
    };

    let safe_id: String = preset
        .id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let base_dir = appdata_dir().join("staging").join(safe_id);
    let content_dir = base_dir.join("content");
    if content_dir.exists() {
        let _ = fs::remove_dir_all(&content_dir);
    }
    fs::create_dir_all(&content_dir).map_err(|e| format!("Failed to create staging dir: {e}"))?;

    let pack_name = pack_src
        .file_name()
        .ok_or_else(|| "Invalid pack filename".to_string())?;
    let staged_pack = content_dir.join(pack_name);
    if fs::hard_link(&pack_src, &staged_pack).is_err() {
        fs::copy(&pack_src, &staged_pack)
            .map_err(|e| format!("Failed to stage .pack file: {e}"))?;
    }

    let vdf_path = base_dir.join("workshop_item.vdf");
    let vdf_content = build_vdf_content(preset, &content_dir, preview_path.as_deref());
    fs::write(&vdf_path, vdf_content).map_err(|e| format!("Failed to write VDF file: {e}"))?;

    Ok((vdf_path, content_dir))
}

pub fn run_steamcmd_upload(
    steamcmd_exe: &Path,
    username: &str,
    vdf_path: &Path,
) -> Result<(bool, String), String> {
    let user = username.trim();
    if user.is_empty() {
        return Err("Steam username is required.".to_string());
    }

    // Run inside a visible console window so first-time password / Steam Guard 2FA works interactively.
    let cmd_str = format!(
        "\"{}\" +login \"{}\" +workshop_build_item \"{}\" +quit",
        steamcmd_exe.display(),
        user,
        vdf_path.display()
    );
    let status = Command::new("cmd")
        .args(["/C", &format!("{cmd_str} & if errorlevel 1 (echo. & echo Upload failed. Press any key... & pause >nul) else (timeout /t 2 >nul)")])
        .status()
        .map_err(|e| format!("Failed to start SteamCMD: {e}"))?;

    let updated_id = read_published_id_from_vdf(vdf_path).unwrap_or_default();
    Ok((status.success(), updated_id))
}

pub fn read_published_id_from_vdf(vdf_path: &Path) -> Option<String> {
    let content = fs::read_to_string(vdf_path).ok()?;
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed
            .to_ascii_lowercase()
            .starts_with("\"publishedfileid\"")
        {
            let parts: Vec<&str> = trimmed.split('"').collect();
            if parts.len() >= 4 {
                let id = parts[3].trim();
                if !id.is_empty() && id != "0" {
                    return Some(id.to_string());
                }
            }
        }
    }
    None
}

pub fn pick_file_dialog(filter: &str, title: &str) -> Option<PathBuf> {
    let script = format!(
        "Add-Type -AssemblyName System.Windows.Forms; $d = New-Object System.Windows.Forms.OpenFileDialog; $d.Filter = '{}'; $d.Title = '{}'; if ($d.ShowDialog() -eq 'OK') {{ $d.FileName }}",
        filter.replace('\'', "''"),
        title.replace('\'', "''")
    );
    let out = Command::new("powershell")
        .args(["-NoProfile", "-STA", "-Command", &script])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let path_str = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if path_str.is_empty() {
        None
    } else {
        Some(PathBuf::from(path_str))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vdf_escapes_and_includes_fields() {
        let preset = UploadPreset {
            id: "test".into(),
            published_file_id: "0".into(),
            title: "My \"Cool\" Mod".into(),
            description: "Line 1\nLine 2".into(),
            change_note: "v1".into(),
            pack_path: r"D:\Mods\cool.pack".into(),
            preview_path: String::new(),
            visibility: UploadVisibility::FriendsOnly,
        };
        let vdf = build_vdf_content(&preset, Path::new(r"C:\staging\content"), None);
        assert!(vdf.contains("\"appid\"\t\t\"34330\""));
        assert!(vdf.contains("\"publishedfileid\"\t\t\"0\""));
        assert!(vdf.contains(r#""contentfolder"		"C:\\staging\\content""#));
        assert!(vdf.contains("\"visibility\"\t\t\"1\""));
        assert!(vdf.contains(r#""title"		"My \"Cool\" Mod""#));
        assert!(!vdf.contains("previewfile"));
    }

    #[test]
    fn parses_published_id_from_vdf() {
        let dir = std::env::temp_dir().join("better_runcher_vdf_test");
        let _ = fs::create_dir_all(&dir);
        let p = dir.join("item.vdf");
        fs::write(
            &p,
            "\"workshopitem\"\n{\n\t\"appid\"\t\t\"34330\"\n\t\"publishedfileid\"\t\t\"3899123456\"\n}\n",
        )
        .unwrap();
        assert_eq!(
            read_published_id_from_vdf(&p).as_deref(),
            Some("3899123456")
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
