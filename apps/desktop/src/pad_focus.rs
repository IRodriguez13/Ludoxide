//! Going from button to button with a controller's D-pad in the in-game
//! overlay. The pointer goes along, so a button looks and clicks like it
//! does with the mouse, and a ring shows where you are.

use egui::{Context, Event, Id, LayerId, Pos2, Rect, Vec2, vec2};

#[derive(Default)]
pub struct PadFocus {
    /// Where the pointer is.
    pointer: Option<Pos2>,
    /// What the D-pad picked, while the pointer stays there.
    on: Option<Id>,
    /// Being scrolled into view, to pick once it shows, and for how many
    /// more frames to wait for it.
    scrolling_to: Option<(Id, u8)>,
}

/// A button, or anything else to click.
struct Target {
    id: Id,
    layer: LayerId,
    /// The whole of it, and the part that shows.
    rect: Rect,
    shown: Rect,
}

impl Target {
    /// Shows, and isn't under another window.
    fn reachable(&self, ctx: &Context) -> bool {
        visible(self.rect, self.shown) && ctx.layer_id_at(self.shown.center()).is_none_or(|l| l == self.layer)
    }
}

/// At least half of `rect` shows.
fn visible(rect: Rect, shown: Rect) -> bool {
    shown.is_positive() && shown.area() >= rect.area() * 0.5
}

/// Scroll bars are thinner than this, and nothing to stop at.
const THIN: f32 = 14.0;

/// Everything to click, as last drawn.
fn targets(ctx: &Context) -> Vec<Target> {
    ctx.viewport(|v| {
        let all = v.prev_pass.widgets.layers().flat_map(|(_, widgets)| widgets);
        all.filter(|w| w.enabled && w.visible && w.sense.senses_click() && w.rect.size().min_elem() >= THIN && w.id != w.layer_id.id.with("move"))
            .map(|w| Target { id: w.id, layer: w.layer_id, rect: w.rect, shown: w.interact_rect })
            .collect()
    })
}

/// How far `to` is from `from` in the direction `way`, or `None` if it isn't
/// that way: what's beside it counts for more than what's ahead. `wide` also
/// takes what's more than 45 degrees aside.
fn distance(from: Rect, to: Rect, way: Vec2, wide: bool) -> Option<f32> {
    let ((from_along, from_across), (to_along, to_across)) = if way.x != 0.0 { ((from.x_range(), from.y_range()), (to.x_range(), to.y_range())) } else { ((from.y_range(), from.x_range()), (to.y_range(), to.x_range())) };
    let ahead = (to.center() - from.center()).dot(way);
    // In line when they share half of the smaller one.
    let shared = from_across.max.min(to_across.max) - from_across.min.max(to_across.min);
    let aside = if shared >= from_across.span().min(to_across.span()) * 0.5 { 0.0 } else { (to_across.center() - from_across.center()).abs() };
    let gap = (to_along.min - from_along.max).max(from_along.min - to_along.max);
    (ahead > 1.0 && (aside <= ahead || wide && gap >= 0.0)).then(|| gap.max(0.0) + aside * 3.0 + ahead * 0.1)
}

fn nearest<'a>(targets: impl Iterator<Item = &'a Target>, from: Rect, way: Vec2, wide: bool) -> Option<&'a Target> {
    targets.filter_map(|t| distance(from, t.rect, way, wide).map(|d| (d, t))).min_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, t)| t)
}

impl PadFocus {
    /// The pointer moved. Further than rounding can take it, it was by hand.
    pub fn pointer_at(&mut self, pos: Pos2) {
        if self.pointer.is_none_or(|p| p.distance(pos) > 3.0) {
            *self = Self { pointer: Some(pos), ..Default::default() };
        }
    }

    /// The D-pad was pressed. Returns where the pointer goes, or scrolls (in
    /// `events`) when the next button that way is out of view.
    pub fn step(&mut self, ctx: &Context, way: Vec2, events: &mut Vec<Event>) -> Option<Pos2> {
        let all = targets(ctx);
        let pointer = self.pointer.unwrap_or_else(|| ctx.content_rect().center());
        let on = all.iter().find(|t| Some(t.id) == self.on && t.shown.contains(pointer));
        let from = on.map_or(Rect::from_center_size(pointer, Vec2::ZERO), |t| t.rect);
        let layer = on.map(|t| t.layer).or_else(|| ctx.layer_id_at(pointer));
        let others = || all.iter().filter(|t| Some(t.id) != on.map(|o| o.id));
        let here = || others().filter(|t| Some(t.layer) == layer);
        // The same window first, then what's further down in it, then the others.
        let mut next = nearest(here().filter(|t| t.reachable(ctx)), from, way, false);
        if next.is_none()
            && way.y != 0.0
            && let Some(hidden) = nearest(here().filter(|t| !visible(t.rect, t.shown)), from, way, false)
        {
            let by = from.center().y - hidden.rect.center().y;
            self.scrolling_to = Some((hidden.id, 3));
            scroll(by, events);
            return None;
        }
        let anywhere = |wide| nearest(others().filter(|t| t.reachable(ctx)), from, way, wide);
        next = next.or_else(|| anywhere(false)).or_else(|| anywhere(true));
        // Nowhere yet: the closest one, whichever way it is.
        if next.is_none() && on.is_none() {
            let far = |t: &&Target| t.shown.distance_sq_to_pos(pointer);
            next = others().filter(|t| t.reachable(ctx)).min_by(|a, b| far(a).total_cmp(&far(b)));
        }
        let (id, to) = next.map(|t| (t.id, t.shown.center()))?;
        Some(self.go(id, to))
    }

