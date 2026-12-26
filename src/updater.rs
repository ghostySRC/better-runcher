use serde::Deserialize;
use std::fs;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::process::Command;

pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const RELEASES_PAGE_URL: &str = "https://github.com/ghostySRC/better-runcher/releases";
const LATEST_API_URL: &str =
    "https://api.github.com/repos/ghostySRC/better-runcher/releases/latest";

#[derive(Debug, Clone)]
pub struct ReleaseInfo {
    pub tag: String,
    pub body: String,
    pub html_url: String,
    pub download_url: Option<String>,
    /// SHA-256 of the download as GitHub recorded it, if it did.
    pub sha256: Option<String>,
}

#[derive(Deserialize)]
struct GitHubRelease {
    tag_name: String,
    body: Option<String>,
    html_url: String,
    assets: Option<Vec<GitHubAsset>>,
}

#[derive(Deserialize)]
struct GitHubAsset {
    name: String,
    browser_download_url: String,
    digest: Option<String>,
}

fn parse_semver(tag: &str) -> Option<(u32, u32, u32)> {
    let clean = tag.trim().trim_start_matches('v');
    let mut parts = clean.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next().unwrap_or("0").parse().ok()?;
    let patch = parts
        .next()
        .unwrap_or("0")
        .split('-')
        .next()?
        .parse()
        .ok()?;
    Some((major, minor, patch))
}

pub fn is_newer_version(remote_tag: &str, current: &str) -> bool {
    match (parse_semver(remote_tag), parse_semver(current)) {
        (Some(r), Some(c)) => r > c,
        _ => false,
    }
}

pub fn check_for_updates() -> Result<Option<ReleaseInfo>, String> {
    let resp: GitHubRelease = ureq::get(LATEST_API_URL)
        .set("User-Agent", "better-runcher")
        .set("Accept", "application/vnd.github+json")
        .call()
        .map_err(|e| format!("Update check failed: {e}"))?
        .into_json()
        .map_err(|e| format!("Invalid GitHub release JSON: {e}"))?;

    if !is_newer_version(&resp.tag_name, APP_VERSION) {
        return Ok(None);
    }

    let asset = resp.assets.and_then(|mut assets| {
        let ends = |a: &GitHubAsset, ext: &str| a.name.to_ascii_lowercase().ends_with(ext);
        let index = assets
            .iter()
            .position(|a| ends(a, ".zip"))
            .or_else(|| assets.iter().position(|a| ends(a, ".exe")))?;
        Some(assets.swap_remove(index))
    });
    let sha256 = asset
        .as_ref()
        .and_then(|a| a.digest.as_deref()?.strip_prefix("sha256:"))
        .map(str::to_string);

    Ok(Some(ReleaseInfo {
        tag: resp.tag_name,
        body: resp.body.unwrap_or_default(),
        html_url: resp.html_url,
        download_url: asset.map(|a| a.browser_download_url),
        sha256,
    }))
}

/// Compare a download with its published SHA-256, using Windows to do the hashing.
fn verify_sha256(bytes: &[u8], expected: &str, scratch: &Path) -> Result<(), String> {
    fs::write(scratch, bytes).map_err(|e| format!("Failed to write download: {e}"))?;
    let mut command = Command::new("certutil");
    command.arg("-hashfile").arg(scratch).arg("SHA256");
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut command, 0x0800_0000);
    let output = command.output();
    let _ = fs::remove_file(scratch);
    let output = output.map_err(|e| format!("Could not check the download: {e}"))?;

    // The hash is the only line of 64 hex digits, whatever language Windows uses.
    let actual = String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(|line| line.replace(' ', "").trim().to_string())
        .find(|line| line.len() == 64 && line.chars().all(|c| c.is_ascii_hexdigit()))
        .ok_or("Could not check the download.")?;
    if actual.eq_ignore_ascii_case(expected) {
        Ok(())
    } else {
        Err("The download does not match the published checksum. Nothing was installed.".into())
    }
}

