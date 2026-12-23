//! What profiles, the inventory, the Market and Steam Support show.

use super::*;

impl Online {
    pub(super) fn load_profile(&self, steam_id: SteamId, sink: &Sink) {
        let (conn, sink) = (self.conn.clone(), sink.clone());
        tokio::spawn(async move {
            let mut info = model::ProfileInfo { steam_id, ..Default::default() };
            let items: Result<CPlayerGetProfileItemsEquippedResponse, _> = conn
                .call(
                    "Player.GetProfileItemsEquipped#1",
                    &CPlayerGetProfileItemsEquippedRequest { steamid: Some(steam_id), language: Some("english".into()) },
                )
                .await;
            if let Ok(items) = items {
                let url = |i: &Option<ProfileItem>| {
                    i.as_ref().map(|i| i.image_large()).filter(|s| !s.is_empty()).map(model::art::community_item)
                };
                let movie = |i: &Option<ProfileItem>| {
                    i.as_ref().map(|i| i.movie_mp4()).filter(|s| !s.is_empty()).map(model::art::community_item)
                };
                info.background = url(&items.profile_background);
                info.background_video = movie(&items.profile_background);
                // Steam's "Full Screen" flag on the equipped background.
                info.background_full = items.profile_background.as_ref().is_some_and(|i| i.equipped_flags() & 1 != 0);
                info.mini_background = url(&items.mini_profile_background);
                info.mini_background_video = movie(&items.mini_profile_background);
                info.animated_avatar = items
                    .animated_avatar
                    .as_ref()
                    .map(|i| i.image_small())
                    .filter(|s| !s.is_empty())
                    .map(model::art::community_item);
                info.avatar_frame = items
                    .avatar_frame
                    .as_ref()
                    .map(|i| i.image_small())
                    .filter(|s| !s.is_empty())
                    .map(model::art::community_item);
            }
            let custom: Result<CPlayerGetProfileCustomizationResponse, _> = conn
                .call("Player.GetProfileCustomization#1", &CPlayerGetProfileCustomizationRequest { steamid: Some(steam_id), ..Default::default() })
                .await;
            if let Ok(c) = custom {
                info.theme = c.profile_theme.as_ref().map(|t| t.theme_id().to_string()).unwrap_or_default();
            }
            let reply = conn
                .request(emsg::CLIENT_FRIEND_PROFILE_INFO, &CMsgClientFriendProfileInfo { steamid_friend: Some(steam_id) })
                .await;
            if let Ok(r) = reply.and_then(|p| p.body::<CMsgClientFriendProfileInfoResponse>()) {
                info.real_name = r.real_name().into();
                info.summary = r.summary().into();
                info.location = [r.city_name(), r.state_name(), r.country_name()]
                    .into_iter()
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join(", ");
                info.member_since = Some(r.time_created() as u64).filter(|t| *t > 0);
            }
            (info.visibility, info.vac_banned) = public_summary(steam_id).await;
            sink(Event::Profile(info));
        });
    }

