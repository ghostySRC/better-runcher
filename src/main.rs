#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod backup;
mod bisect;
mod conflicts;
mod crash;
mod details;
mod launcher;
mod mods;
mod ordering;
mod profiles;
mod share;
mod steam;
mod updater;
mod uploader;

use crash::{analyze_crashes, CrashReport, LiveExitInfo, Severity};

use eframe::egui;
use mods::{
    apply_remote_metadata, discover_workshop_mods, extract_legacy_mod, load_settings,
    save_settings, save_state, sort_enabled_first, AppSettings, PackType, WorkshopMod,
};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};
use std::time::Instant;
use steam::{discover_steam_paths, fetch_workshop_details, RemoteWorkshopMeta, SteamPaths};
use updater::{
    check_for_updates, cleanup_old_update_binary, download_and_apply_update_with_progress,
    open_url, ReleaseInfo, UpdateProgress, APP_VERSION, PATCH_NOTES, RELEASES_PAGE_URL,
};
use uploader::{
    download_steamcmd, find_steamcmd, list_local_mod_packs, load_upload_config, pick_file_dialog,
    run_steamcmd_upload, save_upload_config, stage_and_build_vdf, UploadConfig, UploadPreset,
    UploadVisibility,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActiveTab {
    Mods,
    Upload,
    Conflicts,
    CrashTracer,
    PatchNotes,
    Settings,
}

enum UploadWorkerMsg {
    SteamCmdDownloaded(Result<PathBuf, String>),
    UploadFinished {
        preset_id: String,
        result: Result<(bool, String), String>,
    },
}

fn main() -> eframe::Result<()> {
    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size([1160.0, 740.0])
        .with_min_inner_size([860.0, 540.0])
        .with_title(format!(
            "Better Runcher v{APP_VERSION} — Total War: Shogun 2"
        ));

    if let Ok(icon) = eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png")) {
        viewport = viewport.with_icon(std::sync::Arc::new(icon));
    }

    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    eframe::run_native(
        "Better Runcher",
        options,
        Box::new(|cc| Ok(Box::new(BetterRuncherApp::new(cc)))),
    )
}

struct BetterRuncherApp {
    active_tab: ActiveTab,
    steam_paths: SteamPaths,
    mods: Vec<WorkshopMod>,
    selected_id: Option<String>,
    search: String,
    enabled_only: bool,
    status_msg: String,
    show_script_preview: bool,
    meta_rx: Option<Receiver<Result<Vec<RemoteWorkshopMeta>, String>>>,
    dirty: bool,
    settings: AppSettings,
    profiles: profiles::ProfileUi,
    selection: ordering::Selection,
    share: share::ShareUi,
    conflicts: conflicts::ConflictUi,
    bisect: Option<bisect::Bisect>,
    details: details::DetailsUi,

    // Uploader state
    upload_cfg: UploadConfig,
    selected_preset_idx: usize,
    local_packs: Vec<PathBuf>,
    steamcmd_path: Option<PathBuf>,
    upload_busy: bool,
    upload_rx: Option<Receiver<UploadWorkerMsg>>,

    // Updater state
    update_rx: Option<Receiver<Result<Option<ReleaseInfo>, String>>>,
    available_update: Option<ReleaseInfo>,
    update_checking: bool,
    update_applying: bool,
    update_installing: bool,
    update_progress: Option<(u64, Option<u64>)>,
    update_apply_rx: Option<Receiver<UpdateProgress>>,

    // Crash tracer state
    game_running: bool,
    game_exit_rx: Option<Receiver<LiveExitInfo>>,
    last_live_exit: Option<LiveExitInfo>,
    crash_report: Option<CrashReport>,
    crash_rx: Option<Receiver<CrashReport>>,
    crash_scanning: bool,
}

impl BetterRuncherApp {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        cleanup_old_update_binary();
        cc.egui_ctx.set_visuals(egui::Visuals::dark());
        let start = Instant::now();
        let steam_paths = discover_steam_paths();
        let (mods, missing_ids) = discover_workshop_mods(&steam_paths);
        let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;

        let selected_id = mods.first().map(|m| m.steam_id.clone());
        let status_msg = format!(
            "Loaded {} Workshop mods in {:.1} ms",
            mods.len(),
            elapsed_ms
        );

        let mut upload_cfg = load_upload_config();
        if upload_cfg.presets.is_empty() {
            upload_cfg.presets.push(UploadPreset::default());
        }
        let local_packs = list_local_mod_packs(steam_paths.game_dir.as_deref());
        let steamcmd_path = find_steamcmd();

        let details = details::DetailsUi::load(&mods);
        let mut app = Self {
            active_tab: ActiveTab::Mods,
            steam_paths,
            mods,
            selected_id,
            search: String::new(),
            enabled_only: false,
            status_msg,
            show_script_preview: false,
            meta_rx: None,
            dirty: false,
            settings: load_settings(),
            profiles: profiles::ProfileUi::load(),
            selection: Default::default(),
            share: Default::default(),
            conflicts: Default::default(),
            bisect: bisect::load(),
            details,
            upload_cfg,
            selected_preset_idx: 0,
            local_packs,
            steamcmd_path,
            upload_busy: false,
            upload_rx: None,
            update_rx: None,
            available_update: None,
            update_checking: false,
            update_applying: false,
            update_installing: false,
            update_progress: None,
            update_apply_rx: None,
            game_running: false,
            game_exit_rx: None,
            last_live_exit: None,
            crash_report: None,
            crash_rx: None,
            crash_scanning: false,
        };