pub fn open_url(url: &str) {
    let _ = Command::new("cmd").args(["/C", "start", "", url]).spawn();
}

/// Remove leftover `.exe.old` from a previous in-app self-update.
pub fn cleanup_old_update_binary() {
    if let Ok(exe) = std::env::current_exe() {
        let old = exe.with_extension("exe.old");
        if old.is_file() {
            let _ = fs::remove_file(old);
        }
    }
}

#[derive(Debug, Clone)]
pub enum UpdateProgress {
    Downloading { downloaded: u64, total: Option<u64> },
    Installing,
    Finished(Result<PathBuf, String>),
}

fn extract_exe_bytes(downloaded: Vec<u8>) -> Result<Vec<u8>, String> {
    let exe_bytes = if downloaded.starts_with(b"PK\x03\x04") {
        let mut archive = zip::ZipArchive::new(Cursor::new(downloaded))
            .map_err(|e| format!("Failed to open update zip archive: {e}"))?;
        let mut target_index = None;
        for i in 0..archive.len() {
            let file = archive
                .by_index(i)
                .map_err(|e| format!("Failed reading zip entry: {e}"))?;
            let name = file.name().to_ascii_lowercase();
            if name.ends_with("better-runcher.exe") {
                target_index = Some(i);
                break;
            }
            if target_index.is_none() && name.ends_with(".exe") {
                target_index = Some(i);
            }
        }
        let idx = target_index.ok_or_else(|| {
            "Update zip archive does not contain a Windows executable.".to_string()
        })?;
        let mut exe_file = archive
            .by_index(idx)
            .map_err(|e| format!("Failed to extract executable from zip: {e}"))?;
        let mut out = Vec::with_capacity(exe_file.size() as usize);
        exe_file
            .read_to_end(&mut out)
            .map_err(|e| format!("Failed reading executable from zip: {e}"))?;
        out
    } else {
        downloaded
    };

    if exe_bytes.len() < 100 * 1024 || &exe_bytes[0..2] != b"MZ" {
        return Err("Downloaded file is not a valid Windows executable.".to_string());
    }
    Ok(exe_bytes)
}

/// Download the new release `.zip` or `.exe` with progress callbacks, swap it with the running
/// binary, and return the path to relaunch.
pub fn download_and_apply_update_with_progress(
    download_url: &str,
    sha256: Option<&str>,
    mut on_progress: impl FnMut(UpdateProgress),
) -> Result<PathBuf, String> {
    let current_exe =
        std::env::current_exe().map_err(|e| format!("Failed to locate current exe: {e}"))?;
    let parent = current_exe
        .parent()
        .ok_or_else(|| "Current exe has no parent directory".to_string())?;

    let staged_exe = parent.join("better-runcher.exe.new");
    let old_exe = current_exe.with_extension("exe.old");

    let resp = ureq::get(download_url)
        .set("User-Agent", "better-runcher")
        .call()
        .map_err(|e| format!("Failed to download update: {e}"))?;

    let total = resp
        .header("Content-Length")
        .and_then(|s| s.parse::<u64>().ok());

    let mut reader = resp.into_reader().take(50 * 1024 * 1024);
    let mut bytes = Vec::with_capacity(total.unwrap_or(8 * 1024 * 1024) as usize);
    let mut buf = [0u8; 32 * 1024];
    let mut downloaded = 0u64;

    on_progress(UpdateProgress::Downloading { downloaded, total });

    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| format!("Failed reading update stream: {e}"))?;
        if n == 0 {
            break;
        }
        bytes.extend_from_slice(&buf[..n]);
        downloaded += n as u64;
        on_progress(UpdateProgress::Downloading { downloaded, total });
    }

    on_progress(UpdateProgress::Installing);

    if let Some(expected) = sha256 {
        verify_sha256(&bytes, expected, &parent.join("better-runcher.download"))?;
    }

    let exe_bytes = extract_exe_bytes(bytes)?;

    fs::write(&staged_exe, &exe_bytes)
        .map_err(|e| format!("Failed to write staged update: {e}"))?;

    if old_exe.exists() {
        let _ = fs::remove_file(&old_exe);
    }

    if let Err(e) = fs::rename(&current_exe, &old_exe) {
        let _ = fs::remove_file(&staged_exe);
        return Err(format!("Failed to stage current executable: {e}"));
    }

    if let Err(e) = fs::rename(&staged_exe, &current_exe) {
        let _ = fs::rename(&old_exe, &current_exe);
        return Err(format!("Failed to install new executable: {e}"));
    }

    Ok(current_exe)
}

