//! `--check-buttons=<page>[:<arg>]`: presses everything that can be pressed on
//! a page of the demo, one at a time, menus and dialogs included, and prints
//! what does nothing to be seen. Only in debug builds; `make buttons` runs it.
//!
//! It presses settings and links too, so it only runs with a home folder of
//! its own: `make buttons` gives it one, and hides the browser, the file
//! chooser and every other program from it.
//!
//! Some lines are fine (the tab that's already open does nothing): it's a
//! list to go through, so it never fails.

use egui::{Context, Event, Id, LayerId, Order, PointerButton, Pos2, Rect, Shape};
use std::collections::HashSet;
use std::hash::{Hash, Hasher};

/// Seconds to load a page, to rest on a control, and to see what it did.
const LOAD: f64 = 3.0;
const REST: f64 = 0.45;
const SEE: f64 = 0.55;
/// Pages with endless lists stop here.
const MOST: usize = 220;

/// These end the session or the app.
const LEAVE_ALONE: [&str; 6] = ["Log out", "Sign out", "Exit", "Quit", "Switch account", "Big Picture"];

/// What the window showed at a moment.
#[derive(Default, PartialEq, Clone)]
struct Seen {
    texts: Vec<String>,
    layers: Vec<LayerId>,
    /// The shapes on the control itself.
    control: u64,
    /// The page, and the messages that popped up.
    page: String,
    notes: usize,
    focus: Option<Id>,
}

struct Target {
    name: String,
    rect: Rect,
    layer: LayerId,
}

enum Phase {
    Load,
    Rest(Target),
    Pressed(Target, Seen),
}

pub struct ButtonCheck {
    page: String,
    arg: Option<String>,
    phase: Phase,
    since: f64,
    tried: HashSet<String>,
    dead: usize,
    /// How many were tried when it last closed a dialog.
    closed: usize,
    events: Vec<Event>,
}

impl ButtonCheck {
    pub fn new() -> Option<Self> {
        let v = std::env::args().find_map(|a| a.strip_prefix("--check-buttons=").map(String::from)).filter(|_| cfg!(debug_assertions))?;
        let home = std::env::var_os("HOME").map(std::path::PathBuf::from).unwrap_or_default();
        if !home.file_name().is_some_and(|n| n.to_string_lossy().starts_with("button-check.")) {
            eprintln!("--check-buttons would change your own settings: run `make buttons` instead");
            std::process::exit(2);
        }
        let (page, arg) = v.split_once(':').map_or((v.as_str(), None), |(p, a)| (p, Some(a.to_string())));
        Some(Self { page: page.into(), arg, phase: Phase::Load, since: 0.0, tried: HashSet::new(), dead: 0, closed: 0, events: Vec::new() })
    }

    /// The pointer's moves, in place of the real one's.
    pub fn input(&mut self, raw: &mut egui::RawInput) {
        raw.events.retain(|e| !matches!(e, Event::PointerGone | Event::PointerMoved(_) | Event::PointerButton { .. }));
        raw.events.append(&mut self.events);
    }

    /// Call after everything is drawn, with the page that's open and how many
    /// messages are up. Gives the page to go (back) to.
    pub fn tick(&mut self, ctx: &Context, page: &str, notes: usize) -> Option<(String, Option<String>)> {
        ctx.request_repaint_after(std::time::Duration::from_millis(50));
        let now = ctx.input(|i| i.time);
        if self.since == 0.0 {
            self.since = now;
            return Some((self.page.clone(), self.arg.clone()));
        }
        let wait = match self.phase {
            Phase::Load => LOAD,
            Phase::Rest(_) => REST,
            Phase::Pressed(..) => SEE,
        };
        if now - self.since < wait {
            return None;
        }
        self.since = now;
        match std::mem::replace(&mut self.phase, Phase::Load) {
            Phase::Load => {}
            Phase::Rest(t) => {
                let before = look(ctx, &t, page, notes);
                for pressed in [true, false] {
                    self.events.push(Event::PointerButton { pos: t.rect.center(), button: PointerButton::Primary, pressed, modifiers: Default::default() });
                }
                self.phase = Phase::Pressed(t, before);
                return None;
            }
            Phase::Pressed(t, before) => {
                let after = look(ctx, &t, page, notes);
                if after == before {
                    self.dead += 1;
                    println!("{} {}: \"{}\" at {:?} did nothing", self.page, self.arg.as_deref().unwrap_or_default(), t.name, t.rect);
                }
                if after.page != before.page {
                    return Some((self.page.clone(), self.arg.clone()));
                }
            }
        }
        if self.tried.len() < MOST
            && let Some(t) = self.next(ctx)
        {
            self.events.push(Event::PointerMoved(t.rect.center()));
            self.phase = Phase::Rest(t);
            return None;
        }
        // A dialog may be covering the rest: close it and look again.
        if self.tried.len() < MOST && self.closed != self.tried.len() {
            self.closed = self.tried.len();
            for pressed in [true, false] {
                self.events.push(Event::Key { key: egui::Key::Escape, physical_key: None, pressed, repeat: false, modifiers: Default::default() });
            }
            return Some((self.page.clone(), self.arg.clone()));
        }
        println!("{} {}: pressed {}, {} did nothing", self.page, self.arg.as_deref().unwrap_or_default(), self.tried.len(), self.dead);
        std::process::exit(0);
    }

