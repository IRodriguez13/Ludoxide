//! Big Picture's screensaver, like Steam's: after a few minutes without
//! input, a logo that bounces around the screen and changes color at every
//! edge (or pictures of your own, in turn), or a slideshow of your recent games and screenshots. Any button,
//! key or mouse move ends it, and does nothing else.
//!
//! It costs nothing until it starts (Big Picture already draws all the time,
//! so there's no timer). Once it runs the page behind isn't drawn, and the
//! slideshow only draws while it fades.

use super::{paint, screens};
use crate::app::SteamApp;
use egui::{Align2, Color32, ColorImage, CornerRadius, Event, Rect, TextureHandle, Ui, Vec2, pos2, vec2};
use extensions::Action;
use local::screenshots::Shot;
use model::AppId;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use ui::brand::Logo;
use ui::widgets as w;

pub const OFF: u8 = 0;
pub const LOGO: u8 = 1;
pub const SLIDESHOW: u8 = 2;
/// Minutes without input to pick from.
pub const MINUTES: [u8; 6] = [1, 3, 5, 10, 15, 30];
/// The logos to pick from: not the black ones, which wouldn't show.
pub const LOGOS: [Logo; 6] = [Logo::CutoutWhite, Logo::OutlineWhite, Logo::Purple, Logo::Classic, Logo::Outline, Logo::Cutout];
/// The most pictures of your own that take turns.
pub const PICTURES: usize = 30;

/// The logo's size on a 1080p screen.
const SIDE: f32 = 230.0;
/// Seconds a picture stays before the next one is looked for.
const STAY: f64 = 10.0;
/// Seconds it takes to fade in.
const FADE: f64 = 1.2;
/// Seconds to wait for a picture before trying another.
const GIVE_UP: f64 = 15.0;
/// Seconds between two looks for a picture when there was none to show.
const RETRY: f64 = 2.0;
/// The most games and screenshots the slideshow goes through.
const GAMES: usize = 20;
const SHOTS: usize = 40;

/// A picture of the slideshow: the game, and where to get it (the first
/// address that works).
#[derive(Clone, PartialEq, Debug)]
struct Slide {
    game: AppId,
    urls: Vec<String>,
}

#[derive(Default)]
pub struct Screensaver {
    /// When it started, while it runs, and which one it is.
    since: Option<f64>,
    kind: u8,
    /// The last button, key or mouse move.
    last_input: f64,
    /// Once it runs: the mouse's last move, and whether it has been at rest.
    last_move: f64,
    rested: bool,
    /// "Show it now", or a preview: which one.
    start_now: Option<u8>,
    /// Your own pictures, once they've been read in the background, and when
    /// they were shown first.
    reading: Arc<Mutex<Option<Vec<ColorImage>>>>,
    own: Option<(Vec<TextureHandle>, f64)>,
    games: Vec<Slide>,
    /// Your screenshots, read from disk in the background.
    shots: Arc<Mutex<Option<Vec<Shot>>>>,
    slides: Vec<Slide>,
    next: usize,
    shown: Option<Slide>,
    /// When `shown` was fully faded in.
    shown_at: f64,
    /// The picture that comes next, when it was asked for, and when it had
    /// loaded and started to fade in.
    coming: Option<(Slide, f64, Option<f64>)>,
    retry_at: f64,
    /// When the bouncing logo asks for its next picture.
    pace: Pace,
}

/// The pace while something bounces: a picture at every refresh of the
/// screen, so each one moves it as far as the last. A timer can't do that: it
/// lands now on one refresh, now on the next, and the logo stutters.
#[derive(Default)]
struct Pace {
    /// When the first pictures started, to see whether the screen paces them.
    starts: Vec<f64>,
    /// Whether it doesn't (vsync turned off by the graphics driver).
    unpaced: Option<bool>,
}

/// Pictures measured before deciding.
const MEASURED: usize = 12;
/// Closer together than this, nothing waits for the screen (500 refreshes a
/// second): drawing at every chance would keep a core busy.
const PACED_FROM: f64 = 0.002;