    pub(super) fn load_inventory(&self, steam_id: SteamId, app_id: AppId, context_id: u64, language: String, sink: &Sink) {
        // Someone else's: Steam's public inventory endpoint (the connection's
        // service says AccessDenied for any other account, so public
        // inventories looked private).
        if steam_id != self.me {
            self.with_web(sink, move |web, sink| async move {
                let mut inv = model::Inventory { steam_id, app_id, context_id, ..Default::default() };
                match crate::market::others_inventory(web.as_deref().ok(), steam_id, app_id, context_id, &language).await {
                    Ok((items, total)) => {
                        inv.total = total.max(items.len() as u32);
                        inv.items = items;
                    }
                    Err(e) => inv.error = Some(e),
                }
                sink(Event::Inventory(inv));
            });
            return;
        }
        let (conn, sink) = (self.conn.clone(), sink.clone());
        tokio::spawn(async move {
            let mut inv = model::Inventory { steam_id, app_id, context_id, ..Default::default() };
            let mut start = None;
            // Steam caps a page at 2000 items; stop at a sane total.
            while inv.items.len() < 20_000 {
                let req = CEconGetInventoryItemsWithDescriptionsRequest {
                    steamid: Some(steam_id),
                    appid: Some(app_id),
                    contextid: Some(context_id),
                    get_descriptions: Some(true),
                    language: Some(language.clone()),
                    start_assetid: start,
                    count: Some(2000),
                    ..Default::default()
                };
                match conn.call::<_, CEconGetInventoryItemsWithDescriptionsResponse>("Econ.GetInventoryItemsWithDescriptions#1", &req).await {
                    Ok(r) => {
                        inv.total = r.total_inventory_count();
                        let descs: HashMap<(u64, u64), &CEconItemDescription> = r.descriptions.iter().map(|d| ((d.classid(), d.instanceid()), d)).collect();
                        for a in &r.assets {
                            let Some(d) = descs.get(&(a.classid(), a.instanceid())) else { continue };
                            inv.items.push(econ_item(steam_id, a, d));
                        }
                        if r.more_items() && r.last_assetid() != 0 {
                            start = Some(r.last_assetid());
                        } else {
                            break;
                        }
                    }
                    Err(net::Error::EResult(code, _)) if code == eresult::ACCESS_DENIED => {
                        inv.error = Some("private".into());
                        break;
                    }
                    Err(e) => {
                        inv.error = Some(e.to_string());
                        break;
                    }
                }
            }
            if inv.total == 0 {
                inv.total = inv.items.len() as u32;
            }
            sink(Event::Inventory(inv));
        });
    }

    /// Run `f` with the signed-in web session (made on first use).
    pub(super) fn with_web<F, Fut>(&self, sink: &Sink, f: F)
    where
        F: FnOnce(Result<std::sync::Arc<crate::market::Web>, String>, Sink) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = ()> + Send + 'static,
    {
        let (conn, sink, me, refresh, cache) = (self.conn.clone(), sink.clone(), self.me, self.refresh_token.clone(), self.web.clone());
        tokio::spawn(async move {
            let web = crate::market::web(&conn, me, &refresh, &cache).await;
            if let Err(e) = &web {
                tracing::warn!("web sign-in: {e}");
            }
            f(web, sink).await;
        });
    }

    pub(super) fn load_inventory_apps(&self, steam_id: SteamId, sink: &Sink) {
        self.with_web(sink, move |web, sink| async move {
            let (result, rules) = crate::market::inventory_apps(web.as_deref().ok(), steam_id).await;
            if let Some(rules) = rules {
                sink(Event::FeeRules(rules));
            }
            if let Err(e) = &result {
                tracing::info!("inventory list for {steam_id}: {e}");
            }
            sink(Event::InventoryApps { steam_id, result });
        });
    }

    pub(super) fn market_price(&self, app_id: AppId, hash_name: String, currency: i32, country: String, full: bool, sink: &Sink) {
        self.with_web(sink, move |web, sink| async move {
            let result = crate::market::price(web.as_deref().ok(), app_id, &hash_name, currency, &country, full).await;
            sink(Event::MarketPrice { app_id, hash_name, result });
        });
    }

    pub(super) fn sell_item(&self, app_id: AppId, context_id: u64, asset_id: u64, amount: u64, receive: u64, sink: &Sink) {
        self.with_web(sink, move |web, sink| async move {
            let result = match web {
                Ok(w) => crate::market::sell(&w, app_id, context_id, asset_id, amount, receive).await,
                Err(e) => Err(e),
            };
            sink(Event::ItemListed { asset_id, result });
        });
    }

    pub(super) fn trade_offers(&self, language: String, sink: &Sink) {
        let conn = self.conn.clone();
        self.with_web(sink, move |web, sink| async move {
            let result = match web {
                Ok(w) => crate::trade::offers(&w, &language).await,
                Err(e) => Err(e),
            };
            // Names and avatars for partners who aren't your friends.
            if let Ok(o) = &result {
                let mut ids: Vec<SteamId> = o.received.iter().chain(o.sent.iter()).map(|x| x.partner).collect();
                ids.sort_unstable();
                ids.dedup();
                if !ids.is_empty() {
                    let _ = conn.send(emsg::CLIENT_REQUEST_FRIEND_DATA, &CMsgClientRequestFriendData { persona_state_requested: Some(PERSONA_FLAGS), friends: ids });
                }
            }
            sink(Event::TradeOffers(result));
        });
    }

