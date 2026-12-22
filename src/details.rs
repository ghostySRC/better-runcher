//! Readable descriptions, update dates, "updated" badges and Workshop thumbnails.

use crate::mods::{app_state_path, WorkshopMod};
use crate::steam::fetch_workshop_details;
use crate::BetterRuncherApp;
use eframe::egui;
use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};

const TAGS: &[&str] = &[
    "b", "i", "u", "strike", "spoiler", "noparse", "code", "h1", "h2", "h3", "list", "olist",
    "quote", "table", "tr", "td", "th", "url", "img", "hr", "previewyoutube",
];

/// Strip Steam's BBCode. Unknown bracketed text such as "[FotS]" is left alone.
pub fn clean_description(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find('[') {
        out.push_str(&rest[..start]);
        rest = &rest[start..];
        let Some(end) = rest.find(']') else {
            break;
        };
        let tag = &rest[1..end];
        let name = tag
            .trim_start_matches('/')
            .split('=')
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        if name == "*" {
            out.push_str("• ");
        } else if !TAGS.contains(&name.as_str()) {
            out.push('[');
            rest = &rest[1..];
            continue;
        }
        rest = &rest[end + 1..];
        // The text inside [img] is only a link to the picture.
        if name == "img" && !tag.starts_with('/') {
            if let Some(close) = rest.find("[/img]") {
                rest = &rest[close..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// "YYYY-MM-DD" (UTC) from a Unix timestamp.
pub fn format_date(unix: u64) -> String {
    let z = (unix / 86_400) as i64 + 719_468;
    let era = z / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

type Picture = Option<egui::ColorImage>;

#[derive(Default)]
pub struct DetailsUi {
    /// The update time of each mod as the user last saw it.
    seen: HashMap<String, u64>,
    thumbs: HashMap<String, Option<egui::TextureHandle>>,
    pending: Option<(String, Receiver<Picture>)>,
}

fn seen_path() -> PathBuf {
    app_state_path().with_file_name("seen.json")
}

impl DetailsUi {
    pub fn load(mods: &[WorkshopMod]) -> Self {
        let mut details = Self {
            seen: fs::read_to_string(seen_path())
                .ok()
                .and_then(|s| serde_json::from_str(&s).ok())
                .unwrap_or_default(),
            ..Default::default()
        };
        details.record_new(mods);
        details
    }

    /// Mods met for the first time start as seen, so only later updates get a badge.
    pub fn record_new(&mut self, mods: &[WorkshopMod]) {
        let before = self.seen.len();
        for m in mods.iter().filter(|m| m.time_updated > 0) {
            self.seen
                .entry(m.steam_id.clone())
                .or_insert(m.time_updated);
        }
        if self.seen.len() != before {
            self.save();
        }
    }

    pub fn is_updated(&self, m: &WorkshopMod) -> bool {
        self.seen
            .get(&m.steam_id)
            .is_some_and(|&t| m.time_updated > t)
    }

    pub fn mark_seen(&mut self, m: &WorkshopMod) {
        if self.is_updated(m) {
            self.seen.insert(m.steam_id.clone(), m.time_updated);
            self.save();
        }
    }

    fn save(&self) {
        let path = seen_path();
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string(&self.seen) {
            let _ = fs::write(path, json);
        }
    }
}

/// Load a thumbnail from the cache, or download it from Steam.
fn load_picture(id: &str) -> Picture {
    let cache = app_state_path().with_file_name("thumbs").join(id);
    let bytes = match fs::read(&cache) {
        Ok(bytes) => bytes,
        Err(_) => {
            let url = fetch_workshop_details(&[id.to_string()])
                .ok()?
                .pop()?
                .preview_url;
            if !url.starts_with("https://") {
                return None;
            }
            let mut bytes = Vec::new();
            ureq::get(&url)
                .timeout(std::time::Duration::from_secs(20))
                .call()
                .ok()?
                .into_reader()
                .take(5 * 1024 * 1024)
                .read_to_end(&mut bytes)
                .ok()?;
            let _ = fs::create_dir_all(cache.parent()?);
            let _ = fs::write(&cache, &bytes);
            bytes
        }
    };
    let picture = image::load_from_memory(&bytes)
        .ok()?
        .thumbnail(320, 320)
        .to_rgba8();
    let size = [picture.width() as usize, picture.height() as usize];
    Some(egui::ColorImage::from_rgba_unmultiplied(size, &picture))
}

impl BetterRuncherApp {
    /// The selected mod's thumbnail, fetched in the background one at a time.
    pub(crate) fn selected_thumbnail(
        &mut self,
        ctx: &egui::Context,
    ) -> Option<egui::TextureHandle> {
        if let Some((id, rx)) = &self.details.pending {
            if let Ok(picture) = rx.try_recv() {
                let texture =
                    picture.map(|p| ctx.load_texture(id.as_str(), p, Default::default()));
                self.details.thumbs.insert(id.clone(), texture);
                self.details.pending = None;
            }
        }
        let id = self.selected_id.as_ref()?;
        // The id is used as a cache filename, so only Workshop numbers qualify.
        if !id.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        if let Some(thumb) = self.details.thumbs.get(id) {
            return thumb.clone();
        }
        if self.details.pending.is_none() {
            let (tx, rx) = mpsc::channel();
            self.details.pending = Some((id.clone(), rx));
            let (id, ctx) = (id.clone(), ctx.clone());
            std::thread::spawn(move || {
                let _ = tx.send(load_picture(&id));
                ctx.request_repaint();
            });
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleans_bbcode_but_keeps_other_brackets() {
        let text = "[h1]Title[/h1] [FotS] [url=https://x.test]site[/url][img]https://x.test/a.png[/img]\n[list][*]one[/list] [";
        assert_eq!(clean_description(text), "Title [FotS] site\n• one [");
    }

    #[test]
    fn formats_dates() {
        assert_eq!(format_date(0), "1970-01-01");
        assert_eq!(format_date(951_782_400), "2000-02-29");
        assert_eq!(format_date(1_798_761_599), "2026-12-31");
    }
}
