//! Signed-in steamcommunity.com session and the Community Market.
//!
//! The web session is made the same way the official client makes it: a
//! short-lived access token generated from your saved sign-in, sent as the
//! `steamLoginSecure` cookie. It lives in memory only. Listing an item still
//! needs your confirmation in the Steam Mobile app, exactly like on Steam.

use model::{AppId, SteamId};
use net::Connection;
use proto::*;
use serde_json::Value;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

pub struct Web {
    pub http: reqwest::Client,
    pub me: SteamId,
    pub session_id: String,
    /// The web sign-in's access token, for Steam's web API.
    pub access_token: String,
    /// Steam stopped accepting this session: [`web`] makes a new one.
    expired: AtomicBool,
}

/// Said when a change got no clear answer: it may have gone through, so it
/// must not simply be sent again.
pub const NO_ANSWER: &str = "Steam didn't give a clear answer, so this may or may not have gone through. Check on Steam before trying again.";
/// The change never left this computer.
pub const NOT_SENT: &str = "Couldn't connect to Steam, so nothing was sent. Check your connection and try again.";
/// Steam refused the session, so it did nothing.
pub const SESSION_EXPIRED: &str = "Your session with Steam's website ran out, so nothing was changed. Try again.";

impl Web {
    /// A signed-out session, for public pages.
    pub fn anonymous() -> Web {
        Web { http: anonymous_http(), me: 0, session_id: String::new(), access_token: String::new(), expired: AtomicBool::new(false) }
    }

    /// Send something that changes your account on Steam's site. Every such
    /// request goes through here. It's sent once and never repeated, and the
    /// error says whether Steam can have acted on it.
    pub async fn write(&self, request: reqwest::RequestBuilder) -> Result<reqwest::Response, String> {
        let r = request.send().await.map_err(|e| {
            let sent = !(e.is_connect() || e.is_builder());
            tracing::warn!("change on Steam's site: {}", e.without_url());
            if sent { NO_ANSWER } else { NOT_SENT }.to_string()
        })?;
        if self.signed_out(&r) { Err(SESSION_EXPIRED.into()) } else { Ok(r) }
    }

    /// Steam answers a session it no longer takes with 401 or its sign-in page.
    fn signed_out(&self, r: &reqwest::Response) -> bool {
        let path = r.url().path();
        let out = r.status() == reqwest::StatusCode::UNAUTHORIZED || path == "/login" || path.starts_with("/login/");
        if out {
            self.expired.store(true, Ordering::Relaxed);
        }
        out
    }
}

/// The JSON answer to a change. Anything else leaves the result unknown.
pub(crate) async fn write_answer(r: reqwest::Response) -> Result<Value, String> {
    if r.status() == reqwest::StatusCode::TOO_MANY_REQUESTS {
        return Err(BUSY.into());
    }
    r.json().await.ok().filter(Value::is_object).ok_or_else(|| NO_ANSWER.to_string())
}

pub(crate) fn anonymous_http() -> reqwest::Client {
    reqwest::Client::builder().timeout(Duration::from_secs(20)).build().unwrap_or_default()
}

pub type WebCache = Arc<tokio::sync::Mutex<Option<(Arc<Web>, Instant)>>>;

const COMMUNITY: &str = "https://steamcommunity.com";
const STEAM_WEB_HOSTS: [&str; 3] = ["steamcommunity.com", "store.steampowered.com", "help.steampowered.com"];
const BUSY: &str = "Steam is busy right now. Try again in a minute.";
const MARKET_BUSY: &str = "The Market is busy. Try again in a minute.";

/// Steam's newer market frontend talks to these action endpoints instead of
/// the old `/market/search/render/` pages (which now answer 404 HTML).
/// Queries are GET `/market/actions?q=<Action>&qp=<JSON args>` and mutations
/// are POST `/market/actions` with `{"m": <Action>, "mp": [args...]}`; both
/// wrap their result in `{"data": ...}`.
fn action_url(action: &str, args: &[Value]) -> Result<reqwest::Url, String> {
    let qp = serde_json::to_string(args).map_err(|e| e.to_string())?;
    let mut url = reqwest::Url::parse(&format!("{COMMUNITY}/market/actions")).map_err(|e| e.to_string())?;
    url.query_pairs_mut().append_pair("q", action).append_pair("qp", &qp);
    Ok(url)
}

async fn query_action(http: &reqwest::Client, action: &str, args: &[Value]) -> Result<Value, String> {
    query_action_in(http, action, args, "").await
}

/// [`query_action`] with item names in `language` (Steam's name for it, like
/// "french"; "" = Steam's choice).
async fn query_action_in(http: &reqwest::Client, action: &str, args: &[Value], language: &str) -> Result<Value, String> {
    let mut url = action_url(action, args)?;
    if !language.is_empty() {
        url.query_pairs_mut().append_pair("l", language);
    }
    let resp = http
        .get(url)
        .header("x-valve-request-type", "queryAction")
        .header("Referer", format!("{COMMUNITY}/market/"))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if resp.status() == reqwest::StatusCode::TOO_MANY_REQUESTS {
        return Err(MARKET_BUSY.into());
    }
    if !resp.status().is_success() {
        return Err(format!("Steam answered {}", resp.status()));
    }
    let v: Value = resp.json().await.map_err(|e| e.to_string())?;
    Ok(v.get("data").cloned().unwrap_or(v))
}

async fn mutation_action(web: &Web, action: &str, args: &[Value]) -> Result<Value, String> {
    let body = serde_json::json!({"m": action, "mp": args});
    let request = web
        .http
        .post(format!("{COMMUNITY}/market/actions"))
        .header("x-valve-request-type", "mutationAction")
        .header("Content-Type", "application/json; charset=utf-8")
        .header("Referer", format!("{COMMUNITY}/market/"))
        .body(serde_json::to_string(&body).map_err(|e| e.to_string())?);
    let resp = web.write(request).await?;
    if resp.status() == reqwest::StatusCode::TOO_MANY_REQUESTS {
        return Err(MARKET_BUSY.into());
    }
    if !resp.status().is_success() {
        return Err(format!("Steam answered {}", resp.status()));
    }
    let v: Value = resp.json().await.map_err(|_| NO_ANSWER.to_string())?;
    Ok(v.get("data").cloned().unwrap_or(v))
}

/// The signed-in web session, made on first use and renewed every 20 minutes.
pub async fn web(conn: &Connection, me: SteamId, refresh: &str, cache: &WebCache) -> Result<Arc<Web>, String> {
    let mut slot = cache.lock().await;
    if let Some((w, at)) = slot.as_ref() {
        if at.elapsed() < Duration::from_secs(20 * 60) && !w.expired.load(Ordering::Relaxed) {
            return Ok(w.clone());
        }
    }
    let req = CAuthenticationAccessTokenGenerateForAppRequest { refresh_token: Some(refresh.to_string()), steamid: Some(me), ..Default::default() };
    let r: CAuthenticationAccessTokenGenerateForAppResponse =
        conn.call("Authentication.GenerateAccessTokenForApp#1", &req).await.map_err(|e| e.to_string())?;
    if r.access_token().is_empty() {
        return Err("Steam didn't give a web sign-in".into());
    }
    let session_id = new_session_id();
    let jar = build_cookie_jar(me, r.access_token(), &session_id, utc_offset());
    let http = build_web_http(jar)?;
    let w = Arc::new(Web { http, me, session_id, access_token: r.access_token().to_string(), expired: AtomicBool::new(false) });
    *slot = Some((w.clone(), Instant::now()));
    Ok(w)
}

