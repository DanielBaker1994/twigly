//! Daily rotating Japan photo behind the panel, faint (same rule as Ghostty's
//! background and the Home Files panel: one photo per local day, in filename order).

use eframe::egui::{self, Color32, ColorImage, CornerRadius, Rect, TextureHandle, TextureOptions};
use std::path::PathBuf;

/// How strong the photo is. Ghostty uses 0.05 behind text; Home Files uses 0.12.
pub const PHOTO_OPACITY: f32 = 0.12;

/// `$TWIGLY_PHOTOS`, then `<app>/Contents/Resources/photos`, then `assets/photos` (dev).
fn photo_dir() -> Option<PathBuf> {
    if let Some(d) = std::env::var_os("TWIGLY_PHOTOS") {
        return Some(PathBuf::from(d));
    }
    let bundled = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(|p| p.join("../Resources/photos")));
    let dev = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("assets/photos");
    bundled.into_iter().chain([dev]).find(|d| d.is_dir())
}

/// Index of today's photo: whole local days since the epoch, modulo `count`.
pub fn photo_index(now: i64, utc_offset: i64, count: usize) -> usize {
    if count == 0 {
        return 0;
    }
    (now + utc_offset).div_euclid(86_400) as usize % count
}

fn todays_index(count: usize) -> usize {
    let now = chrono::Local::now();
    photo_index(now.timestamp(), now.offset().local_minus_utc() as i64, count)
}

#[derive(Default)]
pub struct Photo {
    files: Option<Vec<PathBuf>>,
    loaded: Option<(usize, Option<TextureHandle>)>,
}

impl Photo {
    fn files(&mut self) -> &[PathBuf] {
        self.files.get_or_insert_with(|| {
            let mut files: Vec<PathBuf> = photo_dir()
                .and_then(|d| std::fs::read_dir(d).ok())
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("jpg")))
                .collect();
            files.sort();
            files
        })
    }

    fn texture(&mut self, ctx: &egui::Context) -> Option<&TextureHandle> {
        let count = self.files().len();
        if count == 0 {
            return None;
        }
        let idx = todays_index(count);
        if self.loaded.as_ref().map(|(i, _)| *i) != Some(idx) {
            let path = self.files()[idx].clone();
            // A bad file still counts as "loaded" for today, so it isn't retried every frame.
            let tex = image::open(&path).ok().map(|img| {
                let img = img.to_rgba8();
                let size = [img.width() as usize, img.height() as usize];
                let color = ColorImage::from_rgba_unmultiplied(size, img.as_raw());
                ctx.load_texture("twigly-photo", color, TextureOptions::LINEAR)
            });
            self.loaded = Some((idx, tex));
        }
        self.loaded.as_ref().and_then(|(_, t)| t.as_ref())
    }

    /// Paints today's photo over `rect` (aspect fill, centre crop), faded to `PHOTO_OPACITY`.
    pub fn paint(&mut self, ctx: &egui::Context, painter: &egui::Painter, rect: Rect, radius: u8) {
        let Some(tex) = self.texture(ctx) else {
            return;
        };
        let [w, h] = tex.size().map(|v| v as f32);
        let (rw, rh) = (rect.width(), rect.height());
        let scale = (rw / w).max(rh / h);
        let (u, v) = ((rw / (w * scale)).min(1.0), (rh / (h * scale)).min(1.0));
        let uv = Rect::from_center_size(egui::pos2(0.5, 0.5), egui::vec2(u, v));
        // Premultiplied white at the opacity (Color32::from_white_alpha goes via linear and comes out ~3x stronger).
        let a = (PHOTO_OPACITY * 255.0).round() as u8;
        let tint = Color32::from_rgba_premultiplied(a, a, a, a);
        painter.add(
            egui::epaint::RectShape::filled(rect, CornerRadius::same(radius), tint)
                .with_texture(tex.id(), uv),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::photo_index;

    #[test]
    fn rotates_at_local_midnight() {
        let est = -5 * 3600;
        // 2026-11-29 04:59 UTC = 23:59 on the 28th in New York; 05:00 UTC = the 29th
        let before = 1_795_928_340;
        assert_eq!(photo_index(before + 60, est, 19), (photo_index(before, est, 19) + 1) % 19);
        assert_eq!(photo_index(0, est, 0), 0);
    }
}
