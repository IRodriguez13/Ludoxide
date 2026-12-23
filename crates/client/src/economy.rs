//! Gems, booster packs, and answering pending gifts.
//!
//! Every request here matches what Steam's own web pages send. Anything that
//! spends gems or destroys an item runs only from a [`Request`] the app sends
//! after you've confirmed the exact amounts, and nothing retries on its own.
//! Spending money isn't here: that happens on Steam's website.

use crate::Event;
use crate::market::{Web, num, str_of};
use model::economy::*;
use model::{AppId, SteamId};
use serde_json::Value;
use std::collections::HashMap;

const COMMUNITY: &str = "https://steamcommunity.com";

pub use crate::market::NO_ANSWER as UNKNOWN_RESULT;

#[derive(Clone)]
pub enum Request {
    /// The country Steam sells to you in.
    LoadCountry,
    /// How many gems an item is worth. `game` comes from the item's action.
    LoadGemValue { game: AppId, context_id: u64, asset_id: u64 },
    /// Destroy an item for gems. `expected` is the amount you were shown.
    Grind { game: AppId, context_id: u64, asset_id: u64, expected: u64 },
    /// Gems to sacks (1 -> 1000) or sacks to gems (1000 -> 1).
    ExchangeGems { game: AppId, asset_id: u64, from_size: u64, to_size: u64, amount_in: u64 },
    LoadBoosters,
    MakeBooster { app_id: AppId, series: u32, preference: u8 },
    OpenBooster { game: AppId, asset_id: u64 },
    LoadGifts,
    /// `to_library`: add it to your library now; otherwise keep it in your inventory.
    AcceptGift { id: u64, to_library: bool },
    DeclineGift { id: u64, sender: SteamId, note: String },
}

// Only the name: a gift's note is private.
impl std::fmt::Debug for Request {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Request::LoadCountry => "LoadCountry",
            Request::LoadGemValue { .. } => "LoadGemValue",
            Request::Grind { .. } => "Grind",
            Request::ExchangeGems { .. } => "ExchangeGems",
            Request::LoadBoosters => "LoadBoosters",
            Request::MakeBooster { .. } => "MakeBooster",
            Request::OpenBooster { .. } => "OpenBooster",
            Request::LoadGifts => "LoadGifts",
            Request::AcceptGift { .. } => "AcceptGift",
            Request::DeclineGift { .. } => "DeclineGift",
        })
    }
}

#[derive(Debug, Clone)]
pub enum Reply {
    Country(Result<String, String>),
    GemValue { asset_id: u64, result: Result<u64, String> },
    Ground { asset_id: u64, result: Result<u64, String> },
    Exchanged { from_size: u64, amount_in: u64, amount_out: u64, result: Result<(), String> },
    Boosters(Result<BoosterCatalog, String>),
    BoosterMade { app_id: AppId, result: Result<(u64, u64, u64), String> },
    BoosterOpened { asset_id: u64, result: Result<Vec<BoosterCard>, String> },
    Gifts(Result<Vec<PendingGift>, String>),
    GiftAnswered { id: u64, accepted: bool, to_library: bool, result: Result<(), String> },
}

/// What's been loaded for these features.
#[derive(Debug, Clone, Default)]
pub struct Book {
    pub country: Option<Result<String, String>>,
    pub gem_values: HashMap<u64, Result<u64, String>>,
    pub boosters: Option<Result<BoosterCatalog, String>>,
    pub gifts: Option<Result<Vec<PendingGift>, String>>,
}