fn build_cookie_jar(me: SteamId, access_token: &str, session_id: &str, tz_offset: i64) -> Arc<reqwest::cookie::Jar> {
    let jar = Arc::new(reqwest::cookie::Jar::default());
    for host in STEAM_WEB_HOSTS {
        let url: reqwest::Url = format!("https://{host}").parse().unwrap();
        // Omit Domain= so cookies stay host-only and cannot be sent to subdomains.
        jar.add_cookie_str(&format!("steamLoginSecure={me}%7C%7C{access_token}; Path=/; Secure; HttpOnly"), &url);
        jar.add_cookie_str(&format!("sessionid={session_id}; Path=/; Secure"), &url);
        // Times on Steam's pages in your time zone, like a browser gets them (also host-only).
        jar.add_cookie_str(&format!("timezoneOffset={tz_offset},0; Path=/; Secure"), &url);
    }
    jar
}

fn build_web_http(jar: Arc<reqwest::cookie::Jar>) -> Result<reqwest::Client, String> {
    let redirect = reqwest::redirect::Policy::custom(|attempt| {
        if attempt.previous().len() >= 10 {
            return attempt.error("too many redirects");
        }
        if check_steam_url_parts(attempt.url(), &STEAM_WEB_HOSTS).is_ok() {
            attempt.follow()
        } else {
            attempt.error("redirect leaves allowed Steam origins")
        }
    });
    reqwest::Client::builder()
        .cookie_provider(jar)
        .redirect(redirect)
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(|e| e.to_string())
}

fn decode_percent_segment(seg: &str) -> Result<String, String> {
    let bytes = seg.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = bytes.get(i + 1..i + 3).and_then(|s| std::str::from_utf8(s).ok()).ok_or_else(|| "invalid percent-encoding in URL path".to_string())?;
            let b = u8::from_str_radix(hex, 16).map_err(|_| "invalid percent-encoding in URL path".to_string())?;
            out.push(b);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    if out.iter().any(|&b| b == b'/' || b == b'\\' || b < 0x20 || b == 0x7f) {
        return Err("forbidden character in URL path".into());
    }
    String::from_utf8(out).map_err(|_| "non-UTF-8 URL path".into())
}

fn check_segment(seg: &str) -> Result<(), String> {
    if seg == "." || seg == ".." {
        return Err("path traversal in URL".into());
    }
    let decoded = decode_percent_segment(seg)?;
    if decoded == "." || decoded == ".." {
        return Err("encoded path traversal in URL".into());
    }
    Ok(())
}

fn check_steam_url_parts(url: &reqwest::Url, allowed_hosts: &[&str]) -> Result<(), String> {
    if url.scheme() != "https" {
        return Err("Steam URL must use https".into());
    }
    let Some(host) = url.host_str() else {
        return Err("Steam URL missing host".into());
    };
    if !allowed_hosts.contains(&host) {
        return Err("not a Steam URL".into());
    }
    if !url.username().is_empty() || url.password().is_some() || url.port().is_some() {
        return Err("unexpected authority components in Steam URL".into());
    }
    if let Some(segments) = url.path_segments() {
        for seg in segments {
            check_segment(seg)?;
        }
    }
    Ok(())
}

pub(crate) fn validate_steam_url_hosts(raw: &str, allowed_hosts: &[&str]) -> Result<reqwest::Url, String> {
    if raw.bytes().any(|b| b < 0x20 || b == 0x7f) || raw.contains('\\') {
        return Err("forbidden character in URL".into());
    }
    let url = reqwest::Url::parse(raw).map_err(|e| e.to_string())?;
    check_steam_url_parts(&url, allowed_hosts)?;
    // Check raw pre-normalization segments so literal `/../` is rejected before Url::parse collapses it.
    if let Some((_, after_scheme)) = raw.split_once("://") {
        let before_q = after_scheme.split(['?', '#']).next().unwrap_or("");
        if let Some((_, raw_path)) = before_q.split_once('/') {
            for seg in raw_path.split('/') {
                check_segment(seg)?;
            }
        }
    }
    Ok(url)
}

pub(crate) fn validate_steam_url(raw: &str, expected_host: &str) -> Result<reqwest::Url, String> {
    validate_steam_url_hosts(raw, &[expected_host])
}

fn new_session_id() -> String {
    auth::random_hex(12)
}

/// Your time zone's offset from UTC right now, in seconds (east positive).
pub fn utc_offset() -> i64 {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::SYSTEMTIME;
        use windows_sys::Win32::System::SystemInformation::{GetLocalTime, GetSystemTime};
        let (mut local, mut utc) = unsafe { (std::mem::zeroed::<SYSTEMTIME>(), std::mem::zeroed::<SYSTEMTIME>()) };
        unsafe {
            GetLocalTime(&mut local);
            GetSystemTime(&mut utc);
        }
        let secs = |t: &SYSTEMTIME| model::days_from_civil(t.wYear as i64, t.wMonth as i64, t.wDay as i64) * 86_400 + t.wHour as i64 * 3600 + t.wMinute as i64 * 60;
        // Whole quarter hours (the two clocks are read a moment apart).
        ((secs(&local) - secs(&utc)) as f64 / 900.0).round() as i64 * 900
    }
    #[cfg(not(windows))]
    {
        // struct tm up to tm_gmtoff (the same layout on macOS and Linux).
        #[repr(C)]
        struct Tm {
            fields: [i32; 9],
            gmtoff: std::ffi::c_long,
            zone: *const std::ffi::c_char,
        }
        unsafe extern "C" {
            fn localtime_r(t: *const i64, out: *mut Tm) -> *mut Tm;
        }
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
        let mut tm = Tm { fields: [0; 9], gmtoff: 0, zone: std::ptr::null() };
        if unsafe { localtime_r(&now, &mut tm) }.is_null() { 0 } else { tm.gmtoff as i64 }
    }
}

/// Every game with items in an account's inventory, read from the
/// `g_rgAppContextData` list that Steam's inventory page is built from.
/// Someone else's inventory for one game, from Steam's public endpoint (the
/// one Steam's inventory page uses). The Steam connection's
/// `Econ.GetInventoryItemsWithDescriptions` answers AccessDenied for other
/// people's inventories, public or not, so it only serves your own.
/// "private" when Steam says so (403).
pub async fn others_inventory(web: Option<&Web>, steam_id: SteamId, app_id: AppId, context_id: u64, language: &str) -> Result<(Vec<model::InventoryItem>, u32), String> {
    let plain = reqwest::Client::builder().timeout(Duration::from_secs(20)).build().map_err(|e| e.to_string())?;
    let http = web.map(|w| &w.http).unwrap_or(&plain);
    let mut items = Vec::new();
    let mut total = 0;
    let mut start: Option<u64> = None;
    // Steam caps a page at 2000 items; stop at a sane total.
    while items.len() < 20_000 {
        let mut url = format!("{COMMUNITY}/inventory/{steam_id}/{app_id}/{context_id}?l={language}&count=2000");
        if let Some(s) = start {
            url.push_str(&format!("&start_assetid={s}"));
        }
        let r = http.get(&url).send().await.map_err(|e| e.to_string())?;
        match r.status().as_u16() {
            // Signed in, 403 means private; without a session Steam
            // refuses every inventory, public ones too.
            403 if web.is_some() => return Err("private".into()),
            403 => return Err("Couldn't sign in to Steam Community to read this inventory. Try again in a moment.".into()),
            429 => return Err("Steam is limiting inventory requests. Try again in a minute.".into()),
            s if !(200..300).contains(&s) => return Err(format!("Steam answered {s}")),
            _ => {}
        }
        let v: Value = r.json().await.map_err(|e| e.to_string())?;
        if v.is_null() || v.get("success").is_some_and(|s| s.as_u64() == Some(0) || s.as_bool() == Some(false)) {
            return Err(if v.get("error").and_then(|e| e.as_str()).is_some_and(|e| e.to_lowercase().contains("private")) || v.is_null() { "private".into() } else { "unavailable".into() });
        }
        let (page, next, count) = crate::trade::inventory_page(&v, steam_id);
        total = total.max(count);
        items.extend(page);
        match next {
            Some(n) => start = Some(n),
            None => break,
        }
    }
    Ok((items, total))
}