    pub(super) fn my_listings(&self, sink: &Sink) {
        self.with_web(sink, move |web, sink| async move {
            let result = match web {
                Ok(w) => crate::market::my_listings(&w).await,
                Err(e) => Err(e),
            };
            sink(Event::MyListings(result));
        });
    }

    pub(super) fn load_notifications(&self, sink: &Sink) {
        tokio::spawn(Online::fetch_notifications(self.conn.clone(), sink.clone()));
    }

    pub(super) async fn fetch_notifications(conn: Connection, sink: Sink) {
        let req = proto::webui::CSteamNotificationGetSteamNotificationsRequest { include_hidden: Some(false), include_read: Some(true), ..Default::default() };
        match conn.call::<_, proto::webui::CSteamNotificationGetSteamNotificationsResponse>("SteamNotification.GetSteamNotifications#1", &req).await {
            Ok(r) => {
                let mut items: Vec<model::Notification> = r.notifications.iter().map(crate::notify::convert).collect();
                items.sort_by_key(|n| std::cmp::Reverse(n.time));
                sink(Event::Notifications(model::Notifications {
                    unread: r.unread_count.unwrap_or_else(|| items.iter().filter(|n| !n.read).count() as u32),
                    items,
                    pending_gifts: r.pending_gift_count(),
                    pending_friends: r.pending_friend_count(),
                    confirmations: r.confirmation_count().max(0) as u32,
                }));
            }
            Err(e) => tracing::warn!("notifications: {e}"),
        }
    }