impl Pace {
    /// A picture started at `now`: ask for the next one.
    fn next(&mut self, ctx: &egui::Context, now: f64) {
        if self.unpaced(now) {
            ctx.request_repaint_after(Duration::from_millis(16));
        } else {
            ctx.request_repaint();
        }
    }

    fn unpaced(&mut self, now: f64) -> bool {
        if let Some(unpaced) = self.unpaced {
            return unpaced;
        }
        self.starts.push(now);
        if self.starts.len() <= MEASURED {
            return false;
        }
        let mut gaps: Vec<f64> = self.starts.windows(2).map(|w| w[1] - w[0]).collect();
        gaps.sort_by(f64::total_cmp);
        self.starts = Vec::new();
        // The middle one: a picture that took long doesn't count.
        *self.unpaced.insert(gaps[gaps.len() / 2] < PACED_FROM)
    }
}

impl Screensaver {
    /// Start without waiting (the settings' button, previews).
    pub fn show_now(&mut self, kind: u8) {
        self.start_now = Some(kind);
    }

    /// Run it if it's time. Returns whether it has the screen: then nothing
    /// else is drawn, and this frame's input was only to wake up.
    /// `pressed`: a controller button; `busy`: a video plays or a question waits.
    pub fn frame(&mut self, app: &mut SteamApp, ui: &mut Ui, actions: &mut Vec<Action>, pressed: bool, busy: bool) -> bool {
        let now = ui.input(|i| i.time);
        // In the background (a game is in front) the time doesn't count.
        let front = ui.input(|i| i.viewport().focused) != Some(false) || crate::app::offscreen();
        let Some(since) = self.since else {
            let start = std::mem::take(&mut self.start_now);
            if pressed || busy || !front || self.last_input == 0.0 || touched(ui) || ui.input(|i| i.pointer.delta() != egui::Vec2::ZERO) {
                self.last_input = now;
            }
            let wait = f64::from(app.prefs.bigpicture_saver_minutes.max(1)) * 60.0;
            let due = (now - self.last_input >= wait).then_some(app.prefs.bigpicture_saver);
            if let Some(kind) = start.or(due).filter(|k| *k != OFF) {
                self.begin(app, ui, actions, kind);
            }
            return false;
        };
        let moved = self.moved(now, since, ui.input(|i| i.pointer.delta().length() > 2.0));
        if pressed || busy || !front || moved || touched(ui) {
            ui.painter().rect_filled(ui.max_rect(), 0.0, Color32::BLACK);
            *self = Self { last_input: now, ..Default::default() };
            ui.ctx().request_repaint();
            return true;
        }
        self.paint(app, ui, actions);
        true
    }

    /// Start it in `ui`'s context, which then draws it with [`Self::paint`].
    pub(crate) fn begin(&mut self, app: &mut SteamApp, ui: &Ui, actions: &mut Vec<Action>, kind: u8) {
        if app.prefs.bigpicture_saver_own {
            let side = ui.max_rect().height() / 1080.0 * SIDE * ui.ctx().pixels_per_point();
            self.read_own(app.prefs.bigpicture_saver_pictures.clone(), side);
        }
        self.start(app, actions, kind, ui.input(|i| i.time));
    }

    /// Draw it over all of `ui`, once it was started there.
    pub(crate) fn paint(&mut self, app: &mut SteamApp, ui: &mut Ui, actions: &mut Vec<Action>) {
        let now = ui.input(|i| i.time);
        let since = self.since.unwrap_or(now);
        let screen = ui.max_rect();
        ui.painter().rect_filled(screen, 0.0, Color32::BLACK);
        ui.ctx().set_cursor_icon(egui::CursorIcon::None);
        let fade = ((now - since) as f32).clamp(0.0, 1.0);
        // The slideshow's first picture fades in over the logo.
        if self.kind != SLIDESHOW || self.shown.is_none() {
            let read = self.reading.lock().unwrap_or_else(|e| e.into_inner()).take();
            if let Some(images) = read {
                let textures = images.into_iter().map(|i| ui.ctx().load_texture("screensaver", i, egui::TextureOptions::LINEAR)).collect();
                self.own = Some((textures, now));
            }
            match &self.own {
                _ if !app.prefs.bigpicture_saver_own => logo(ui, screen, app.prefs.bigpicture_saver_logo, now - since, fade),
                // None of the files could be read.
                Some((own, _)) if own.is_empty() => logo(ui, screen, app.prefs.bigpicture_saver_logo, now - since, fade),
                Some((own, at)) => pictures(ui, screen, own, now - since, ((now - at) as f32).clamp(0.0, 1.0)),
                None => {}
            }
            self.pace.next(ui.ctx(), now);
        }
        if self.kind == SLIDESHOW {
            self.slideshow(app, ui, actions, now);
        }
    }

