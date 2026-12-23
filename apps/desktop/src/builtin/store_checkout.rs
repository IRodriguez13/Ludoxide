//! Following a purchase made on Steam's website (see `model::checkout`):
//! opening the page, and what the cart says until Steam settles it.

use super::Store;
use client::{Command, Event};
use egui::Ui;
use extensions::{Action, Ctx};
use i18n::t;
use model::checkout::{Checkout, Stage};
use ui::{Theme, icons, widgets as w};

const PAGE: &str = "https://store.steampowered.com/cart";

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

impl Store {
    pub(super) fn start_checkout(&mut self, ctx: &mut Ctx) {
        // The page of a purchase under way opens again; it's still that one.
        if !self.checkout.as_ref().is_some_and(|c| c.stage == Stage::Waiting && c.account == ctx.state.steam_id) {
            let cart = ctx.state.cart.as_deref().unwrap_or_default();
            self.checkout = Some(Checkout::new(ctx.state.steam_id, now(), cart, ctx.state.packages.as_deref()));
        }
        let opened = crate::links::open_http(PAGE);
        if let Some(c) = &mut self.checkout {
            c.opened(opened);
        }
        ctx.act(Action::Save);
    }

    pub(super) fn checkout_event(&mut self, event: &Event, ctx: &mut Ctx) {
        let (Event::Licenses { packages }, Some(c)) = (event, &mut self.checkout) else { return };
        if c.account != ctx.state.steam_id {
            return;
        }
        if c.licenses(packages) {
            ctx.toast(t!("Steam confirmed your purchase"));
            ctx.send(Command::LoadCart);
        }
        ctx.act(Action::Save);
    }

    /// Above the cart: where the last purchase stands and what to do about it.
    pub(super) fn checkout_status(&mut self, ui: &mut Ui, t: &Theme, ctx: &mut Ctx) {
        let in_front = ui.input(|i| i.focused);
        let back = in_front && !std::mem::replace(&mut self.in_front, in_front);
        let Some(c) = self.checkout.as_mut().filter(|c| c.account == ctx.state.steam_id) else { return };
        c.tick(now());
        let (icon, color, title, text) = match c.stage {
            Stage::Started | Stage::Waiting => {
                // Back from the browser: the cart may have changed there.
                if back {
                    ctx.send(Command::LoadCart);
                }
                (icons::CLOCK, t.accent, t!("Waiting for Steam to confirm your purchase"), t!("Pay on the page that opened in your browser. Your library updates by itself."))
            }
            Stage::Completed => (icons::CHECK, t.online, t!("Steam confirmed your purchase"), t!("It's in your library.")),
            Stage::Failed => (icons::WARNING, t.danger, t!("Couldn't open your browser"), t!("Nothing was bought.")),
            Stage::Unknown => (icons::WARNING, t.away, t!("Steam hasn't confirmed this purchase"), t!("It may or may not have gone through. Look at your purchase history before paying again.")),
            Stage::Cancelled => return,
        };
        let stage = c.stage;
        w::card(t).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(w::text(icon, 20.0, color));
                ui.vertical(|ui| {
                    ui.label(w::text_semibold(title, 15.0, t.text));
                    ui.add(egui::Label::new(w::body_m(t, text, t.text_dim)).wrap());
                });
            });
            ui.add_space(t.spacing.sm);
            ui.horizontal_wrapped(|ui| {
                let mut button = |label: &str, kind| w::button(ui, t, None, label, kind, w::Size::Sm).clicked();
                match stage {
                    Stage::Started | Stage::Waiting => {
                        if button(t!("Open the page again"), w::Kind::Secondary) {
                            self.start_checkout(ctx);
                        }
                        if button(t!("I didn't buy it"), w::Kind::Secondary) {
                            self.end_checkout(ctx);
                        }
                    }
                    Stage::Unknown => {
                        if button(t!("Purchase history"), w::Kind::Primary) {
                            ctx.navigate("settings", Some("history".into()));
                        }
                        if button(t!("Dismiss"), w::Kind::Secondary) {
                            self.end_checkout(ctx);
                        }
                    }
                    Stage::Failed => {
                        if button(t!("Try again"), w::Kind::Primary) {
                            self.start_checkout(ctx);
                        }
                    }
                    Stage::Completed => {
                        if button(t!("Dismiss"), w::Kind::Secondary) {
                            self.end_checkout(ctx);
                        }
                    }
                    Stage::Cancelled => {}
                }
            });
        });
        ui.add_space(t.spacing.md);
    }

    /// The player has seen it. One Steam hasn't settled is still followed.
    fn end_checkout(&mut self, ctx: &mut Ctx) {
        if let Some(c) = &mut self.checkout {
            c.cancel();
        }
        self.checkout.take_if(|c| c.stage == Stage::Completed);
        ctx.act(Action::Save);
    }
}