    /// After a frame: go to what was being scrolled into view.
    pub fn scrolled(&mut self, ctx: &Context) -> Option<Pos2> {
        let (id, frames) = self.scrolling_to.take()?;
        if let Some(t) = targets(ctx).into_iter().find(|t| t.id == id).filter(|t| t.reachable(ctx)) {
            return Some(self.go(id, t.shown.center()));
        }
        if frames > 1 {
            self.scrolling_to = Some((id, frames - 1));
            ctx.request_repaint();
        }
        None
    }

    fn go(&mut self, id: Id, to: Pos2) -> Pos2 {
        *self = Self { pointer: Some(to), on: Some(id), scrolling_to: None };
        to
    }

    /// What the D-pad is on, for the ring; none once the pointer left it.
    pub fn ring(&self, ctx: &Context) -> Option<Rect> {
        let shown = ctx.viewport(|v| v.prev_pass.widgets.get(self.on?).map(|w| w.interact_rect))?;
        shown.contains(self.pointer?).then_some(shown)
    }
}

/// Scroll what's under the pointer by so many points, at once: like fingers on
/// a trackpad, since a wheel is smoothed. (An end in the same frame would undo
/// it; egui ends it by itself.)
fn scroll(by: f32, events: &mut Vec<Event>) {
    use egui::TouchPhase::{Move, Start};
    for (phase, y) in [(Start, 0.0), (Move, by)] {
        events.push(Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: vec2(0.0, y), phase, source: egui::MouseWheelSource::Wheel, modifiers: Default::default() });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Sense, pos2};

    const DOWN: Vec2 = Vec2::DOWN;

    /// Two buttons side by side, then a list of 20 rows of 30 points, of
    /// which 100 points show.
    fn frame(ctx: &Context, events: Vec<Event>) -> Vec<Rect> {
        let raw = egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(400.0, 300.0))), events, focused: true, ..Default::default() };
        let mut rects = Vec::new();
        let mut out = ctx.run_ui(raw, |ui| {
            rects.clear();
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            ui.horizontal(|ui| {
                for _ in 0..2 {
                    rects.push(ui.allocate_exact_size(vec2(60.0, 30.0), Sense::click()).0);
                    ui.add_space(40.0);
                }
            });
            egui::ScrollArea::vertical().max_height(100.0).auto_shrink([false, true]).show(ui, |ui| {
                for _ in 0..20 {
                    rects.push(ui.allocate_exact_size(vec2(200.0, 30.0), Sense::click()).0);
                }
            });
        });
        out.textures_delta.clear();
        rects
    }

    #[test]
    fn goes_from_button_to_button_and_scrolls_to_the_hidden_ones() {
        let ctx = Context::default();
        let rects = frame(&ctx, vec![]);
        let mut focus = PadFocus::default();
        focus.pointer_at(pos2(5.0, 5.0));
        let mut events = Vec::new();
        assert_eq!(focus.step(&ctx, Vec2::RIGHT, &mut events), Some(rects[0].center()));
        assert_eq!(focus.ring(&ctx), Some(rects[0]));
        assert_eq!(focus.step(&ctx, Vec2::RIGHT, &mut events), Some(rects[1].center()));
        assert_eq!(focus.step(&ctx, Vec2::RIGHT, &mut events), None);
        assert_eq!(focus.step(&ctx, DOWN, &mut events), Some(rects[2].center()));
        assert!(events.is_empty());
        // Down to the last row, scrolling when there's no more in view.
        let mut to = rects[2].center();
        for _ in 0..19 {
            let mut events = vec![Event::PointerMoved(to)];
            let went = focus.step(&ctx, DOWN, &mut events);
            frame(&ctx, events);
            let mut scrolled = || {
                focus.scrolled(&ctx).or_else(|| {
                    frame(&ctx, vec![]);
                    focus.scrolled(&ctx)
                })
            };
            to = went.or_else(&mut scrolled).expect("a row below");
        }
        let rects = frame(&ctx, vec![Event::PointerMoved(to)]);
        assert!(rects[21].contains(to), "{to:?} isn't on the last row {:?}", rects[21]);
        // The mouse takes over.
        focus.pointer_at(to + vec2(0.0, 1.0));
        assert!(focus.ring(&ctx).is_some());
        focus.pointer_at(to - vec2(0.0, 8.0));
        assert!(focus.ring(&ctx).is_none());
    }

    #[test]
    fn straight_ahead_beats_closer_but_aside() {
        let at = |x: f32, y: f32| Rect::from_min_size(pos2(x, y), vec2(50.0, 20.0));
        let from = at(0.0, 0.0);
        let straight = distance(from, at(0.0, 60.0), DOWN, false).unwrap();
        assert!(straight < distance(from, at(60.0, 90.0), DOWN, false).unwrap());
        assert_eq!(distance(from, at(0.0, -60.0), DOWN, true), None);
        assert_eq!(distance(from, at(300.0, 30.0), DOWN, false), None);
        assert!(distance(from, at(300.0, 30.0), DOWN, true).is_some());
        // Out of a row, into a button at its end.
        assert!(distance(at(0.0, 0.0), Rect::from_min_size(pos2(40.0, 5.0), vec2(10.0, 10.0)), Vec2::RIGHT, false).is_some());
    }
}