    /// Whether a mouse move ends it. The hand that clicked "Show it now" may
    /// still move: that doesn't count until the mouse came to rest, for 3
    /// seconds at most.
    fn moved(&mut self, now: f64, since: f64, moving: bool) -> bool {
        if !moving {
            self.rested |= now - self.last_move.max(since) > 0.5;
            return false;
        }
        self.last_move = now;
        self.rested || now - since > 3.0
    }

    /// Read your pictures, no larger than they're drawn (`side`: the logo's, in pixels).
    fn read_own(&mut self, files: Vec<PathBuf>, side: f32) {
        self.reading = Arc::default();
        let slot = self.reading.clone();
        std::thread::spawn(move || {
            let mut images = Vec::with_capacity(files.len().min(PICTURES));
            for file in files.iter().take(PICTURES) {
                // It ended meanwhile.
                if Arc::strong_count(&slot) == 1 {
                    return;
                }
                images.extend(crate::builtin::chat::decode_within(file, (side * 1.5).clamp(64.0, 2048.0) as u32).map(trimmed));
            }
            *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(images);
        });
    }

    fn start(&mut self, app: &mut SteamApp, actions: &mut Vec<Action>, kind: u8, now: f64) {
        (self.since, self.kind) = (Some(now), kind);
        if kind != SLIDESHOW {
            return;
        }
        let recent = screens::recent_games(app);
        // Not the games hidden from the library.
        let recent = screens::with_library(app, actions, |lib, _| recent.into_iter().filter(|g| !lib.is_hidden(g.0)).take(GAMES).collect::<Vec<_>>()).unwrap_or_default();
        self.games = recent.into_iter().map(|(game, ..)| Slide { game, urls: vec![model::art::hero(game), model::art::header(game)] }).collect();
        self.slides = self.games.clone();
        if app.local.steam_root.as_os_str().is_empty() || app.state.steam_id == 0 || crate::app::demo() {
            return;
        }
        let (root, account) = (app.local.steam_root.clone(), model::account_id(app.state.steam_id));
        self.shots = Arc::default();
        let slot = self.shots.clone();
        std::thread::spawn(move || {
            let mut list = crate::builtin::screenshots::for_slideshow(&root, account);
            list.truncate(SHOTS);
            *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(list);
        });
    }

    /// Draw the slideshow: nothing until its first picture has loaded.
    fn slideshow(&mut self, app: &mut SteamApp, ui: &mut Ui, actions: &mut Vec<Action>, now: f64) {
        let shots = self.shots.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(list) = shots {
            let shots = screens::with_library(app, actions, |lib, _| list.iter().filter_map(shot_slide).filter(|s| !lib.is_hidden(s.game)).collect::<Vec<_>>()).unwrap_or_default();
            self.slides = mixed(&self.games, shots);
        }
        if self.coming.is_none() && now >= self.retry_at && (self.shown.is_none() || now - self.shown_at >= STAY) {
            match self.pick(app, actions) {
                Some(s) => self.coming = Some((s, now, None)),
                None => self.retry_at = now + RETRY,
            }
        }
        let screen = ui.max_rect();
        if let Some(s) = &self.shown {
            draw(ui, app, screen, s, 1.0);
        }
        let mut wait = if self.shown.is_some() { (STAY - (now - self.shown_at)).max(self.retry_at - now).clamp(0.05, STAY) } else { 0.05 };
        if let Some((slide, asked, ready)) = &mut self.coming {
            let e = ready.map_or(0.0, |at| (now - at) / FADE);
            // Drawn clear until it has loaded, which is what loads it.
            if draw(ui, app, screen, slide, e as f32) && ready.is_none() {
                *ready = Some(now);
            }
            wait = if ready.is_some() { 0.016 } else { 0.1 };
            if e >= 1.0 {
                (self.shown, self.shown_at, self.coming) = (Some(slide.clone()), now, None);
                wait = STAY;
            } else if ready.is_none() && (now - *asked > GIVE_UP || slide.urls.iter().all(|u| w::image_state(ui, u) == w::ImageState::Missing)) {
                self.coming = None;
            }
        }
        ui.ctx().request_repaint_after(Duration::from_secs_f64(wait));
    }

