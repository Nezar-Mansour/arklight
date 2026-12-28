//! Floating Dropover-style "Drop Shelf" view: park files, screenshots, or text from anywhere,
//! then drag them all out in one motion, copy them, or bundle into a ZIP archive.

use crate::shelf::TAKE_SHELF_ALL;
use crate::state::*;
use crate::ui::*;
use smooth_core::stash::StashKind;
use smooth_core::{rect, Rect};

const W: f32 = 430.0;
const PAD: f32 = 18.0;
const ROW: f32 = 48.0;

pub fn size(st: &State, ctx: Ctx) -> (f32, f32) {
    let n = st.shelf.len();
    let list_h = if n == 0 {
        170.0
    } else {
        (n as f32 * ROW).clamp(110.0, 290.0)
    };
    let h = PAD + 36.0 + 12.0 + list_h + 12.0 + 40.0 + PAD;
    (W.min(ctx.w - 24.0), h.min(ctx.h - 24.0))
}

pub fn draw(ui: &mut Ui) {
    let (st, c) = (ui.st, ui.c);
    let mut a = ui.p.area().inset(PAD, PAD);

    // Header: title + count pill + Close button.
    let mut head = a.cut_top(36.0);
    ui.icon_button(head.cut_right(32.0).center(30.0, 30.0), g::CLOSE, "Close", Act::Close);
    if !st.shelf.is_empty() {
        head.cut_right(6.0);
        let cw = ui.p.measure("Clear", 12.0, 600) + 18.0;
        ui.button(head.cut_right(cw).inset(0.0, 3.0), None, "Clear", Kind::Quiet, Act::ShelfClear);
    }
    let title = "Drop Shelf";
    let tw = ui.p.measure(title, 16.5, 600) + 10.0;
    ui.text(title, head.cut_left(tw), 16.5, 600, c.text);
    if !st.shelf.is_empty() {
        let badge = format!("{} staged", st.shelf.len());
        let bw = ui.p.measure(&badge, 11.5, 600) + 16.0;
        let br = head.cut_left(bw).center(bw, 22.0);
        ui.p.fill(br, 11.0, c.accent.alpha(0.18));
        ui.center(&badge, br, 11.5, 600, c.accent);
    }
    a.cut_top(12.0);

    // Footer actions.
    let mut foot = a.cut_bottom(40.0);
    a.cut_bottom(12.0);
    let n = st.shelf.len();
    let has_files = !st.shelf.file_paths().is_empty();
    if n > 0 {
        if has_files {
            let zw = ui.p.measure("Zip", 12.5, 600) + 34.0;
            ui.button(foot.cut_right(zw), Some(g::DOWNLOAD), "Zip", Kind::Normal, Act::ShelfZip);
            foot.cut_right(8.0);
        }
        let cpw = ui.p.measure("Copy", 12.5, 600) + 34.0;
        ui.button(foot.cut_right(cpw), Some(g::COPY), "Copy", Kind::Normal, Act::ShelfCopyAll);
        foot.cut_right(8.0);
        let drag_lbl = if n == 1 { "Drag 1 item out".to_string() } else { format!("Drag All ({n}) out") };
        let s = ui.button(foot, Some(g::APPS), &drag_lbl, Kind::Primary, Act::ShelfCopyAll);
        s.take = Some(TAKE_SHELF_ALL);
        s.tip = Some("Drag this button into any app, or click to copy all".into());
    } else {
        ui.center("Win + Shift + D toggles Drop Shelf · Drag files onto the pill anytime", foot, 11.5, 400, c.faint);
    }

    if n == 0 {
        ui.p.fill(a, 16.0, c.well);
        ui.p.stroke(a, 16.0, 1.5, c.accent.alpha(0.35));
        ui.empty(a, g::STASH, "Drop files, screenshots, or text here", "Park items across folders, then drag them all out at once");
        return;
    }

    ui.out.body = Some((a, n as f32 * ROW));
}

pub fn body(ui: &mut Ui) {
    let (st, c) = (ui.st, ui.c);
    let mut a = ui.p.area();
    for item in &st.shelf.items {
        let r = a.cut_top(ROW);
        let q = r.inset(2.0, 2.0);
        let mut inner = q.inset(8.0, 0.0);
        let x = inner.cut_right(28.0).center(26.0, 26.0);
        inner.cut_right(4.0);
        // The buttons also of what is out of sight: a long list is painted in strips, and those of the last one count.
        ui.spot(x, "Remove from shelf", x.h / 2.0, Act::ShelfRemove(item.id));
        let act = match &item.kind {
            StashKind::Image(p) => Act::Reveal(p.clone()),
            StashKind::Files(v) => v.first().map_or(Act::None, |p| Act::Reveal(p.clone())),
            StashKind::Text(t) | StashKind::Code { code: t, .. } => Act::Copy(t.clone()),
        };
        ui.spot(rect(q.x, q.y, q.w - 36.0, q.h), &item.label, 12.0, act).take = Some(TAKE_SHELF_ALL);
        if !ui.p.sees(q) {
            continue;
        }
        ui.p.fill(q, 12.0, c.card);
        ui.p.icon(g::CLOSE, x, 15.0, c.dim);
        let thumb = inner.cut_left(34.0).center(32.0, 32.0);
        draw_shelf_icon(ui, &item.kind, thumb);
        inner.cut_left(10.0);

        let sub = match &item.kind {
            StashKind::Image(p) => p.rsplit_once(['\\', '/']).map_or("Image", |(d, _)| d.rsplit(['\\', '/']).next().unwrap_or("Image")).to_string(),
            StashKind::Files(v) => v.first().and_then(|p| p.rsplit_once(['\\', '/'])).map_or("File", |(d, _)| d.rsplit(['\\', '/']).next().unwrap_or("File")).to_string(),
            StashKind::Text(_) | StashKind::Code { .. } => "Text snippet".to_string(),
        };
        ui.text(&item.label, rect(inner.x, inner.y + 5.0, inner.w, 19.0), 13.0, 600, c.text);
        ui.text(&sub, rect(inner.x, inner.y + 24.0, inner.w, 15.0), 11.5, 400, c.dim);
    }
}

fn draw_shelf_icon(ui: &Ui, kind: &StashKind, r: Rect) {
    let c = ui.c;
    match kind {
        StashKind::Image(p) => {
            if let Some(b) = ui.st.icon(&format!("preview:{p}")) {
                ui.p.image(&b, r, 8.0, 1.0);
                ui.p.stroke(r, 8.0, 1.0, c.line);
            } else {
                ui.p.fill(r, 8.0, c.track);
                ui.p.icon(g::PICTURE, r, 15.0, c.dim);
            }
        }
        StashKind::Files(v) => {
            let p = v.first().cloned().unwrap_or_default();
            ui.picture(&IconRef::File(p), r.center(26.0, 26.0));
        }
        StashKind::Text(_) | StashKind::Code { .. } => {
            ui.p.fill(r, 8.0, c.track);
            ui.p.icon(g::TEXT, r, 15.0, c.dim);
        }
    }
}
