#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod launcher;
mod mods;
mod steam;

use eframe::egui;
use mods::{apply_remote_metadata, discover_workshop_mods, save_state, PackType, WorkshopMod};
use std::sync::mpsc::{self, Receiver};
use std::time::Instant;
use steam::{discover_steam_paths, fetch_workshop_details, RemoteWorkshopMeta, SteamPaths};

fn main() -> eframe::Result<()> {
    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size([1120.0, 720.0])
        .with_min_inner_size([820.0, 520.0])
        .with_title("Better Runcher — Total War: Shogun 2");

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
    steam_paths: SteamPaths,
    mods: Vec<WorkshopMod>,
    selected_id: Option<String>,
    search: String,
    enabled_only: bool,
    status_msg: String,
    show_script_preview: bool,
    meta_rx: Option<Receiver<Result<Vec<RemoteWorkshopMeta>, String>>>,
    dirty: bool,
}

impl BetterRuncherApp {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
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

        let mut app = Self {
            steam_paths,
            mods,
            selected_id,
            search: String::new(),
            enabled_only: false,
            status_msg,
            show_script_preview: false,
            meta_rx: None,
            dirty: false,
        };

        app.spawn_metadata_fetch(missing_ids, cc.egui_ctx.clone());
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
        self.steam_paths = discover_steam_paths();
        let (mods, missing_ids) = discover_workshop_mods(&self.steam_paths);
        self.mods = mods;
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

    fn poll_metadata(&mut self) {
        let Some(rx) = &self.meta_rx else {
            return;
        };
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

    fn save_all(&mut self) {
        match (
            save_state(&self.mods),
            launcher::write_user_script(&self.mods, self.steam_paths.game_dir.as_deref()),
        ) {
            (Ok(()), Ok((path, count, skipped))) => {
                self.dirty = false;
                if skipped > 0 {
                    self.status_msg = format!(
                        "Saved {count} mods to {} ({skipped} unextracted legacy mods skipped)",
                        path.display()
                    );
                } else {
                    self.status_msg = format!("Saved {count} mods to {}", path.display());
                }
            }
            (Err(e), _) | (_, Err(e)) => {
                self.status_msg = format!("Error: {e}");
            }
        }
    }

    fn launch_game(&mut self) {
        self.save_all();
        if let Err(e) = launcher::launch_shogun2(self.steam_paths.game_dir.as_deref()) {
            self.status_msg = e;
        } else {
            self.status_msg = "Launched shogun2.exe directly (bypassing CA mod menu).".to_string();
        }
    }

    fn move_mod(&mut self, index: usize, delta: isize) {
        let target = index as isize + delta;
        if target < 0 || target >= self.mods.len() as isize {
            return;
        }
        self.mods.swap(index, target as usize);
        self.dirty = true;
    }

    fn enabled_count(&self) -> usize {
        self.mods.iter().filter(|m| m.enabled).count()
    }
}

impl eframe::App for BetterRuncherApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_metadata();

