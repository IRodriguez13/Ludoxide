//! `--check-layout`: goes through the main pages at several window widths and
//! prints every place where two texts are drawn on top of each other. Ends
//! with 1 when there are any. Only in debug builds; `make layout` runs it.

use egui::{Context, Rect, Shape};
use std::collections::HashSet;

/// Overlaps smaller than this are line spacing, not a problem.
const SLACK: f32 = 3.0;

/// Window widths in pixels, from the narrowest the app allows.
const WIDTHS: [f32; 3] = [1060.0, 1240.0, 1600.0];
/// Seconds to load a page, and to settle at each width.
const LOAD: f64 = 2.5;
const SETTLE: f64 = 0.7;

const PAGES: [(&str, Option<&str>); 18] = [
    ("store", None),
    ("store", Some("app:570")),
    ("store", Some("browse")),
    ("store", Some("wishlist")),
    ("store", Some("cart")),
    ("store", Some("points")),
    ("library", None),
    ("library", Some("570")),
    ("downloads", None),
    ("community", None),
    ("hub", Some("570")),
    ("workshop", None),
    ("inventory", None),
    ("inventory", Some("market")),
    ("profile", None),
    ("profile", Some("edit")),
    ("settings", None),
    ("settings", Some("appearance")),
];

#[derive(Default)]
pub struct LayoutCheck {
    said: HashSet<(String, String, String, u32)>,
    /// How many page-and-width steps have started, and when the last did.
    step: usize,
    since: f64,
}

impl LayoutCheck {
    pub fn new() -> Option<Self> {
        (cfg!(debug_assertions) && std::env::args().any(|a| a == "--check-layout")).then(Self::default)
    }

    /// Call after everything is drawn. Gives the page to open next, if it's
    /// time to move on.
    pub fn tick(&mut self, ctx: &Context) -> Option<(&'static str, Option<&'static str>)> {
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
        let now = ctx.input(|i| i.time);
        let (page, width) = (self.step.saturating_sub(1) / WIDTHS.len(), self.step.saturating_sub(1) % WIDTHS.len());
        // The first width also waits for the page to load.
        let wait = if width == 0 { LOAD } else { SETTLE };
        if self.step > 0 && now - self.since > wait - 0.3 {
            let (name, arg) = PAGES[page];
            self.look(ctx, &format!("{name} {}", arg.unwrap_or_default()), WIDTHS[width] as u32);
        }
        if now - self.since < wait {
            return None;
        }
        if self.step == PAGES.len() * WIDTHS.len() {
            println!("{} overlapping texts on {} pages at {} widths", self.said.len(), PAGES.len(), WIDTHS.len());
            std::process::exit(i32::from(!self.said.is_empty()));
        }
        let next = (self.step / WIDTHS.len(), self.step % WIDTHS.len());
        (self.step, self.since) = (self.step + 1, now);
        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(WIDTHS[next.1], 860.0) / ctx.zoom_factor()));
        (next.1 == 0).then_some(PAGES[next.0])
    }

    fn look(&mut self, ctx: &Context, page: &str, width: u32) {
        let layers: Vec<_> = ctx.memory(|m| m.layer_ids().collect());
        for layer in layers {
            let mut texts = Vec::new();
            ctx.graphics(|g| {
                for s in g.get(layer).into_iter().flat_map(|l| l.all_entries()) {
                    collect(&s.shape, s.clip_rect, &mut texts);
                }
            });
            for (a, b) in overlaps(&texts) {
                if self.said.insert((page.into(), a.into(), b.into(), width)) {
                    println!("{page} at {width} px: \"{a}\" is over \"{b}\"");
                }
            }
        }
    }
}

fn collect(shape: &Shape, clip: Rect, out: &mut Vec<(Rect, String)>) {
    match shape {
        Shape::Vec(v) => v.iter().for_each(|s| collect(s, clip, out)),
        Shape::Text(t) if t.opacity_factor > 0.0 && !t.galley.text().trim().is_empty() => {
            // Only the letters: a line's box also covers its empty ends and
            // the room left for what's before it.
            for row in &t.galley.rows {
                let r = row.row.visuals.mesh_bounds.translate(t.pos.to_vec2() + row.pos.to_vec2()).shrink(SLACK / 2.0).intersect(clip);
                if r.is_positive() {
                    out.push((r, t.galley.text().trim().to_string()));
                }
            }
        }
        _ => {}
    }
}

/// Pairs of different texts that cover each other. The same text twice is a
/// shadow.
fn overlaps(texts: &[(Rect, String)]) -> Vec<(&str, &str)> {
    let mut out = Vec::new();
    for (i, (a, x)) in texts.iter().enumerate() {
        for (b, y) in &texts[i + 1..] {
            if x != y && a.intersect(*b).is_positive() {
                out.push((x.as_str(), y.as_str()));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{pos2, vec2};

    #[test]
    fn finds_a_label_running_into_its_value() {
        let at = |x: f32, w: f32, s: &str| (Rect::from_min_size(pos2(x, 0.0), vec2(w, 14.0)), s.to_string());
        let texts = [at(0.0, 120.0, "Fecha de lanzamiento"), at(105.0, 60.0, "16 DIC 2026"), at(200.0, 40.0, "Editor"), at(201.0, 40.0, "Editor")];
        assert_eq!(overlaps(&texts), [("Fecha de lanzamiento", "16 DIC 2026")]);
        assert!(overlaps(&texts[1..]).is_empty());
    }
}
