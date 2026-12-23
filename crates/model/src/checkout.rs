//! A purchase paid on Steam's website, as far as it can be told from here.
//!
//! Steam decides whether a payment went through. This only follows it: a
//! purchase counts as done when Steam puts the license on the account, never
//! because time passed, the browser opened or the cart emptied.

use crate::SteamId;
use serde::{Deserialize, Serialize};

/// How long to expect an answer. After this nobody knows, until Steam says.
pub const PATIENCE: u64 = 30 * 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Stage {
    /// Steam's page is being opened.
    Started,
    /// The page is open: paying and approving happen there.
    Waiting,
    /// Steam added everything to the account.
    Completed,
    /// The player says they didn't buy it.
    Cancelled,
    /// The page couldn't be opened, so nothing was bought.
    Failed,
    /// It may or may not have gone through.
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Checkout {
    pub account: SteamId,
    /// Unix time.
    pub started: u64,
    pub stage: Stage,
    /// Packages in the cart that aren't on the account yet.
    pub missing: Vec<u32>,
    /// The ones Steam has added since.
    pub arrived: Vec<u32>,
    /// Something in the cart leaves no license to look for (gifts, bundles).
    pub untraceable: bool,
}

impl Checkout {
    /// `licenses`: the packages on the account, if Steam has said.
    pub fn new(account: SteamId, now: u64, cart: &[crate::CartLine], licenses: Option<&[u32]>) -> Checkout {
        let mut missing: Vec<u32> = Vec::new();
        let mut untraceable = false;
        for l in cart {
            let gift = l.is_gift || l.gift_to.is_some();
            // Without the list from before, a license proves nothing.
            let new = licenses.is_some_and(|have| !have.contains(&l.package_id));
            if gift || l.bundle_id != 0 || l.package_id == 0 || !new {
                untraceable = true;
            } else if !missing.contains(&l.package_id) {
                missing.push(l.package_id);
            }
        }
        Checkout { account, started: now, stage: Stage::Started, missing, arrived: Vec::new(), untraceable }
    }

    pub fn opened(&mut self, ok: bool) {
        if self.stage == Stage::Started {
            self.stage = if ok { Stage::Waiting } else { Stage::Failed };
        }
    }

    /// The app started again with this one unfinished.
    pub fn resumed(&mut self) {
        if self.stage == Stage::Started {
            self.stage = Stage::Unknown;
        }
    }

    pub fn tick(&mut self, now: u64) {
        if self.stage == Stage::Waiting && now.saturating_sub(self.started) >= PATIENCE {
            self.stage = Stage::Unknown;
        }
    }

    pub fn cancel(&mut self) {
        if matches!(self.stage, Stage::Waiting | Stage::Unknown) {
            self.stage = Stage::Cancelled;
        }
    }

    /// Steam's list of what's on the account. It outweighs everything else,
    /// even a purchase thought cancelled. True when this completes it.
    pub fn licenses(&mut self, have: &[u32]) -> bool {
        let (arrived, missing) = std::mem::take(&mut self.missing).into_iter().partition(|p| have.contains(p));
        self.missing = missing;
        self.arrived.extend::<Vec<u32>>(arrived);
        let done = self.missing.is_empty() && !self.arrived.is_empty() && !self.untraceable;
        let news = done && self.stage != Stage::Completed;
        if done {
            self.stage = Stage::Completed;
        }
        news
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CartLine;

    const T: u64 = 1_000_000;

    fn game(package_id: u32) -> CartLine {
        CartLine { package_id, ..Default::default() }
    }

    fn open(cart: &[CartLine]) -> Checkout {
        let mut c = Checkout::new(1, T, cart, Some(&[7]));
        c.opened(true);
        c
    }

    #[test]
    fn only_steams_license_completes_it() {
        let mut c = open(&[game(10), game(11)]);
        assert!(!c.licenses(&[7]));
        assert!(!c.licenses(&[7, 10]));
        assert_eq!((c.stage, c.arrived.as_slice()), (Stage::Waiting, &[10][..]));
        assert!(c.licenses(&[7, 10, 11]));
        assert_eq!(c.stage, Stage::Completed);
        // The same list again isn't news.
        assert!(!c.licenses(&[7, 10, 11]));
    }

    #[test]
    fn silence_is_unknown_not_failed_and_can_still_be_resolved() {
        let mut c = open(&[game(10)]);
        c.tick(T + PATIENCE - 1);
        assert_eq!(c.stage, Stage::Waiting);
        c.tick(T + PATIENCE);
        assert_eq!(c.stage, Stage::Unknown);
        assert!(c.licenses(&[10]));
        assert_eq!(c.stage, Stage::Completed);
    }

    #[test]
    fn closing_the_app_loses_nothing() {
        let saved = serde_json::to_string(&open(&[game(10)])).unwrap();
        let mut c: Checkout = serde_json::from_str(&saved).unwrap();
        c.resumed();
        assert_eq!(c.stage, Stage::Waiting);
        assert!(c.licenses(&[10]));
        // Closed before knowing whether the page opened.
        let mut c = Checkout::new(1, T, &[game(10)], Some(&[]));
        c.resumed();
        assert_eq!(c.stage, Stage::Unknown);
    }

    #[test]
    fn a_browser_that_never_opened_bought_nothing() {
        let mut c = Checkout::new(1, T, &[game(10)], Some(&[]));
        c.opened(false);
        c.tick(T + PATIENCE);
        assert_eq!(c.stage, Stage::Failed);
    }

    #[test]
    fn steam_outweighs_a_cancelled_one() {
        let mut c = open(&[game(10)]);
        c.cancel();
        c.tick(T + PATIENCE);
        assert_eq!(c.stage, Stage::Cancelled);
        assert!(c.licenses(&[10]));
    }

    #[test]
    fn what_cant_be_checked_is_never_called_done() {
        let gift = CartLine { package_id: 10, is_gift: true, ..Default::default() };
        let bundle = CartLine { bundle_id: 5, ..Default::default() };
        for cart in [vec![gift.clone()], vec![bundle], vec![game(11), gift], vec![game(7)]] {
            let mut c = open(&cart);
            assert!(!c.licenses(&[7, 10, 11]), "{cart:?}");
            c.tick(T + PATIENCE);
            assert_eq!(c.stage, Stage::Unknown, "{cart:?}");
        }
        // Nor when Steam hadn't said what was there before.
        let mut c = Checkout::new(1, T, &[game(10)], None);
        c.opened(true);
        assert!(!c.licenses(&[10]));
    }
}