impl Book {
    pub fn apply(&mut self, r: &Reply) {
        match r {
            Reply::Country(c) => self.country = Some(c.clone()),
            Reply::GemValue { asset_id, result } => {
                self.gem_values.insert(*asset_id, result.clone());
            }
            Reply::Ground { asset_id, result: Ok(_) } => {
                self.gem_values.remove(asset_id);
            }
            Reply::Boosters(b) => self.boosters = Some(b.clone()),
            Reply::BoosterMade { app_id, result: Ok((gems, tradable, untradable)) } => {
                if let Some(Ok(c)) = &mut self.boosters {
                    (c.gems, c.tradable_gems, c.untradable_gems) = (*gems, *tradable, *untradable);
                    if let Some(g) = c.games.iter_mut().find(|g| g.app_id == *app_id) {
                        g.available = false;
                    }
                }
            }
            Reply::Gifts(g) => self.gifts = Some(g.clone()),
            Reply::GiftAnswered { id, result: Ok(()), .. } => {
                if let Some(Ok(g)) = &mut self.gifts {
                    g.retain(|x| x.id != *id);
                }
            }
            _ => {}
        }
    }
}

/// Run one request with the signed-in web session.
pub async fn run(web: Result<std::sync::Arc<Web>, String>, request: Request, sink: crate::Sink) {
    let send = |r: Reply| sink(Event::Economy(r));
    let web = match web {
        Ok(w) => w,
        Err(e) => return send(failed(&request, e)),
    };
    let w = &*web;
    let reply = match request {
        Request::LoadCountry => Reply::Country(country(w).await),
        Request::LoadGemValue { game, context_id, asset_id } => Reply::GemValue { asset_id, result: gem_value(w, game, context_id, asset_id).await },
        Request::Grind { game, context_id, asset_id, expected } => Reply::Ground { asset_id, result: grind(w, game, context_id, asset_id, expected).await },
        Request::ExchangeGems { game, asset_id, from_size, to_size, amount_in } => {
            let amount_out = exchange_out(amount_in, from_size, to_size).unwrap_or(0);
            Reply::Exchanged { from_size, amount_in, amount_out, result: exchange(w, game, asset_id, from_size, to_size, amount_in).await }
        }
        Request::LoadBoosters => Reply::Boosters(boosters(w).await),
        Request::MakeBooster { app_id, series, preference } => Reply::BoosterMade { app_id, result: make_booster(w, app_id, series, preference).await },
        Request::OpenBooster { game, asset_id } => Reply::BoosterOpened { asset_id, result: open_booster(w, game, asset_id).await },
        Request::LoadGifts => Reply::Gifts(gifts(w).await),
        Request::AcceptGift { id, to_library } => Reply::GiftAnswered { id, accepted: true, to_library, result: accept_gift(w, id, to_library).await },
        Request::DeclineGift { id, sender, note } => Reply::GiftAnswered { id, accepted: false, to_library: false, result: decline_gift(w, id, sender, &note).await },
    };
    send(reply);
}

/// The reply for a request that couldn't start (no web session).
fn failed(request: &Request, e: String) -> Reply {
    match request {
        Request::LoadCountry => Reply::Country(Err(e)),
        Request::LoadGemValue { asset_id, .. } => Reply::GemValue { asset_id: *asset_id, result: Err(e) },
        Request::Grind { asset_id, .. } => Reply::Ground { asset_id: *asset_id, result: Err(e) },
        Request::ExchangeGems { from_size, to_size, amount_in, .. } => Reply::Exchanged { from_size: *from_size, amount_in: *amount_in, amount_out: exchange_out(*amount_in, *from_size, *to_size).unwrap_or(0), result: Err(e) },
        Request::LoadBoosters => Reply::Boosters(Err(e)),
        Request::MakeBooster { app_id, .. } => Reply::BoosterMade { app_id: *app_id, result: Err(e) },
        Request::OpenBooster { asset_id, .. } => Reply::BoosterOpened { asset_id: *asset_id, result: Err(e) },
        Request::LoadGifts => Reply::Gifts(Err(e)),
        Request::AcceptGift { id, to_library } => Reply::GiftAnswered { id: *id, accepted: true, to_library: *to_library, result: Err(e) },
        Request::DeclineGift { id, .. } => Reply::GiftAnswered { id: *id, accepted: false, to_library: false, result: Err(e) },
    }
}