    pub(super) fn mark_read(&self, ids: Vec<u64>, sink: &Sink) {
        let req = proto::webui::CSteamNotificationMarkNotificationsReadNotification {
            mark_all_read: Some(ids.is_empty()),
            notification_ids: ids,
            ..Default::default()
        };
        if let Err(e) = self.conn.notify_service("SteamNotification.MarkNotificationsRead#1", &req) {
            tracing::warn!("mark read: {e}");
        }
        // Reload once Steam has applied it, so the counts are right.
        let (st, sink) = (self.conn.clone(), sink.clone());
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(800)).await;
            Online::fetch_notifications(st, sink).await;
        });
    }

    pub(super) fn support_tickets(&self, sink: &Sink) {
        self.with_web(sink, move |web, sink| async move {
            let result = match web {
                Ok(w) => match crate::market::page(&w, "https://help.steampowered.com/en/wizard/HelpRequests").await {
                    Ok(body) => {
                        Ok(crate::support::parse_tickets(&body))
                    }
                    Err(e) => Err(e),
                },
                Err(e) => Err(e),
            };
            sink(Event::SupportTickets(result));
        });
    }

    pub(super) fn support_ticket(&self, id: String, url: String, sink: &Sink) {
        self.with_web(sink, move |web, sink| async move {
            let result = match web {
                Ok(w) => match validate_support_ticket_url(&url) {
                    Ok(valid) => crate::market::page(&w, valid.as_str()).await.map(|b| crate::support::parse_messages(&b)),
                    Err(e) => Err(e),
                },
                Err(e) => Err(e),
            };
            sink(Event::SupportTicket { id, result });
        });
    }

    pub(super) fn cancel_listing(&self, listing_id: u64, sink: &Sink) {
        self.with_web(sink, move |web, sink| async move {
            let result = match web {
                Ok(w) => crate::market::cancel_listing(&w, listing_id).await,
                Err(e) => Err(e),
            };
            sink(Event::ListingCancelled { listing_id, result });
        });
    }

    pub(super) fn cancel_buy_order(&self, order_id: u64, sink: &Sink) {
        self.with_web(sink, move |web, sink| async move {
            let result = match web {
                Ok(w) => crate::market::cancel_buy_order(&w, order_id).await,
                Err(e) => Err(e),
            };
            sink(Event::BuyOrderCancelled { order_id, result });
        });
    }

    pub(super) fn load_achievement_progress(&self, app_ids: Vec<AppId>, sink: &Sink) {
        let (conn, sink, me) = (self.conn.clone(), sink.clone(), self.me);
        tokio::spawn(async move {
            let req = CPlayerGetAchievementsProgressRequest { steamid: Some(me), language: Some("english".into()), appids: app_ids, ..Default::default() };
            match conn.call::<_, CPlayerGetAchievementsProgressResponse>("Player.GetAchievementsProgress#1", &req).await {
                Ok(r) => sink(Event::AchievementProgress(r.achievement_progress.iter().map(|a| (a.appid() as AppId, a.unlocked(), a.total())).collect())),
                Err(e) => tracing::debug!("achievement progress: {e}"),
            }
        });
    }

    pub(super) fn load_achievements(&self, app_id: AppId, language: String, sink: &Sink) {
        let (conn, sink, me) = (self.conn.clone(), sink.clone(), self.me);
        tokio::spawn(async move {
            let schema = conn
                .call::<_, CPlayerGetGameAchievementsResponse>("Player.GetGameAchievements#1", &CPlayerGetGameAchievementsRequest { appid: Some(app_id), language: Some(language), hash_only: Some(false) })
                .await;
            let mine = conn.call::<_, CPlayerGetUserAchievementsResponse>("Player.GetUserAchievements#1", &CPlayerGetUserAchievementsRequest { steamid: Some(me), appid: Some(app_id) }).await;
            let result = match schema {
                Err(e) => Err(e.to_string()),
                Ok(schema) => {
                    let unlocked: HashMap<u32, u64> = mine.map(|m| m.achievements.iter().filter(|a| a.unlocked()).map(|a| (a.internal_key(), a.unlock_time() as u64)).collect()).unwrap_or_default();
                    let image = |file: &str| if file.is_empty() { String::new() } else { format!("https://shared.akamai.steamstatic.com/community_assets/images/apps/{app_id}/{file}") };
                    Ok(schema
                        .achievements
                        .iter()
                        .filter(|a| !a.archived())
                        .map(|a| model::Achievement {
                            name: a.localized_name().to_string(),
                            description: a.localized_desc().to_string(),
                            icon: image(a.icon()),
                            icon_gray: image(a.icon_gray()),
                            hidden: a.hidden(),
                            unlocked: unlocked.contains_key(&a.internal_key()),
                            unlock_time: unlocked.get(&a.internal_key()).copied().unwrap_or(0),
                            global_percent: a.player_percent_unlocked().parse().unwrap_or(0.0),
                        })
                        .collect())
                }
            };
            sink(Event::Achievements { app_id, result });
        });
    }

    pub(super) fn load_player_games(&self, steam_id: SteamId, language: String, sink: &Sink) {
        let (conn, sink) = (self.conn.clone(), sink.clone());
        tokio::spawn(async move {
            let req = CPlayerGetOwnedGamesRequest {
                steamid: Some(steam_id),
                include_appinfo: Some(true),
                include_played_free_games: Some(true),
                language: Some(language),
                ..Default::default()
            };
            let result = match conn.call::<_, CPlayerGetOwnedGamesResponse>("Player.GetOwnedGames#1", &req).await {
                // Steam answers a private profile with an empty reply.
                Ok(r) if r.game_count.is_none() && r.games.is_empty() => Err("private".to_string()),
                Ok(r) => Ok(r
                    .games
                    .iter()
                    .map(|g| model::PlayerGame {
                        app_id: g.appid() as AppId,
                        name: g.name().to_string(),
                        playtime_minutes: g.playtime_forever().max(0) as u64,
                        playtime_2weeks: g.playtime_2weeks().max(0) as u64,
                        last_played: Some(g.rtime_last_played() as u64).filter(|t| *t > 0),
                        icon: Some(g.img_icon_url().to_string()).filter(|s| !s.is_empty()),
                    })
                    .collect()),
                Err(net::Error::EResult(code, _)) if code == eresult::ACCESS_DENIED => Err("private".to_string()),
                Err(e) => Err(e.to_string()),
            };
            sink(Event::PlayerGames { steam_id, result });
        });
    }
}