pub async fn inventory_apps(web: Option<&Web>, steam_id: SteamId) -> (Result<Vec<model::InventoryApp>, String>, Option<model::fees::Rules>) {
    let url = format!("{COMMUNITY}/profiles/{steam_id}/inventory/");
    let resp = match web {
        Some(w) => w.http.get(&url).send().await,
        None => anonymous_http().get(&url).send().await,
    };
    let body = match resp {
        Ok(r) => r.text().await.map_err(|e| e.to_string()),
        Err(e) => Err(e.to_string()),
    };
    match body {
        Ok(b) => (parse_app_contexts(&b), wallet_rules(&b)),
        Err(e) => (Err(e), None),
    }
}

/// Fee rules for the signed-in wallet, from a page's `g_rgWalletInfo`.
pub fn wallet_rules(body: &str) -> Option<model::fees::Rules> {
    let at = body.find("g_rgWalletInfo")?;
    let rest = &body[at..];
    let start = rest.find('{')?;
    let v: Value = serde_json::Deserializer::from_str(&rest[start..]).into_iter::<Value>().next()?.ok()?;
    let f = |k: &str| v.get(k).and_then(|x| x.as_f64().or_else(|| x.as_str()?.parse().ok()));
    let d = model::fees::Rules::default();
    Some(model::fees::Rules {
        minimum: f("wallet_fee_minimum").map(|x| x as u64).unwrap_or(d.minimum).max(1),
        percent: f("wallet_fee_percent").unwrap_or(d.percent),
        base: f("wallet_fee_base").map(|x| x as u64).unwrap_or(d.base),
        game_default: f("wallet_publisher_fee_percent_default").unwrap_or(d.game_default),
    })
}

pub fn parse_app_contexts(body: &str) -> Result<Vec<model::InventoryApp>, String> {
    let Some(at) = body.find("g_rgAppContextData") else {
        return Err(if body.contains("profile_private_info") || body.contains("private_profile") { "private".into() } else { "unavailable".into() });
    };
    let rest = &body[at..];
    let start = rest.find('{').ok_or("unavailable")?;
    let value = serde_json::Deserializer::from_str(&rest[start..]).into_iter::<Value>().next().ok_or("unavailable")?.map_err(|e| e.to_string())?;
    let mut apps: Vec<model::InventoryApp> = value
        .as_object()
        .map(|o| o.values().collect::<Vec<_>>())
        .unwrap_or_default()
        .into_iter()
        .filter_map(|a| {
            let app_id = num(a.get("appid")?)? as AppId;
            let mut contexts: Vec<(u64, String, u32)> = a
                .get("rgContexts")
                .and_then(|c| c.as_object())
                .map(|c| {
                    c.values()
                        .filter_map(|x| {
                            let id = num(x.get("id")?)?;
                            Some((id, str_of(x, "name"), x.get("asset_count").and_then(num).unwrap_or(0) as u32))
                        })
                        .collect()
                })
                .unwrap_or_default();
            contexts.sort_by_key(|c| c.0);
            Some(model::InventoryApp { app_id, name: str_of(a, "name"), icon: Some(str_of(a, "icon")).filter(|s| !s.is_empty()), contexts })
        })
        .collect();
    let count = |a: &model::InventoryApp| a.contexts.iter().map(|c| c.2 as u64).sum::<u64>();
    apps.sort_by(|a, b| count(b).cmp(&count(a)).then_with(|| a.name.cmp(&b.name)));
    Ok(apps)
}

pub(crate) fn num(v: &Value) -> Option<u64> {
    v.as_u64().or_else(|| v.as_str()?.replace(',', "").parse().ok())
}

pub(crate) fn str_of(v: &Value, key: &str) -> String {
    v.get(key).and_then(|n| n.as_str()).unwrap_or_default().to_string()
}

