//! The demo's made-up account: answers what the buttons ask of Steam, and
//! remembers it until the app closes. Nothing leaves this PC.
//!
//! [`Account::answer`] lists every command on purpose, without a catch-all: a
//! new one doesn't compile until it's decided what it does here, so no button
//! can end up doing nothing. What can't be acted out says so.

use client::{ChatTarget, Command, Event, State, hub, screenshots};
use model::{Persona, Relationship, SteamId};

/// Shown for what needs a real account.
const NO: &str = "The demo has no Steam account, so this can't be tried here.";

fn no<T>() -> Result<T, String> {
    Err(NO.into())
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

pub struct Account {
    /// What the app has been told, so answers start from it.
    state: State,
    next_id: u64,
    /// A download was touched: it now moves along at the speed it shows.
    downloading: bool,
}

/// What to do with a command.
enum Answer {
    Events(Vec<Event>),
    /// The real engine handles this one, signed out (signing in, voice…).
    Pass(Command),
}

/// Take the app's commands until it closes.
pub async fn run(mut commands: client::Commands, mut account: Account, engine: client::Client, tx: std::sync::mpsc::Sender<Event>, wake: impl Fn()) {
    let store = store::StoreClient::default();
    loop {
        let command = if account.moving() {
            tokio::time::timeout(std::time::Duration::from_secs(1), commands.recv()).await
        } else {
            Ok(commands.recv().await)
        };
        let events = match command {
            Err(_) => account.tick(),
            Ok(None) => return,
            Ok(Some(c)) => match account.answer(c) {
                Answer::Events(e) => e,
                Answer::Pass(c) => {
                    engine.send(c);
                    continue;
                }
            },
        };
        for mut e in events {
            if let Event::Cart(lines) = &mut e {
                price(&store, lines).await;
            }
            account.state.apply(&e);
            let _ = tx.send(e);
        }
        wake();
    }
}

/// What newly added lines cost, from the public store.
async fn price(store: &store::StoreClient, lines: &mut [model::CartLine]) {
    use store::offers::OfferKind;
    for l in lines.iter_mut().filter(|l| l.price.is_empty()) {
        let (kind, id) = if l.bundle_id != 0 { (OfferKind::Bundle, l.bundle_id) } else { (OfferKind::Package, l.package_id) };
        if let Ok(o) = store.offer(kind, id).await {
            l.price = o.price;
        }
    }
}

impl Account {
    pub fn new(told: &[Event]) -> Self {
        let mut state = State::default();
        told.iter().for_each(|e| state.apply(e));
        Self { state, next_id: 1_000_000, downloading: false }
    }

    fn id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    /// The download that's running, not waiting or finished.
    fn active(&self) -> Option<&model::DownloadStatus> {
        self.state.downloads.values().find(|d| d.phase == model::DownloadPhase::Downloading)
    }

    fn moving(&self) -> bool {
        self.downloading && self.active().is_some_and(|d| !d.paused && d.disk_done < d.disk_total)
    }

    fn tick(&mut self) -> Vec<Event> {
        let Some(mut d) = self.active().cloned() else { return Vec::new() };
        d.downloaded = (d.downloaded + d.speed).min(d.download_total);
        d.disk_done = (d.disk_done + d.speed).min(d.disk_total);
        vec![Event::Download(d)]
    }

    fn start(&self, app_id: u32) -> Event {
        let total = 2_000_000_000;
        let done = (self.state.set_aside.get(&app_id).copied().unwrap_or(0.0) as f64 * total as f64) as u64;
        Event::Download(model::DownloadStatus {
            app_id,
            phase: model::DownloadPhase::Downloading,
            downloaded: done,
            download_total: total,
            disk_done: done,
            disk_total: total,
            speed: 3_200_000,
            ..Default::default()
        })
    }

    fn pause(&mut self, app_id: u32, paused: bool) -> Vec<Event> {
        self.downloading = true;
        let Some(d) = self.state.downloads.get(&app_id) else { return Vec::new() };
        vec![Event::Download(model::DownloadStatus { paused, ..d.clone() })]
    }

    fn persona(&self, id: SteamId, change: impl FnOnce(&mut Persona)) -> Vec<Event> {
        let mut p = self.state.personas.get(&id).cloned().unwrap_or(Persona { steam_id: id, ..Default::default() });
        change(&mut p);
        vec![Event::Personas(vec![p])]
    }

    fn friends(&self, id: SteamId, now: Option<Relationship>) -> Vec<Event> {
        let mut all = self.state.friends.clone();
        match now {
            Some(r) => all.insert(id, r),
            None => all.remove(&id),
        };
        vec![Event::Friends(all.into_iter().collect())]
    }

    fn say(&mut self, to: ChatTarget, text: String) -> Vec<Event> {
        let (from, ordinal, time) = (self.state.steam_id, self.id() as u32, now());
        vec![match to {
            ChatTarget::Friend(friend) => {
                let (plain, invite) = model::chat::parse(&text);
                Event::Message(model::ChatMessage { friend, from, text: plain, time, invite, raw: text, ordinal, reactions: Vec::new() })
            }
            ChatTarget::Group { group, room } => Event::GroupMessage(model::GroupMessage { group, room, sender: from, text, time: time as u32, ordinal, reactions: Vec::new() }),
        }]
    }

    fn cart(&self, change: impl FnOnce(&mut Vec<model::CartLine>)) -> Vec<Event> {
        let mut lines = self.state.cart.clone().unwrap_or_default();
        change(&mut lines);
        vec![Event::Cart(lines)]
    }

    fn cart_add(&mut self, package_id: u32, bundle_id: u32, gift: bool, to: Option<SteamId>) -> Vec<Event> {
        let line_item_id = self.id();
        self.cart(|lines| {
            let price = lines.iter().find(|l| l.package_id == package_id && l.bundle_id == bundle_id).map(|l| l.price.clone()).unwrap_or_default();
            lines.push(model::CartLine { line_item_id, package_id, price, gift_to: to.map(model::account_id), is_gift: gift || to.is_some(), bundle_id });
        })
    }

    fn comments(&self, steam_id: SteamId, change: impl FnOnce(&mut model::Comments)) -> Vec<Event> {
        let mut c = self.state.comments.get(&steam_id).cloned().and_then(Result::ok).unwrap_or_default();
        change(&mut c);
        c.total = c.items.len() as u32;
        vec![Event::Comments { steam_id, result: Ok(c) }]
    }

    fn profile(&self, what: model::ProfileSave, change: impl FnOnce(&mut model::ProfileEdit, &mut model::ProfileInfo)) -> Vec<Event> {
        let me = self.state.steam_id;
        let mut edit = self.state.profile_edit.clone().and_then(Result::ok).unwrap_or_default();
        let mut info = self.state.profiles.get(&me).cloned().unwrap_or(model::ProfileInfo { steam_id: me, ..Default::default() });
        change(&mut edit, &mut info);
        vec![Event::ProfileSaved { what, result: Ok(()) }, Event::ProfileEdit(Ok(edit)), Event::Profile(info)]
    }

    fn clan(&self, group: SteamId, now: client::community_actions::ClanRelationship) -> Vec<Event> {
        let mut all = self.state.clans.clone();
        all.insert(group, now);
        vec![Event::Clans(all.into_iter().collect()), Event::Hub(hub::Response::GroupChanged { group, result: Ok(()) })]
    }

    fn wish_order(&self, app_id: u32, to: usize) -> Vec<Event> {
        let mut list = self.state.wishlist.clone().unwrap_or_default();
        if let Some(i) = list.iter().position(|w| w.0 == app_id) {
            let one = list.remove(i);
            list.insert(to.min(list.len()), one);
        }
        vec![Event::Wishlist(list)]
    }

    fn answer(&mut self, command: Command) -> Answer {
        use Command as C;
        let me = self.state.steam_id;
        let s = &self.state;
        Answer::Events(match command {
            // The real sign-in, for trying it from the demo.
            c @ (C::LoginPassword { .. } | C::LoginQr | C::LoginSaved { .. } | C::StartOffline { .. } | C::SubmitCode(_) | C::CancelLogin) => return Answer::Pass(c),
            // Acted out by the engine when signed out.
            c @ (C::ChatAdmin { .. } | C::Voice(_)) => return Answer::Pass(c),
            // A saved account is real: the demo leaves those alone.
            C::ForgetAccount { .. } => vec![Event::StoreError(NO.into())],
            C::LogOut => vec![Event::LoggedOut { reason: "Logged out".into() }],
            C::GoOnline => vec![Event::Link(client::Link::Online)],
            C::GoOffline => vec![Event::Link(client::Link::Offline), Event::Idle(Default::default())],

            // Games.
            C::Launch { app_id, .. } | C::LaunchWithoutCloud { app_id, .. } => vec![Event::GameStarted { app_id }],
            C::StopGame { app_id } => vec![Event::GameStopped { app_id }],
            C::CloudSync { app_id, .. } => vec![Event::CloudReport { report: model::CloudReport { app_id, finished: now(), ..Default::default() }, held_launch: None }],
            C::VerifyGame { game, .. } => vec![Event::VerifyFinished { app_id: game.app_id, result: no() }],
            C::IdleStart { app_ids, duration, pause_on_launch } => {
                vec![Event::Idle(client::IdleStatus { games: app_ids.into_iter().map(|a| (a, 0)).collect(), duration, pause_on_launch, ..Default::default() })]
            }
            C::IdleGames { app_ids } => {
                let games = app_ids.into_iter().map(|a| (a, s.idle.games.iter().find(|g| g.0 == a).map_or(0, |g| g.1))).collect();
                vec![Event::Idle(client::IdleStatus { games, ..s.idle.clone() })]
            }
            C::IdleOptions { pause_on_launch, duration } => vec![Event::Idle(client::IdleStatus { pause_on_launch, duration, ..s.idle.clone() })],
            C::IdleStop => vec![Event::Idle(Default::default())],
            C::ActivateKey { .. } => vec![Event::KeyActivated(no())],
            C::RequestFreeLicense { app_id } => {
                let mut apps: Vec<_> = s.apps.iter().flat_map(|a| a.values().cloned()).collect();
                if !apps.iter().any(|a| a.app_id == app_id) {
                    let name = s.app_names.get(&app_id).cloned().unwrap_or_else(|| format!("App {app_id}"));
                    apps.push(model::OwnedApp { app_id, name, kind: "game".into(), categories: vec![2], ..Default::default() });
                }
                vec![Event::Apps(apps), Event::FreeLicense { app_id, result: Ok(()) }]
            }
            // About games running or installed on this PC: the demo has none.
            C::CloudSettings { .. } | C::AttachGame { .. } | C::JoinRunningGame { .. } | C::InviteToLobby { .. } | C::CancelVerify { .. } => Vec::new(),

            // Downloads.
            C::Install(req) => {
                self.downloading = true;
                let app = req.app_id;
                let waiting = self.state.download_queue.contains(&app) || self.active().is_some_and(|d| d.app_id == app);
                match self.active() {
                    _ if waiting => Vec::new(),
                    None => vec![self.start(app)],
                    Some(_) => vec![Event::DownloadQueue(self.state.download_queue.iter().copied().chain([app]).collect())],
                }
            }
            C::PauseDownload { app_id } => self.pause(app_id, true),
            C::ResumeDownload { app_id } => self.pause(app_id, false),
            C::CancelDownload { app_id } => {
                self.downloading = true;
                let mut queue = self.state.download_queue.clone();
                queue.retain(|a| *a != app_id);
                let mut out = Vec::new();
                if self.active().is_some_and(|d| d.app_id == app_id) {
                    // As the engine reports a cancelled one.
                    out.push(Event::DownloadFinished { app_id, result: Err("Cancelled".into()) });
                    if !queue.is_empty() {
                        out.push(self.start(queue.remove(0)));
                    }
                }
                out.push(Event::DownloadQueue(queue));
                out
            }
            C::MoveDownload { app_id, to } => {
                let mut queue = s.download_queue.clone();
                queue.retain(|a| *a != app_id);
                queue.insert(to.min(queue.len()), app_id);
                vec![Event::DownloadQueue(queue)]
            }
            C::DownloadNow { app_id } => {
                self.downloading = true;
                let mut queue = self.state.download_queue.clone();
                queue.retain(|a| *a != app_id);
                let mut out = Vec::new();
                if let Some(d) = self.active().filter(|d| d.app_id != app_id) {
                    queue.insert(0, d.app_id);
                    out.push(Event::DownloadStopped { app_id: d.app_id });
                }
                out.push(Event::DownloadQueue(queue));
                out.push(self.start(app_id));
                out
            }
            C::ProbeRegions => {
                let ping = 18 + (self.id() % 7) as u32;
                let region = |cell_id, name: &str, code: &str, more| model::DownloadRegion { cell_id, name: name.into(), code: code.into(), load: 20 + more / 4, ping_ms: Some(ping + more), ..Default::default() };
                vec![Event::Regions(vec![region(5, "Frankfurt", "fra", 0), region(14, "Paris", "par", 9), region(4, "London", "lhr", 15), region(65, "Buenos Aires", "eze", 190)])]
            }
            C::DownloadRegion { .. } | C::DownloadLimits { .. } | C::UpdateHours(_) => Vec::new(),

            // Friends and chat.
            C::SetPersonaState(state) => self.persona(me, |p| p.state = state),
            C::AddFriend { steam_id } => {
                let accepts = s.friends.get(&steam_id) == Some(&Relationship::RequestRecipient);
                self.friends(steam_id, Some(if accepts { Relationship::Friend } else { Relationship::RequestInitiator }))
            }
            C::RemoveFriend { steam_id } => self.friends(steam_id, None),
            C::SetNickname { steam_id, nickname } => self.persona(steam_id, |p| p.nickname = nickname.filter(|n| !n.is_empty())),
            C::BlockFriend { steam_id, block } => vec![Event::Blocked { steam_id, result: Ok(block) }],
            C::QueryServer { addr } => vec![Event::ServerInfo { addr, result: no() }],
            C::Typing { .. } => Vec::new(),
            C::SendMessage { to, text } => self.say(ChatTarget::Friend(to), text),
            C::SendChat { to, text } => self.say(to, text),
            C::SendGroupMessage { group, room, text } => self.say(ChatTarget::Group { group, room }, text),
            C::SendChatImage { to, .. } => {
                let mut out = self.say(to, model::chat::image("https://shared.akamai.steamstatic.com/store_item_assets/steam/apps/620/header.jpg", 460, 215));
                out.push(Event::ChatImageSent { to, result: Ok(()) });
                out
            }
            C::ReactToMessage { to, time, ordinal, reaction, sticker, add } => vec![Event::MessageReaction { to, time, ordinal, reactor: me, reaction, sticker, add }],
            C::ReportMessage { .. } => vec![Event::MessageReported(Ok(()))],
            C::LoadHistory { friend } => vec![Event::History { friend, messages: s.chats.get(&friend).cloned().unwrap_or_default() }],
            C::LoadChatGroups => s.chat_groups.clone().map(Event::ChatGroups).into_iter().collect(),
            C::LoadGroupHistory { group, room, before } => vec![Event::GroupHistory { group, room, result: Ok((Vec::new(), false)), older: before.is_some() }],
            C::AckGroupRoom { group, room, .. } => vec![Event::GroupRoomRead { group, room }],
            C::CreateChatGroup { name, partner, invitees } => {
                let id = self.id();
                let mut groups = self.state.chat_groups.clone().and_then(Result::ok).unwrap_or_default();
                let room = model::ChatRoom { id: id * 10, name: "Home".into(), ..Default::default() };
                groups.push(model::ChatGroup { id, name, default_room: room.id, active_members: 1, rooms: vec![room], ..Default::default() });
                let members = [me].into_iter().chain(partner).chain(invitees).collect();
                vec![Event::ChatGroupMembers(vec![(id, members)]), Event::ChatGroups(Ok(groups)), Event::ChatGroupCreated(Ok(id))]
            }
            C::InviteToChatGroup { .. } => Vec::new(),
            C::LeaveChatGroup { group } => {
                let mut groups = s.chat_groups.clone().and_then(Result::ok).unwrap_or_default();
                groups.retain(|g| g.id != group);
                vec![Event::ChatGroups(Ok(groups))]
            }
            C::LoadEmoticons => s.emoticons.clone().map(Event::Emoticons).into_iter().collect(),
            C::LoadTradeLink { .. } => vec![Event::TradeLink(Ok("https://steamcommunity.com/tradeoffer/new/?partner=1&token=demo".into()))],
            C::VoiceConnectionTest => vec![Event::VoiceConnectionTest(no())],
            C::LoadQuickInvite { .. } => vec![Event::QuickInvite(Ok(model::QuickInvite { link: "https://s.team/p/demo/demo".into(), expires: now() as u32 + 30 * 86_400 }))],
            C::RedeemQuickInvite { steam_id, .. } => vec![Event::QuickInviteRedeemed { steam_id, result: no() }],
            C::SearchUsers { text, page } => {
                let q = text.to_lowercase();
                let users: Vec<_> = s
                    .personas
                    .values()
                    .filter(|p| p.steam_id != me && p.name.to_lowercase().contains(&q))
                    .map(|p| model::FoundUser { steam_id: p.steam_id, name: p.name.clone(), ..Default::default() })
                    .collect();
                vec![Event::UserSearch(Ok(model::UserSearch { text, page, total: users.len() as u32, users }))]
            }

            // Profiles.
            C::LoadProfile { steam_id } => vec![Event::Profile(s.profiles.get(&steam_id).cloned().unwrap_or(model::ProfileInfo { steam_id, ..Default::default() }))],
            C::LoadPersonas { ids } => vec![Event::Personas(ids.iter().filter_map(|i| s.personas.get(i).cloned()).collect())],
            C::LoadProfileEdit { .. } => vec![Event::ProfileEdit(s.profile_edit.clone().unwrap_or_else(no))],
            C::SaveProfileInfo(e) => {
                let mut out = vec![Event::AccountInfo { persona_name: e.persona_name.clone(), country: s.country.clone() }];
                out.extend(self.persona(me, |p| p.name = e.persona_name.clone()));
                out.extend(self.profile(model::ProfileSave::Info, |edit, info| {
                    info.real_name = e.real_name.clone();
                    info.summary = e.summary.clone();
                    // Saved elsewhere on the page.
                    *edit = model::ProfileEdit { privacy: edit.privacy, theme: edit.theme.clone(), equipped: edit.equipped, background_full: edit.background_full, favorite_badge: edit.favorite_badge, ..*e };
                }));
                out
            }
            C::SaveProfilePrivacy(p) => self.profile(model::ProfileSave::Privacy, |edit, _| edit.privacy = p),
            C::UploadAvatar { .. } => vec![Event::ProfileSaved { what: model::ProfileSave::Avatar, result: no() }],
            C::EquipProfileItem { kind, id } => self.profile(model::ProfileSave::Item, |edit, _| {
                if let Some(slot) = edit.equipped.get_mut(kind as usize) {
                    *slot = id;
                }
            }),
            C::SetProfileTheme(theme) => self.profile(model::ProfileSave::Theme, |edit, info| {
                info.theme = theme.clone();
                edit.theme = theme;
            }),
            C::SetBackgroundFullScreen { full, .. } => self.profile(model::ProfileSave::Item, |edit, info| {
                edit.background_full = full;
                info.background_full = full;
            }),
            C::SetFavoriteBadge { badge } => self.profile(model::ProfileSave::Item, |edit, _| edit.favorite_badge = badge),
            C::LoadLocations { country, state } => vec![Event::Locations { country, state, result: no() }],
            C::LoadComments { steam_id, .. } => self.comments(steam_id, |_| {}),
            C::PostComment { steam_id, text } => {
                let id = self.id();
                let html = text.replace('&', "&amp;").replace('<', "&lt;").replace('\n', "<br>");
                let name = self.state.persona(me).name;
                let mut out = vec![Event::CommentPosted { steam_id, result: Ok(()) }];
                out.extend(self.comments(steam_id, |c| c.items.insert(0, model::Comment { id, author: me, name, avatar: None, time: now(), html })));
                out
            }
            C::DeleteComment { steam_id, comment_id } => self.comments(steam_id, |c| c.items.retain(|x| x.id != comment_id)),
            C::LoadBadges { steam_id } => vec![Event::Badges { steam_id, result: s.badges.get(&steam_id).cloned().unwrap_or_else(no) }],
            C::LoadBadge { url } => vec![Event::Badge { result: s.badge_pages.get(&url).cloned().unwrap_or_else(no), url }],
            C::CraftBadge { app_id, .. } => vec![Event::BadgeCrafted { app_id, result: no() }],
            C::LoadProfileFriends { steam_id } => {
                let mine = || Ok(s.friends.iter().filter(|f| *f.1 == Relationship::Friend).map(|f| *f.0).collect());
                vec![Event::ProfileFriends { steam_id, result: s.profile_friends.get(&steam_id).cloned().unwrap_or_else(|| if steam_id == me { mine() } else { Ok(vec![me]) }) }]
            }
            C::LoadProfileReviews { steam_id } => vec![Event::ProfileReviews { steam_id, result: s.profile_reviews.get(&steam_id).cloned().unwrap_or(Ok(Vec::new())) }],
            C::LoadProfileGroups { steam_id } => vec![Event::ProfileGroups { steam_id, result: s.profile_groups.get(&steam_id).cloned().unwrap_or(Ok(Vec::new())) }],
            C::LoadPlayerGames { steam_id, .. } => vec![Event::PlayerGames { steam_id, result: s.player_games.get(&steam_id).cloned().unwrap_or_else(no) }],
            C::LoadAchievements { app_id, .. } => vec![Event::Achievements { app_id, result: s.achievement_list.get(&app_id).cloned().unwrap_or(Ok(Vec::new())) }],
            C::LoadAchievementProgress { app_ids } => vec![Event::AchievementProgress(app_ids.iter().filter_map(|a| s.achievements.get(a).map(|(n, of)| (*a, *n, *of))).collect())],
            C::LoadAppNames { ids } => vec![Event::AppNames(ids.iter().filter_map(|i| Some((*i, s.app_name(*i)?.to_string()))).collect())],

            // Inventory, market and trades.
            C::LoadInventory { steam_id, app_id, context_id, .. } => {
                let known = s.inventories.get(&(steam_id, app_id, context_id)).cloned();
                vec![Event::Inventory(known.unwrap_or(model::Inventory { steam_id, app_id, context_id, ..Default::default() }))]
            }
            C::LoadInventoryApps { steam_id } => vec![Event::InventoryApps { steam_id, result: s.inventory_apps.get(&steam_id).cloned().unwrap_or(Ok(Vec::new())) }],
            C::MarketPrice { app_id, hash_name, .. } => vec![Event::MarketPrice { app_id, result: s.market_prices.get(&(app_id, hash_name.clone())).cloned().unwrap_or_else(no), hash_name }],
            C::MarketPrices { app_id, .. } => vec![Event::MarketPricesDone { app_id }],
            C::MarketSearch { query, app, start } => vec![Event::MarketSearch { query, app, start, result: no() }],
            C::SellItem { app_id, asset_id, amount, receive, .. } => {
                let item = s.inventories.values().flat_map(|i| &i.items).find(|i| i.asset_id == asset_id);
                let (name, icon) = item.map(|i| (i.name.clone(), i.icon.clone())).unwrap_or_default();
                let mut l = s.my_listings.clone().and_then(Result::ok).unwrap_or_default();
                let game = s.app_name(app_id).unwrap_or_default().to_string();
                let currency = s.wallet.map_or(1, |w| w.1);
                let listing_id = self.id();
                l.listings.insert(0, model::MyListing { listing_id, app_id, name: name.clone(), game, icon, you_receive: receive, buyer_pays: receive + (receive * 15).div_ceil(100).max(2), currency, amount, created: now(), market_hash_name: name, ..Default::default() });
                vec![Event::ItemListed { asset_id, result: Ok(false) }, Event::MyListings(Ok(l))]
            }
            C::LoadMyListings => vec![Event::MyListings(s.my_listings.clone().unwrap_or(Ok(Default::default())))],
            C::LoadMarketHistory { start, .. } => vec![Event::MarketHistory { start, result: s.market_history.clone().unwrap_or(Ok((Vec::new(), 0))) }],
            C::CancelListing { listing_id } => vec![Event::ListingCancelled { listing_id, result: Ok(()) }],
            C::CancelBuyOrder { order_id } => vec![Event::BuyOrderCancelled { order_id, result: Ok(()) }],
            // The inventory page answers these itself (`economy_demo`).
            C::Economy(_) => Vec::new(),
            C::LoadTradeOffers { .. } => vec![Event::TradeOffers(s.trade_offers.clone().unwrap_or(Ok(Default::default())))],
            C::RespondTradeOffer { id, action, .. } => vec![Event::TradeOfferAnswered { id, action, result: Ok(false) }],
            C::SendTradeOffer { partner, .. } => vec![Event::TradeOfferSent { partner, result: Ok((self.id(), false)) }],

            // Collections are kept by the library page; saving always works.
            C::LoadSteamCollections => Vec::new(),
            C::SaveSteamCollections(_) => vec![Event::SteamCollectionsSaved(Ok(()))],

            // Your account.
            C::LoadNotifications => s.notifications.clone().map(Event::Notifications).into_iter().collect(),
            C::MarkNotificationsRead { ids } => {
                let mut n = s.notifications.clone().unwrap_or_default();
                n.items.iter_mut().filter(|i| ids.is_empty() || ids.contains(&i.id)).for_each(|i| i.read = true);
                n.unread = n.items.iter().filter(|i| !i.read).count() as u32;
                vec![Event::Notifications(n)]
            }
            C::LoadSupportTickets => vec![Event::SupportTickets(s.support_tickets.clone().unwrap_or(Ok(Vec::new())))],
            C::LoadSupportTicket { id, .. } => vec![Event::SupportTicket { result: s.support_messages.get(&id).cloned().unwrap_or_else(no), id }],
            C::LoadAccountSecurity => vec![Event::AccountSecurity(s.account_security.clone().unwrap_or_else(no))],
            C::LoadPurchases { cursor, .. } => vec![Event::Purchases { more: cursor.is_some(), result: s.purchases.clone().unwrap_or(Ok(model::PurchasePage { rows: Vec::new(), more: None })) }],
            C::LoadLicenses { .. } => vec![Event::LicenseList(s.licenses.clone().unwrap_or(Ok(Vec::new())))],
            C::LoadFamily { .. } => vec![Event::Family(s.family.clone().unwrap_or_else(no))],
            C::FamilyAction { action, .. } => vec![Event::FamilyActionDone { action, result: no() }],

            // Workshop. The tags it knows are already on the page.
            C::LoadWorkshopTags { .. } => Vec::new(),
            C::WorkshopQuery { request_id, .. } => vec![Event::WorkshopResults { request_id, total: 0, items: Vec::new() }],
            C::WorkshopSubscribe { file_id, .. } => vec![Event::WorkshopSubscribed { file_id, result: Ok(()) }],
            C::UnsubscribeWorkshop { file_id, .. } => vec![Event::WorkshopUnsubscribed { file_id, result: Ok(()) }],
            C::SyncWorkshop { app_id } => vec![Event::WorkshopSync { app_id, result: no() }],

            // Store.
            C::LoadWishlist => vec![Event::Wishlist(s.wishlist.clone().unwrap_or_default())],
            C::LoadUserWishlist { steam_id } => vec![Event::UserWishlist { steam_id, result: s.user_wishlists.get(&steam_id).cloned().unwrap_or(Ok(Vec::new())) }],
            C::WishlistAdd { app_id } => vec![Event::WishlistChanging { app_id, add: true }],
            C::WishlistRemove { app_id } => vec![Event::WishlistChanging { app_id, add: false }],
            C::WishlistMove { app_id, to } => self.wish_order(app_id, to),
            C::LoadDiscoveryQueue { rebuild } => {
                let mut queue = s.discovery.clone().unwrap_or(Ok(Vec::new()));
                // "New picks": the same games, others first.
                if let Ok(q) = &mut queue
                    && rebuild
                    && !q.is_empty()
                {
                    let n = q.len() / 2;
                    q.rotate_left(n.max(1));
                }
                vec![Event::DiscoveryQueue(queue)]
            }
            C::DiscoverySeen { .. } => Vec::new(),
            C::IgnoreApp { app_id, ignore } => vec![Event::AppIgnored { app_id, ignore, result: Ok(()) }],
            C::LoadMyReview { app_id } => vec![Event::MyReview { app_id, result: s.my_reviews.get(&app_id).cloned().unwrap_or(Ok(None)) }],
            C::SaveReview { app_id, review } => {
                let id = if review.id == 0 { self.id() } else { review.id };
                vec![Event::ReviewSaved { app_id, deleted: false, result: Ok(()) }, Event::MyReview { app_id, result: Ok(Some(model::MyReview { id, updated: now(), ..review })) }]
            }
            C::DeleteReview { app_id } => vec![Event::ReviewSaved { app_id, deleted: true, result: Ok(()) }, Event::MyReview { app_id, result: Ok(None) }],
            C::LoadFriendReviews { app_id } => vec![Event::FriendReviews { app_id, result: s.friend_reviews.get(&app_id).cloned().unwrap_or(Ok(Vec::new())) }],
            C::LoadReviewsBy { app_id, .. } => vec![Event::ReviewsBy { app_id, reviews: Vec::new() }],
            C::VoteReview { review, vote } => vec![Event::ReviewVoted { review, vote, result: Ok(()) }],
            // The points shop and curators pages bring their own sample data.
            C::LoadPoints | C::LoadRewardInventory { .. } | C::LoadStoreUser => Vec::new(),
            C::RedeemPoints { .. } => vec![Event::StoreError(NO.into())],
            C::FollowCurator { clan, follow } => vec![Event::CuratorFollowed { clan, follow, result: Ok(()) }],
            C::LoadCart => self.cart(|_| {}),
            C::CartAdd { package_id, gift, gift_to } => self.cart_add(package_id, 0, gift, gift_to),
            C::CartAddBundle { bundle_id, gift } => self.cart_add(0, bundle_id, gift, None),
            C::CartModify { line_item_id, gift, gift_to } => self.cart(|lines| {
                if let Some(l) = lines.iter_mut().find(|l| l.line_item_id == line_item_id) {
                    l.is_gift = gift || gift_to.is_some();
                    l.gift_to = gift_to.map(model::account_id);
                }
            }),
            C::CartRemove { line_item_id } => self.cart(|lines| lines.retain(|l| l.line_item_id != line_item_id)),

            C::Hub(r) => self.hub(r),
            C::Screenshots(r) => vec![Event::Screenshots(match r {
                screenshots::Request::List { page } => screenshots::Response::List { page, result: Ok((0, Vec::new())) },
                screenshots::Request::Upload { shot, .. } => screenshots::Response::Uploaded { name: shot.name, result: no() },
                screenshots::Request::Update { id, edit } => screenshots::Response::Updated { id, edit, result: Ok(()) },
                screenshots::Request::Delete { id, .. } => screenshots::Response::Deleted { id, result: Ok(()) },
            })],
        })
    }

    fn hub(&mut self, request: hub::Request) -> Vec<Event> {
        use client::community_actions::ClanRelationship as Clan;
        use hub::{Request as R, Response as A};
        let h = &self.state.hub;
        let answer = match request {
            // Pages: what the demo brings is already there; the rest says why not.
            R::Item { file_id, .. } => A::Item { file_id, result: h.items.get(&file_id).cloned().unwrap_or_else(no) },
            R::Guide { file_id, .. } => A::Guide { file_id, result: h.guides.get(&file_id).cloned().unwrap_or_else(no) },
            R::FileComments { file_id, .. } => A::FileComments { file_id, result: h.comments.get(&file_id).cloned().unwrap_or(Ok(Default::default())) },
            R::News { app_id, .. } => A::News { app_id, result: h.news.get(&app_id).cloned().unwrap_or(Ok(Vec::new())) },
            R::Achievements { steam_id, app_id, .. } => A::Achievements { steam_id, app_id, result: h.achievements.get(&(steam_id, app_id)).cloned().unwrap_or_else(no) },
            R::Group { key } => A::Group { result: h.groups.get(&key).cloned().unwrap_or_else(no), key },
            R::Activity { start, .. } => A::Activity { start, result: h.activity.get(&start).cloned().unwrap_or(Ok(Default::default())) },
            R::Files(q) => A::Files { key: q.key(), result: h.files.get(&q.key()).cloned().unwrap_or_else(no) },
            R::Explore(q) => A::Explore { key: q.key(), result: h.explore.get(&q.key()).cloned().unwrap_or_else(no) },
            R::UserFiles { .. } | R::Topics { .. } | R::Thread { .. } | R::GroupTopics { .. } | R::WatchBroadcast(_) => return Vec::new(),
            R::Vote { file_id, up } => A::Voted { file_id, up, result: Ok(()) },
            R::Favorite { file_id, add, .. } => A::Favorited { file_id, add, result: Ok(()) },
            R::Reply { thread_url, text, .. } => return self.reply(thread_url, text),
            R::PostStatus { .. } => A::StatusPosted { result: Ok(()) },
            R::NewTopic { key, .. } => A::TopicCreated { key, result: no() },
            R::JoinGroup { group, .. } => return self.clan(group, Clan::Member),
            R::LeaveGroup { group } => return self.clan(group, Clan::None),
            R::AnswerGroupInvite { group, accept } => return self.clan(group, if accept { Clan::Member } else { Clan::None }),
        };
        vec![Event::Hub(answer)]
    }

    /// Add a post to a thread, on every page of it that's loaded.
    fn reply(&mut self, thread_url: String, text: String) -> Vec<Event> {
        let post = hub::Post {
            id: self.id(),
            author: self.state.steam_id,
            name: self.state.persona(self.state.steam_id).name,
            avatar: None,
            time: now(),
            html: text.replace('&', "&amp;").replace('<', "&lt;").replace('\n', "<br>"),
        };
        let prefix = format!("{thread_url}#");
        let pages: Vec<_> = self.state.hub.threads.iter().filter(|(k, _)| k.starts_with(&prefix)).map(|(k, t)| (k.clone(), t.clone())).collect();
        // The answer drops the loaded pages, so they follow it.
        let mut out = vec![Event::Hub(hub::Response::Replied { thread_url, result: Ok(()) })];
        for (key, mut result) in pages {
            if let Ok(t) = &mut result {
                t.posts.push(post.clone());
                t.total += 1;
            }
            out.push(Event::Hub(hub::Response::Thread { key, result }));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ME: SteamId = 76561197960265729;

    fn demo() -> Account {
        let line = |line_item_id, is_gift| model::CartLine { line_item_id, package_id: 5, price: "$1".into(), is_gift, ..Default::default() };
        let running = model::DownloadStatus { app_id: 1, phase: model::DownloadPhase::Downloading, disk_total: 10, download_total: 10, speed: 4, ..Default::default() };
        Account::new(&[
            Event::LoggedIn { steam_id: ME, account: "demo".into() },
            Event::Cart(vec![line(1, false), line(2, true)]),
            Event::Wishlist(vec![(7, 0), (8, 0)]),
            Event::Friends(vec![(20, Relationship::RequestRecipient)]),
            Event::Download(running),
            Event::DownloadQueue(vec![2, 3]),
        ])
    }

    /// Send a command and take in what it answers, like the app does.
    fn send(a: &mut Account, c: Command) {
        let Answer::Events(events) = a.answer(c) else { panic!("passed on") };
        assert!(!events.is_empty());
        events.iter().for_each(|e| a.state.apply(e));
    }

    fn cart(a: &Account) -> Vec<(u32, bool, String)> {
        a.state.cart.iter().flatten().map(|l| (l.package_id, l.is_gift, l.price.clone())).collect()
    }

    #[test]
    fn the_cart_adds_changes_and_removes() {
        let mut a = demo();
        send(&mut a, Command::CartAdd { package_id: 5, gift: true, gift_to: None });
        assert_eq!(cart(&a).last().unwrap(), &(5, true, "$1".to_string()));
        send(&mut a, Command::CartRemove { line_item_id: 1 });
        send(&mut a, Command::CartModify { line_item_id: 2, gift: false, gift_to: None });
        assert_eq!(cart(&a), [(5, false, "$1".into()), (5, true, "$1".into())]);
        let ids: Vec<u64> = a.state.cart.iter().flatten().map(|l| l.line_item_id).collect();
        ids.into_iter().for_each(|line_item_id| send(&mut a, Command::CartRemove { line_item_id }));
        assert!(cart(&a).is_empty());
    }

    #[test]
    fn the_wishlist_heart_goes_on_and_off() {
        let mut a = demo();
        let ids = |a: &Account| a.state.wishlist.iter().flatten().map(|w| w.0).collect::<Vec<_>>();
        send(&mut a, Command::WishlistAdd { app_id: 9 });
        send(&mut a, Command::WishlistMove { app_id: 9, to: 0 });
        assert_eq!(ids(&a), [9, 7, 8]);
        send(&mut a, Command::WishlistRemove { app_id: 7 });
        assert_eq!(ids(&a), [9, 8]);
    }

    #[test]
    fn a_profile_without_comments_isnt_left_loading() {
        let mut a = demo();
        send(&mut a, Command::LoadComments { steam_id: ME, start: 0 });
        assert!(matches!(&a.state.comments[&ME], Ok(c) if c.items.is_empty()));
        send(&mut a, Command::PostComment { steam_id: ME, text: "<b>hi</b>".into() });
        let Ok(c) = a.state.comments[&ME].clone() else { panic!() };
        assert_eq!((c.total, c.items[0].html.as_str()), (1, "&lt;b>hi&lt;/b>"));
        send(&mut a, Command::DeleteComment { steam_id: ME, comment_id: c.items[0].id });
        assert!(matches!(&a.state.comments[&ME], Ok(c) if c.items.is_empty()));
    }

    #[test]
    fn friend_requests_are_accepted_or_sent() {
        let mut a = demo();
        send(&mut a, Command::AddFriend { steam_id: 20 });
        send(&mut a, Command::AddFriend { steam_id: 21 });
        assert_eq!((a.state.friends[&20], a.state.friends[&21]), (Relationship::Friend, Relationship::RequestInitiator));
        send(&mut a, Command::RemoveFriend { steam_id: 20 });
        assert!(!a.state.friends.contains_key(&20));
    }

    #[test]
    fn downloads_pause_swap_and_cancel() {
        let mut a = demo();
        assert!(!a.moving());
        send(&mut a, Command::PauseDownload { app_id: 1 });
        assert!(!a.moving());
        send(&mut a, Command::ResumeDownload { app_id: 1 });
        assert!(a.moving());
        a.tick().iter().for_each(|e| a.state.apply(e));
        assert_eq!(a.active().unwrap().disk_done, 4);
        send(&mut a, Command::DownloadNow { app_id: 3 });
        assert_eq!((a.active().unwrap().app_id, a.state.download_queue.as_slice()), (3, &[1, 2][..]));
        send(&mut a, Command::CancelDownload { app_id: 3 });
        assert_eq!((a.active().unwrap().app_id, a.state.download_queue.as_slice()), (1, &[2][..]));
    }
}