    /// The next control, those on top (an open menu's) first. Rows that
    /// repeat the same one count once.
    fn next(&mut self, ctx: &Context) -> Option<Target> {
        let screen = ctx.content_rect();
        let mut all: Vec<(LayerId, Rect)> = ctx.viewport(|v| {
            let w = &v.this_pass.widgets;
            w.layers().flat_map(|(l, ws)| ws.iter().filter(|w| w.enabled && w.sense.senses_click()).map(|w| (*l, w.interact_rect))).collect()
        });
        all.retain(|(l, r)| {
            // The window's own buttons, and what's covered by something else.
            // The bar on top is the same everywhere: once, with the store.
            let bar = r.top() < 60.0 && l.order == Order::Background;
            let own = bar && (r.right() > screen.right() - 150.0 || self.page != "store" || self.arg.is_some());
            r.is_positive() && r.width() > 6.0 && r.height() > 6.0 && screen.contains(r.center()) && !own && ctx.layer_id_at(r.center()) == Some(*l)
        });
        all.sort_by_key(|(l, r)| (std::cmp::Reverse(l.order), r.top() as i32, r.left() as i32));
        for (layer, rect) in all {
            // A card's own click, where one of its buttons isn't.
            let name = texts_in(ctx, layer, rect).join(" · ");
            let plain: String = name.chars().filter(|c| !c.is_ascii_digit()).collect();
            if LEAVE_ALONE.iter().any(|x| name.contains(x)) {
                continue;
            }
            let icon_only = plain.chars().count() <= 2;
            let key = if icon_only { format!("{plain} {:.0}x{:.0} {:.0}", rect.width(), rect.height(), rect.left()) } else { plain };
            if self.tried.insert(format!("{:?} {key}", layer.order)) {
                return Some(Target { name, rect, layer });
            }
        }
        None
    }
}

fn each_shape(ctx: &Context, layer: LayerId, mut f: impl FnMut(&Shape, Rect)) {
    ctx.graphics(|g| g.get(layer).into_iter().flat_map(|l| l.all_entries()).for_each(|s| f(&s.shape, s.clip_rect)));
}

fn texts(shape: &Shape, at: Rect, out: &mut Vec<(Pos2, String)>) {
    match shape {
        Shape::Vec(v) => v.iter().for_each(|s| texts(s, at, out)),
        Shape::Text(t) if at.contains(t.visual_bounding_rect().center()) && !t.galley.text().trim().is_empty() => out.push((t.pos, t.galley.text().trim().to_string())),
        _ => {}
    }
}

fn texts_in(ctx: &Context, layer: LayerId, at: Rect) -> Vec<String> {
    let mut out = Vec::new();
    each_shape(ctx, layer, |s, clip| texts(s, at.intersect(clip), &mut out));
    out.into_iter().map(|(_, s)| s).collect()
}

fn look(ctx: &Context, t: &Target, page: &str, notes: usize) -> Seen {
    let layers: Vec<LayerId> = ctx.memory(|m| m.layer_ids().filter(|l| m.areas().is_visible(l)).collect());
    let mut all = Vec::new();
    for l in &layers {
        // Where each text is matters: a page may scroll or reorder.
        each_shape(ctx, *l, |s, clip| texts(s, clip, &mut all));
    }
    let mut control = std::hash::DefaultHasher::new();
    each_shape(ctx, t.layer, |s, _| {
        let r = s.visual_bounding_rect();
        if t.rect.expand(2.0).contains_rect(r) && !matches!(s, Shape::Callback(_)) {
            format!("{s:?}").hash(&mut control);
        }
    });
    Seen {
        texts: all.into_iter().map(|(p, s)| format!("{} {} {s}", p.x as i32, p.y as i32)).collect(),
        layers,
        control: control.finish(),
        page: page.into(),
        notes,
        focus: ctx.memory(|m| m.focused()),
    }
}