    /// The next picture whose game your content settings let the store show.
    fn pick(&mut self, app: &mut SteamApp, actions: &mut Vec<Action>) -> Option<Slide> {
        let n = self.slides.len();
        let allowed = screens::with_store(app, actions, |store, _| self.slides.iter().map(|s| store.shown(s.game) == Some(true)).collect::<Vec<_>>())?;
        let at = (0..n).map(|i| (self.next + i) % n).find(|i| allowed[*i] && self.shown.as_ref() != Some(&self.slides[*i]))?;
        self.next = at + 1;
        Some(self.slides[at].clone())
    }
}

/// A key or mouse button went down, or the wheel turned (a release doesn't
/// count: it may belong to the press that started the screensaver).
fn touched(ui: &Ui) -> bool {
    ui.input(|i| {
        i.events.iter().any(|e| matches!(e, Event::Key { pressed: true, .. } | Event::PointerButton { pressed: true, .. } | Event::MouseWheel { .. } | Event::Touch { .. } | Event::Text(_)))
    })
}

fn shot_slide(s: &Shot) -> Option<Slide> {
    let game = AppId::try_from(s.game).ok().filter(|_| !s.spoiler)?;
    Some(Slide { game, urls: vec![crate::builtin::screenshots::uri(&s.path)] })
}

/// Games and screenshots in turn; what's left of the longer list at the end.
fn mixed(games: &[Slide], shots: Vec<Slide>) -> Vec<Slide> {
    let mut out = Vec::with_capacity(games.len() + shots.len());
    let (mut games, mut shots) = (games.iter().cloned(), shots.into_iter());
    loop {
        let (g, s) = (games.next(), shots.next());
        if g.is_none() && s.is_none() {
            return out;
        }
        out.extend(g);
        out.extend(s);
    }
}

/// One picture over the screen with its game's name. False until it loaded.
fn draw(ui: &mut Ui, app: &SteamApp, screen: Rect, slide: &Slide, opacity: f32) -> bool {
    let c = paint::faded(ui, screen, super::focus::ease(opacity));
    let urls: Vec<&str> = slide.urls.iter().map(String::as_str).collect();
    if !w::paint_cover_first(&c, screen, &urls, CornerRadius::ZERO) {
        return false;
    }
    if let Some(name) = app.state.app_name(slide.game) {
        let s = screen.height() / 1080.0;
        let bottom = Rect::from_min_max(pos2(screen.left(), screen.bottom() - 220.0 * s), screen.max);
        w::gradient(c.painter(), bottom, Color32::TRANSPARENT, Color32::from_black_alpha(190), false);
        paint::line(c.painter(), pos2(screen.left() + 80.0 * s, screen.bottom() - 70.0 * s), Align2::LEFT_CENTER, name, w::font_semibold(34.0 * s), Color32::WHITE, screen.width() * 0.6);
    }
    true
}

/// Where a point that moved `distance` back and forth over `room` is, and
/// how many times it has turned around.
fn bounce(distance: f64, room: f64) -> (f64, u64) {
    if room <= 0.0 {
        return (0.0, 0);
    }
    let (turns, at) = ((distance / room).floor(), distance.rem_euclid(room));
    (if (turns as u64).is_multiple_of(2) { at } else { room - at }, turns as u64)
}

