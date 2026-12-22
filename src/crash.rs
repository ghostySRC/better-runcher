use crate::launcher::user_script_path;
use crate::mods::{PackType, WorkshopMod};
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::Command;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Critical,
    Warning,
    Info,
}

impl Severity {
    pub fn label(self) -> &'static str {
        match self {
            Severity::Critical => "CRITICAL",
            Severity::Warning => "WARNING",
            Severity::Info => "INFO",
        }
    }
}

#[derive(Debug, Clone)]
pub struct LiveExitInfo {
    pub exit_code: Option<i32>,
    pub elapsed_secs: f64,
    pub launched_vanilla: bool,
}

#[derive(Debug, Clone)]
pub struct CrashEvent {
    pub source: String,
    pub timestamp: String,
    pub exit_code: Option<String>,
    pub faulting_module: Option<String>,
    pub summary: String,
}

#[derive(Debug, Clone)]
pub struct CrashFinding {
    pub severity: Severity,
    pub title: String,
    pub details: String,
    pub solutions: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct PackConflict {
    pub pack_a: String,
    pub pack_b: String,
    pub overlapping_paths: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct CrashReport {
    pub recent_events: Vec<CrashEvent>,
    pub findings: Vec<CrashFinding>,
    pub pack_conflicts: Vec<PackConflict>,
    pub log_snippets: Vec<(String, String)>,
    pub dump_files: Vec<PathBuf>,
}

pub fn shogun2_appdata_dir() -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("The Creative Assembly").join("Shogun2")
}

pub fn decode_windows_exit_code(code: i32) -> (&'static str, &'static str, Vec<&'static str>) {
    let u = code as u32;
    match u {
        0xC000_0005 => (
            "Access Violation (0xC0000005)",
            "Shogun 2 tried to read or write invalid memory. This is the most common CTD in Shogun 2.",
            vec![
                "Check for conflicting mods (especially multiple overhauls, startpos.esf, or db/ table edits).",
                "Test launching Vanilla (MP) to confirm whether a mod is causing the crash.",
                "Delete or rename %APPDATA%\\The Creative Assembly\\Shogun2\\scripts\\preferences.script.txt so the game regenerates it.",
                "Disable third-party overlays (Steam Overlay, Discord, RivaTuner/MSI Afterburner, GeForce Experience).",
            ],
        ),
        0xC000_00FD => (
            "Stack Overflow (0xC00000FD)",
            "A script, UI layout, or corrupted pack caused infinite recursion.",
            vec![
                "Disable recently added script/UI mods and test again.",
                "Verify integrity of game files in Steam.",
            ],
        ),
        0xC000_0409 => (
            "Stack Buffer Overrun (0xC0000409)",
            "A native library or graphics/audio hook aborted due to memory corruption.",
            vec![
                "Disable audio/overlay software (Nahimic, Sonic Studio, RivaTuner, Discord Overlay).",
                "Switch DirectX mode in preferences.script.txt (DX11 <-> DX9).",
            ],
        ),
        0xC000_0135 => (
            "Missing DLL (0xC0000135)",
            "Windows could not find a required DLL when starting Shogun 2.",
            vec![
                "Verify game files in Steam (Properties -> Installed Files -> Verify integrity).",
                "Install/repair Microsoft Visual C++ 2005/2008/2010 (x86) Redistributables and DirectX 9.0c.",
            ],
        ),
        0xC000_007B => (
            "Invalid Image Format (0xC000007B)",
            "A 64-bit DLL was loaded instead of a 32-bit DLL (Shogun 2 is 32-bit).",
            vec![
                "Reinstall 32-bit (x86) Visual C++ Redistributables and DirectX End-User Runtime.",
                "Remove any 64-bit ReShade/d3d11.dll/dxgi.dll files placed in the Shogun 2 folder.",
            ],
        ),
        0xE06D_7363 => (
            "Unhandled C++ Exception (0xE06D7363)",
            "Shogun 2 threw an unhandled internal C++ exception.",
            vec![
                "Check modified.log and Pack Conflicts below for broken or conflicting mod data.",
                "Clear %APPDATA%\\The Creative Assembly\\Shogun2\\fx_cache and restart.",
            ],
        ),
        _ => (
            "Abnormal Exit",
            "Shogun 2 exited with a non-zero status code.",
            vec![
                "Review the Windows Event Log entries and Pack Conflicts below.",
                "Try Launch Vanilla (MP) to isolate whether the crash is mod-related.",
            ],
        ),
    }
}

fn diagnose_faulting_module(module: &str) -> Option<CrashFinding> {
    let m = module.to_ascii_lowercase();
    if m.contains("awesomium") {
        return Some(CrashFinding {
            severity: Severity::Critical,
            title: format!("Faulting Module: {module} (In-Game Encyclopedia / Web View)"),
            details: "Shogun 2's legacy Awesomium browser component crashed. This commonly happens when opening the encyclopedia or on modern Windows builds.".to_string(),
            solutions: vec![
                "Clear %APPDATA%\\The Creative Assembly\\Shogun2\\fx_cache.".to_string(),
                "Avoid opening the in-game encyclopedia during campaigns, or run shogun2.exe in Windows 7/8 compatibility mode.".to_string(),
                "Verify integrity of game files in Steam to ensure Awesomium.dll is intact.".to_string(),
            ],
        });
    }
    if m.contains("d3d11")
        || m.contains("dxgi")
        || m.contains("d3d9")
        || m.contains("nvwgf2um")
        || m.contains("nvd3dum")
        || m.contains("atidxx")
        || m.contains("aticfx")
        || m.contains("igdumdim")
    {
        return Some(CrashFinding {
            severity: Severity::Critical,
            title: format!("Faulting Module: {module} (DirectX / GPU Driver)"),
            details: "The crash occurred inside the graphics driver or DirectX runtime.".to_string(),
            solutions: vec![
                "Switch between DirectX 11 and DirectX 9 in preferences.script.txt (gfx_device_type 0; for DX9, 1; for DX11).".to_string(),
                "Disable MSAA / anti-aliasing or lower shader model in Shogun 2 graphics settings.".to_string(),
                "Disable overlays (Steam Overlay, Discord, RivaTuner/Afterburner) and remove any ReShade/ENB DLLs from the Shogun 2 folder.".to_string(),
                "Update or clean-reinstall your GPU drivers.".to_string(),
            ],
        });
    }
    if m.contains("gameoverlayrenderer") || m.contains("rtsshooks") || m.contains("nahimic") {
        return Some(CrashFinding {
            severity: Severity::Critical,
            title: format!("Faulting Module: {module} (Third-Party Overlay / Audio Hook)"),
            details: "An external overlay or audio enhancement DLL injected into Shogun 2 and caused a crash.".to_string(),
            solutions: vec![
                "Disable Steam Overlay for Shogun 2 (Steam -> Properties -> General -> Enable the Steam Overlay).".to_string(),
                "Close or exclude shogun2.exe in RivaTuner Statistics Server, MSI Afterburner, Discord, or Nahimic/Sonic Studio.".to_string(),
            ],
        });
    }
    if m.contains("ntdll") {
        return Some(CrashFinding {
            severity: Severity::Warning,
            title: format!("Faulting Module: {module} (Windows Heap / Memory Fault)"),
            details: "Crashes in ntdll.dll usually point to heap corruption from a bad mod pack, corrupted preferences, or hitting the 32-bit memory limit.".to_string(),
            solutions: vec![
                "Delete %APPDATA%\\The Creative Assembly\\Shogun2\\scripts\\preferences.script.txt and let the game recreate it.".to_string(),
                "Check Pack Conflicts below and disable conflicting or outdated mods.".to_string(),
                "If crashing in large battles/late campaign, lower unit size or texture quality to reduce 32-bit RAM usage.".to_string(),
            ],
        });
    }
    None
}

#[derive(Deserialize)]
struct WinEventRaw {
    #[serde(rename = "TimeCreated")]
    time_created: Option<String>,
    #[serde(rename = "Id")]
    id: Option<u32>,
    #[serde(rename = "Msg")]
    msg: Option<String>,
}

fn extract_field_value(msg: &str, prefixes: &[&str]) -> Option<String> {
    for line in msg.lines() {
        let trimmed = line.trim();
        for prefix in prefixes {
            if let Some(rest) = trimmed.strip_prefix(prefix) {
                let val = rest.trim().trim_end_matches(',').trim();
                if !val.is_empty() {
                    return Some(val.to_string());
                }
            }
        }
    }
    None
}

fn extract_hex_code(msg: &str) -> Option<String> {
    for token in msg.split(|c: char| c.is_whitespace() || c == ',' || c == ';' || c == ')') {
        let t = token.trim_start_matches('(');
        if (t.starts_with("0x") || t.starts_with("0X"))
            && t.len() >= 6
            && t[2..].chars().all(|c| c.is_ascii_hexdigit())
        {
            return Some(t.to_string());
        }
    }
    None
}

#[cfg(windows)]
fn query_windows_crash_events() -> Vec<CrashEvent> {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let ps_script = r#"
$events = Get-WinEvent -FilterHashtable @{LogName='Application'; Id=1000,1001} -MaxEvents 60 -ErrorAction SilentlyContinue |
  Where-Object { $_.Message -match 'Shogun2|Awesomium' } |
  Select-Object -First 5 @{N='TimeCreated';E={$_.TimeCreated.ToString('yyyy-MM-dd HH:mm:ss')}}, Id, @{N='Msg';E={$_.Message}};
if ($events) { $events | ConvertTo-Json -Compress }
"#;

    let Ok(output) = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", ps_script])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
    else {
        return Vec::new();
    };

    if !output.status.success() {
        return Vec::new();
    }

    let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if text.is_empty() {
        return Vec::new();
    }

    let raw_events: Vec<WinEventRaw> = if text.starts_with('[') {
        serde_json::from_str(&text).unwrap_or_default()
    } else if text.starts_with('{') {
        serde_json::from_str::<WinEventRaw>(&text)
            .map(|e| vec![e])
            .unwrap_or_default()
    } else {
        Vec::new()
    };

    raw_events
        .into_iter()
        .map(|ev| {
            let msg = ev.msg.unwrap_or_default();
            let faulting_module = extract_field_value(
                &msg,
                &[
                    "Faulting module name:",
                    "Name des fehlerhaften Moduls:",
                    "Nom du module défaillant",
                ],
            )
            .map(|s| s.split(',').next().unwrap_or(&s).trim().to_string());

            let exc_code = extract_field_value(
                &msg,
                &["Exception code:", "Ausnahmecode:", "Code d’exception"],
            )
            .or_else(|| extract_hex_code(&msg));

            let summary = msg
                .lines()
                .take(4)
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .collect::<Vec<_>>()
                .join(" | ");

            CrashEvent {
                source: format!("Windows Event Log (ID {})", ev.id.unwrap_or(1000)),
                timestamp: ev.time_created.unwrap_or_else(|| "Unknown time".to_string()),
                exit_code: exc_code,
                faulting_module,
                summary,
            }
        })
        .collect()
}

#[cfg(not(windows))]
fn query_windows_crash_events() -> Vec<CrashEvent> {
    Vec::new()
}

/// Safely reads internal file paths from a PFH2/PFH3/PFH4/PFH5 `.pack` file index.
/// Returns an empty vector if the file is unreadable or has an unexpected layout.
pub fn read_pack_internal_paths(path: &Path) -> Vec<String> {
    let Ok(mut file) = File::open(path) else {
        return Vec::new();
    };
    let Ok(file_len) = file.metadata().map(|m| m.len()) else {
        return Vec::new();
    };
    if file_len < 28 {
        return Vec::new();
    }

    let mut header = [0u8; 28];
    if file.read_exact(&mut header).is_err() {
        return Vec::new();
    }

    let magic = &header[0..4];
    if magic != b"PFH2" && magic != b"PFH3" && magic != b"PFH4" && magic != b"PFH5" {
        return Vec::new();
    }

    let flags = u32::from_le_bytes(header[4..8].try_into().unwrap());
    let deps_size = u32::from_le_bytes(header[12..16].try_into().unwrap()) as u64;
    let num_files = u32::from_le_bytes(header[16..20].try_into().unwrap()) as usize;
    let index_size = u32::from_le_bytes(header[20..24].try_into().unwrap()) as usize;

    // Sanity bounds to prevent allocating huge buffers on malformed files
    if num_files == 0 || num_files > 100_000 || index_size == 0 || index_size > 16 * 1024 * 1024 {
        return Vec::new();
    }

    // PFH2/PFH3 headers end in an 8-byte timestamp, PFH4/PFH5 in a 4-byte one.
    let is_old = magic == b"PFH2" || magic == b"PFH3";
    let header_len: u64 = if is_old { 32 } else { 28 };

    let index_offset = header_len.saturating_add(deps_size);
    if index_offset.saturating_add(index_size as u64) > file_len {
        return Vec::new();
    }

    if file.seek(SeekFrom::Start(index_offset)).is_err() {
        return Vec::new();
    }

    let mut buf = vec![0u8; index_size];
    if file.read_exact(&mut buf).is_err() {
        return Vec::new();
    }

    // Each entry is a u32 size, an optional timestamp (flag 0x40), a PFH5-only
    // compression byte, then the null-terminated path.
    let timestamp_len = match (flags & 0x40 != 0, is_old) {
        (false, _) => 0,
        (true, true) => 8,
        (true, false) => 4,
    };
    let entry_prefix = 4 + timestamp_len + usize::from(magic == b"PFH5");

    let mut paths = Vec::with_capacity(num_files.min(2048));
    let mut pos = 0usize;
    for _ in 0..num_files {
        if pos + entry_prefix >= buf.len() {
            break;
        }
        pos += entry_prefix;
        let Some(nul_rel) = buf[pos..].iter().position(|&b| b == 0) else {
            break;
        };
        if let Ok(s) = std::str::from_utf8(&buf[pos..pos + nul_rel]) {
            let norm = s.replace('/', "\\").to_ascii_lowercase();
            if !norm.is_empty() {
                paths.push(norm);
            }
        }
        pos += nul_rel + 1;
    }

    paths
}

fn is_conflict_critical_path(path: &str) -> bool {
    path.starts_with("db\\")
        || path.ends_with("startpos.esf")
        || path.ends_with("scripting.lua")
        || path.starts_with("script\\")
}

fn scan_pack_conflicts(mods: &[WorkshopMod]) -> Vec<PackConflict> {
    let mut file_owners: HashMap<String, Vec<String>> = HashMap::new();

    for m in mods.iter().filter(|m| m.enabled) {
        let Some(pack_path) = &m.pack_path else {
            continue;
        };
        if !pack_path.is_file() {
            continue;
        }
        let internal_paths = read_pack_internal_paths(pack_path);
        let mut seen_in_pack = HashSet::new();
        for p in internal_paths {
            if is_conflict_critical_path(&p) && seen_in_pack.insert(p.clone()) {
                file_owners.entry(p).or_default().push(m.pack_name.clone());
            }
        }
    }

    let mut pair_overlaps: HashMap<(String, String), Vec<String>> = HashMap::new();
    for (internal_path, owners) in file_owners {
        if owners.len() < 2 {
            continue;
        }
        for i in 0..owners.len() {
            for j in (i + 1)..owners.len() {
                let (a, b) = (&owners[i], &owners[j]);
                if a == b {
                    continue;
                }
                let key = if a < b {
                    (a.clone(), b.clone())
                } else {
                    (b.clone(), a.clone())
                };
                pair_overlaps
                    .entry(key)
                    .or_default()
                    .push(internal_path.clone());
            }
        }
    }

    let mut conflicts: Vec<PackConflict> = pair_overlaps
        .into_iter()
        .map(|((pack_a, pack_b), mut overlapping_paths)| {
            overlapping_paths.sort();
            overlapping_paths.dedup();
            PackConflict {
                pack_a,
                pack_b,
                overlapping_paths,
            }
        })
        .collect();

    conflicts.sort_by(|a, b| b.overlapping_paths.len().cmp(&a.overlapping_paths.len()));
    conflicts
}

fn collect_dump_files(appdata: &Path, game_dir: Option<&Path>) -> Vec<PathBuf> {
    let mut dirs = vec![appdata.join("crash_report"), appdata.to_path_buf()];
    if let Some(gd) = game_dir {
        dirs.push(gd.to_path_buf());
    }

    let mut dumps = Vec::new();
    for dir in dirs {
        if let Ok(entries) = fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.is_file() {
                    let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
                    if name.ends_with(".mdmp") || name.ends_with(".dmp") {
                        dumps.push(p);
                    }
                }
            }
        }
    }

    dumps.sort_by(|a, b| {
        let ma = fs::metadata(a).and_then(|m| m.modified()).ok();
        let mb = fs::metadata(b).and_then(|m| m.modified()).ok();
        mb.cmp(&ma)
    });
    dumps.truncate(10);
    dumps
}

