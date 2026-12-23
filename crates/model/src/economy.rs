//! Gems, booster packs and pending gifts.

use crate::{AppId, SteamId};

/// A Sack of Gems holds this many gems.
pub const GEMS_PER_SACK: u64 = 1000;

/// What you can do with a Steam item, from the actions Steam attaches to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemAction {
    /// Turn it into gems. `game` is the game the item belongs to.
    Grind { game: AppId },
    OpenBooster { game: AppId },
    PackGems { game: AppId },
    UnpackSack { game: AppId },
}

/// Read Steam's item action links (`javascript:OpenBooster( 440, '1' )`).
pub fn item_actions(links: &[(String, String)]) -> Vec<ItemAction> {
    fn args<'a>(link: &'a str, name: &str) -> Option<Vec<&'a str>> {
        let start = link.find(name)? + name.len();
        let rest = link[start..].trim_start().strip_prefix('(')?;
        let inner = &rest[..rest.find(')')?];
        Some(inner.split(',').map(|a| a.trim().trim_matches(['\'', '"'])).collect())
    }
    let game = |a: &[&str], i: usize| a.get(i).and_then(|x| x.parse::<AppId>().ok()).filter(|g| *g != 0);
    let sizes = |a: &[&str]| (a.get(2).and_then(|x| x.parse::<u64>().ok()), a.get(3).and_then(|x| x.parse::<u64>().ok()));
    links
        .iter()
        .filter_map(|(_, link)| {
            if let Some(a) = args(link, "GetGooValue") {
                return Some(ItemAction::Grind { game: game(&a, 2)? });
            }
            if let Some(a) = args(link, "OpenBooster") {
                return Some(ItemAction::OpenBooster { game: game(&a, 0)? });
            }
            if let Some(a) = args(link, "UnpackGameGooFromBarrel") {
                return (sizes(&a) == (Some(GEMS_PER_SACK), Some(1))).then_some(ItemAction::UnpackSack { game: game(&a, 0)? });
            }
            if let Some(a) = args(link, "PackGameGooIntoBarrel") {
                return (sizes(&a) == (Some(1), Some(GEMS_PER_SACK))).then_some(ItemAction::PackGems { game: game(&a, 0)? });
            }
            None
        })
        .collect()
}

/// A game you could make a booster pack for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BoosterGame {
    pub app_id: AppId,
    pub name: String,
    pub series: u32,
    /// Cost in gems.
    pub gems: u64,
    pub available: bool,
    /// When it can next be made, as Steam words it.
    pub available_at: Option<String>,
}

/// Steam's booster pack creator: the packs and your gems.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BoosterCatalog {
    pub games: Vec<BoosterGame>,
    pub gems: u64,
    pub tradable_gems: u64,
    pub untradable_gems: u64,
}

/// Whether a pack can be made here, and how.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoosterChoice {
    /// Make it, with this value for Steam's `tradability_preference`.
    Make { preference: u8 },
    /// Already made one for this game recently.
    Unavailable,
    NotEnoughGems,
    /// You'd have to spend gems that can't be traded, which Steam asks about
    /// on its own page.
    UseSteam,
}

impl BoosterCatalog {
    pub fn choice(&self, game: &BoosterGame) -> BoosterChoice {
        if !game.available {
            BoosterChoice::Unavailable
        } else if self.gems < game.gems {
            BoosterChoice::NotEnoughGems
        } else if self.untradable_gems == 0 {
            // Steam's default when it has nothing to ask.
            BoosterChoice::Make { preference: 2 }
        } else if self.tradable_gems >= game.gems {
            // Steam's "tradable pack": only tradable gems are spent.
            BoosterChoice::Make { preference: 1 }
        } else {
            BoosterChoice::UseSteam
        }
    }
}

/// A card that came out of a booster pack.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BoosterCard {
    pub name: String,
    pub image: String,
    pub series: u32,
    pub foil: bool,
}

/// A gift someone sent you that's waiting for your answer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PendingGift {
    pub id: u64,
    /// The game or item. Empty when Steam's page didn't say.
    pub name: String,
    pub sender: SteamId,
    pub sender_name: String,
    pub message: String,
    pub image: String,
    pub can_add_to_library: bool,
    pub can_keep_in_inventory: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_steams_item_actions() {
        let links: Vec<(String, String)> = [
            "https://steamcommunity.com/my/gamecards/730/",
            "javascript:GetGooValue( '%contextid%', '123', 730, 6, 0 )",
            "javascript:OpenBooster( 465540, '123' )",
            "javascript:UnpackGameGooFromBarrel( 753, '123', 1000, 1, this )",
            "javascript:PackGameGooIntoBarrel( 753, '123', 1, 1000, this )",
            "javascript:PackGameGooIntoBarrel( 753, '123', 1, 7, this )",
        ]
        .iter()
        .map(|l| (String::new(), l.to_string()))
        .collect();
        assert_eq!(
            item_actions(&links),
            vec![ItemAction::Grind { game: 730 }, ItemAction::OpenBooster { game: 465540 }, ItemAction::UnpackSack { game: 753 }, ItemAction::PackGems { game: 753 }]
        );
    }

    #[test]
    fn booster_choice_never_spends_untradable_gems_silently() {
        let game = BoosterGame { gems: 400, available: true, ..Default::default() };
        let cat = |gems, tradable, untradable| BoosterCatalog { games: vec![], gems, tradable_gems: tradable, untradable_gems: untradable };
        assert_eq!(cat(500, 500, 0).choice(&game), BoosterChoice::Make { preference: 2 });
        assert_eq!(cat(900, 500, 400).choice(&game), BoosterChoice::Make { preference: 1 });
        assert_eq!(cat(500, 100, 400).choice(&game), BoosterChoice::UseSteam);
        assert_eq!(cat(300, 300, 0).choice(&game), BoosterChoice::NotEnoughGems);
        let used = BoosterGame { available: false, ..game };
        assert_eq!(cat(900, 900, 0).choice(&used), BoosterChoice::Unavailable);
    }
}