/// Where something of this size that bounces is `time` seconds after it
/// started, and how many edges it has met.
fn bouncing(screen: Rect, size: Vec2, time: f64) -> (Rect, u64) {
    let s = f64::from(screen.height()) / 1080.0;
    let (x, turns_x) = bounce((200.0 + time * 170.0) * s, f64::from(screen.width() - size.x));
    let (y, turns_y) = bounce((330.0 + time * 130.0) * s, f64::from(screen.height() - size.y));
    (Rect::from_min_size(screen.min + vec2(x as f32, y as f32), size), turns_x + turns_y)
}

/// A picture without the clear margins many logos come with: it would turn
/// around before it meets the edge, and look small.
fn trimmed(picture: ColorImage) -> ColorImage {
    let [w, h] = picture.size;
    let seen = |x: usize, y: usize| picture.pixels[y * w + x].a() > 8;
    let Some(top) = (0..h).find(|y| (0..w).any(|x| seen(x, *y))) else { return picture };
    let bottom = (top..h).rev().find(|y| (0..w).any(|x| seen(x, *y))).unwrap_or(top);
    let left = (0..w).find(|x| (top..=bottom).any(|y| seen(*x, y))).unwrap_or(0);
    let right = (left..w).rev().find(|x| (top..=bottom).any(|y| seen(*x, y))).unwrap_or(left);
    if (left, top, right + 1, bottom + 1) == (0, 0, w, h) {
        return picture;
    }
    picture.region_by_pixels([left, top], [right + 1 - left, bottom + 1 - top])
}

/// A picture's size, as large to the eye as the logo (`side`): the same
/// area, unless it's very wide or tall.
fn fitted(picture: Vec2, side: f32) -> Vec2 {
    let ratio = if picture.x > 0.0 && picture.y > 0.0 { picture.x / picture.y } else { 1.0 };
    let size = vec2(side * ratio.sqrt(), side / ratio.sqrt());
    size * (side * 1.5 / size.max_elem()).min(1.0)
}

/// Your own pictures, bouncing like the logo: another one at every edge.
fn pictures(ui: &mut Ui, screen: Rect, own: &[TextureHandle], time: f64, fade: f32) {
    let side = screen.height() / 1080.0 * SIDE;
    // They share one box, so the way doesn't change with the picture.
    let room = own.iter().map(|t| fitted(t.size_vec2(), side)).fold(Vec2::ZERO, Vec2::max);
    let (rect, turns) = bouncing(screen, room, time);
    let picture = &own[(turns % own.len() as u64) as usize];
    let c = paint::faded(ui, screen, fade);
    egui::Image::from_texture(picture).paint_at(&c, Rect::from_center_size(rect.center(), fitted(picture.size_vec2(), side)));
}

