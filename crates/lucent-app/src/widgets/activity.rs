//! Activity widgets: Recently Opened (ActivityWidgets.tsx: files and folders
//! in Windows' Recent list, one click to reopen; programs and scripts are only revealed in Explorer by the core).

use chrono::{TimeZone, Timelike};
use lucent_render::Quad;
use serde_json::Value;

use super::data::{list, num, text};
use super::format;
use super::ui::{Ui, glyph};
use super::{Act, Cx, DockWidget, Need, Span};
use crate::ui::paint::Align;
use crate::ui::theme::with_alpha;

pub fn make(id: &str) -> Option<Box<dyn DockWidget>> {
    match id {
        "recent" => Some(Box::new(Recent)),
        _ => None,
    }
}

// ---------------------------------------------------------------- recently opened

struct Recent;

/// The row icon by kind.
// shortcut: images, audio, code and folders get their own Fluent glyph, every other file the document one (the
// WebView also had video / archive / spreadsheet icons); add glyphs once they are checked against the font's cmap.
pub(super) fn kind_glyph(item: &Value) -> char {
    if item.get("isDir").and_then(Value::as_bool) == Some(true) {
        return glyph::FOLDER;
    }
    let name = text(item, "name").to_lowercase();
    let ext = name.rsplit_once('.').map_or("", |(_, e)| e);
    match ext {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "svg" | "heic" | "avif" | "ico" => glyph::PHOTO,
        "mp3" | "wav" | "flac" | "m4a" | "ogg" | "aac" => glyph::MUSIC,
        "ts" | "tsx" | "js" | "jsx" | "rs" | "py" | "json" | "html" | "css" | "md" | "toml" | "yml" | "yaml" | "c" | "cpp" | "cs" | "java" | "go" => glyph::CODE,
        _ => glyph::DOC,
    }
}

impl DockWidget for Recent {
    fn tile(&mut self, ui: &mut Ui, r: [f32; 4], span: Span) {
        let cx = ui.cx;
        if ui.card(r, true) {
            ui.toggle_flyout = true;
        }
        let items = cx.data.get("recent");
        let cy = r[1] + r[3] / 2.0;
        let accent = cx.theme.accent;
        if span == Span::One {
            ui.glyph(glyph::HISTORY, 17.0, r[0] + r[2] / 2.0, cy, accent);
            return;
        }
        ui.glyph(glyph::HISTORY, 17.0, ui.at(r, 10.0, 17.0) + 8.5, cy, accent);
        let x = 10.0 + 17.0 + 8.0;
        let w = r[2] - x - 10.0;
        let (text_c, muted) = (cx.theme.text, cx.theme.muted);
        ui.label(cx.t("widget.recent.name"), cx.size.font, 600, ui.at(r, x, w), w, cy - crate::widgets::ls(7.0), Align::Start, text_c);
        let small = cx.size.small;
        match items.as_array().and_then(|a| a.first()) {
            Some(latest) => {
                ui.glyph(kind_glyph(latest), 10.0, ui.at(r, x, 10.0) + 5.0, cy + crate::widgets::ls(8.0), muted);
                ui.label(text(latest, "name"), small, 400, ui.at(r, x + 14.0, w - 14.0), w - 14.0, cy + crate::widgets::ls(8.0), Align::Start, muted);
            }
            None => {
                let line = if items.is_null() { cx.t("common.loading") } else { cx.t("recent.empty") };
                ui.label(line, small, 400, ui.at(r, x, w), w, cy + crate::widgets::ls(8.0), Align::Start, muted);
            }
        }
    }

    fn flyout_width(&self, _cx: &Cx) -> Option<f32> {
        Some(360.0)
    }

    fn opened(&mut self, acts: &mut Vec<Act>) {
        acts.push(Act::Poke(Need::Recent));
    }

    fn flyout(&mut self, ui: &mut Ui, r: [f32; 4]) -> f32 {
        let cx = ui.cx;
        let data = cx.data.get("recent");
        let items = data.as_array().map_or(&[][..], Vec::as_slice);
        let (text_c, muted, faint) = (cx.theme.text, cx.theme.muted, cx.theme.faint);
        let mut y = r[1];
        ui.label(cx.t("widget.recent.name"), cx.size.font, 600, r[0], r[2], y + 9.0, Align::Start, text_c);
        y += 22.0;
        if items.is_empty() {
            let line = if data.is_null() { cx.t("common.loading") } else { cx.t("recent.empty") };
            ui.label(line, 12.0, 400, r[0], r[2], y + 24.0, Align::Center, muted);
            y += 48.0;
        } else {
            let row_h = 40.0;
            let content = items.len() as f32 * row_h;
            let view = [r[0], y, r[2], content.min(340.0)];
            let tf = &cx.settings.time_format;
            let now = cx.now.timestamp_millis();
            ui.scroll(1, view, content, |ui, off| {
                for (i, item) in items.iter().enumerate() {
                    let ry = view[1] - off + i as f32 * row_h;
                    if ry + row_h < view[1] || ry > view[1] + view[3] {
                        continue;
                    }
                    let row = [r[0], ry, r[2], row_h - 2.0];
                    let rcy = ry + (row_h - 2.0) / 2.0;
                    let path = text(item, "path");
                    if ui.row(row) {
                        ui.act(Act::OpenRecent(path.to_string()));
                        ui.close_flyout = true;
                    }
                    let dir = item.get("isDir").and_then(Value::as_bool) == Some(true);
                    let color = if dir { super::ui::AMBER } else { cx.theme.accent };
                    ui.glyph(kind_glyph(item), 16.0, ui.at(row, 8.0, 16.0) + 8.0, rcy, color);
                    let at = num(item, "openedAt").unwrap_or(0.0) as i64;
                    let when = chrono::Local.timestamp_millis_opt(at).single().map_or_else(String::new, |t| {
                        if now - at < 86_400_000 { format::time(cx.lang, tf, &t) } else { format::relative_day(cx.lang, t.date_naive(), cx.now.date_naive()) }
                    });
                    let ww = ui.measure(&when, 10.5, 400) + 4.0;
                    ui.label_ltr(&when, 10.5, 400, ui.at(row, row[2] - ww - 8.0, ww), ww, rcy, Align::End, muted);
                    let tw = row[2] - 34.0 - ww - 16.0;
                    let folder = path.rsplit_once('\\').map_or(path, |(d, _)| if d.is_empty() { path } else { d });
                    ui.label(text(item, "name"), 12.5, 600, ui.at(row, 34.0, tw), tw, rcy - 7.0, Align::Start, text_c);
                    ui.label(folder, 10.5, 400, ui.at(row, 34.0, tw), tw, rcy + 8.0, Align::Start, faint);
                }
            });
            y += view[3];
        }
        y += 6.0;
        y += ui.wrapped(cx.t("recent.hint"), 10.5, 400, r[0] + 6.0, r[2] - 12.0, y, 14.0, faint);
        y - r[1]
    }

    fn needs(&self, _open: bool) -> Vec<Need> {
        vec![Need::Recent]
    }
}