        // Top action bar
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
                    self.launch_game();
                }

                let save_label = if self.dirty { "Save *" } else { "Save" };
                if ui.button(save_label).clicked() {
                    self.save_all();
                }

                if ui.button("↻ Refresh").clicked() {
                    self.refresh(ctx);
                }

                ui.separator();

                if ui.button("Scripts Folder").clicked() {
                    if let Some(dir) = launcher::user_script_path().parent() {
                        launcher::open_in_explorer(dir);
                    }
                }
                if let Some(ws) = &self.steam_paths.workshop_content_dir {
                    if ui.button("Workshop Folder").clicked() {
                        launcher::open_in_explorer(ws);
                    }
                }
                if let Some(game) = &self.steam_paths.game_dir {
                    if ui.button("Game Data").clicked() {
                        launcher::open_in_explorer(&game.join("data"));
                    }
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.checkbox(&mut self.show_script_preview, "Script Preview");
                    ui.separator();
                    ui.label(
                        egui::RichText::new(format!(
                            "{} / {} enabled",
                            self.enabled_count(),
                            self.mods.len()
                        ))
                        .strong(),
                    );
                });
            });

            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label("Search:");
                ui.add(
                    egui::TextEdit::singleline(&mut self.search)
                        .hint_text("Filter by name, .pack, or Workshop ID...")
                        .desired_width(280.0),
                );
                if !self.search.is_empty() && ui.button("✕").clicked() {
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
            });
            ui.add_space(4.0);
        });

        // Bottom status bar
        egui::TopBottomPanel::bottom("status_bar").show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(&self.status_msg);
                if self.meta_rx.is_some() {
                    ui.spinner();
                    ui.label("Syncing Workshop metadata...");
                }
            });
        });

        // Right details / script preview panel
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
                        if ui.button("Open on Steam Workshop").clicked() {
                            launcher::open_workshop_page(&m.steam_id);
                        }
                        if ui.button("Open Folder").clicked() {
                            launcher::open_in_explorer(&m.workshop_dir);
                        }
                    });
                    ui.separator();

                    egui::Grid::new("mod_meta_grid")
                        .num_columns(2)
                        .spacing([12.0, 4.0])
                        .show(ui, |ui| {
                            ui.label(egui::RichText::new("Workshop ID:").weak());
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
                            let src = if m.pack_path.is_none() {
                                "Unextracted legacy.bin"
                            } else if m.in_game_data {
                                "Game data/ (legacy)"
                            } else {
                                "Steam Workshop"
                            };
                            ui.label(src);
                            ui.end_row();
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
                            ui.label(&m.description);
                        }
                    });
                } else {
                    ui.centered_and_justified(|ui| {
                        ui.label("Select a mod to view details.");
                    });
                }
            });

        // Main mod list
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
            let mut enabled_order = 0usize;

            // Precompute enabled load-order numbers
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
                    for row in row_range {
                        let idx = visible_indices[row];
                        let is_selected = self
                            .selected_id
                            .as_ref()
                            .is_some_and(|id| id == &self.mods[idx].steam_id);

                        ui.horizontal(|ui| {
                            let order_text = match order_nums[idx] {
                                Some(n) => format!("{n:>2}"),
                                None => " -".to_string(),
                            };
                            ui.monospace(order_text);

                            if ui.checkbox(&mut self.mods[idx].enabled, "").changed() {
                                self.dirty = true;
                            }

                            let title_text = if self.mods[idx].enabled {
                                egui::RichText::new(&self.mods[idx].title).strong()
                            } else {
                                egui::RichText::new(&self.mods[idx].title)
                            };

                            if ui.selectable_label(is_selected, title_text).clicked() {
                                self.selected_id = Some(self.mods[idx].steam_id.clone());
                            }

                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui.small_button("▼").clicked() {
                                        move_action = Some((idx, 1));
                                    }
                                    if ui.small_button("▲").clicked() {
                                        move_action = Some((idx, -1));
                                    }

                                    let badge = match self.mods[idx].pack_type {
                                        PackType::Movie => ("[Movie]", egui::Color32::LIGHT_BLUE),
                                        _ if self.mods[idx].pack_path.is_none() => {
                                            ("[Unextracted]", egui::Color32::LIGHT_RED)
                                        }
                                        _ if self.mods[idx].is_legacy => {
                                            ("[Legacy]", egui::Color32::KHAKI)
                                        }
                                        _ => ("[Mod]", egui::Color32::GRAY),
                                    };
                                    ui.label(
                                        egui::RichText::new(badge.0).small().color(badge.1),
                                    );
                                    ui.label(
                                        egui::RichText::new(&self.mods[idx].pack_name)
                                            .small()
                                            .weak(),
                                    );
                                },
                            );
                        });
                    }
                });

            if let Some((idx, delta)) = move_action {
                self.move_mod(idx, delta);
            }
        });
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