/// The bouncing logo, `time` seconds after it started.
fn logo(ui: &mut Ui, screen: Rect, which: Logo, time: f64, fade: f32) {
    let (rect, turns) = bouncing(screen, Vec2::splat(screen.height() / 1080.0 * SIDE), time);
    // The white ones take a new color at every edge: the golden angle keeps
    // each one far from the last. The violet ones keep theirs.
    let tint = if matches!(which, Logo::CutoutWhite | Logo::OutlineWhite) {
        let hue = (0.75 + turns as f32 * 0.618_034).fract();
        Color32::from(egui::ecolor::Hsva::new(hue, 0.65, 1.0, 1.0))
    } else {
        Color32::WHITE
    };
    let c = paint::faded(ui, screen, fade);
    which.image().tint(tint).paint_at(&c, rect);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hand_that_started_it_does_not_end_it() {
        let mut s = Screensaver::default();
        assert!(!s.moved(10.1, 10.0, true));
        assert!(!s.moved(10.4, 10.0, false));
        assert!(!s.moved(10.5, 10.0, true));
        assert!(!s.moved(11.2, 10.0, false));
        assert!(s.moved(11.3, 10.0, true));
        // Never still: it ends after a while anyway.
        let mut s = Screensaver::default();
        assert!(!s.moved(12.9, 10.0, true));
        assert!(s.moved(13.1, 10.0, true));
    }

    #[test]
    fn draws_at_every_refresh_unless_nothing_waits_for_the_screen() {
        let mut pace = Pace::default();
        // A 60 Hz screen.
        assert!((0..100).all(|i| !pace.unpaced(f64::from(i) / 60.0)));
        let mut pace = Pace::default();
        // No vsync: pictures come as fast as they're drawn.
        let unpaced: Vec<bool> = (0..20).map(|i| pace.unpaced(f64::from(i) * 0.0004)).collect();
        assert!(unpaced[..MEASURED].iter().all(|u| !u) && unpaced[MEASURED..].iter().all(|u| *u));
    }

    #[test]
    fn the_logo_turns_around_at_the_edges() {
        assert_eq!(bounce(30.0, 100.0), (30.0, 0));
        assert_eq!(bounce(130.0, 100.0), (70.0, 1));
        assert_eq!(bounce(230.0, 100.0), (30.0, 2));
        // A window smaller than the logo.
        assert_eq!(bounce(30.0, 0.0), (0.0, 0));
        // It never jumps or leaves the screen, even after days.
        for i in 0..5_000 {
            let at = 1_000_000.0 + f64::from(i) * 2.7;
            let (a, b) = (bounce(at, 811.3).0, bounce(at + 2.7, 811.3).0);
            assert!((0.0..=811.3).contains(&a) && (a - b).abs() <= 2.7 + 1e-6, "{a} then {b}");
        }
    }

    #[test]
    fn your_pictures_are_as_large_as_the_logo() {
        assert_eq!(fitted(vec2(512.0, 512.0), 200.0), vec2(200.0, 200.0));
        let wide = fitted(vec2(400.0, 200.0), 200.0);
        assert!((wide.x / wide.y - 2.0).abs() < 1e-3 && (wide.x * wide.y - 40_000.0).abs() < 1.0, "{wide:?}");
        // A banner stays within bounds, in its own proportions.
        let banner = fitted(vec2(4000.0, 100.0), 200.0);
        assert!((banner.x - 300.0).abs() < 1e-3 && (banner.y - 7.5).abs() < 1e-3, "{banner:?}");
        assert_eq!(fitted(Vec2::ZERO, 200.0), vec2(200.0, 200.0));
    }

    #[test]
    fn clear_margins_are_cut_off() {
        let mut picture = ColorImage::filled([8, 6], Color32::TRANSPARENT);
        // Nothing to see: left alone.
        assert_eq!(trimmed(picture.clone()).size, [8, 6]);
        picture.pixels[2 * 8 + 3] = Color32::WHITE;
        picture.pixels[4 * 8 + 5] = Color32::RED;
        let cut = trimmed(picture);
        assert_eq!(cut.size, [3, 3]);
        assert_eq!((cut.pixels[0], cut.pixels[8]), (Color32::WHITE, Color32::RED));
        assert_eq!(trimmed(ColorImage::filled([4, 4], Color32::BLACK)).size, [4, 4]);
    }

    #[test]
    fn games_and_screenshots_take_turns() {
        let slide = |game| Slide { game, urls: Vec::new() };
        let order: Vec<AppId> = mixed(&[slide(1), slide(2), slide(3)], vec![slide(11)]).iter().map(|s| s.game).collect();
        assert_eq!(order, [1, 11, 2, 3]);
        assert!(mixed(&[], Vec::new()).is_empty());
    }

    #[test]
    fn spoilers_and_other_games_are_left_out() {
        let shot = |game, spoiler| Shot {
            game,
            name: String::new(),
            path: "a.jpg".into(),
            thumbnail: None,
            created: 0,
            width: 0,
            height: 0,
            bytes: 0,
            caption: String::new(),
            spoiler,
            visibility: Default::default(),
            published: None,
            handle: None,
        };
        assert_eq!(shot_slide(&shot(620, false)).map(|s| s.game), Some(620));
        assert_eq!(shot_slide(&shot(620, true)), None);
        // A non-Steam game's id doesn't fit an app id.
        assert_eq!(shot_slide(&shot(u64::MAX, false)), None);
    }
}