pub(crate) fn encode(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// Market listing page of an item.
pub fn listing_url(app: AppId, hash_name: &str) -> String {
    format!("{COMMUNITY}/market/listings/{app}/{}", encode(hash_name))
}

/// What an item's market page tells us: order book, price history, fee rules.
#[derive(Default)]
struct Page {
    name_id: Option<u64>,
    rules: Option<model::fees::Rules>,
    book: Option<Value>,
    history: Option<Value>,
}

async fn listing_page(http: &reqwest::Client, app: AppId, hash_name: &str) -> Page {
    let Ok(r) = http.get(listing_url(app, hash_name)).send().await else { return Page::default() };
    if !r.status().is_success() {
        return Page::default();
    }
    let body = r.text().await.unwrap_or_default();
    Page {
        // Older market pages load the order book with a separate request.
        name_id: body.find("Market_LoadOrderSpread(").and_then(|at| {
            let rest = &body[at + "Market_LoadOrderSpread(".len()..];
            rest.trim_start().chars().take_while(|c| c.is_ascii_digit()).collect::<String>().parse().ok()
        }),
        rules: wallet_rules(&body),
        // Current market pages embed their data as an escaped JSON string.
        book: embedded(&body, r#"{\"amtMaxBuyOrder\""#),
        history: embedded(&body, r#"{\"ecurrency\":"#).filter(|v| v.get("prices").is_some()),
    }
}

/// Parse the JSON object starting at `marker` inside a JS string literal.
pub(crate) fn embedded(body: &str, marker: &str) -> Option<Value> {
    let at = body.find(marker)?;
    let mut text = String::new();
    let mut chars = body[at..].chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next()? {
                'n' => text.push('\n'),
                't' => text.push('\t'),
                'u' => {
                    let hex: String = chars.by_ref().take(4).collect();
                    text.push(char::from_u32(u32::from_str_radix(&hex, 16).ok()?).unwrap_or('?'));
                }
                other => text.push(other),
            }
        } else if c == '"' {
            break; // end of the JS string
        } else {
            text.push(c);
        }
    }
    serde_json::Deserializer::from_str(&text).into_iter::<Value>().next()?.ok()
}

/// [price, count, price, count, ...] -> pairs, best first as Steam sends them.
fn ladder(v: Option<&Value>) -> Vec<(u64, u64)> {
    let nums: Vec<u64> = v.and_then(|x| x.as_array()).map(|a| a.iter().filter_map(num).collect()).unwrap_or_default();
    nums.chunks(2).filter(|c| c.len() == 2).map(|c| (c[0], c[1])).collect()
}

pub async fn price(web: Option<&Web>, app: AppId, hash_name: &str, currency: i32, country: &str, full: bool) -> Result<model::MarketPrice, String> {
    let fallback = anonymous_http();
    let http = web.map(|w| &w.http).unwrap_or(&fallback);
    let currency = if currency > 0 { currency } else { 1 };
    let mut out = model::MarketPrice { currency, ..Default::default() };
    let r = http
        .get(format!("{COMMUNITY}/market/priceoverview/"))
        .query(&[("appid", app.to_string()), ("currency", currency.to_string()), ("market_hash_name", hash_name.to_string())])
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if r.status().as_u16() == 429 {
        return Err("Steam is limiting price requests. Try again in a minute.".into());
    }
    let v: Value = r.json().await.unwrap_or(Value::Null);
    if v.get("success").and_then(|s| s.as_bool()) == Some(true) {
        out.lowest = v.get("lowest_price").and_then(|s| s.as_str()).map(String::from);
        out.median = v.get("median_price").and_then(|s| s.as_str()).map(String::from);
        out.volume = v.get("volume").and_then(num);
    }
    if !full {
        return Ok(out);
    }
    let page = listing_page(http, app, hash_name).await;
    out.fee_rules = page.rules;
    if let Some(book) = &page.book {
        let book_currency = book.get("eCurrency").and_then(num).map(|c| c as i32);
        // Only use the embedded book if it's in your wallet currency.
        if book_currency.is_none_or(|c| c == currency) {
            out.highest_buy = book.get("amtMaxBuyOrder").and_then(num);
            out.lowest_sell = book.get("amtMinSellOrder").and_then(num);
            out.buy_count = book.get("cBuyOrders").and_then(num);
            out.sell_count = book.get("cSellOrders").and_then(num);
            out.buy_ladder = ladder(book.get("rgCompactBuyOrders")).into_iter().take(8).collect();
            out.sell_ladder = ladder(book.get("rgCompactSellOrders")).into_iter().take(8).collect();
        }
    }
    if let Some(h) = &page.history {
        let same = h.get("ecurrency").and_then(num).map(|c| c as i32).is_none_or(|c| c == currency);
        if same {
            out.history = h
                .get("prices")
                .and_then(|p| p.as_array())
                .map(|p| {
                    p.iter()
                        .filter_map(|x| Some((num(x.get("time")?)?, x.get("price_median")?.as_f64()?, x.get("purchases").and_then(num).unwrap_or(0) as u32)))
                        .collect()
                })
                .unwrap_or_default();
        }
    }
    if out.lowest_sell.is_none() {
        if let Some(id) = page.name_id {
            let h: Value = http
                .get(format!("{COMMUNITY}/market/itemordershistogram"))
                .query(&[
                    ("country", country.to_uppercase()),
                    ("language", "english".into()),
                    ("currency", currency.to_string()),
                    ("item_nameid", id.to_string()),
                    ("two_factor", "0".into()),
                ])
                .send()
                .await
                .map_err(|e| e.to_string())?
                .json()
                .await
                .unwrap_or(Value::Null);
            out.highest_buy = h.get("highest_buy_order").and_then(num);
            out.lowest_sell = h.get("lowest_sell_order").and_then(num);
            out.buy_count = h.get("buy_order_count").and_then(num);
            out.sell_count = h.get("sell_order_count").and_then(num);
        }
    }
    if out.lowest.is_none() && out.lowest_sell.is_none() && out.volume.is_none() {
        return Err("Nobody is selling this item right now".into());
    }
    Ok(out)
}

/// List an item. Returns whether Steam wants a mobile/email confirmation.
pub async fn sell(web: &Web, app: AppId, context: u64, asset: u64, amount: u64, receive: u64) -> Result<bool, String> {
    let request = web
        .http
        .post(format!("{COMMUNITY}/market/sellitem/"))
        .header("Referer", format!("{COMMUNITY}/profiles/{}/inventory/", web.me))
        .form(&[
            ("sessionid", web.session_id.clone()),
            ("appid", app.to_string()),
            ("contextid", context.to_string()),
            ("assetid", asset.to_string()),
            ("amount", amount.max(1).to_string()),
            ("price", receive.to_string()),
        ]);
    let v = write_answer(web.write(request).await?).await?;
    if v.get("success").and_then(|s| s.as_bool()) == Some(true) {
        Ok(v.get("requires_confirmation").and_then(num).unwrap_or(0) == 1 || v.get("needs_mobile_confirmation").and_then(|b| b.as_bool()).unwrap_or(false))
    } else {
        Err(Some(str_of(&v, "message")).filter(|m| !m.is_empty()).unwrap_or_else(|| "Steam didn't accept the listing".into()))
    }
}

pub async fn cancel_listing(web: &Web, listing: u64) -> Result<(), String> {
    let v = mutation_action(web, "CancelSellListing", &[serde_json::json!(listing)]).await?;
    if num(&v) == Some(1) { Ok(()) } else { Err("Steam didn't cancel the listing".into()) }
}

pub async fn cancel_buy_order(web: &Web, order: u64) -> Result<(), String> {
    let v = mutation_action(web, "CancelBuyOrder", &[serde_json::json!(order)]).await?;
    if num(&v) == Some(1) { Ok(()) } else { Err("Steam didn't cancel the order".into()) }
}

/// Your active listings, ones waiting for confirmation, and buy orders.
pub async fn my_listings(web: &Web) -> Result<model::MyListings, String> {
    let mut out = model::MyListings::default();
    for (category, status) in [
        ("active", model::ListingStatus::Active),
        ("onhold", model::ListingStatus::OnHold),
        ("pendingconfirmation", model::ListingStatus::NeedsConfirmation),
    ] {
        let mut start = 0u64;
        loop {
            let args = [
                serde_json::json!(start),
                serde_json::json!(100u64),
                serde_json::json!({"category": category, "bGetAllData": true}),
            ];
            let v = query_action(&web.http, "QueryMyListings", &args)
                .await
                .map_err(|_| "Couldn't read your listings. Is the market available on your account?".to_string())?;
            if v.get("eResult").and_then(num).is_some_and(|r| r != 1) {
                return Err("Steam didn't return your listings".into());
            }
            let items = v.get("rgItems").and_then(|l| l.as_array()).map(|l| l.as_slice()).unwrap_or_default();
            out.listings.extend(items.iter().filter_map(|x| listing(x, status)));
            let total = v.get("cTotal").and_then(num).unwrap_or(0);
            start += items.len() as u64;
            if items.len() < 100 || start >= total || start >= 2000 {
                break;
            }
        }
    }
    let mut start = 0u64;
    loop {
        // Arguments are (start, count, bCountOnly): false asks for the rows.
        let args = [serde_json::json!(start), serde_json::json!(100u64), serde_json::json!(false)];
        let v = query_action(&web.http, "QueryMyBuyOrders", &args)
            .await
            .map_err(|_| "Couldn't read your buy orders. Is the market available on your account?".to_string())?;
        if v.get("eResult").and_then(num).is_some_and(|r| r != 1) {
            return Err("Steam didn't return your buy orders".into());
        }
        let items = v.get("rgItems").and_then(|l| l.as_array()).map(|l| l.as_slice()).unwrap_or_default();
        out.buy_orders.extend(items.iter().filter_map(buy_order));
        let total = v.get("cTotal").and_then(num).unwrap_or(0);
        start += items.len() as u64;
        if items.len() < 100 || start >= total || start >= 2000 {
            break;
        }
    }
    Ok(out)
}

/// A page of your Community Market history (newest first) and how many
/// rows there are in all.
pub async fn history(web: &Web, start: u32, language: &str) -> Result<(Vec<model::HistoryRow>, u32), String> {
    const UNREADABLE: &str = "Couldn't read your market history. Is the market available on your account?";
    let v = query_action_in(&web.http, "QueryMyHistory", &[start.into(), 50.into()], language).await.map_err(|e| if e == MARKET_BUSY { e } else { UNREADABLE.to_string() })?;
    let (items, total) = action_items(&v).ok_or(UNREADABLE)?;
    Ok((items.iter().filter_map(|x| history_row(x, this_year())).collect(), total as u32))
}

/// A list reply of Steam's new Market: its items and how many there are in all.
fn action_items(v: &Value) -> Option<(&Vec<Value>, u64)> {
    if v.get("eResult").and_then(num) != Some(1) {
        return None;
    }
    Some((v.get("rgItems")?.as_array()?, v.get("cTotal").and_then(num).unwrap_or(0)))
}

/// One event of `QueryMyHistory`: {event_type, time_event, time_listing,
/// listing: {listingid, asset}, purchase: {paid_amount, paid_fee,
/// currencyid}, description}. Event types, as Steam numbers them: 1 listed,
/// 2 listing canceled, 3 sold, 4 bought.
fn history_row(x: &Value, year_now: i64) -> Option<model::HistoryRow> {
    let d = x.get("description");
    let listing = x.get("listing").and_then(|l| l.get("listingid")).and_then(num).unwrap_or(0);
    let kind = match x.get("event_type").and_then(num) {
        Some(1) => model::HistoryKind::Listed,
        Some(2) => model::HistoryKind::Canceled,
        Some(3) => model::HistoryKind::Sold,
        Some(4) => model::HistoryKind::Bought,
        _ => model::HistoryKind::Other,
    };
    // Steam sends these times in milliseconds; older replies used seconds.
    let secs = |k: &str| x.get(k).and_then(num).map(|t| if t > 100_000_000_000 { t / 1000 } else { t });
    let acted = secs("time_event").unwrap_or(0);
    let price = x.get("purchase").map(|p| {
        let paid = p.get("paid_amount").and_then(num).unwrap_or(0);
        let fee = p.get("paid_fee").and_then(num).unwrap_or(0);
        let tax = p.get("added_tax").and_then(num).unwrap_or(0);
        let currency = p.get("currencyid").and_then(num).map(|c| (c as i32) - 2000).filter(|c| *c > 0).unwrap_or(1);
        // You receive the amount; the buyer pays it plus the fees and any
        // tax added on them.
        let cents = if kind == model::HistoryKind::Sold { paid } else { paid + fee + tax };
        model::format_money(cents as i64, currency)
    });
    let icon = d.map(|d| str_of(d, "icon_url")).unwrap_or_default();
    Some(model::HistoryRow {
        id: format!("{listing}_{acted}"),
        kind,
        name: d.map(|d| str_of(d, "name")).filter(|n| !n.is_empty()).or_else(|| d.map(|d| str_of(d, "market_hash_name")))?,
        name_color: d.map(|d| str_of(d, "name_color")).filter(|c| c.len() == 6 && c.bytes().all(|b| b.is_ascii_hexdigit())),
        game: d.map(|d| str_of(d, "type")).unwrap_or_default(),
        image: if icon.is_empty() { String::new() } else { format!("https://community.fastly.steamstatic.com/economy/image/{icon}/62fx62f") },
        price: price.unwrap_or_default(),
        acted: day_text(acted, year_now),
        listed: secs("time_listing").map(|t| day_text(t, year_now)).unwrap_or_default(),
        other: String::new(),
        note: String::new(),
    })
}

/// "17 Nov", or "17 Nov 2025" in another year (seconds since 1970, UTC).
fn day_text(secs: u64, year_now: i64) -> String {
    if secs == 0 {
        return String::new();
    }
    // Days to a civil date (Howard Hinnant's algorithm).
    let z = (secs / 86_400) as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let m = MONTHS[(month - 1) as usize];
    if year == year_now { format!("{day} {m}") } else { format!("{day} {m} {year}") }
}

fn this_year() -> i64 {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    day_text(secs, 0).rsplit(' ').next().and_then(|y| y.parse().ok()).unwrap_or(1970)
}

/// Your wallet and billing details, as the Market's own purchase window asks
/// for them (the old `/market/userbillinginfo` answers 404).
pub async fn user_billing_info(web: &Web) -> Result<Value, String> {
    query_action(&web.http, "QueryUserBillingInfo", &[]).await
}

fn listing(x: &Value, status: model::ListingStatus) -> Option<model::MyListing> {
    // Current market responses wrap the row as {listing: {...}, description: {...}}.
    // Older responses were flat with an `asset` object; accept both.
    let l = x.get("listing").unwrap_or(x);
    let a = x.get("description").or_else(|| x.get("asset")).or_else(|| l.get("asset"))?;
    if tracing::enabled!(tracing::Level::DEBUG) {
        let keys = ["price", "original_price", "fee", "steam_fee", "publisher_fee", "publisher_fee_percent", "converted_price", "converted_fee", "currencyid", "converted_currencyid", "original_amount_listed"];
        tracing::debug!("listing fields: {:?}", keys.iter().map(|k| (*k, l.get(*k))).collect::<Vec<_>>());
    }
    let receive = l.get("original_price").or_else(|| l.get("price")).and_then(num).unwrap_or(0);
    let fee = match l.get("fee").and_then(num) {
        Some(fee) => fee,
        None => l.get("steam_fee").and_then(num).unwrap_or(0) + l.get("publisher_fee").and_then(num).unwrap_or(0),
    };
    let currency = l.get("currencyid").and_then(num).map(|c| {
        let c = c as i32;
        if c > 2000 { c - 2000 } else { c.max(1) }
    }).unwrap_or(1);
    // Status 17 is a listing waiting for mobile/email confirmation.
    let status = if l.get("status").and_then(num) == Some(17) { model::ListingStatus::NeedsConfirmation } else { status };
    Some(model::MyListing {
        listing_id: num(l.get("listingid").or_else(|| x.get("listingid"))?)?,
        app_id: a.get("appid").and_then(num).unwrap_or(0) as AppId,
        name: str_of(a, "name"),
        game: str_of(a, "type"),
        icon: str_of(a, "icon_url"),
        name_color: Some(str_of(a, "name_color")).filter(|c| !c.is_empty()),
        you_receive: receive,
        buyer_pays: receive + fee,
        currency,
        amount: a.get("amount").or_else(|| l.get("amount")).and_then(num).unwrap_or(1).max(1),
        created: l.get("time_created").and_then(num).unwrap_or(0),
        status,
        market_hash_name: str_of(a, "market_hash_name"),
    })
}

fn buy_order(x: &Value) -> Option<model::BuyOrder> {
    let o = x.get("order").unwrap_or(x);
    let d = x.get("description").or_else(|| o.get("description"));
    let app_id = o.get("appid").or_else(|| x.get("appid")).or_else(|| d.and_then(|d| d.get("appid"))).and_then(num).unwrap_or(0) as AppId;
    let name = d.map(|d| str_of(d, "name")).filter(|n| !n.is_empty())
        .or_else(|| Some(str_of(o, "hash_name")).filter(|n| !n.is_empty()))
        .or_else(|| Some(str_of(x, "hash_name")).filter(|n| !n.is_empty()))
        .unwrap_or_default();
    let hash = [str_of(o, "hash_name"), str_of(x, "hash_name"), d.map(|d| str_of(d, "market_hash_name")).unwrap_or_default()]
        .into_iter()
        .find(|h| !h.is_empty())
        .unwrap_or_default();
    Some(model::BuyOrder {
        order_id: num(o.get("buy_orderid").or_else(|| x.get("buy_orderid"))?)?,
        app_id,
        name,
        icon: d.map(|d| str_of(d, "icon_url")).unwrap_or_default(),
        price: o.get("price").or_else(|| x.get("price")).and_then(num).unwrap_or(0),
        currency: o.get("wallet_currency").or_else(|| x.get("wallet_currency")).and_then(num).unwrap_or(1) as i32,
        quantity: o.get("quantity").or_else(|| x.get("quantity")).and_then(num).unwrap_or(0),
        remaining: o.get("quantity_remaining").or_else(|| x.get("quantity_remaining")).and_then(num).unwrap_or(0),
        market_hash_name: hash,
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn reads_embedded_order_book() {
        let page = r#"<script>x = JSON.parse("{\"queries\":[{\"state\":{\"data\":{\"amtMaxBuyOrder\":null,\"amtMinSellOrder\":3,\"eCurrency\":1,\"cBuyOrders\":0,\"cSellOrders\":51830,\"rgCompactBuyOrders\":[],\"rgCompactSellOrders\":[3,11059,4,25755]},\"x\":1}]}");</script>"#;
        let book = super::embedded(page, r#"{\"amtMaxBuyOrder\""#).unwrap();
        assert_eq!(book["cSellOrders"], 51830);
        assert_eq!(super::ladder(book.get("rgCompactSellOrders")), vec![(3, 11059), (4, 25755)]);
    }

    #[test]
    fn reads_market_history() {
        // As QueryMyHistory answers (Steam's new Market).
        let v: serde_json::Value = serde_json::from_str(r#"{"eResult":1,"cTotal":2,"rgItems":[
            {"event_type":4,"time_event":1795392000000,"time_listing":1795219200000,"listing":{"listingid":"12","asset":{"appid":730}},
             "purchase":{"added_tax":"0","currencyid":"2003","paid_amount":"3","paid_fee":"2"},
             "description":{"appid":730,"name":"Chroma Case","market_hash_name":"Chroma Case","name_color":"CF6A32","type":"Base Grade Container","icon_url":"abc"}},
            {"event_type":2,"time_event":1730000000,"time_listing":1729900000,"listing":{"listingid":"34"},
             "description":{"appid":753,"name":"Card","market_hash_name":"570-Card","type":"Dota 2 Trading Card","icon_url":""}}]}"#).unwrap();
        let (items, total) = super::action_items(&v).unwrap();
        assert_eq!((items.len(), total), (2, 2));
        let r = super::history_row(&items[0], 2026).unwrap();
        assert_eq!(r.kind, model::HistoryKind::Bought);
        assert_eq!((r.name.as_str(), r.game.as_str(), r.price.as_str()), ("Chroma Case", "Base Grade Container", "0,05\u{20ac}"));
        assert_eq!(r.name_color.as_deref(), Some("CF6A32"));
        assert_eq!((r.acted.as_str(), r.listed.as_str()), ("23 Nov", "21 Nov"));
        assert!(r.image.ends_with("abc/62fx62f"));
        let r = super::history_row(&items[1], 2026).unwrap();
        assert_eq!(r.kind, model::HistoryKind::Canceled);
        assert_eq!((r.price.as_str(), r.image.as_str()), ("", ""));
        assert_eq!(r.acted, "27 Oct 2024");
    }

    #[test]
    fn reads_app_contexts() {
        let page = r#"<script>var g_rgAppContextData = {"753":{"appid":753,"name":"Steam","icon":"https://x/753.jpg","asset_count":12,"rgContexts":{"6":{"asset_count":12,"id":"6","name":"Community"}}},"730":{"appid":730,"name":"Counter-Strike 2","asset_count":40,"rgContexts":{"2":{"asset_count":40,"id":"2","name":"Backpack"}}}};
var g_strInventoryLoadURL = "x";</script>"#;
        let apps = super::parse_app_contexts(page).unwrap();
        assert_eq!(apps.len(), 2);
        assert_eq!(apps[0].app_id, 730);
        assert_eq!(apps[0].contexts, vec![(2, "Backpack".to_string(), 40)]);
        assert_eq!(apps[1].contexts[0].0, 6);
    }
}

/// Fetch a signed-in Steam web page (for features without an API).
pub async fn page(web: &Web, url: &str) -> Result<String, String> {
    let url = validate_steam_url_hosts(url, &STEAM_WEB_HOSTS)?;
    let r = web.http.get(url).send().await.map_err(|e| e.to_string())?;
    if web.signed_out(&r) {
        return Err("Steam signed you out. Try again.".into());
    }
    let status = r.status();
    let body = r.text().await.map_err(|e| e.to_string())?;
    if !status.is_success() {
        return Err(format!("Steam answered {status}"));
    }
    Ok(body)
}

/// Search the Community Market (Steam's market search, most popular first).
/// `app` limits it to one game. Returns the results and how many there are.
pub async fn search(web: Option<&Web>, query: &str, app: Option<model::AppId>, start: u32) -> Result<(Vec<model::MarketResult>, u32), String> {
    // "cards:<appid>": a game's trading cards, filtered the way Steam's
    // Market page does it (matching names finds the wrong things).
    let cards = query.strip_prefix("cards:").and_then(|g| g.trim().parse::<model::AppId>().ok());
    let (query, app) = match cards {
        Some(_) => ("", Some(753)),
        None => (query, app),
    };
    let mut q = serde_json::json!({
        "count": 30u32,
        "filters": {},
        "accessoryFilters": {},
        "start": start,
    });
    if !query.is_empty() {
        q["strQuery"] = serde_json::json!(query);
    }
    if let Some(game) = cards {
        q["appid"] = serde_json::json!(753u32);
        q["filters"] = steam_item_filters(&game.to_string(), true);
    } else if let Some(app) = app {
        q["appid"] = serde_json::json!(app);
    }
    let client = web.map(|w| w.http.clone()).unwrap_or_default();
    let v = query_action(&client, "Search", &[q]).await?;
    parse_search(&v).ok_or_else(|| MARKET_BUSY.into())
}

/// Search filters for one game's Steam items (or only its trading cards), by
/// the tags' own names: with the old pages' `753_Game: tag_app_<appid>` the
/// new search finds nothing.
fn steam_item_filters(game: &str, cards_only: bool) -> Value {
    let mut f = serde_json::json!({ "Game": [format!("app_{game}")] });
    if cards_only {
        f["item_class"] = serde_json::json!(["item_class_2"]);
    }
    f
}

/// Many prices at once, the way browser extensions get them: the market
/// search lists up to 100 items per request with their cheapest price. Steam
/// items (trading cards, backgrounds, emoticons) are searched per game, and
/// other games in the search's own order. `found` gets each page's prices;
/// names it never sees are left for the one-at-a-time lookup.
pub async fn price_pages(web: Option<&Web>, app: AppId, names: &[String], currency: i32, mut found: impl FnMut(Vec<(String, model::MarketPrice)>)) -> Result<(), String> {
    use std::collections::{BTreeMap, HashSet};
    let mut left: HashSet<&str> = names.iter().map(|s| s.as_str()).collect();
    // (search filters, pages at most)
    let mut queries: Vec<(Value, u32)> = Vec::new();
    if app == 753 {
        let mut games: BTreeMap<&str, ()> = BTreeMap::new();
        for n in names {
            if let Some((g, _)) = n.split_once('-').filter(|(g, _)| !g.is_empty() && g.bytes().all(|b| b.is_ascii_digit())) {
                games.insert(g, ());
            }
        }
        for g in games.keys() {
            queries.push((steam_item_filters(g, false), 4));
        }
    } else {
        queries.push((serde_json::json!({}), 10));
    }
    let client = web.map(|w| w.http.clone()).unwrap_or_default();
    let currency = if currency > 0 { currency } else { 1 };
    let mut first = true;
    for (filters, pages) in queries {
        let mut start = 0u32;
        for _ in 0..pages {
            if left.is_empty() {
                return Ok(());
            }
            if !first {
                tokio::time::sleep(Duration::from_millis(1300)).await;
            }
            first = false;
            // No "sort": Steam answers 500 to the one the old pages took.
            let q = serde_json::json!({
                "appid": app,
                "count": 100u32,
                "start": start,
                "filters": filters,
                "accessoryFilters": {},
                "price": {"eCurrency": currency},
            });
            let v = query_action(&client, "Search", &[q]).await?;
            let list = v.get("results").and_then(|r| r.as_array()).cloned().unwrap_or_default();
            let total = v.get("total_count").and_then(|n| n.as_u64()).unwrap_or(0) as u32;
            let page: Vec<(String, model::MarketPrice)> = list.iter().filter_map(|r| search_price(r, currency)).collect();
            for (n, _) in &page {
                left.remove(n.as_str());
            }
            if !page.is_empty() {
                found(page);
            }
            start += list.len() as u32;
            if list.is_empty() || start >= total {
                break;
            }
        }
    }
    Ok(())
}

fn search_hash_name(r: &Value) -> String {
    let d = r.get("asset_description");
    [str_of(r, "hash_name"), d.map(|d| str_of(d, "market_hash_name")).unwrap_or_default(), d.map(|d| str_of(d, "market_name")).unwrap_or_default(), str_of(r, "name")]
        .into_iter()
        .find(|s| !s.is_empty())
        .unwrap_or_default()
}

fn search_price_text(r: &Value) -> String {
    [str_of(r, "sell_price_text"), str_of(r, "strMinSellSubtotal")]
        .into_iter()
        .find(|s| !s.is_empty())
        .unwrap_or_default()
}

fn search_listing_count(r: &Value) -> u64 {
    r.get("sell_listings").and_then(num).or_else(|| r.get("cSellOrders").and_then(num)).unwrap_or(0)
}

fn search_icon(d: Option<&Value>) -> String {
    let icon = d.map(|d| str_of(d, "icon_url")).unwrap_or_default();
    if icon.is_empty() {
        String::new()
    } else if icon.starts_with("https://") {
        icon
    } else {
        format!("https://community.fastly.steamstatic.com/economy/image/{icon}/120x120")
    }
}

/// One market search result as a price, if it's in `currency`. Steam may
/// answer in another one (US dollars when signed out): that item is then left
/// for the one-at-a-time lookup.
fn search_price(r: &Value, currency: i32) -> Option<(String, model::MarketPrice)> {
    if r.get("eCurrency").and_then(num).is_some_and(|c| c as i32 != currency) {
        return None;
    }
    let name = search_hash_name(r);
    if name.is_empty() {
        return None;
    }
    let text = search_price_text(r);
    let listings = search_listing_count(r);
    if listings == 0 || text.is_empty() {
        return None;
    }
    Some((name, model::MarketPrice { lowest_sell: model::parse_money(&text), lowest: Some(text), sell_count: Some(listings), currency, ..Default::default() }))
}

pub fn parse_search(v: &serde_json::Value) -> Option<(Vec<model::MarketResult>, u32)> {
    let total = v.get("total_count")?.as_u64()? as u32;
    let list = v
        .get("results")?
        .as_array()?
        .iter()
        .filter_map(|r| {
            let d = r.get("asset_description");
            let s = |o: Option<&serde_json::Value>, k: &str| o.and_then(|o| o.get(k)).and_then(|x| x.as_str()).unwrap_or_default().to_string();
            let hash_name = search_hash_name(r);
            if hash_name.is_empty() {
                return None;
            }
            let name = Some(s(Some(r), "name")).filter(|n| !n.is_empty())
                .or_else(|| d.map(|d| str_of(d, "name")).filter(|n| !n.is_empty()))
                .unwrap_or_else(|| hash_name.clone());
            let app_name = Some(s(Some(r), "app_name")).filter(|n| !n.is_empty())
                .or_else(|| r.get("app").map(|a| str_of(a, "strName")).filter(|n| !n.is_empty()))
                .unwrap_or_default();
            Some(model::MarketResult {
                app_id: d.and_then(|d| d.get("appid")).and_then(num).unwrap_or(0) as model::AppId,
                app_name,
                name,
                hash_name: Some(hash_name)?,
                icon: search_icon(d),
                color: s(d, "name_color"),
                listings: search_listing_count(r) as u32,
                price: search_price_text(r),
            })
        })
        .collect();
    Some((list, total))
}

#[cfg(test)]
mod search_tests {
    #[test]
    fn reads_market_search() {
        let v: serde_json::Value = serde_json::from_str(r#"{"success":true,"start":0,"pagesize":30,"total_count":1234,"results":[
            {"name":"Revolution Case","hash_name":"Revolution Case","sell_listings":98765,"sell_price":45,"sell_price_text":"$0.45","app_name":"Counter-Strike 2",
             "asset_description":{"appid":730,"icon_url":"abc","name_color":"D2D2D2","type":"Base Grade Container"},"sale_price_text":"$0.43"}]}"#).unwrap();
        let (list, total) = super::parse_search(&v).unwrap();
        assert_eq!(total, 1234);
        assert_eq!((list[0].app_id, list[0].hash_name.as_str(), list[0].listings, list[0].price.as_str()), (730, "Revolution Case", 98765, "$0.45"));
        assert!(list[0].icon.ends_with("/abc/120x120"));
        assert!(super::parse_search(&serde_json::Value::Null).is_none());
    }
}

#[cfg(test)]
mod market_action_tests {
    #[test]
    fn reads_new_market_search_response() {
        let v: serde_json::Value = serde_json::from_str(r#"{"eResult":1,"start":0,"total_count":1,"results":[
            {"strHash":"Revolution Case","cSellOrders":406795,"eCurrency":1,"strMinSellSubtotal":"$0.16",
             "asset_description":{"appid":730,"icon_url":"abc","name":"Revolution Case","market_hash_name":"Revolution Case","name_color":"D2D2D2"},
             "app":{"appid":730,"strName":"Counter-Strike 2"}}]}"#).unwrap();
        let (list, total) = super::parse_search(&v).unwrap();
        assert_eq!(total, 1);
        assert_eq!((list[0].app_id, list[0].name.as_str(), list[0].hash_name.as_str()), (730, "Revolution Case", "Revolution Case"));
        assert_eq!((list[0].app_name.as_str(), list[0].price.as_str(), list[0].listings), ("Counter-Strike 2", "$0.16", 406795));
        assert!(list[0].icon.ends_with("/abc/120x120"));
        let price = super::search_price(&v["results"][0], 1).unwrap();
        assert_eq!((price.0.as_str(), price.1.lowest.as_deref(), price.1.sell_count), ("Revolution Case", Some("$0.16"), Some(406795)));
        // Dollars aren't passed off as euros.
        assert!(super::search_price(&v["results"][0], 3).is_none());
    }

    #[test]
    fn filters_steam_items_by_game() {
        assert_eq!(super::steam_item_filters("620", false), serde_json::json!({"Game": ["app_620"]}));
        assert_eq!(super::steam_item_filters("620", true), serde_json::json!({"Game": ["app_620"], "item_class": ["item_class_2"]}));
    }

    #[test]
    fn reads_new_wrapped_listings_and_buy_orders() {
        let item: serde_json::Value = serde_json::from_str(r#"{
            "listing":{"listingid":123,"price":"100","steam_fee":"5","publisher_fee":"10","currencyid":2001,"time_created":1700000000,"status":1},
            "description":{"appid":730,"name":"Case","type":"Container","icon_url":"abc","name_color":"D2D2D2","market_hash_name":"Case","amount":"2"}
        }"#).unwrap();
        let l = super::listing(&item, model::ListingStatus::Active).unwrap();
        assert_eq!((l.listing_id, l.app_id, l.you_receive, l.buyer_pays, l.currency, l.amount), (123, 730, 100, 115, 1, 2));
        assert_eq!((l.name.as_str(), l.market_hash_name.as_str(), l.status), ("Case", "Case", model::ListingStatus::Active));

        let order: serde_json::Value = serde_json::from_str(r#"{
            "order":{"buy_orderid":77,"price":"250","wallet_currency":1,"quantity":"5","quantity_remaining":"3"},
            "description":{"appid":570,"name":"Item","icon_url":"def","market_hash_name":"Item"}
        }"#).unwrap();
        let o = super::buy_order(&order).unwrap();
        assert_eq!((o.order_id, o.app_id, o.price, o.quantity, o.remaining), (77, 570, 250, 5, 3));
        assert_eq!((o.name.as_str(), o.market_hash_name.as_str(), o.icon.as_str()), ("Item", "Item", "def"));
    }

    #[test]
    fn builds_action_urls() {
        let url = super::action_url("Search", &[serde_json::json!({"strQuery":"Case"})]).unwrap();
        assert_eq!(url.path(), "/market/actions");
        let pairs: Vec<(String, String)> = url.query_pairs().map(|(k, v)| (k.into_owned(), v.into_owned())).collect();
        assert_eq!(pairs[0], ("q".into(), "Search".into()));
        assert!(pairs[1].1.contains(r#""strQuery":"Case""#));
    }
}

#[cfg(test)]
mod security_tests {
    #[tokio::test]
    async fn cookies_are_host_only_and_redirects_stay_on_steam() {
        use reqwest::cookie::CookieStore;
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let jar = super::build_cookie_jar(76561198000000001, "tok", "deadbeef", 3600);
        for host in ["steamcommunity.com", "store.steampowered.com", "help.steampowered.com"] {
            let root: reqwest::Url = format!("https://{host}/market/").parse().unwrap();
            let sub: reqwest::Url = format!("https://evil.{host}/market/").parse().unwrap();
            let cookies = jar.cookies(&root).expect("expected cookies on root host");
            let s = cookies.to_str().unwrap();
            assert!(s.contains("steamLoginSecure="));
            assert!(s.contains("sessionid="));
            assert!(s.contains("timezoneOffset="));
            assert!(jar.cookies(&sub).is_none(), "cookie must be host-only, leaked to {sub}");
        }

        for bad in [
            "https://steamcommunity.com.evil.tld/discussions/",
            "https://user@steamcommunity.com/discussions/",
            "http://steamcommunity.com/discussions/",
            "https://steamcommunity.com/app/440/../secret",
            "https://steamcommunity.com/app/440/%2e%2e/secret",
            "https://steamcommunity.com/app/440/%2E./secret",
        ] {
            assert!(super::validate_steam_url(bad, "steamcommunity.com").is_err(), "must reject {bad}");
        }
        assert!(super::validate_steam_url("https://steamcommunity.com/app/440/discussions/", "steamcommunity.com").is_ok());

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            let mut buf = [0u8; 1024];
            let _ = sock.read(&mut buf);
            let _ = sock.write_all(
                b"HTTP/1.1 302 Found\r\nLocation: https://steamcommunity.com.evil.tld/steal\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            );
        });
        let http = super::build_web_http(jar).unwrap();
        let err = http.get(format!("http://{addr}/start")).send().await.unwrap_err();
        assert!(err.is_redirect(), "expected redirect policy error, got {err}");
        srv.join().unwrap();
    }
}

/// Changes to your account when Steam misbehaves, against a local server.
#[cfg(test)]
mod write_tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// Answers every request the same way ("" = hangs up without answering)
    /// and counts them.
    async fn server(answer: &'static str) -> (String, Arc<AtomicUsize>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/market/sellitem/", listener.local_addr().unwrap());
        let count = Arc::new(AtomicUsize::new(0));
        let seen = count.clone();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let mut buf = [0; 4096];
                let n = s.read(&mut buf).await.unwrap_or(0);
                if buf[..n].starts_with(b"POST") {
                    seen.fetch_add(1, Ordering::Relaxed);
                }
                // The page a redirect leads to.
                let answer = if buf[..n].starts_with(b"GET /login/") { "HTTP/1.1 200 OK\r\nContent-Length: 6\r\n\r\n<html>" } else { answer };
                let _ = s.write_all(answer.as_bytes()).await;
            }
        });
        (url, count)
    }

    async fn change(answer: &'static str) -> (Result<Value, String>, usize, bool) {
        let (url, count) = server(answer).await;
        let web = Web::anonymous();
        let r = match web.write(web.http.post(url).body("x")).await {
            Ok(r) => write_answer(r).await,
            Err(e) => Err(e),
        };
        (r, count.load(Ordering::Relaxed), web.expired.load(Ordering::Relaxed))
    }

    #[tokio::test]
    async fn a_clear_answer_gets_through() {
        let (r, sent, expired) = change("HTTP/1.1 200 OK\r\nContent-Length: 13\r\n\r\n{\"success\":1}").await;
        assert_eq!((r, sent, expired), (Ok(serde_json::json!({"success": 1})), 1, false));
        // Steam explains refusals in the body of failed requests too.
        let (r, ..) = change("HTTP/1.1 500 x\r\nContent-Length: 16\r\n\r\n{\"strError\":\"n\"}").await;
        assert_eq!(r, Ok(serde_json::json!({"strError": "n"})));
    }

    #[tokio::test]
    async fn an_unclear_answer_is_unknown_and_never_sent_twice() {
        for answer in [
            "",
            "HTTP/1.1 500 x\r\nContent-Length: 6\r\n\r\n<html>",
            "HTTP/1.1 200 OK\r\nContent-Length: 6\r\n\r\n<html>",
            "HTTP/1.1 200 OK\r\nContent-Length: 4\r\n\r\nnull",
            // Cut off half way.
            "HTTP/1.1 200 OK\r\nContent-Length: 13\r\n\r\n{\"succ",
        ] {
            assert_eq!(change(answer).await, (Err(NO_ANSWER.into()), 1, false), "{answer}");
        }
    }

    #[tokio::test]
    async fn an_expired_session_is_said_and_renewed() {
        for answer in ["HTTP/1.1 401 x\r\nContent-Length: 0\r\n\r\n", "HTTP/1.1 302 x\r\nLocation: /login/home/?goto=x\r\nContent-Length: 0\r\n\r\n"] {
            assert_eq!(change(answer).await, (Err(SESSION_EXPIRED.into()), 1, true), "{answer}");
        }
    }

    #[tokio::test]
    async fn too_many_requests_is_not_retried() {
        assert_eq!(change("HTTP/1.1 429 x\r\nContent-Length: 0\r\n\r\n").await, (Err(BUSY.into()), 1, false));
    }

    #[tokio::test]
    async fn no_connection_means_nothing_was_sent() {
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let web = Web::anonymous();
        assert_eq!(web.write(web.http.post(format!("http://127.0.0.1:{port}/"))).await.err(), Some(NOT_SENT.into()));
    }

    /// Every POST with your session goes through [`Web::write`].
    #[test]
    fn nothing_changes_your_account_behind_writes_back() {
        let mut stack = vec![std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src")];
        let mut bad = Vec::new();
        while let Some(dir) = stack.pop() {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                    continue;
                }
                let src = std::fs::read_to_string(&p).unwrap();
                let code: String = src.split_whitespace().collect();
                // Not this test itself.
                let code = code.split("modwrite_tests{").next().unwrap_or_default();
                for (at, _) in code.match_indices("web.http.post(").chain(code.match_indices("w.http.post(")) {
                    let before = &code[..at];
                    let after: String = code[at..].chars().take(3000).collect();
                    let ok = before.ends_with(".write(") || (before.ends_with("letrequest=") && after.contains(".write(request)"));
                    // Only says you're still watching, every few seconds.
                    if !ok && !after.starts_with("web.http.post(format!(\"{COMMUNITY}/broadcast/heartbeat/") {
                        bad.push(format!("{}: {}", p.display(), after.chars().take(80).collect::<String>()));
                    }
                }
            }
        }
        assert!(bad.is_empty(), "{}", bad.join("\n"));
    }
}
