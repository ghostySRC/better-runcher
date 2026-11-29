use serde::Deserialize;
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

    let download_url = resp.assets.and_then(|assets| {
        assets
            .into_iter()
            .find(|a| a.name.to_ascii_lowercase().ends_with(".exe"))
            .map(|a| a.browser_download_url)
    });

    Ok(Some(ReleaseInfo {
        tag: resp.tag_name,
        body: resp.body.unwrap_or_default(),
        html_url: resp.html_url,
        download_url,
    }))
}

pub fn open_url(url: &str) {
    let _ = Command::new("cmd").args(["/C", "start", "", url]).spawn();
}

pub struct PatchNoteEntry {
    pub version: &'static str,
    pub date: &'static str,
    pub highlights: &'static [&'static str],
}

pub const PATCH_NOTES: &[PatchNoteEntry] = &[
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

    #[test]
    fn semver_comparison_works() {
        assert!(is_newer_version("v0.3.1", "0.3.0"));
        assert!(is_newer_version("v1.0.0", "0.3.0"));
        assert!(!is_newer_version("v0.3.0", "0.3.0"));
        assert!(!is_newer_version("v0.2.9", "0.3.0"));
    }
}