fn read_tail_lines(path: &Path, max_lines: usize) -> Option<String> {
    let bytes = fs::read(path).ok()?;
    if bytes.is_empty() {
        return None;
    }
    let text = if bytes.starts_with(&[0xFF, 0xFE]) {
        let u16s: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16_lossy(&u16s)
    } else {
        String::from_utf8_lossy(&bytes).to_string()
    };

    let lines: Vec<&str> = text.lines().collect();
    let start = lines.len().saturating_sub(max_lines);
    let snippet = lines[start..].join("\n").trim().to_string();
    if snippet.is_empty() {
        None
    } else {
        Some(snippet)
    }
}

pub fn analyze_crashes(
    mods: &[WorkshopMod],
    game_dir: Option<&Path>,
    live_exit: Option<&LiveExitInfo>,
) -> CrashReport {
    let appdata = shogun2_appdata_dir();
    let mut recent_events = Vec::new();
    let mut findings = Vec::new();

    // 1. Live session exit analysis
    if let Some(live) = live_exit {
        if let Some(code) = live.exit_code {
            if code != 0 {
                let (title, details, sols) = decode_windows_exit_code(code);
                let mode = if live.launched_vanilla {
                    "Vanilla"
                } else {
                    "Modded"
                };
                recent_events.push(CrashEvent {
                    source: format!("Live Session ({mode})"),
                    timestamp: format!("Ran for {:.1}s", live.elapsed_secs),
                    exit_code: Some(format!("0x{:08X} ({code})", code as u32)),
                    faulting_module: None,
                    summary: format!("shogun2.exe exited abnormally with {title}"),
                });

                let mut solutions: Vec<String> = sols.into_iter().map(str::to_string).collect();
                if live.elapsed_secs < 15.0 {
                    solutions.insert(
                        0,
                        "Startup crash (<15s): Most often caused by a mod conflict, bad user.script.txt, or corrupted preferences.script.txt.".to_string(),
                    );
                }
                findings.push(CrashFinding {
                    severity: Severity::Critical,
                    title: format!("Last Launch Crashed: {title}"),
                    details: format!("{details} (Exited after {:.1}s)", live.elapsed_secs),
                    solutions,
                });
            }
        }
    }

    // 2. Windows Event Log crash entries
    let win_events = query_windows_crash_events();
    for ev in &win_events {
        if let Some(module) = &ev.faulting_module {
            if let Some(finding) = diagnose_faulting_module(module) {
                if !findings.iter().any(|f| f.title == finding.title) {
                    findings.push(finding);
                }
            }
        }
        if let Some(code_str) = &ev.exit_code {
            if let Some(hex) = code_str.strip_prefix("0x").or_else(|| code_str.strip_prefix("0X"))
            {
                if let Ok(u) = u32::from_str_radix(hex, 16) {
                    let (title, details, sols) = decode_windows_exit_code(u as i32);
                    let finding_title = format!("Event Log Crash: {title}");
                    if !findings.iter().any(|f| f.title == finding_title) {
                        findings.push(CrashFinding {
                            severity: Severity::Warning,
                            title: finding_title,
                            details: format!("Recorded at {} — {}", ev.timestamp, details),
                            solutions: sols.into_iter().map(str::to_string).collect(),
                        });
                    }
                }
            }
        }
    }
    recent_events.extend(win_events);

    // 3. Crash dump files (.mdmp / .dmp)
    let dump_files = collect_dump_files(&appdata, game_dir);
    if !dump_files.is_empty() {
        findings.push(CrashFinding {
            severity: Severity::Info,
            title: format!("Found {} Shogun 2 crash dump file(s)", dump_files.len()),
            details: format!(
                "Most recent dump: {}",
                dump_files[0].display()
            ),
            solutions: vec![
                "You can open the crash dump folder below to inspect or share .mdmp files.".to_string(),
            ],
        });
    }

    // 4. Shogun 2 logs (modified.log & any *.log / *.txt in logs/)
    let mut log_snippets = Vec::new();
    let logs_dir = appdata.join("logs");
    if logs_dir.is_dir() {
        if let Ok(entries) = fs::read_dir(&logs_dir) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.is_file() {
                    let name = entry.file_name().to_string_lossy().to_string();
                    if let Some(snippet) = read_tail_lines(&p, 35) {
                        if name.eq_ignore_ascii_case("modified.log") {
                            let file_count = snippet.lines().filter(|l| !l.trim().is_empty()).count();
                            if file_count > 0 {
                                findings.push(CrashFinding {
                                    severity: Severity::Info,
                                    title: format!("modified.log lists {file_count} modified/extra file(s) in data/"),
                                    details: "Leftover or manually placed files in data/ can cause unexpected crashes or multiplayer desyncs.".to_string(),
                                    solutions: vec![
                                        "Inspect modified.log below; remove any old/leftover .pack files you no longer use from Total War SHOGUN 2/data/.".to_string(),
                                    ],
                                });
                            }
                        }
                        log_snippets.push((name, snippet));
                    }
                }
            }
        }
    }

    // 5. user.script.txt & preferences.script.txt checks
    let script_path = user_script_path();
    if script_path.is_file() {
        if let Ok(bytes) = fs::read(&script_path) {
            if !bytes.is_empty() && !bytes.starts_with(&[0xFF, 0xFE]) {
                findings.push(CrashFinding {
                    severity: Severity::Critical,
                    title: "user.script.txt is not UTF-16LE with BOM".to_string(),
                    details: "Shogun 2 requires user.script.txt to be encoded as UTF-16LE with BOM (FF FE); wrong encoding can crash or silently break mod loading.".to_string(),
                    solutions: vec![
                        "Click 'Save' or 'Launch Shogun 2' in Better Runcher to rewrite user.script.txt with the proper encoding.".to_string(),
                    ],
                });
            }
        }
    }

    let prefs_path = appdata.join("scripts").join("preferences.script.txt");
    if prefs_path.is_file() {
        if let Ok(meta) = fs::metadata(&prefs_path) {
            if meta.len() < 32 {
                findings.push(CrashFinding {
                    severity: Severity::Warning,
                    title: "preferences.script.txt appears empty or corrupted".to_string(),
                    details: "An empty or truncated preferences.script.txt can cause immediate startup crashes.".to_string(),
                    solutions: vec![
                        "Delete preferences.script.txt so Shogun 2 regenerates default graphics/audio settings on next launch.".to_string(),
                    ],
                });
            }
        }
    }

    // 6. Mod-specific checks (unextracted legacy, active pack count, internal pack conflicts)
    let enabled_mods: Vec<&WorkshopMod> = mods.iter().filter(|m| m.enabled).collect();
    let unextracted: Vec<&str> = enabled_mods
        .iter()
        .filter(|m| m.is_legacy && m.pack_path.is_none())
        .map(|m| m.title.as_str())
        .collect();
    if !unextracted.is_empty() {
        findings.push(CrashFinding {
            severity: Severity::Warning,
            title: format!("{} enabled legacy mod(s) are not extracted", unextracted.len()),
            details: format!("Unextracted mods: {}", unextracted.join(", ")),
            solutions: vec![
                "Click 'Extract All Legacy' in the Mod Manager tab so Shogun 2 can load them.".to_string(),
            ],
        });
    }

    let active_pack_count = enabled_mods
        .iter()
        .filter(|m| m.pack_path.is_some() && m.pack_type != PackType::Movie)
        .count();
    if active_pack_count > 35 {
        findings.push(CrashFinding {
            severity: Severity::Warning,
            title: format!("High active mod count ({active_pack_count} packs)"),
            details: "Shogun 2's 32-bit engine has a known limit on open .pack handles/memory (~35-50 packs) that can trigger 0xC0000005 crashes.".to_string(),
            solutions: vec![
                "Disable unused mods or merge smaller compatible packs using RPFM (Rusted PackFile Manager).".to_string(),
            ],
        });
    }

    let pack_conflicts = scan_pack_conflicts(mods);
    if !pack_conflicts.is_empty() {
        let startpos_conflicts = pack_conflicts
            .iter()
            .filter(|c| c.overlapping_paths.iter().any(|p| p.ends_with("startpos.esf")))
            .count();
        let severity = if startpos_conflicts > 0 {
            Severity::Critical
        } else {
            Severity::Warning
        };
        findings.push(CrashFinding {
            severity,
            title: format!("Detected {} mod pack file conflict(s)", pack_conflicts.len()),
            details: if startpos_conflicts > 0 {
                "Multiple enabled mods overwrite startpos.esf or core db/ tables — this frequently causes campaign/startup crashes.".to_string()
            } else {
                "Multiple enabled mods modify the same db/ tables or script files.".to_string()
            },
            solutions: vec![
                "In Shogun 2, mods listed HIGHER in the enabled list (and user.script.txt) take priority.".to_string(),
                "Disable one of the conflicting mods, or install a compatibility patch and place it ABOVE both mods.".to_string(),
            ],
        });
    }

    if findings.is_empty() && recent_events.is_empty() {
        findings.push(CrashFinding {
            severity: Severity::Info,
            title: "No crashes or mod conflicts detected".to_string(),
            details: "No recent Shogun2.exe crashes were found in Windows Event Log, crash_report/, or your active mod load order.".to_string(),
            solutions: vec![
                "Launch Shogun 2 from Better Runcher — if it crashes, Better Runcher will capture the exact exit code and run a fresh trace automatically.".to_string(),
            ],
        });
    }

    findings.sort_by_key(|f| f.severity);

    CrashReport {
        recent_events,
        findings,
        pack_conflicts,
        log_snippets,
        dump_files,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_access_violation_code() {
        let (title, _, sols) = decode_windows_exit_code(0xC000_0005u32 as i32);
        assert!(title.contains("0xC0000005"));
        assert!(!sols.is_empty());
    }

    #[test]
    fn parses_synthetic_pfh3_pack_index() {
        let dir = std::env::temp_dir().join("better_runcher_pfh_test");
        let _ = fs::create_dir_all(&dir);
        let pack_path = dir.join("test_conflict.pack");

        // Build minimal PFH3 with 2 entries: "db\\units_tables\\data__" and "script\\scripting.lua"
        let mut index = Vec::new();
        index.extend_from_slice(&100u32.to_le_bytes());
        index.extend_from_slice(b"db\\units_tables\\data__\0");
        index.extend_from_slice(&200u32.to_le_bytes());
        index.extend_from_slice(b"script\\scripting.lua\0");

        let mut data = Vec::new();
        data.extend_from_slice(b"PFH3");
        data.extend_from_slice(&3u32.to_le_bytes()); // Mod pack
        data.extend_from_slice(&0u32.to_le_bytes()); // num_deps
        data.extend_from_slice(&0u32.to_le_bytes()); // deps_size
        data.extend_from_slice(&2u32.to_le_bytes()); // num_files
        data.extend_from_slice(&(index.len() as u32).to_le_bytes()); // index_size
        data.extend_from_slice(&0x01DB_5A3C_9F12_4E80u64.to_le_bytes()); // timestamp
        data.extend_from_slice(&index);
        data.extend_from_slice(&[0u8; 300]); // dummy payload

        fs::write(&pack_path, &data).unwrap();
        let paths = read_pack_internal_paths(&pack_path);
        let _ = fs::remove_file(&pack_path);

        assert_eq!(
            paths,
            vec![
                "db\\units_tables\\data__".to_string(),
                "script\\scripting.lua".to_string()
            ]
        );
    }
}