        app.spawn_metadata_fetch(missing_ids, cc.egui_ctx.clone());
        if app.settings.auto_check_updates {
            app.start_update_check(&cc.egui_ctx, true);
        }
        app
    }

    fn spawn_metadata_fetch(&mut self, missing_ids: Vec<String>, ctx: egui::Context) {
        if missing_ids.is_empty() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.meta_rx = Some(rx);
        std::thread::spawn(move || {
            let res = fetch_workshop_details(&missing_ids);
            let _ = tx.send(res);
            ctx.request_repaint();
        });
    }

    fn refresh(&mut self, ctx: &egui::Context) {
        let start = Instant::now();
        if self.dirty {
            let _ = save_state(&self.mods);
        }
        self.steam_paths = discover_steam_paths();
        let (mods, missing_ids) = discover_workshop_mods(&self.steam_paths);
        self.mods = mods;
        self.details.record_new(&self.mods);
        self.local_packs = list_local_mod_packs(self.steam_paths.game_dir.as_deref());
        self.steamcmd_path = find_steamcmd();
        if self
            .selected_id
            .as_ref()
            .is_some_and(|id| !self.mods.iter().any(|m| &m.steam_id == id))
        {
            self.selected_id = self.mods.first().map(|m| m.steam_id.clone());
        }
        self.status_msg = format!(
            "Refreshed {} Workshop mods in {:.1} ms",
            self.mods.len(),
            start.elapsed().as_secs_f64() * 1000.0
        );
        self.spawn_metadata_fetch(missing_ids, ctx.clone());
    }

    fn poll_background(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.meta_rx {
            if let Ok(result) = rx.try_recv() {
                self.meta_rx = None;
                match result {
                    Ok(updates) if !updates.is_empty() => {
                        apply_remote_metadata(&mut self.mods, &updates);
                        let _ = save_state(&self.mods);
                        self.status_msg =
                            format!("Synced Steam Workshop details for {} mods", updates.len());
                    }
                    Ok(_) => {}
                    Err(err) => {
                        self.status_msg = format!("Workshop sync warning: {err}");
                    }
                }
            }
        }

        if let Some(rx) = &self.upload_rx {
            if let Ok(msg) = rx.try_recv() {
                self.upload_rx = None;
                self.upload_busy = false;
                match msg {
                    UploadWorkerMsg::SteamCmdDownloaded(Ok(exe)) => {
                        self.steamcmd_path = Some(exe);
                        self.status_msg = "SteamCMD downloaded and ready.".to_string();
                    }
                    UploadWorkerMsg::SteamCmdDownloaded(Err(e)) => {
                        self.status_msg = format!("SteamCMD download error: {e}");
                    }
                    UploadWorkerMsg::UploadFinished { preset_id, result } => match result {
                        Ok((ok, new_id)) => {
                            if !new_id.is_empty() {
                                if let Some(p) = self
                                    .upload_cfg
                                    .presets
                                    .iter_mut()
                                    .find(|p| p.id == preset_id)
                                {
                                    p.published_file_id = new_id.clone();
                                    let _ = save_upload_config(&self.upload_cfg);
                                }
                                self.status_msg =
                                    format!("Workshop upload complete! Published ID: {new_id}");
                            } else if ok {
                                self.status_msg = "Workshop upload finished.".to_string();
                            } else {
                                self.status_msg =
                                    "SteamCMD exited with an error. Check the console output."
                                        .to_string();
                            }
                        }
                        Err(e) => {
                            self.status_msg = format!("Upload failed: {e}");
                        }
                    },
                }
            }
        }

        if let Some(rx) = &self.update_rx {
            if let Ok(res) = rx.try_recv() {
                self.update_rx = None;
                self.update_checking = false;
                match res {
                    Ok(Some(info)) => {
                        self.status_msg = format!("Update available: {}", info.tag);
                        self.available_update = Some(info);
                    }
                    Ok(None) => {
                        if self.status_msg.starts_with("Checking") {
                            self.status_msg =
                                format!("Better Runcher v{APP_VERSION} is up to date.");
                        }
                    }
                    Err(e) => {
                        if self.status_msg.starts_with("Checking") {
                            self.status_msg = e;
                        }
                    }
                }
            }
        }

        if let Some(rx) = &self.game_exit_rx {
            if let Ok(exit_info) = rx.try_recv() {
                self.game_exit_rx = None;
                self.game_running = false;
                let crashed = exit_info.exit_code.is_some_and(|c| c != 0);
                let code_str = exit_info
                    .exit_code
                    .map(|c| format!("0x{:08X}", c as u32))
                    .unwrap_or_else(|| "unknown".to_string());
                self.last_live_exit = Some(exit_info);
                if crashed {
                    self.status_msg =
                        format!("Shogun 2 exited with error {code_str}. Running Crash Tracer...");
                    self.active_tab = ActiveTab::CrashTracer;
                    self.start_crash_scan(ctx);
                } else {
                    self.status_msg = "Shogun 2 closed normally.".to_string();
                }
            }
        }

        if let Some(rx) = &self.crash_rx {
            if let Ok(report) = rx.try_recv() {
                self.crash_rx = None;
                self.crash_scanning = false;
                self.status_msg = format!(
                    "Crash trace complete: {} finding(s), {} pack conflict(s).",
                    report.findings.len(),
                    report.pack_conflicts.len()
                );
                self.crash_report = Some(report);
            }
        }

        if let Some(rx) = &self.update_apply_rx {
            let mut finished = None;
            while let Ok(msg) = rx.try_recv() {
                match msg {
                    UpdateProgress::Downloading { downloaded, total } => {
                        self.update_progress = Some((downloaded, total));
                        self.update_installing = false;
                        self.status_msg = match total {
                            Some(t) if t > 0 => format!(
                                "Downloading update: {:.2} / {:.2} MB",
                                downloaded as f64 / (1024.0 * 1024.0),
                                t as f64 / (1024.0 * 1024.0)
                            ),
                            _ => format!(
                                "Downloading update: {:.2} MB",
                                downloaded as f64 / (1024.0 * 1024.0)
                            ),
                        };
                    }
                    UpdateProgress::Installing => {
                        self.update_installing = true;
                        self.status_msg = "Swapping executable and restarting...".to_string();
                    }
                    UpdateProgress::Finished(res) => {
                        finished = Some(res);
                    }
                }
            }

            if let Some(res) = finished {
                self.update_apply_rx = None;
                self.update_applying = false;
                self.update_installing = false;
                self.update_progress = None;
                match res {
                    Ok(exe_path) => {
                        if self.dirty {
                            let _ = save_state(&self.mods);
                        }
                        if std::process::Command::new(&exe_path).spawn().is_ok() {
                            std::process::exit(0);
                        } else {
                            self.status_msg =
                                "Update installed! Please restart Better Runcher manually."
                                    .to_string();
                        }
                    }
                    Err(e) => {
                        self.status_msg = format!("Auto-update failed: {e}");
                    }
                }
            }
        }
    }

    fn spawn_game_watcher(
        &mut self,
        mut child: std::process::Child,
        launched_vanilla: bool,
        ctx: &egui::Context,
    ) {
        let (tx, rx) = mpsc::channel();
        self.game_exit_rx = Some(rx);
        self.game_running = true;
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let start = Instant::now();
            let exit_code = child.wait().ok().and_then(|s| s.code());
            let _ = tx.send(LiveExitInfo {
                exit_code,
                elapsed_secs: start.elapsed().as_secs_f64(),
                launched_vanilla,
            });
            ctx.request_repaint();
        });
    }

    fn start_crash_scan(&mut self, ctx: &egui::Context) {
        if self.crash_scanning {
            return;
        }
        self.crash_scanning = true;
        self.status_msg = "Tracing crashes, logs, and mod pack conflicts...".to_string();
        let mods = self.mods.clone();
        let game_dir = self.steam_paths.game_dir.clone();
        let live_exit = self.last_live_exit.clone();
        let (tx, rx) = mpsc::channel();
        self.crash_rx = Some(rx);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let report = analyze_crashes(&mods, game_dir.as_deref(), live_exit.as_ref());
            let _ = tx.send(report);
            ctx.request_repaint();
        });
    }

    fn start_update_check(&mut self, ctx: &egui::Context, silent: bool) {
        if self.update_checking {
            return;
        }
        self.update_checking = true;
        if !silent {
            self.status_msg = "Checking GitHub for updates...".to_string();
        }
        let (tx, rx) = mpsc::channel();
        self.update_rx = Some(rx);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let res = check_for_updates();
            let _ = tx.send(res);
            ctx.request_repaint();
        });
    }

    fn update_progress_bar_state(&self) -> (f32, String) {
        if self.update_installing {
            return (1.0, "Installing & restarting...".to_string());
        }
        match self.update_progress {
            Some((dl, Some(total))) if total > 0 => {
                let frac = (dl as f64 / total as f64).clamp(0.0, 1.0) as f32;
                let label = format!(
                    "{:.1} / {:.1} MB ({:.0}%)",
                    dl as f64 / (1024.0 * 1024.0),
                    total as f64 / (1024.0 * 1024.0),
                    frac * 100.0
                );
                (frac, label)
            }
            Some((dl, _)) => (
                0.0,
                format!("Downloading {:.1} MB...", dl as f64 / (1024.0 * 1024.0)),
            ),
            None => (0.0, "Starting download...".to_string()),
        }
    }

    fn start_apply_update(&mut self, ctx: &egui::Context) {
        if self.update_applying {
            return;
        }
        let Some(upd) = &self.available_update else {
            return;
        };
        let Some(url) = upd.download_url.clone() else {
            open_url(&upd.html_url);
            return;
        };

        let sha256 = upd.sha256.clone();
        self.update_applying = true;
        self.update_installing = false;
        self.update_progress = Some((0, None));
        self.status_msg = format!("Downloading and installing {}...", upd.tag);
        let (tx, rx) = mpsc::channel();
        self.update_apply_rx = Some(rx);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let res = download_and_apply_update_with_progress(&url, sha256.as_deref(), |prog| {
                let _ = tx.send(prog);
                ctx.request_repaint();
            });
            let _ = tx.send(UpdateProgress::Finished(res));
            ctx.request_repaint();
        });
    }

    /// Back up before launching. A failure is reported and stops the launch.
    fn backup_before_launch(&mut self) -> bool {
        if !self.settings.backup_before_launch {
            return true;
        }
        match backup::backup_now(self.profiles.active.as_deref()) {
            Ok(_) => true,
            Err(e) => {
                self.status_msg =
                    format!("{e}. Not launched; you can turn backups off in Settings.");
                false
            }
        }
    }

    fn launch_vanilla(&mut self, ctx: &egui::Context) {
        if !self.backup_before_launch() {
            return;
        }
        let _ = save_state(&self.mods);
        match launcher::prepare_vanilla_launch(self.steam_paths.game_dir.as_deref()) {
            Ok(parked) => match launcher::launch_shogun2(self.steam_paths.game_dir.as_deref()) {
                Ok(child) => {
                    self.spawn_game_watcher(child, true, ctx);
                    if parked > 0 {
                        self.status_msg = format!(
                            "Launched Vanilla Shogun 2 (parked {parked} Movie packs; modlist preserved)."
                        );
                    } else {
                        self.status_msg =
                            "Launched Vanilla Shogun 2 (modlist preserved in state.json)."
                                .to_string();
                    }
                }
                Err(e) => {
                    self.status_msg = e;
                }
            },
            Err(e) => {
                self.status_msg = format!("Vanilla launch error: {e}");
            }
        }
    }

    fn extract_legacy_by_id(&mut self, steam_id: &str) {
        let game_dir = self.steam_paths.game_dir.clone();
        if let Some(m) = self.mods.iter_mut().find(|m| m.steam_id == steam_id) {
            match extract_legacy_mod(m, game_dir.as_deref()) {
                Ok(msg) => {
                    let _ = save_state(&self.mods);
                    self.status_msg = msg;
                }
                Err(e) => {
                    self.status_msg = format!("Extract failed: {e}");
                }
            }
        }
    }

    fn extract_all_legacy(&mut self) {
        let game_dir = self.steam_paths.game_dir.clone();
        let mut ok_count = 0usize;
        let mut err_count = 0usize;
        for m in &mut self.mods {
            if m.is_legacy && m.pack_path.is_none() {
                match extract_legacy_mod(m, game_dir.as_deref()) {
                    Ok(_) => ok_count += 1,
                    Err(_) => err_count += 1,
                }
            }
        }
        let _ = save_state(&self.mods);
        self.status_msg = format!(
            "Extracted {ok_count} legacy mods/maps ({err_count} failed or already extracted)."
        );
    }

    fn save_all(&mut self) {
        // Sync first: it can move packs, and the saved state should record where they ended up.
        let script =
            launcher::write_user_script(&mut self.mods, self.steam_paths.game_dir.as_deref());
        match (save_state(&self.mods), script) {
            (Ok(()), Ok((path, count, skipped, backed_up))) => {
                self.dirty = false;
                if skipped > 0 {
                    self.status_msg = format!(
                        "Saved {count} mods to {} ({skipped} unextracted legacy mods skipped)",
                        path.display()
                    );
                } else {
                    self.status_msg = format!("Saved {count} mods to {}", path.display());
                }
                if backed_up > 0 {
                    self.status_msg.push_str(&format!(
                        ". Backed up {backed_up} existing pack(s) to data/_replaced_packs"
                    ));
                }
            }
            (Err(e), _) | (_, Err(e)) => {
                self.status_msg = format!("Error: {e}");
            }
        }
    }

    fn launch_game(&mut self, ctx: &egui::Context) {
        if !self.backup_before_launch() {
            return;
        }
        self.save_all();
        match launcher::launch_shogun2(self.steam_paths.game_dir.as_deref()) {
            Ok(child) => {
                self.spawn_game_watcher(child, false, ctx);
                self.status_msg =
                    "Launched shogun2.exe directly (monitoring for crashes).".to_string();
            }
            Err(e) => {
                self.status_msg = e;
            }
        }
    }

    fn move_mod(&mut self, index: usize, delta: isize) {
        let target = index as isize + delta;
        if target < 0 || target >= self.mods.len() as isize {
            return;
        }
        let target = target as usize;
        if self.mods[index].enabled != self.mods[target].enabled {
            return;
        }
        self.mods.swap(index, target);
        self.dirty = true;
    }

    fn enabled_count(&self) -> usize {
        self.mods.iter().filter(|m| m.enabled).count()
    }

    fn start_steamcmd_download(&mut self, ctx: &egui::Context) {
        if self.upload_busy {
            return;
        }
        self.upload_busy = true;
        self.status_msg = "Downloading SteamCMD...".to_string();
        let (tx, rx) = mpsc::channel();
        self.upload_rx = Some(rx);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let res = download_steamcmd();
            let _ = tx.send(UploadWorkerMsg::SteamCmdDownloaded(res));
            ctx.request_repaint();
        });
    }

    fn start_workshop_upload(&mut self, ctx: &egui::Context) {
        if self.upload_busy {
            return;
        }
        let Some(steamcmd) = self.steamcmd_path.clone() else {
            self.status_msg = "SteamCMD not found. Click Download SteamCMD first.".to_string();
            return;
        };
        let Some(preset) = self
            .upload_cfg
            .presets
            .get(self.selected_preset_idx)
            .cloned()
        else {
            return;
        };
        let _ = save_upload_config(&self.upload_cfg);

        let (vdf_path, _) = match stage_and_build_vdf(&preset) {
            Ok(v) => v,
            Err(e) => {
                self.status_msg = format!("Upload validation error: {e}");
                return;
            }
        };

        let username = self.upload_cfg.steam_username.clone();
        let preset_id = preset.id.clone();
        self.upload_busy = true;
        self.status_msg =
            "Running SteamCMD upload (check console for login / Steam Guard)...".to_string();
        let (tx, rx) = mpsc::channel();
        self.upload_rx = Some(rx);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let res = run_steamcmd_upload(&steamcmd, &username, &vdf_path);
            let _ = tx.send(UploadWorkerMsg::UploadFinished {
                preset_id,
                result: res,
            });
            ctx.request_repaint();
        });
    }

    fn render_mods_ui(&mut self, ctx: &egui::Context) {
        let thumbnail = self.selected_thumbnail(ctx);
        egui::SidePanel::right("details_panel")
            .default_width(360.0)
            .min_width(260.0)
            .show(ctx, |ui| {
                if self.show_script_preview {
                    ui.heading("user.script.txt Preview");
                    ui.separator();
                    let (script, _, _) = launcher::build_user_script(&self.mods);
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        ui.add(
                            egui::TextEdit::multiline(&mut script.as_str())
                                .font(egui::TextStyle::Monospace)
                                .desired_width(f32::INFINITY),
                        );
                    });
                    return;
                }

                let selected = self
                    .selected_id
                    .as_ref()
                    .and_then(|id| self.mods.iter().find(|m| &m.steam_id == id));

                if let Some(m) = selected {
                    ui.heading(&m.title);
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        if !m.steam_id.starts_with("local:")
                            && ui.button("Open on Steam Workshop").clicked()
                        {
                            launcher::open_workshop_page(&m.steam_id);
                        }
                        if ui.button("Open Folder").clicked() {
                            launcher::open_in_explorer(&m.workshop_dir);
                        }
                    });
                    if m.is_legacy && m.pack_path.is_none() {
                        let id_to_extract = m.steam_id.clone();
                        ui.add_space(4.0);
                        if ui.button("Extract Legacy Mod / Map").clicked() {
                            self.extract_legacy_by_id(&id_to_extract);
                            return;
                        }
                    }
                    if let Some(picture) = &thumbnail {
                        ui.add_space(4.0);
                        ui.add(egui::Image::new(picture).max_height(180.0));
                    }
                    ui.separator();

                    egui::Grid::new("mod_meta_grid")
                        .num_columns(2)
                        .spacing([12.0, 4.0])
                        .show(ui, |ui| {
                            ui.label(egui::RichText::new("ID:").weak());
                            ui.label(&m.steam_id);
                            ui.end_row();

                            ui.label(egui::RichText::new("Pack File:").weak());
                            ui.label(&m.pack_name);
                            ui.end_row();

                            ui.label(egui::RichText::new("Type:").weak());
                            ui.label(m.pack_type.label());
                            ui.end_row();

                            ui.label(egui::RichText::new("Size:").weak());
                            ui.label(format_size(m.file_size));
                            ui.end_row();

                            ui.label(egui::RichText::new("Source:").weak());
                            let src = if m.steam_id.starts_with("local:") {
                                "Local data/ folder"
                            } else if m.pack_path.is_none() {
                                "Unextracted legacy.bin"
                            } else if m.in_game_data {
                                "Game data/ (legacy)"
                            } else {
                                "Steam Workshop"
                            };
                            ui.label(src);
                            ui.end_row();

                            if m.time_updated > 0 {
                                ui.label(egui::RichText::new("Updated:").weak());
                                ui.label(details::format_date(m.time_updated));
                                ui.end_row();
                            }
                        });

                    if let Some(p) = &m.pack_path {
                        ui.add_space(4.0);
                        ui.label(egui::RichText::new(p.to_string_lossy()).small().weak());
                    }

                    ui.separator();
                    ui.label(egui::RichText::new("Description").strong());
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        if m.description.is_empty() {
                            ui.label(egui::RichText::new("No description cached.").weak());
                        } else {
                            ui.label(details::clean_description(&m.description));
                        }
                    });
                } else {
                    ui.centered_and_justified(|ui| {
                        ui.label("Select a mod to view details.");
                    });
                }
            });

        egui::CentralPanel::default().show(ctx, |ui| {
            if self.mods.is_empty() {
                ui.centered_and_justified(|ui| {
                    ui.label(
                        "No Shogun 2 Workshop subscriptions found.\nCheck that Steam and Total War: Shogun 2 (34330) are installed.",
                    );
                });
                return;
            }

            let needle = self.search.trim().to_ascii_lowercase();
            let mut move_action: Option<(usize, isize)> = None;
            let mut resort_enabled = false;
            let mut drop_target: Option<(egui::Response, String)> = None;
            let mut enabled_order = 0usize;

            let order_nums: Vec<Option<usize>> = self
                .mods
                .iter()
                .map(|m| {
                    if m.enabled {
                        enabled_order += 1;
                        Some(enabled_order)
                    } else {
                        None
                    }
                })
                .collect();

            let visible_indices: Vec<usize> = self
                .mods
                .iter()
                .enumerate()
                .filter(|(_, m)| {
                    if self.enabled_only && !m.enabled {
                        return false;
                    }
                    if needle.is_empty() {
                        return true;
                    }
                    m.title.to_ascii_lowercase().contains(&needle)
                        || m.pack_name.to_ascii_lowercase().contains(&needle)
                        || m.steam_id.contains(&needle)
                })
                .map(|(i, _)| i)
                .collect();

            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show_rows(ui, 26.0, visible_indices.len(), |ui, row_range| {
                    // Scroll the list while a mod is dragged near its top or bottom edge.
                    if egui::DragAndDrop::has_payload_of_type::<ordering::DragMod>(ui.ctx()) {
                        if let Some(p) = ui.input(|i| i.pointer.interact_pos()) {
                            let clip = ui.clip_rect();
                            if p.y < clip.top() + 30.0 {
                                ui.scroll_with_delta(egui::vec2(0.0, 8.0));
                                ui.ctx().request_repaint();
                            } else if p.y > clip.bottom() - 30.0 {
                                ui.scroll_with_delta(egui::vec2(0.0, -8.0));
                                ui.ctx().request_repaint();
                            }
                        }
                    }
                    for row in row_range {
                        let idx = visible_indices[row];
                        let row_id = self.mods[idx].steam_id.clone();
                        let is_selected = self.selected_id.as_ref() == Some(&row_id)
                            || self.selection.ids.contains(&row_id);
                        let mut clicked = false;

                        let row_response = ui.horizontal(|ui| {
                            let order_text = match order_nums[idx] {
                                Some(n) => format!("{n:>2}"),
                                None => " -".to_string(),
                            };
                            ui.monospace(order_text);

                            if ui.checkbox(&mut self.mods[idx].enabled, "").changed() {
                                self.dirty = true;
                                resort_enabled = true;
                            }

                            let title_text = if self.mods[idx].enabled {
                                egui::RichText::new(&self.mods[idx].title).strong()
                            } else {
                                egui::RichText::new(&self.mods[idx].title)
                            };

                            let title = ui
                                .selectable_label(is_selected, title_text)
                                .interact(egui::Sense::click_and_drag());
                            title.dnd_set_drag_payload(ordering::DragMod(row_id.clone()));
                            clicked = title.clicked();

                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    let can_move_down = idx + 1 < self.mods.len()
                                        && self.mods[idx].enabled == self.mods[idx + 1].enabled;
                                    let can_move_up = idx > 0
                                        && self.mods[idx].enabled == self.mods[idx - 1].enabled;

                                    if ui
                                        .add_enabled(can_move_down, egui::Button::new("⏷").small())
                                        .clicked()
                                    {
                                        move_action = Some((idx, 1));
                                    }
                                    if ui
                                        .add_enabled(can_move_up, egui::Button::new("⏶").small())
                                        .clicked()
                                    {
                                        move_action = Some((idx, -1));
                                    }

                                    let is_local = self.mods[idx].steam_id.starts_with("local:");
                                    let badge = match self.mods[idx].pack_type {
                                        PackType::Movie if is_local => {
                                            ("[Local Movie]", egui::Color32::LIGHT_BLUE)
                                        }
                                        PackType::Movie => ("[Movie]", egui::Color32::LIGHT_BLUE),
                                        _ if is_local => ("[Local]", egui::Color32::LIGHT_GREEN),
                                        _ if self.mods[idx].pack_path.is_none() => {
                                            ("[Unextracted]", egui::Color32::LIGHT_RED)
                                        }
                                        _ if self.mods[idx].is_legacy => {
                                            ("[Legacy]", egui::Color32::KHAKI)
                                        }
                                        _ => ("[Mod]", egui::Color32::GRAY),
                                    };
                                    ui.label(egui::RichText::new(badge.0).small().color(badge.1));
                                    if self.details.is_updated(&self.mods[idx]) {
                                        ui.label(
                                            egui::RichText::new("[Updated]")
                                                .small()
                                                .color(egui::Color32::YELLOW),
                                        )
                                        .on_hover_text("Changed since you last clicked this mod");
                                    }
                                    ui.label(
                                        egui::RichText::new(&self.mods[idx].pack_name)
                                            .small()
                                            .weak(),
                                    );
                                },
                            );
                        });
                        if clicked {
                            let modifiers = ui.input(|i| i.modifiers);
                            self.click_mod(idx, &visible_indices, modifiers);
                        }
                        // The list may only be reordered after every row has been drawn.
                        if row_response.response.contains_pointer() {
                            drop_target = Some((row_response.response, row_id));
                        }
                    }
                    if let Some((response, id)) = drop_target.take() {
                        self.drop_on_row(ui, &response, &id);
                    }
                });

            if resort_enabled {
                sort_enabled_first(&mut self.mods);
            }
            if let Some((idx, delta)) = move_action {
                self.move_mod(idx, delta);
            }
        });
    }

    fn render_upload_ui(&mut self, ctx: &egui::Context) {
        if self.selected_preset_idx >= self.upload_cfg.presets.len() {
            self.selected_preset_idx = 0;
        }

        egui::SidePanel::left("upload_presets_panel")
            .default_width(270.0)
            .min_width(220.0)
            .show(ctx, |ui| {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.heading("Mod Projects");
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("+ New").clicked() {
                            self.upload_cfg.presets.push(UploadPreset::default());
                            self.selected_preset_idx = self.upload_cfg.presets.len() - 1;
                            let _ = save_upload_config(&self.upload_cfg);
                        }
                    });
                });
                ui.separator();

                let mut delete_idx = None;
                egui::ScrollArea::vertical()
                    .id_salt("presets_scroll")
                    .max_height(240.0)
                    .show(ui, |ui| {
                        for (i, p) in self.upload_cfg.presets.iter().enumerate() {
                            let label = if p.title.trim().is_empty() {
                                "Untitled Mod".to_string()
                            } else {
                                p.title.clone()
                            };
                            ui.horizontal(|ui| {
                                if ui
                                    .selectable_label(i == self.selected_preset_idx, label)
                                    .clicked()
                                {
                                    self.selected_preset_idx = i;
                                }
                                if self.upload_cfg.presets.len() > 1 {
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if ui.small_button("✖").clicked() {
                                                delete_idx = Some(i);
                                            }
                                        },
                                    );
                                }
                            });
                        }
                    });
                if let Some(idx) = delete_idx {
                    self.upload_cfg.presets.remove(idx);
                    if self.selected_preset_idx >= self.upload_cfg.presets.len() {
                        self.selected_preset_idx = self.upload_cfg.presets.len().saturating_sub(1);
                    }
                    let _ = save_upload_config(&self.upload_cfg);
                }

                ui.separator();
                ui.label(egui::RichText::new("Quick-Pick from data/").strong());
                ui.label(
                    egui::RichText::new("Click a local .pack to load it into this project.")
                        .small()
                        .weak(),
                );
                egui::ScrollArea::vertical()
                    .id_salt("local_packs_scroll")
                    .show(ui, |ui| {
                        if self.local_packs.is_empty() {
                            ui.label(egui::RichText::new("No custom .pack files in data/").weak());
                        } else {
                            for p in &self.local_packs {
                                let fname = p
                                    .file_name()
                                    .map(|n| n.to_string_lossy().to_string())
                                    .unwrap_or_default();
                                if ui.button(&fname).clicked() {
                                    if let Some(preset) =
                                        self.upload_cfg.presets.get_mut(self.selected_preset_idx)
                                    {
                                        preset.pack_path = p.to_string_lossy().to_string();
                                        if preset.title.trim().is_empty() {
                                            preset.title =
                                                fname.trim_end_matches(".pack").replace('_', " ");
                                        }
                                        let _ = save_upload_config(&self.upload_cfg);
                                    }
                                }
                            }
                        }
                    });
            });

        egui::CentralPanel::default().show(ctx, |ui| {
            ui.add_space(4.0);
            ui.heading("Upload / Update Shogun 2 Workshop Mod");
            ui.separator();

            // SteamCMD status & account bar
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("SteamCMD:").strong());
                if let Some(exe) = &self.steamcmd_path {
                    ui.label(
                        egui::RichText::new(format!("Ready ({})", exe.display()))
                            .color(egui::Color32::LIGHT_GREEN),
                    );
                } else {
                    ui.label(egui::RichText::new("Not installed").color(egui::Color32::LIGHT_RED));
                    if ui
                        .add_enabled(!self.upload_busy, egui::Button::new("Download SteamCMD"))
                        .clicked()
                    {
                        self.start_steamcmd_download(ctx);
                    }
                }
            });

            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label("Steam Username:");
                if ui
                    .add(
                        egui::TextEdit::singleline(&mut self.upload_cfg.steam_username)
                            .hint_text("Your Steam account name (token cached after 1st login)")
                            .desired_width(240.0),
                    )
                    .changed()
                {
                    let _ = save_upload_config(&self.upload_cfg);
                }
            });

            ui.separator();

            let mut changed = false;
            let mut open_ws_id: Option<String> = None;

            if let Some(preset) = self.upload_cfg.presets.get_mut(self.selected_preset_idx) {
                egui::Grid::new("upload_form_grid")
                    .num_columns(2)
                    .spacing([12.0, 8.0])
                    .show(ui, |ui| {
                        ui.label("Mod .pack File:");
                        ui.horizontal(|ui| {
                            if ui
                                .add(
                                    egui::TextEdit::singleline(&mut preset.pack_path)
                                        .hint_text(r"Path to your .pack file...")
                                        .desired_width(420.0),
                                )
                                .changed()
                            {
                                changed = true;
                            }
                            if ui.button("Browse...").clicked() {
                                if let Some(p) = pick_file_dialog(
                                    "Total War Pack (*.pack)|*.pack",
                                    "Select Mod .pack File",
                                ) {
                                    preset.pack_path = p.to_string_lossy().to_string();
                                    if preset.title.trim().is_empty() {
                                        if let Some(stem) = p.file_stem() {
                                            preset.title = stem.to_string_lossy().replace('_', " ");
                                        }
                                    }
                                    changed = true;
                                }
                            }
                        });
                        ui.end_row();

                        ui.label("Preview Image:");
                        ui.horizontal(|ui| {
                            if ui
                                .add(
                                    egui::TextEdit::singleline(&mut preset.preview_path)
                                        .hint_text("Optional (.jpg / .png, under 1 MB recommended)")
                                        .desired_width(420.0),
                                )
                                .changed()
                            {
                                changed = true;
                            }
                            if ui.button("Browse...").clicked() {
                                if let Some(p) = pick_file_dialog(
                                    "Images (*.jpg;*.jpeg;*.png)|*.jpg;*.jpeg;*.png",
                                    "Select Workshop Preview Image",
                                ) {
                                    preset.preview_path = p.to_string_lossy().to_string();
                                    changed = true;
                                }
                            }
                        });
                        ui.end_row();

                        ui.label("Workshop ID:");
                        ui.horizontal(|ui| {
                            if ui
                                .add(
                                    egui::TextEdit::singleline(&mut preset.published_file_id)
                                        .hint_text("0 = Create New")
                                        .desired_width(160.0),
                                )
                                .changed()
                            {
                                changed = true;
                            }
                            ui.label(
                                egui::RichText::new("(0 = new mod, or existing ID to update)")
                                    .small()
                                    .weak(),
                            );
                            let id_trim = preset.published_file_id.trim();
                            if !id_trim.is_empty()
                                && id_trim != "0"
                                && ui.button("Open on Workshop").clicked()
                            {
                                open_ws_id = Some(id_trim.to_string());
                            }
                        });
                        ui.end_row();

                        ui.label("Title:");
                        if ui
                            .add(egui::TextEdit::singleline(&mut preset.title).desired_width(420.0))
                            .changed()
                        {
                            changed = true;
                        }
                        ui.end_row();

                        ui.label("Visibility:");
                        egui::ComboBox::from_id_salt("visibility_combo")
                            .selected_text(preset.visibility.label())
                            .show_ui(ui, |ui| {
                                for v in [
                                    UploadVisibility::Public,
                                    UploadVisibility::FriendsOnly,
                                    UploadVisibility::Private,
                                    UploadVisibility::Unlisted,
                                ] {
                                    if ui
                                        .selectable_value(&mut preset.visibility, v, v.label())
                                        .changed()
                                    {
                                        changed = true;
                                    }
                                }
                            });
                        ui.end_row();

                        ui.label("Change Note:");
                        if ui
                            .add(
                                egui::TextEdit::singleline(&mut preset.change_note)
                                    .desired_width(420.0),
                            )
                            .changed()
                        {
                            changed = true;
                        }
                        ui.end_row();
                    });

                ui.add_space(6.0);
                ui.label("Description:");
                if ui
                    .add(
                        egui::TextEdit::multiline(&mut preset.description)
                            .desired_rows(6)
                            .desired_width(540.0),
                    )
                    .changed()
                {
                    changed = true;
                }
            }

            if let Some(id) = open_ws_id {
                launcher::open_workshop_page(&id);
            }
            if changed {
                let _ = save_upload_config(&self.upload_cfg);
            }

            ui.add_space(10.0);
            ui.horizontal(|ui| {
                let is_update = self
                    .upload_cfg
                    .presets
                    .get(self.selected_preset_idx)
                    .is_some_and(|p| {
                        let t = p.published_file_id.trim();
                        !t.is_empty() && t != "0"
                    });
                let btn_label = if is_update {
                    "  ⬆ Update Mod on Steam Workshop  "
                } else {
                    "  ⬆ Publish New Mod to Steam Workshop  "
                };
                let upload_btn = egui::Button::new(
                    egui::RichText::new(btn_label)
                        .strong()
                        .color(egui::Color32::WHITE),
                )
                .fill(egui::Color32::from_rgb(44, 108, 176));

                if ui.add_enabled(!self.upload_busy, upload_btn).clicked() {
                    self.start_workshop_upload(ctx);
                }
                if ui.button("Save Preset").clicked() {
                    let _ = save_upload_config(&self.upload_cfg);
                    self.status_msg = "Upload preset saved.".to_string();
                }
            });
        });
    }

    fn render_settings_ui(&mut self, ctx: &egui::Context) {
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.add_space(4.0);
            ui.heading("Settings");
            ui.separator();
            if ui
                .checkbox(
                    &mut self.settings.auto_check_updates,
                    "Check for updates automatically when Better Runcher opens",
                )
                .changed()
            {
                if let Err(e) = save_settings(&self.settings) {
                    self.status_msg = format!("Settings save error: {e}");
                }
            }

            ui.separator();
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
                    self.status_msg =
                        match backup::backup_now(self.profiles.active.as_deref()) {
                            Ok(Some(dir)) => format!("Backed up to {}", dir.display()),
                            Ok(None) => "Nothing to back up yet.".to_string(),
                            Err(e) => e,
                        };
                }
                if backup::backups_dir().is_dir() && ui.button("Open backups folder").clicked() {
                    launcher::open_in_explorer(&backup::backups_dir());
                }
            });
            ui.label(
                egui::RichText::new(
                    "To restore, close the game and copy the files back into \
                     %APPDATA%\\The Creative Assembly\\Shogun2.",
                )
                .small()
                .weak(),
            );
        });
    }

    fn render_patch_notes_ui(&mut self, ctx: &egui::Context) {
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.heading(format!(
                    "Better Runcher Patch Notes (Current: v{APP_VERSION})"
                ));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Open GitHub Releases").clicked() {
                        open_url(RELEASES_PAGE_URL);
                    }
                    if ui
                        .add_enabled(
                            !self.update_checking,
                            egui::Button::new("Check for Updates"),
                        )
                        .clicked()
                    {
                        self.start_update_check(ctx, false);
                    }
                });
            });
            ui.separator();

            let mut trigger_update = false;
            if let Some(upd) = &self.available_update {
                egui::Frame::group(ui.style())
                    .fill(egui::Color32::from_rgb(28, 56, 38))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                egui::RichText::new(format!("New release available: {}", upd.tag))
                                    .strong()
                                    .color(egui::Color32::LIGHT_GREEN),
                            );
                            let btn_text = if self.update_applying {
                                "Installing Update..."
                            } else {
                                "Install & Restart"
                            };
                            if ui
                                .add_enabled(!self.update_applying, egui::Button::new(btn_text))
                                .clicked()
                            {
                                trigger_update = true;
                            }
                        });
                        if self.update_applying {
                            ui.add_space(6.0);
                            let (frac, label) = self.update_progress_bar_state();
                            ui.add(
                                egui::ProgressBar::new(frac)
                                    .text(label)
                                    .animate(self.update_installing),
                            );
                        }
                        if !upd.body.trim().is_empty() {
                            ui.add_space(4.0);
                            ui.label(upd.body.trim());
                        }
                    });
                ui.add_space(8.0);
            }
            if trigger_update {
                self.start_apply_update(ctx);
            }

            egui::ScrollArea::vertical().show(ui, |ui| {
                for entry in PATCH_NOTES {
                    egui::Frame::group(ui.style()).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new(entry.version).heading().strong());
                            ui.label(egui::RichText::new(format!("— {}", entry.date)).weak());
                        });
                        ui.add_space(4.0);
                        for item in entry.highlights {
                            ui.label(format!("• {item}"));
                        }
                    });
                    ui.add_space(8.0);
                }
            });
        });
    }

    fn render_crash_tracer_ui(&mut self, ctx: &egui::Context) {
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.heading("Crash Tracer & Mod Conflict Diagnostics");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let scan_btn = egui::Button::new(
                        egui::RichText::new("  🔍 Run Crash Trace  ")
                            .strong()
                            .color(egui::Color32::WHITE),
                    )
                    .fill(egui::Color32::from_rgb(44, 108, 176));
                    if ui.add_enabled(!self.crash_scanning, scan_btn).clicked() {
                        self.start_crash_scan(ctx);
                    }

                    let logs_dir = crash::shogun2_appdata_dir().join("logs");
                    if logs_dir.is_dir() && ui.button("Open Logs Folder").clicked() {
                        launcher::open_in_explorer(&logs_dir);
                    }
                    let crash_dir = crash::shogun2_appdata_dir().join("crash_report");
                    if crash_dir.is_dir() && ui.button("Open Crash Dumps").clicked() {
                        launcher::open_in_explorer(&crash_dir);
                    }
                });
            });
            ui.label(
                egui::RichText::new(
                    "Monitors Shogun 2 exits, inspects Windows Event Log crash reports, .mdmp dumps, Shogun 2 logs, and overlapping .pack mod files.",
                )
                .weak(),
            );
            ui.separator();

            if self.crash_scanning {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Analyzing crash logs, Windows Event Viewer, and active .pack files...");
                });
                return;
            }

            let Some(report) = &self.crash_report else {
                ui.add_space(16.0);
                ui.vertical_centered(|ui| {
                    ui.label("Click 'Run Crash Trace' to scan for recent Shogun 2 crashes, mod conflicts, and possible solutions.");
                    ui.add_space(6.0);
                    ui.label(
                        egui::RichText::new(
                            "Tip: Launching Shogun 2 from Better Runcher also monitors shogun2.exe and opens this tracer automatically if the game crashes.",
                        )
                        .small()
                        .weak(),
                    );
                });
                return;
            };

            egui::ScrollArea::vertical().show(ui, |ui| {
                ui.label(egui::RichText::new("Diagnosis & Possible Solutions").heading().strong());
                ui.add_space(4.0);
                for finding in &report.findings {
                    let (border_col, badge_col) = match finding.severity {
                        Severity::Critical => (
                            egui::Color32::from_rgb(130, 42, 42),
                            egui::Color32::LIGHT_RED,
                        ),
                        Severity::Warning => (
                            egui::Color32::from_rgb(130, 100, 38),
                            egui::Color32::KHAKI,
                        ),
                        Severity::Info => (
                            egui::Color32::from_rgb(48, 82, 118),
                            egui::Color32::LIGHT_BLUE,
                        ),
                    };
                    egui::Frame::group(ui.style())
                        .stroke(egui::Stroke::new(1.0, border_col))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(
                                    egui::RichText::new(format!("[{}]", finding.severity.label()))
                                        .strong()
                                        .color(badge_col),
                                );
                                ui.label(egui::RichText::new(&finding.title).strong());
                            });
                            if !finding.details.is_empty() {
                                ui.add_space(2.0);
                                ui.label(&finding.details);
                            }
                            if !finding.solutions.is_empty() {
                                ui.add_space(4.0);
                                ui.label(egui::RichText::new("Possible Solutions:").small().strong());
                                for sol in &finding.solutions {
                                    ui.label(format!("  • {sol}"));
                                }
                            }
                        });
                    ui.add_space(6.0);
                }

                if !report.pack_conflicts.is_empty() {
                    ui.add_space(6.0);
                    ui.label(
                        egui::RichText::new(format!(
                            "Active Mod Pack Conflicts ({})",
                            report.pack_conflicts.len()
                        ))
                        .heading()
                        .strong(),
                    );
                    ui.add_space(4.0);
                    for conflict in &report.pack_conflicts {
                        egui::Frame::group(ui.style()).show(ui, |ui| {
                            ui.label(
                                egui::RichText::new(format!(
                                    "{}  ⚔  {}  ({} overlapping file(s))",
                                    conflict.pack_a,
                                    conflict.pack_b,
                                    conflict.overlapping_paths.len()
                                ))
                                .strong(),
                            );
                            for p in conflict.overlapping_paths.iter().take(8) {
                                ui.label(egui::RichText::new(format!("  • {p}")).small().weak());
                            }
                            if conflict.overlapping_paths.len() > 8 {
                                ui.label(
                                    egui::RichText::new(format!(
                                        "  ... and {} more",
                                        conflict.overlapping_paths.len() - 8
                                    ))
                                    .small()
                                    .weak(),
                                );
                            }
                        });
                        ui.add_space(4.0);
                    }
                }

                if !report.recent_events.is_empty() {
                    ui.add_space(6.0);
                    ui.label(egui::RichText::new("Recent Crash Events").heading().strong());
                    ui.add_space(4.0);
                    for ev in &report.recent_events {
                        egui::Frame::group(ui.style()).show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(egui::RichText::new(&ev.source).strong());
                                ui.label(egui::RichText::new(&ev.timestamp).weak());
                                if let Some(code) = &ev.exit_code {
                                    ui.label(
                                        egui::RichText::new(format!("Code: {code}"))
                                            .color(egui::Color32::LIGHT_RED),
                                    );
                                }
                                if let Some(module) = &ev.faulting_module {
                                    ui.label(
                                        egui::RichText::new(format!("Module: {module}"))
                                            .color(egui::Color32::KHAKI),
                                    );
                                }
                            });
                            ui.label(egui::RichText::new(&ev.summary).small().weak());
                        });
                        ui.add_space(4.0);
                    }
                }

                if !report.dump_files.is_empty() {
                    ui.add_space(6.0);
                    ui.label(egui::RichText::new("Crash Dump Files (.mdmp)").heading().strong());
                    for d in &report.dump_files {
                        ui.label(egui::RichText::new(d.to_string_lossy()).small().weak());
                    }
                }

                if !report.log_snippets.is_empty() {
                    ui.add_space(6.0);
                    ui.label(egui::RichText::new("Shogun 2 Log Files").heading().strong());
                    for (name, snippet) in &report.log_snippets {
                        egui::CollapsingHeader::new(name)
                            .default_open(name.eq_ignore_ascii_case("modified.log"))
                            .show(ui, |ui| {
                                ui.add(
                                    egui::TextEdit::multiline(&mut snippet.as_str())
                                        .font(egui::TextStyle::Monospace)
                                        .desired_width(f32::INFINITY),
                                );
                            });
                    }
                }
            });
        });
    }
}