pub struct PatchNoteEntry {
    pub version: &'static str,
    pub date: &'static str,
    pub highlights: &'static [&'static str],
}

pub const PATCH_NOTES: &[PatchNoteEntry] = &[
    PatchNoteEntry {
        version: "v0.5.1",
        date: "2026-12-26",
        highlights: &[
            "Restore a save backup from Settings. Your current files are backed up first.",
            "Undo and redo changes to the mod list, including Enable All and Disable All (Ctrl+Z, Ctrl+Y).",
            "Fixed: the game no longer launches when saving your mods failed.",
            "Fixed: the game can no longer be launched while it is already running.",
            "Fixed: a backup that fails partway is removed instead of counting as a complete one.",
        ],
    },
    PatchNoteEntry {
        version: "v0.5.0",
        date: "2026-12-22",
        highlights: &[
            "Profiles: save, switch and delete named mod sets.",
            "Drag mods to reorder; Ctrl/Shift-click to select several and change them together.",
            "Copy a load-order code to share, or paste one, with links to any missing Workshop mods.",
            "Conflicts tab: lists enabled packs that contain the same files.",
            "Crash finder in Crash Tracer: narrows down a crashing mod by testing half at a time.",
            "Workshop thumbnails, cleaner descriptions, update dates and [Updated] badges.",
            "Saves and preferences are backed up before each launch (last 10 kept; can be turned off in Settings).",
            "Updates are checked against GitHub's SHA-256 checksum before installing.",
            "Fixed: unticked Movie packs no longer load anyway. They are moved to data/_disabled_movies.",
            "Fixed: unmanaged packs in data/ are backed up to data/_replaced_packs before being overwritten.",
            "Fixed: conflict scanner misread some pack headers; unsaved changes are now saved on close and before updating.",
            "Fixed: arrow and remove buttons showing as empty boxes.",
        ],
    },
    PatchNoteEntry {
        version: "v0.4.7",
        date: "2026-12-17",
        highlights: &[
            "Added Settings tab with toggle for automatic update check on startup.",
            "Added Patch Notes entries for v0.4.4 and v0.4.5.",
        ],
    },
    PatchNoteEntry {
        version: "v0.4.6",
        date: "2026-12-17",
        highlights: &[
            "Fixed Refresh disabling newly enabled mods by saving pending mod state before reloading.",
        ],
    },
    PatchNoteEntry {
        version: "v0.4.5",
        date: "2026-12-02",
        highlights: &[
            "Removed Shogun2/maps auto-sync that crashed Empire.Retail.dll on battle type switch.",
        ],
    },
    PatchNoteEntry {
        version: "v0.4.4",
        date: "2026-12-02",
        highlights: &[
            "Synced legacy raw maps to Shogun2/maps.",
        ],
    },
    PatchNoteEntry {
        version: "v0.4.3",
        date: "2026-11-29",
        highlights: &[
            "Added live download progress bar (with MB progress & percentage) during in-app updates.",
            "Startup update auto-check verified.",
        ],
    },
    PatchNoteEntry {
        version: "v0.4.2",
        date: "2026-11-29",
        highlights: &[
            "Updated README documentation and verified in-app auto-updater release.",
        ],
    },
    PatchNoteEntry {
        version: "v0.4.1",
        date: "2026-11-29",
        highlights: &[
            "In-app auto-updater: clicking Install Update downloads the new build, swaps the executable in-place, and restarts Better Runcher automatically.",
        ],
    },
    PatchNoteEntry {
        version: "v0.4.0",
        date: "2026-11-29",
        highlights: &[
            "Enabled mods pinned to top: enabled mods always stay at the top of the mod list while preserving relative load order.",
            "Crash Tracer tab: monitors shogun2.exe exits, queries Windows Event Log crash reports, decodes NTSTATUS exit codes & faulting modules, and scans .mdmp dumps and Shogun 2 logs.",
            "Active .pack conflict scanner: inspects PFH2/PFH3/PFH4 mod file tables to detect overlapping db/, startpos.esf, and script/ edits with load-order solutions.",
        ],
    },
    PatchNoteEntry {
        version: "v0.3.0",
        date: "2026-11-28",
        highlights: &[
            "Built-in _legacy.bin extractor: decompresses legacy Workshop mods & maps directly into data/ or Shogun2/maps/.",
            "Clean Vanilla / Multiplayer Launch mode: launches unmodded Shogun 2 while preserving your saved modlist and load order.",
            "GitHub update checker: checks ghostySRC/better-runcher releases for newer builds.",
            "In-app Patch Notes tab.",
        ],
    },
    PatchNoteEntry {
        version: "v0.2.0",
        date: "2026-11-27",
        highlights: &[
            "Added Upload to Workshop tab with reusable mod presets, data/ quick-pick, and 1-click SteamCMD setup.",
            "Detects standalone local .pack mods in Total War SHOGUN 2/data/ alongside Steam Workshop subscriptions.",
            "Fixed Shogun 2 mod & map loading by syncing enabled Workshop .pack files into data/ and encoding user.script.txt as UTF-16LE with BOM.",
            "Upgraded desktop & taskbar icon to a samurai kabuto crest.",
        ],
    },
    PatchNoteEntry {
        version: "v0.1.0",
        date: "2026-11-27",
        highlights: &[
            "Initial Rust/egui release exclusively for Total War: Shogun 2.",
            "Fast 8-byte PFH header scanning, background Steam Workshop metadata sync, and direct shogun2.exe launch bypassing CA's mod menu.",
        ],
    },
];

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn semver_comparison_works() {
        assert!(is_newer_version("v0.3.1", "0.3.0"));
        assert!(is_newer_version("v1.0.0", "0.3.0"));
        assert!(!is_newer_version("v0.3.0", "0.3.0"));
        assert!(!is_newer_version("v0.2.9", "0.3.0"));
    }

    #[test]
    fn checksum_accepts_a_match_and_rejects_a_mismatch() {
        let file = std::env::temp_dir().join("better_runcher_hash_test");
        let abc = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert!(verify_sha256(b"abc", abc, &file).is_ok());
        assert!(verify_sha256(b"abd", abc, &file).is_err());
        assert!(!file.exists());
    }

    #[test]
    fn extract_exe_bytes_supports_raw_and_zip() {
        let mut fake_exe = vec![0u8; 128 * 1024];
        fake_exe[0] = b'M';
        fake_exe[1] = b'Z';

        assert_eq!(
            extract_exe_bytes(fake_exe.clone()).unwrap().len(),
            fake_exe.len()
        );

        let mut zip_buf = Cursor::new(Vec::new());
        {
            let mut writer = zip::ZipWriter::new(&mut zip_buf);
            let options = zip::write::SimpleFileOptions::default();
            writer.start_file("better-runcher.exe", options).unwrap();
            writer.write_all(&fake_exe).unwrap();
            writer.finish().unwrap();
        }
        let extracted = extract_exe_bytes(zip_buf.into_inner()).unwrap();
        assert_eq!(extracted, fake_exe);

        assert!(extract_exe_bytes(b"not an exe".to_vec()).is_err());
    }
}