type Form = Vec<(&'static str, String)>;

/// POST a form. Gives whether the status was OK, and the JSON answer (Steam
/// puts error details in the body of failed requests too).
async fn post(web: &Web, url: &str, referer: &str, form: &Form) -> Result<(bool, Value), String> {
    let r = web.write(web.http.post(url).header("Referer", referer).form(form)).await?;
    let ok = r.status().is_success();
    let text = r.text().await.map_err(|_| UNKNOWN_RESULT.to_string())?;
    Ok((ok, serde_json::from_str(&text).unwrap_or(Value::Null)))
}

fn message(v: &Value) -> Option<String> {
    ["message", "error", "strError"].iter().map(|k| str_of(v, k)).find(|m| !m.trim().is_empty()).map(|m| crate::hub::decode(&crate::hub::strip_tags(&m)).trim().to_string())
}

fn profile(web: &Web) -> String {
    format!("{COMMUNITY}/profiles/{}", web.me)
}

/// Steam sends this with your wallet and billing address; only the country
/// is read.
async fn country(web: &Web) -> Result<String, String> {
    let v = crate::market::user_billing_info(web).await?;
    Some(str_of(&v, "country_code")).filter(|c| !c.is_empty()).ok_or_else(|| "Steam didn't say your country".into())
}

// ---- Gems ----

async fn gem_value(web: &Web, game: AppId, context: u64, asset: u64) -> Result<u64, String> {
    let r = web
        .http
        .get(format!("{}/ajaxgetgoovalue/", profile(web)))
        .query(&[("sessionid", web.session_id.clone()), ("appid", game.to_string()), ("assetid", asset.to_string()), ("contextid", context.to_string())])
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let v: Value = r.json().await.unwrap_or(Value::Null);
    v.get("goo_value").and_then(num).filter(|n| *n > 0).ok_or_else(|| message(&v).unwrap_or_else(|| "Steam didn't say what this item is worth in gems.".into()))
}

pub fn grind_form(session: &str, game: AppId, context: u64, asset: u64, expected: u64) -> Form {
    vec![("sessionid", session.into()), ("appid", game.to_string()), ("assetid", asset.to_string()), ("contextid", context.to_string()), ("goo_value_expected", expected.to_string())]
}

async fn grind(web: &Web, game: AppId, context: u64, asset: u64, expected: u64) -> Result<u64, String> {
    let referer = format!("{}/inventory/", profile(web));
    let (ok, v) = post(web, &format!("{}/ajaxgrindintogoo/", profile(web)), &referer, &grind_form(&web.session_id, game, context, asset, expected)).await?;
    parse_grind(ok, &v, expected)
}

pub fn parse_grind(ok: bool, v: &Value, expected: u64) -> Result<u64, String> {
    if !v.is_object() {
        return Err(UNKNOWN_RESULT.into());
    }
    let success = v.get("success").and_then(num);
    if !ok || success.is_some_and(|s| s != 1) {
        return Err(message(v).unwrap_or_else(|| "Steam didn't turn this item into gems.".into()));
    }
    // Steam's key has had a stray space in it.
    Ok(["goo_value_received", "goo_value_received "].iter().find_map(|k| v.get(*k).and_then(num)).unwrap_or(expected))
}

/// How much comes out of an exchange, if the amount divides evenly.
pub fn exchange_out(amount_in: u64, from_size: u64, to_size: u64) -> Option<u64> {
    if amount_in == 0 || from_size == 0 || to_size == 0 {
        return None;
    }
    let value = amount_in.checked_mul(from_size)?;
    value.is_multiple_of(to_size).then_some(value / to_size)
}

pub fn exchange_form(session: &str, game: AppId, asset: u64, from_size: u64, to_size: u64, amount_in: u64) -> Option<Form> {
    let out = exchange_out(amount_in, from_size, to_size)?;
    Some(vec![
        ("sessionid", session.into()),
        ("appid", game.to_string()),
        ("assetid", asset.to_string()),
        ("goo_denomination_in", from_size.to_string()),
        ("goo_amount_in", amount_in.to_string()),
        ("goo_denomination_out", to_size.to_string()),
        ("goo_amount_out_expected", out.to_string()),
    ])
}

async fn exchange(web: &Web, game: AppId, asset: u64, from_size: u64, to_size: u64, amount_in: u64) -> Result<(), String> {
    let form = exchange_form(&web.session_id, game, asset, from_size, to_size, amount_in).ok_or("That amount doesn't divide into whole sacks.")?;
    let referer = format!("{}/inventory/", profile(web));
    let (ok, v) = post(web, &format!("{}/ajaxexchangegoo/", profile(web)), &referer, &form).await?;
    if !v.is_object() {
        return Err(UNKNOWN_RESULT.into());
    }
    match v.get("success").and_then(num) {
        Some(1) if ok => Ok(()),
        Some(78) => Err("You don't have enough gems for that.".into()),
        _ => Err(message(&v).unwrap_or_else(|| "Steam didn't exchange your gems.".into())),
    }
}

// ---- Booster packs ----

async fn boosters(web: &Web) -> Result<BoosterCatalog, String> {
    let body = crate::market::page(web, &format!("{COMMUNITY}/tradingcards/boostercreator/")).await?;
    parse_boosters(&body).ok_or_else(|| "Couldn't read Steam's booster pack page.".into())
}

/// The arguments of `CBoosterCreatorPage.Init( [...], gems, tradable, untradable, ...)`.
pub fn parse_boosters(body: &str) -> Option<BoosterCatalog> {
    let at = body.find("CBoosterCreatorPage.Init(")? + "CBoosterCreatorPage.Init(".len();
    let mut rest = body[at..].trim_start();
    let mut stream = serde_json::Deserializer::from_str(rest).into_iter::<Value>();
    let list = stream.next()?.ok()?;
    rest = rest[stream.byte_offset()..].trim_start();
    let mut amounts = [0u64; 3];
    for slot in amounts.iter_mut() {
        rest = rest.strip_prefix(',')?.trim_start();
        let mut s = serde_json::Deserializer::from_str(rest).into_iter::<Value>();
        let v = s.next()?.ok()?;
        rest = rest[s.byte_offset()..].trim_start();
        *slot = v.as_f64().or_else(|| v.as_str()?.replace(',', "").parse().ok())?.max(0.0) as u64;
    }
    let mut games: Vec<BoosterGame> = list
        .as_array()?
        .iter()
        .filter_map(|g| {
            let unavailable = g.get("unavailable").is_some_and(|b| b.as_bool().unwrap_or(false) || b.as_u64() == Some(1));
            Some(BoosterGame {
                app_id: g.get("appid").and_then(num)? as AppId,
                name: crate::hub::decode(&str_of(g, "name")),
                series: g.get("series").and_then(num).unwrap_or(1) as u32,
                gems: g.get("price").and_then(num)?,
                available: !unavailable,
                available_at: Some(str_of(g, "available_at_time")).filter(|s| !s.is_empty()),
            })
        })
        .collect();
    games.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    Some(BoosterCatalog { games, gems: amounts[0], tradable_gems: amounts[1], untradable_gems: amounts[2] })
}

pub fn make_booster_form(session: &str, app: AppId, series: u32, preference: u8) -> Form {
    vec![("sessionid", session.into()), ("appid", app.to_string()), ("series", series.to_string()), ("tradability_preference", preference.to_string())]
}

async fn make_booster(web: &Web, app: AppId, series: u32, preference: u8) -> Result<(u64, u64, u64), String> {
    let (ok, v) = post(web, &format!("{COMMUNITY}/tradingcards/ajaxcreatebooster/"), &format!("{COMMUNITY}/tradingcards/boostercreator/"), &make_booster_form(&web.session_id, app, series, preference)).await?;
    parse_made_booster(ok, &v)
}

/// Your gems after making a pack: (all, tradable, untradable).
pub fn parse_made_booster(ok: bool, v: &Value) -> Result<(u64, u64, u64), String> {
    if !v.is_object() {
        return Err(UNKNOWN_RESULT.into());
    }
    if !ok || v.get("purchase_result").is_none() {
        return Err(message(v).unwrap_or_else(|| "Steam couldn't make this booster pack right now.".into()));
    }
    let n = |k: &str| v.get(k).and_then(num).unwrap_or(0);
    Ok((n("goo_amount"), n("tradable_goo_amount"), n("untradable_goo_amount")))
}

pub fn open_booster_form(session: &str, game: AppId, asset: u64) -> Form {
    vec![("appid", game.to_string()), ("communityitemid", asset.to_string()), ("sessionid", session.into())]
}

async fn open_booster(web: &Web, game: AppId, asset: u64) -> Result<Vec<BoosterCard>, String> {
    let referer = format!("{}/inventory/", profile(web));
    let (_, v) = post(web, &format!("{}/ajaxunpackbooster/", profile(web)), &referer, &open_booster_form(&web.session_id, game, asset)).await?;
    parse_opened_booster(&v)
}

pub fn parse_opened_booster(v: &Value) -> Result<Vec<BoosterCard>, String> {
    if !v.is_object() {
        return Err(UNKNOWN_RESULT.into());
    }
    let items = v.get("rgItems").and_then(|i| i.as_array()).filter(|i| !i.is_empty()).ok_or_else(|| message(v).unwrap_or_else(|| "Steam couldn't open this booster pack. It may already be open.".into()))?;
    Ok(items
        .iter()
        .map(|c| BoosterCard {
            name: str_of(c, "name"),
            image: str_of(c, "image"),
            series: c.get("series").and_then(num).unwrap_or(1) as u32,
            foil: c.get("foil").is_some_and(|f| f.as_bool().unwrap_or(false) || f.as_u64() == Some(1)),
        })
        .collect())
}

// ---- Pending gifts ----

async fn gifts(web: &Web) -> Result<Vec<PendingGift>, String> {
    let body = crate::market::page(web, &format!("{}/inventory/", profile(web))).await?;
    Ok(parse_gifts(&body))
}

/// Pending gifts on your inventory page. Steam's scripts name each gift's
/// block `pending_gift_<id>` and its buttons `DoAcceptGift` and
/// `ShowDeclineGiftOptions`, so those are what's relied on here.
pub fn parse_gifts(html: &str) -> Vec<PendingGift> {
    fn call_args<'a>(s: &'a str, name: &str) -> Vec<Vec<&'a str>> {
        s.match_indices(name)
            .filter_map(|(i, _)| {
                let rest = s[i + name.len()..].trim_start().strip_prefix('(')?;
                let inner = &rest[..rest.find(')')?];
                Some(inner.split(',').map(|a| a.trim().trim_matches(['\'', '"'])).collect())
            })
            .collect()
    }
    /// The text of the first element whose class contains one of `classes`.
    fn text_of(block: &str, classes: &[&str]) -> String {
        for class in classes {
            let Some(at) = block.find(class) else { continue };
            let Some(open) = block[at..].find('>') else { continue };
            let start = at + open + 1;
            let end = block[start..].find("</").map_or(block.len(), |e| start + e);
            let text = crate::hub::decode(&crate::hub::strip_tags(&block[start..end])).split_whitespace().collect::<Vec<_>>().join(" ");
            if !text.is_empty() {
                return text;
            }
        }
        String::new()
    }
    /// The first heading's text (the gift's name when no class says so).
    fn first_heading(block: &str) -> String {
        for tag in ["<h1", "<h2", "<h3"] {
            let Some(at) = block.find(tag) else { continue };
            let Some(open) = block[at..].find('>') else { continue };
            let start = at + open + 1;
            let Some(end) = block[start..].find("</h") else { continue };
            let text = crate::hub::decode(&crate::hub::strip_tags(&block[start..start + end])).split_whitespace().collect::<Vec<_>>().join(" ");
            if !text.is_empty() {
                return text;
            }
        }
        String::new()
    }
    /// A profile link's SteamID and text (who sent it, when the decline
    /// button doesn't say).
    fn profile_link(block: &str) -> Option<(SteamId, String)> {
        let at = block.find("/profiles/")?;
        let digits: String = block[at + 10..].chars().take_while(char::is_ascii_digit).collect();
        let id = digits.parse().ok().filter(|id| *id > 76561197960265728)?;
        let start = at + block[at..].find('>')? + 1;
        let end = start + block[start..].find("</a")?;
        Some((id, crate::hub::decode(&crate::hub::strip_tags(&block[start..end])).trim().to_string()))
    }
    // A gift is spread over several elements whose ids start with
    // `pending_gift_<id>` (the gift, its parts, its dialogs): read them
    // together. Keeping only the first (an empty wrapper) lost the name,
    // the sender and the buttons.
    let mut blocks: Vec<(String, String)> = Vec::new();
    for part in html.split("id=\"pending_gift_").skip(1) {
        let digits: String = part.chars().take_while(char::is_ascii_digit).collect();
        if digits.parse::<u64>().is_err() {
            continue;
        }
        let text = part.replace("&#39;", "'").replace("&quot;", "\"");
        match blocks.iter_mut().find(|(d, _)| *d == digits) {
            Some((_, all)) => all.push_str(&text),
            None => blocks.push((digits, text)),
        }
    }
    let mut out: Vec<PendingGift> = Vec::new();
    for (digits, block) in &blocks {
        let Ok(id) = digits.parse::<u64>() else { continue };
        let of_this = |args: &Vec<&str>| args.first().is_some_and(|a| *a == digits.as_str());
        let link = profile_link(block);
        let sender = call_args(block, "ShowDeclineGiftOptions").iter().find(|a| of_this(a)).and_then(|a| a.get(1)?.parse().ok()).or(link.as_ref().map(|l| l.0)).unwrap_or(0);
        let accepts = call_args(block, "DoAcceptGift");
        let accept = |wanted: [&str; 2]| accepts.iter().any(|a| of_this(a) && a.get(1).is_some_and(|x| wanted.contains(x)));
        // "Accept gift" opening Steam's choice (add to library, or keep in
        // the inventory) means both are offered.
        let offered = !accepts.iter().any(of_this) && call_args(block, "ShowAcceptGiftOptions").iter().any(of_this);
        let image = block.find("<img").and_then(|i| {
            let tag = &block[i..];
            let s = tag.find("src=\"")? + 5;
            Some(tag[s..s + tag[s..].find('"')?].to_string())
        });
        let name = text_of(block, &["gift_name", "pending_gift_title", "gift_title", "giftname", "pending_gift_name"]);
        let sender_name = text_of(block, &["gift_sender", "persona", "sender_name"]);
        out.push(PendingGift {
            id,
            name: if name.is_empty() { first_heading(block) } else { name },
            sender,
            sender_name: if sender_name.is_empty() { link.map(|l| l.1).unwrap_or_default() } else { sender_name },
            message: text_of(block, &["gift_message", "gift_note", "giftmessage"]),
            image: image.filter(|s| s.starts_with("https://")).unwrap_or_default(),
            can_add_to_library: offered || accept(["true", "1"]),
            can_keep_in_inventory: offered || accept(["false", "0"]),
        });
    }
    out
}