impl eframe::App for BetterRuncherApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_background(ctx);
        self.update_conflicts();
        if self.dirty && ctx.input(|i| i.viewport().close_requested()) {
            let _ = save_state(&self.mods);
        }

        egui::TopBottomPanel::top("top_bar").show(ctx, |ui| {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let launch_btn = egui::Button::new(
                    egui::RichText::new("  ▶ Launch Shogun 2  ")
                        .strong()
                        .color(egui::Color32::WHITE),
                )
                .fill(egui::Color32::from_rgb(38, 128, 68));
                if ui.add(launch_btn).clicked() {
                    self.launch_game(ctx);
                }

                let vanilla_btn = egui::Button::new("Launch Vanilla (MP)");
                if ui.add(vanilla_btn).clicked() {
                    self.launch_vanilla(ctx);
                }

                ui.separator();

                if ui
                    .selectable_label(self.active_tab == ActiveTab::Mods, "Mod Manager")
                    .clicked()
                {
                    self.active_tab = ActiveTab::Mods;
                }
                if ui
                    .selectable_label(self.active_tab == ActiveTab::Upload, "Upload to Workshop")
                    .clicked()
                {
                    self.active_tab = ActiveTab::Upload;
                }
                if ui
                    .selectable_label(
                        self.active_tab == ActiveTab::Conflicts,
                        self.conflict_tab_label(),
                    )
                    .clicked()
                {
                    self.active_tab = ActiveTab::Conflicts;
                }
                if ui
                    .selectable_label(self.active_tab == ActiveTab::CrashTracer, "Crash Tracer")
                    .clicked()
                {
                    self.active_tab = ActiveTab::CrashTracer;
                    if self.crash_report.is_none() && !self.crash_scanning {
                        self.start_crash_scan(ctx);
                    }
                }
                if ui
                    .selectable_label(self.active_tab == ActiveTab::PatchNotes, "Patch Notes")
                    .clicked()
                {
                    self.active_tab = ActiveTab::PatchNotes;
                }
                if ui
                    .selectable_label(self.active_tab == ActiveTab::Settings, "Settings")
                    .clicked()
                {
                    self.active_tab = ActiveTab::Settings;
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(egui::RichText::new(format!("v{APP_VERSION}")).weak());
                    ui.separator();
                    if let Some(upd) = &self.available_update {
                        let label = if self.update_applying {
                            "Installing...".to_string()
                        } else {
                            format!("Install {}", upd.tag)
                        };
                        let upd_btn = egui::Button::new(
                            egui::RichText::new(label).color(egui::Color32::WHITE),
                        )
                        .fill(egui::Color32::from_rgb(44, 108, 176));
                        if ui.add_enabled(!self.update_applying, upd_btn).clicked() {
                            self.start_apply_update(ctx);
                        }
                    } else if ui
                        .add_enabled(!self.update_checking, egui::Button::new("Check Updates"))
                        .clicked()
                    {
                        self.start_update_check(ctx, false);
                    }
                });
            });

            if self.active_tab == ActiveTab::Mods {
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    let save_label = if self.dirty { "Save *" } else { "Save" };
                    if ui.button(save_label).clicked() {
                        self.save_all();
                    }

                    if ui.button("↻ Refresh").clicked() {
                        self.refresh(ctx);
                    }

                    if ui.button("Scripts").clicked() {
                        if let Some(dir) = launcher::user_script_path().parent() {
                            launcher::open_in_explorer(dir);
                        }
                    }
                    if let Some(game) = &self.steam_paths.game_dir {
                        if ui.button("Data").clicked() {
                            launcher::open_in_explorer(&game.join("data"));
                        }
                    }

                    ui.separator();
                    ui.label("Search:");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.search)
                            .hint_text("Name, .pack, or ID...")
                            .desired_width(210.0),
                    );
                    if !self.search.is_empty() && ui.button("✖").clicked() {
                        self.search.clear();
                    }

                    ui.checkbox(&mut self.enabled_only, "Enabled only");
                    ui.separator();

                    if ui.button("Enable All").clicked() {
                        for m in &mut self.mods {
                            m.enabled = true;
                        }
                        self.dirty = true;
                    }
                    if ui.button("Disable All").clicked() {
                        for m in &mut self.mods {
                            m.enabled = false;
                        }
                        self.dirty = true;
                    }
                    if self
                        .mods
                        .iter()
                        .any(|m| m.is_legacy && m.pack_path.is_none())
                        && ui.button("Extract All Legacy").clicked()
                    {
                        self.extract_all_legacy();
                    }

                    ui.separator();
                    ui.label(
                        egui::RichText::new(format!(
                            "{} / {} enabled",
                            self.enabled_count(),
                            self.mods.len()
                        ))
                        .strong(),
                    );
                    ui.checkbox(&mut self.show_script_preview, "Script Preview");
                });
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    self.profile_controls(ui);
                    self.share_controls(ui);
                    ui.separator();
                    self.selection_controls(ui);
                });
            }
            ui.add_space(4.0);
        });

        egui::TopBottomPanel::bottom("status_bar").show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(&self.status_msg);
                if self.meta_rx.is_some()
                    || self.upload_busy
                    || self.update_checking
                    || self.update_applying
                    || self.crash_scanning
                {
                    ui.spinner();
                }
                if self.update_applying {
                    ui.separator();
                    let (frac, label) = self.update_progress_bar_state();
                    ui.add(
                        egui::ProgressBar::new(frac)
                            .desired_width(180.0)
                            .text(label)
                            .animate(self.update_installing),
                    );
                }
                if self.game_running {
                    ui.separator();
                    ui.label(
                        egui::RichText::new("● Shogun 2 running (monitoring)")
                            .small()
                            .color(egui::Color32::LIGHT_GREEN),
                    );
                }
            });
        });

        self.share_window(ctx);

        match self.active_tab {
            ActiveTab::Mods => self.render_mods_ui(ctx),
            ActiveTab::Upload => self.render_upload_ui(ctx),
            ActiveTab::Conflicts => self.render_conflicts_ui(ctx),
            ActiveTab::CrashTracer => {
                self.render_bisect_ui(ctx);
                self.render_crash_tracer_ui(ctx);
            }
            ActiveTab::PatchNotes => self.render_patch_notes_ui(ctx),
            ActiveTab::Settings => self.render_settings_ui(ctx),
        }
    }
}

fn format_size(bytes: u64) -> String {
    if bytes == 0 {
        return "Unknown".to_string();
    }
    const MB: f64 = 1024.0 * 1024.0;
    const KB: f64 = 1024.0;
    if bytes as f64 >= MB {
        format!("{:.2} MB", bytes as f64 / MB)
    } else {
        format!("{:.1} KB", bytes as f64 / KB)
    }
}