pub(super) fn econ_item(owner: SteamId, a: &CEconAsset, d: &CEconItemDescription) -> model::InventoryItem {
    let color = |c: &str| Some(c.trim_start_matches('#').to_string()).filter(|c| !c.is_empty());
    model::InventoryItem {
        asset_id: a.assetid(),
        class_id: a.classid(),
        amount: a.amount().max(1) as u64,
        name: if d.name().is_empty() { d.market_name().to_string() } else { d.name().to_string() },
        kind: d.r#type().to_string(),
        name_color: color(d.name_color()),
        background: color(d.background_color()),
        icon: d.icon_url().to_string(),
        icon_large: Some(d.icon_url_large().to_string()).filter(|s| !s.is_empty()),
        tradable: d.tradable(),
        marketable: d.marketable(),
        market_hash_name: d.market_hash_name().to_string(),
        description: d.descriptions.iter().filter(|l| !l.value().trim().is_empty()).map(|l| (l.value().to_string(), color(l.color()))).collect(),
        tags: d
            .tags
            .iter()
            .map(|t| (t.localized_category_name().to_string(), t.localized_tag_name().to_string(), color(t.color())))
            .collect(),
        actions: d
            .actions
            .iter()
            .map(|x| (x.name().to_string(), x.link().replace("%owner_steamid%", &owner.to_string()).replace("%assetid%", &a.assetid().to_string())))
            .collect(),
        context_id: a.contextid(),
        owner_notes: d.owner_descriptions.iter().map(|l| l.value().trim().to_string()).filter(|v| !v.is_empty()).collect(),
        trade_hold_days: d.market_tradable_restriction().max(0) as u32,
        market_hold_days: d.market_marketable_restriction().max(0) as u32,
        commodity: d.commodity(),
        market_fee: d.market_fee().parse().ok(),
        owner_actions: d.owner_actions.iter().map(|x| (x.name().to_string(), x.link().replace("%owner_steamid%", &owner.to_string()).replace("%assetid%", &a.assetid().to_string()))).collect(),
    }
}

/// A profile's community visibility, from its public XML summary.
/// Visibility and VAC status from the profile's public XML summary.
pub(super) async fn public_summary(steam_id: SteamId) -> (model::Visibility, bool) {
    static HTTP: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    let http = HTTP.get_or_init(|| reqwest::Client::builder().timeout(Duration::from_secs(10)).build().unwrap_or_default());
    let url = format!("https://steamcommunity.com/profiles/{steam_id}/?xml=1");
    let Ok(body) = async { http.get(url).send().await?.text().await }.await else { return (model::Visibility::Unknown, false) };
    let tag = |name: &str| -> Option<String> {
        let open = format!("<{name}>");
        let start = body.find(&open)? + open.len();
        let end = body[start..].find('<')? + start;
        Some(body[start..end].trim().to_string())
    };
    let vis = match tag("visibilityState").as_deref() {
        Some("3") => model::Visibility::Public,
        Some("2") => model::Visibility::FriendsOnly,
        Some("1") => model::Visibility::Private,
        _ => model::Visibility::Unknown,
    };
    (vis, tag("vacBanned").as_deref() == Some("1"))
}

pub(super) fn validate_support_ticket_url(url: &str) -> Result<reqwest::Url, String> {
    crate::market::validate_steam_url(url, "help.steampowered.com").map_err(|_| "not a Steam Support link".to_string())
}

#[cfg(test)]
mod support_url_tests {
    #[test]
    fn support_ticket_url_rejects_traversal_and_bad_origins() {
        for bad in [
            "https://help.steampowered.com/en/%2e%2e/admin",
            "https://help.steampowered.com/en/../admin",
            "https://help.steampowered.com.evil.tld/en/",
            "https://user@help.steampowered.com/en/",
            "http://help.steampowered.com/en/",
        ] {
            assert!(super::validate_support_ticket_url(bad).is_err(), "must reject {bad}");
        }
        assert!(super::validate_support_ticket_url("https://help.steampowered.com/en/wizard/HelpRequest/HT-1234").is_ok());
    }
}