pub fn accept_gift_form(session: &str) -> Form {
    vec![("sessionid", session.to_string())]
}

pub fn decline_gift_form(session: &str, sender: SteamId, note: &str) -> Form {
    vec![("sessionid", session.to_string()), ("steamid_sender", sender.to_string()), ("note", note.to_string())]
}

fn gift_answer(ok: bool, v: &Value, fallback: &str) -> Result<(), String> {
    if !v.is_object() {
        return Err(UNKNOWN_RESULT.into());
    }
    if ok && v.get("success").and_then(num) == Some(1) { Ok(()) } else { Err(message(v).unwrap_or_else(|| fallback.to_string())) }
}

async fn accept_gift(web: &Web, id: u64, to_library: bool) -> Result<(), String> {
    let action = if to_library { "acceptunpack" } else { "accept" };
    let (ok, v) = post(web, &format!("{COMMUNITY}/gifts/{id}/{action}"), &format!("{}/inventory/", profile(web)), &accept_gift_form(&web.session_id)).await?;
    gift_answer(ok, &v, "Steam couldn't accept this gift. It may already have been redeemed.")
}

async fn decline_gift(web: &Web, id: u64, sender: SteamId, note: &str) -> Result<(), String> {
    let (ok, v) = post(web, &format!("{COMMUNITY}/gifts/{id}/decline"), &format!("{}/inventory/", profile(web)), &decline_gift_form(&web.session_id, sender, note)).await?;
    gift_answer(ok, &v, "Steam couldn't decline this gift. It may already have been answered.")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn get<'a>(f: &'a Form, k: &str) -> &'a str {
        f.iter().find(|(n, _)| *n == k).map(|(_, v)| v.as_str()).unwrap_or_else(|| panic!("no {k}"))
    }

    #[test]
    fn a_page_instead_of_an_answer_is_never_a_success() {
        let page = Value::Null;
        assert_eq!(parse_grind(true, &page, 40), Err(UNKNOWN_RESULT.into()));
        assert_eq!(parse_made_booster(true, &page), Err(UNKNOWN_RESULT.into()));
        assert_eq!(parse_opened_booster(&page), Err(UNKNOWN_RESULT.into()));
        assert_eq!(gift_answer(true, &page, "x"), Err(UNKNOWN_RESULT.into()));
    }

    #[test]
    fn builds_gem_forms() {
        let f = grind_form("s", 730, 6, 123, 40);
        for (k, v) in [("appid", "730"), ("contextid", "6"), ("assetid", "123"), ("goo_value_expected", "40")] {
            assert_eq!(get(&f, k), v);
        }
        let pack = exchange_form("s", 753, 9, 1, 1000, 3000).unwrap();
        for (k, v) in [("goo_denomination_in", "1"), ("goo_amount_in", "3000"), ("goo_denomination_out", "1000"), ("goo_amount_out_expected", "3")] {
            assert_eq!(get(&pack, k), v);
        }
        let unpack = exchange_form("s", 753, 9, 1000, 1, 2).unwrap();
        assert_eq!(get(&unpack, "goo_amount_out_expected"), "2000");
        // Part of a sack can't be packed.
        assert!(exchange_form("s", 753, 9, 1, 1000, 1500).is_none());
        assert!(exchange_form("s", 753, 9, 1, 1000, 0).is_none());
    }

    #[test]
    fn reads_grind_answers() {
        assert_eq!(parse_grind(true, &json!({"success":1,"goo_value_received ":"46"}), 40), Ok(46));
        assert_eq!(parse_grind(true, &json!({"strHTML":"ok"}), 40), Ok(40));
        assert!(parse_grind(false, &json!({"message":"No"}), 40).is_err());
        assert!(parse_grind(true, &json!({"success":2}), 40).is_err());
    }

    #[test]
    fn reads_the_booster_page() {
        let page = r#"<script>$J(function(){ CBoosterCreatorPage.Init(
            [{"appid":440,"name":"Team &amp; Fortress","series":1,"price":"400","unavailable":true,"available_at_time":"25 Nov @ 4:11am"},
             {"appid":570,"name":"Alpha Game","series":2,"price":"600"}],
            "1,250", 1000, 250, "<div>template, with (commas)</div>", [440] ); });</script>"#;
        let c = parse_boosters(page).unwrap();
        assert_eq!((c.gems, c.tradable_gems, c.untradable_gems), (1250, 1000, 250));
        assert_eq!(c.games[0], BoosterGame { app_id: 570, name: "Alpha Game".into(), series: 2, gems: 600, available: true, available_at: None });
        assert_eq!((c.games[1].name.as_str(), c.games[1].available, c.games[1].available_at.as_deref()), ("Team & Fortress", false, Some("25 Nov @ 4:11am")));
        assert!(parse_boosters("<html></html>").is_none());
    }

    #[test]
    fn reads_booster_answers() {
        let f = make_booster_form("s", 440, 1, 2);
        assert_eq!((get(&f, "appid"), get(&f, "series"), get(&f, "tradability_preference")), ("440", "1", "2"));
        let made = json!({"purchase_result":{"success":1,"communityitemid":"9"},"goo_amount":"850","tradable_goo_amount":"600","untradable_goo_amount":250});
        assert_eq!(parse_made_booster(true, &made), Ok((850, 600, 250)));
        assert!(parse_made_booster(false, &json!({"goo_amount":1})).is_err());
        let f = open_booster_form("s", 440, 9);
        assert_eq!((get(&f, "appid"), get(&f, "communityitemid")), ("440", "9"));
        let cards = parse_opened_booster(&json!({"success":1,"rgItems":[{"image":"https://x/1","name":"Scout","series":1,"foil":false},{"image":"https://x/2","name":"Spy","series":1,"foil":true}]})).unwrap();
        assert_eq!((cards.len(), cards[1].name.as_str(), cards[1].foil), (2, "Spy", true));
        assert!(parse_opened_booster(&json!({"success":2})).is_err());
    }

    #[test]
    fn reads_pending_gifts() {
        let html = r#"<div id="tabcontent_pendinggifts">
        <div class="pending_gift" id="pending_gift_111">
          <img src="https://cdn.example/capsule.jpg">
          <div class="gift_name">Portal &amp; Friends</div>
          <div class="gift_sender">A Friend</div>
          <div class="gift_message">Happy birthday!</div>
          <a onclick="DoAcceptGift( '111', true );">Add</a><a onclick="DoAcceptGift( &#39;111&#39;, false );">Keep</a>
          <a onclick="ShowDeclineGiftOptions( '111', '76561197960265729' );">Decline</a>
        </div>
        <div class="pending_gift" id="pending_gift_222">
          <a onclick="DoAcceptGift( '222', 1 );">Add</a>
          <a onclick="ShowDeclineGiftOptions( '222', '76561197960265730' );">Decline</a>
        </div></div>"#;
        let g = parse_gifts(html);
        assert_eq!(g.len(), 2);
        assert_eq!((g[0].id, g[0].name.as_str(), g[0].sender_name.as_str(), g[0].message.as_str()), (111, "Portal & Friends", "A Friend", "Happy birthday!"));
        assert_eq!((g[0].sender, g[0].can_add_to_library, g[0].can_keep_in_inventory), (76561197960265729, true, true));
        assert_eq!(g[0].image, "https://cdn.example/capsule.jpg");
        assert_eq!((g[1].id, g[1].name.as_str(), g[1].can_add_to_library, g[1].can_keep_in_inventory), (222, "", true, false));
        assert!(parse_gifts("<div>no gifts</div>").is_empty());
    }

    /// A gift spread over several `pending_gift_<id>…` elements (an empty
    /// wrapper first), its name in a heading, the sender only as a profile
    /// link, and "Accept gift" opening Steam's choice dialog.
    #[test]
    fn reads_a_gift_split_over_several_elements() {
        let html = r#"<div id="pending_gift_333" class="pending_gift"></div>
        <div id="pending_gift_333_leftcol"><img src="https://cdn.example/header.jpg"></div>
        <div id="pending_gift_333_rightcol">
          <h2>Hollow Knight</h2>
          <p>From <a href="https://steamcommunity.com/profiles/76561197960265731">Corro</a></p>
          <div class="btn_green_white_innerfade" onclick="ShowAcceptGiftOptions( '333' );"><span>Accept gift</span></div>
        </div>"#;
        let g = parse_gifts(html);
        assert_eq!(g.len(), 1, "one gift, not one per piece");
        assert_eq!((g[0].id, g[0].name.as_str()), (333, "Hollow Knight"));
        assert_eq!((g[0].sender, g[0].sender_name.as_str()), (76561197960265731, "Corro"));
        assert_eq!(g[0].image, "https://cdn.example/header.jpg");
        assert!(g[0].can_add_to_library && g[0].can_keep_in_inventory, "the choice dialog offers both");
    }

    #[test]
    fn builds_gift_forms() {
        assert_eq!(get(&accept_gift_form("s"), "sessionid"), "s");
        let f = decline_gift_form("s", 7, "No thanks");
        assert_eq!((get(&f, "steamid_sender"), get(&f, "note")), ("7", "No thanks"));
    }
}
