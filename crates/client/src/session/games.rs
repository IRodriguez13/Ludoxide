//! Starting games and answering what they ask Steam.

use super::*;

impl Online {
    /// What Steam Cloud needs for this game, if it uses the cloud and the
    /// player hasn't turned it off.
    pub(super) fn cloud_target(&self, app_id: AppId, install_dir: &std::path::Path) -> Option<crate::cloud::Target> {
        if self.cloud_off.contains(&app_id) {
            return None;
        }
        self.cloud_target_any(app_id, install_dir)
    }

    pub(super) fn cloud_target_any(&self, app_id: AppId, install_dir: &std::path::Path) -> Option<crate::cloud::Target> {
        let config = self.apps.get(&app_id)?.cloud.clone()?;
        let wine_prefix = self.apps.get(&app_id).and_then(|a| crate::compat::installed_prefix(a, install_dir));
        Some(crate::cloud::Target { app_id, steam_id: self.me, install_dir: install_dir.to_path_buf(), steam_root: self.steam_root.clone(), config: Some(config), cell_id: self.cell_id, wine_prefix })
    }

    pub(super) fn launch(
        &mut self,
        app_id: AppId,
        dir: &std::path::Path,
        args: &crate::LaunchArgs,
        sink: &Sink,
        exit_tx: &mpsc::UnboundedSender<AppId>,
    ) -> Result<(), Error> {
        if let Err(e) = launch::safe_connect_args(&args.connect) {
            sink(Event::Error(e));
            return Ok(());
        }
        let Some(app) = self.apps.get(&app_id) else {
            sink(Event::Error("Library is still loading, try again in a moment".into()));
            return Ok(());
        };
        if shared_copy_in_use(self.me, app_id, &self.family_shared, &self.family_running) {
            sink(Event::Error(format!("All shared copies of {} are currently in use.", app.name)));
            return Ok(());
        }
        if self.running.contains_key(&app_id) {
            // "Join game" while it runs: hand the join to the game, like Steam
            // (it said "already running" and nothing happened).
            if !args.connect.trim().is_empty() && self.launch_tokens.contains_key(&app_id) {
                let lobby = lobby_of(&args.connect);
                let friend = self.personas.values().find(|p| lobby != 0 && p.lobby == Some(lobby)).map(|p| p.steam_id).unwrap_or(0);
                tracing::info!("joining lobby {lobby} (friend {friend}) in the running game {app_id}");
                self.ipc.push(app_id, crate::ipc::protocol::GameEvent::JoinRequested { lobby, friend, connect: args.connect.clone() });
                return Ok(());
            }
            sink(Event::Error(format!("{} is already running", app.name)));
            return Ok(());
        }
        let mode = launch::mode(app, dir);
        // Steam Play (the Windows version on a Mac): the first time, make the
        // Wine prefix and run Steam's redistributables in it, then start.
        if matches!(mode, crate::LaunchMode::Compat { .. }) && self.setup_checked.insert(app_id) {
            if let (Ok((runner, prefix)), Some(tx)) = (launch::compat_runner(app), self.launch_tx.clone()) {
                let library = dir.parent().and_then(|c| c.parent()).and_then(|s| s.parent()).map(std::path::Path::to_path_buf);
                let done = crate::compat::setup_done(&prefix);
                let steps = library.as_deref().map(|l| crate::installscript::pending_windows(l, app_id, &done)).unwrap_or_default();
                let fresh = !prefix.join("system.reg").is_file();
                // DirectX 10/11 through DXVK on plain Wine, once per prefix.
                let dxvk = crate::compat::wants_dxvk(&runner, &crate::compat::load()) && !done.contains(crate::compat::DXVK_STEP);
                if fresh || !steps.is_empty() || dxvk {
                    tracing::info!("{}: Steam Play setup in {} ({} step(s), new prefix: {fresh}, DXVK: {dxvk})", app.name, prefix.display(), steps.len());
                    let (sink, dir, args) = (sink.clone(), dir.to_path_buf(), args.clone());
                    let total = steps.len() + fresh as usize + dxvk as usize;
                    let first = if fresh {
                        format!("Wine ({})", runner.name)
                    } else if dxvk {
                        "DXVK".to_string()
                    } else {
                        steps[0].label.clone()
                    };
                    sink(Event::FirstTimeSetup { app_id, done: 0, total, step: first });
                    tokio::task::spawn_blocking(move || {
                        let progress = |i: usize, label: &str| sink(Event::FirstTimeSetup { app_id, done: i, total, step: label.to_string() });
                        let ready = crate::compat::ensure_prefix(&runner, &prefix);
                        if let Err(e) = &ready {
                            tracing::warn!("Steam Play prefix for {app_id}: {e}");
                            sink(Event::Error(format!("First-time setup didn't finish: {e}")));
                        } else {
                            if dxvk {
                                progress(fresh as usize, "DXVK");
                                // Not fatal: without it the game still starts (with Wine's own D3D11).
                                match crate::compat::ensure_dxvk().and_then(|d| crate::compat::install_dxvk(&prefix, &d)) {
                                    Ok(()) => crate::compat::mark_setup_done(&prefix, &[crate::compat::DXVK_STEP.to_string()]),
                                    Err(e) => tracing::warn!("DXVK for {app_id}: {e}"),
                                }
                            }
                            let before = fresh as usize + dxvk as usize;
                            let (ran, errors) = crate::compat::run_setup(&runner, &prefix, &steps, &|i, label| progress(i + before, label));
                            crate::compat::mark_setup_done(&prefix, &ran);
                            if !errors.is_empty() {
                                tracing::warn!("Steam Play setup of {app_id}: {}", errors.join("; "));
                            }
                        }
                        sink(Event::FirstTimeSetup { app_id, done: total, total: 0, step: String::new() });
                        if ready.is_ok() {
                            let _ = tx.send((app_id, dir, args));
                        }
                    });
                    return Ok(());
                }
            }
        }
        // Like Steam: install scripts (DirectX, Visual C++, registry…) run
        // before the game, the first time. The official client does its own.
        let native = matches!(mode, crate::LaunchMode::SteamInRust | crate::LaunchMode::NoSteam { .. });
        if native && self.setup_checked.insert(app_id) {
            let library = dir.parent().and_then(|c| c.parent()).and_then(|s| s.parent()).map(std::path::Path::to_path_buf);
            let steps = library.as_deref().map(|l| crate::installscript::pending(l, app_id, self.steam_root.clone())).unwrap_or_default();
            if let (false, Some(tx)) = (steps.is_empty(), self.launch_tx.clone()) {
                tracing::info!("{}: first-time setup, {} step(s)", app.name, steps.len());
                let (sink, dir, args, total) = (sink.clone(), dir.to_path_buf(), args.clone(), steps.len());
                sink(Event::FirstTimeSetup { app_id, done: 0, total, step: steps[0].label.clone() });
                tokio::task::spawn_blocking(move || {
                    let progress = |i: usize, label: &str| sink(Event::FirstTimeSetup { app_id, done: i, total, step: label.to_string() });
                    if let Err(e) = crate::installscript::run(&steps, &progress) {
                        tracing::warn!("first-time setup of {app_id}: {e}");
                        sink(Event::Error(format!("First-time setup didn't finish: {e}")));
                    }
                    sink(Event::FirstTimeSetup { app_id, done: total, total: 0, step: String::new() });
                    let _ = tx.send((app_id, dir, args));
                });
                return Ok(());
            }
        }
        tracing::info!("{} starts as {mode:?}", app.name);
        sink(Event::LaunchMode { app_id, mode: mode.clone() });
        match mode {
            crate::LaunchMode::OfficialSteam { .. } => {
                // The official client runs it; we only follow along. No
                // GamesPlayed from us (Steam sends its own) and no cloud sync.
                self.running.insert(app_id, 0);
                self.official.insert(app_id, dir.to_path_buf());
                let (tx, sink, args, me, offline) = (exit_tx.clone(), sink.clone(), args.clone(), self.me, self.link != Link::Online);
                tokio::task::spawn_blocking(move || {
                    let started = || sink(Event::GameStarted { app_id });
                    if let Err(e) = launch::run_through_steam(app_id, &args, me, offline, started) {
                        sink(Event::Error(e));
                    }
                    let _ = tx.send(app_id);
                });
                return Ok(());
            }
            crate::LaunchMode::SteamInRust => {
                let token = self.ipc.register(app_id);
                let is64 = launch::exe_is_64bit(app, dir).unwrap_or(true);
                let dll = launch::steamclient_dll(is64);
                let account_id = model::account_id(self.me);
                let swapped = dll.as_deref().ok_or_else(|| "steamclient DLL missing".to_string()).and_then(|d| plat::offer_steamclient(&plat::SteamclientOffer { token: &token, library: d, is64, account_id, scratch: &store::config_dir() }));
                let started = swapped.and_then(|_| launch::spawn_with_steamclient(app, dir, args, &self.ipc.env_value(&token), &self.account));
                match started {
                    Ok(child) => {
                        self.launch_tokens.insert(app_id, token.clone());
                        if is64 {
                            self.friend_updates.insert(app_id);
                        } else {
                            self.friend_updates.remove(&app_id);
                        }
                        // A game that never loads the DLL mustn't keep it in the registry.
                        tokio::spawn(async move {
                            tokio::time::sleep(Duration::from_secs(300)).await;
                            plat::steamclient_loaded(&token);
                        });
                        self.track(app_id, dir, child, sink, exit_tx)?;
                    }
                    Err(e) => {
                        launch::swap_exited(&token);
                        self.ipc.forget(&token);
                        sink(Event::Error(e));
                    }
                }
            }
            crate::LaunchMode::NoSteam { .. } => match launch::spawn(app, dir, args) {
                Ok(child) => self.track(app_id, dir, child, sink, exit_tx)?,
                Err(e) => sink(Event::Error(e)),
            },
            crate::LaunchMode::Compat { steam, .. } => {
                // Our Windows steamclient reaches us over localhost (Wine can't use the socket file).
                let token = steam.then(|| self.ipc.register(app_id));
                let ipc_env = token.as_deref().and_then(|t| self.ipc.tcp_env_value(t));
                let how = launch::CompatLaunch { ipc_env, account: &self.account, account_id: model::account_id(self.me) };
                match launch::spawn_compat(app, dir, args, &how) {
                    Ok(child) => {
                        if let Some(t) = token {
                            self.launch_tokens.insert(app_id, t);
                        }
                        self.track(app_id, dir, child, sink, exit_tx)?;
                    }
                    Err(e) => {
                        if let Some(t) = &token {
                            self.ipc.forget(t);
                        }
                        sink(Event::Error(e));
                    }
                }
            }
            // Anti-cheat never runs through Wine: say so plainly instead.
            crate::LaunchMode::AntiCheatOnMac { anti_cheat } => {
                sink(Event::Error(format!("{} uses {anti_cheat}. Games with anti-cheat can't run on a Mac.", app.name)));
            }
            crate::LaunchMode::Unsupported { reason } => sink(Event::Error(format!("{} can't start: {reason}", app.name))),
        }
        Ok(())
    }

    /// A game we started ourselves: we're the one "playing" it.
    pub(super) fn track(&mut self, app_id: AppId, dir: &std::path::Path, child: std::process::Child, sink: &Sink, exit_tx: &mpsc::UnboundedSender<AppId>) -> Result<(), Error> {
        self.running.insert(app_id, child.id());
        self.launched_dirs.insert(app_id, dir.to_path_buf());
        self.playing = Some(app_id);
        self.sync_idle_pause();
        if self.link == Link::Online {
            if let Err(e) = self.send_played() {
                tracing::warn!("couldn't report the game being played: {e}");
            }
        } else {
            // Steam won't see this; keep the time here.
            self.unconnected_play.insert(app_id, (unix_now(), self.link == Link::Offline));
        }
        sink(Event::GameStarted { app_id });
        if self.idle.active() {
            sink(Event::Idle(self.idle.status()));
        }
        let tx = exit_tx.clone();
        let dir = dir.to_path_buf();
        tokio::task::spawn_blocking(move || {
            let _ = tx.send(launch::wait_game(app_id, child, &dir));
        });
        Ok(())
    }

    /// A friend as the games we run see them: game, lobby, server, rich presence.
    pub(super) fn game_friend(&self, id: SteamId, rel: Relationship) -> crate::ipc::protocol::Friend {
        let p = self.personas.get(&id);
        let (server_ip, server_port) = p.and_then(|p| p.server.as_deref()).and_then(|s| s.parse::<std::net::SocketAddrV4>().ok()).map(|a| (u32::from(*a.ip()), a.port())).unwrap_or_default();
        crate::ipc::protocol::Friend {
            steam_id: id,
            name: p.map(|p| p.name.clone()).unwrap_or_default(),
            state: p.map(|p| p.state.as_u32()).unwrap_or(0),
            relationship: relationship_code(rel),
            game: p.and_then(|p| p.game_app_id).unwrap_or(0),
            lobby: p.and_then(|p| p.lobby).unwrap_or(0),
            server_ip,
            server_port,
            rich: self.friend_rich.get(&id).cloned().unwrap_or_default(),
        }
    }

    /// A request from a game running with our steamclient DLL.
    pub(super) fn ipc_call(&mut self, call: crate::ipc::Call, _sink: &Sink) {
        use crate::ipc::protocol::{Reply, Request};
        let crate::ipc::Call { app_id, token, pid, req, reply } = call;
        let (conn, me) = (self.conn.clone(), self.me);
        match req {
            Request::Hello if self.link != Link::Online => {
                tracing::info!("game {app_id} (pid {pid}) connected to SteamInRust's steamclient (offline)");
                dll_loaded(&token, pid);
                let mut session = self.ipc_session(app_id);
                session.stats = offline::offline_view(&offline::load_stats(me, app_id));
                let _ = reply.send(Reply::Hello(Box::new(session)));
            }
            Request::UserStats { steam_id } if self.link != Link::Online => {
                let result = if steam_id == me { offline::offline_view(&offline::load_stats(me, app_id)).ok_or_else(|| "offline".to_string()) } else { Err("offline".into()) };
                let _ = reply.send(Reply::Stats { result });
            }
            Request::StoreStats { stats, crc, reset } if self.link != Link::Online => {
                // Like Steam offline: kept here, sent once back online.
                offline::store_offline(me, app_id, &stats, reset);
                tracing::info!("game {app_id} stored {} stat(s) while offline", stats.len());
                let _ = reply.send(Reply::Stored { eresult: eresult::OK, crc });
            }
            Request::Hello => {
                tracing::info!("game {app_id} (pid {pid}) connected to SteamInRust's steamclient");
                dll_loaded(&token, pid);
                let session = self.ipc_session(app_id);
                let language = session.game_language.clone();
                tokio::spawn(async move {
                    let mut session = session;
                    let badges = async {
                        conn.call::<_, CPlayerGetGameBadgeLevelsResponse>("Player.GetGameBadgeLevels#1", &CPlayerGetGameBadgeLevelsRequest { appid: Some(0) })
                            .await
                            .ok()
                            .map(|r| r.player_level())
                    };
                    let (stats, level) = tokio::join!(crate::ipc::user_stats(&conn, app_id, me, &language), badges);
                    let mut cached = offline::load_stats(me, app_id);
                    match stats {
                        // Changes from an offline session not sent yet still count.
                        Ok(s) if !cached.pending.is_empty() || cached.reset => {
                            cached.stats = Some(s);
                            session.stats = offline::offline_view(&cached);
                        }
                        Ok(s) => {
                            offline::remember_stats(me, app_id, &s);
                            session.stats = Some(s);
                        }
                        Err(e) => {
                            tracing::info!("no stats for {app_id}: {e}");
                            session.stats = offline::offline_view(&cached);
                        }
                    }
                    session.level = level.unwrap_or(0);
                    let _ = reply.send(Reply::Hello(Box::new(session)));
                });
            }
            Request::UserStats { steam_id } => {
                let language = self.ipc_session(app_id).game_language;
                tokio::spawn(async move {
                    let result = crate::ipc::user_stats(&conn, app_id, steam_id, &language).await;
                    let _ = reply.send(Reply::Stats { result });
                });
            }
            Request::StoreStats { stats, crc, reset } => {
                tokio::spawn(async move {
                    let (mut eresult, crc) = crate::ipc::store_stats(&conn, app_id, me, &stats, crc, reset).await;
                    tracing::info!("game {app_id} stored {} stat(s): result {eresult}", stats.len());
                    if eresult == 3 {
                        // The connection is gone: keep them for later, like Steam.
                        offline::store_offline(me, app_id, &stats, reset);
                        eresult = net::eresult::OK;
                    }
                    let _ = reply.send(Reply::Stored { eresult, crc });
                });
            }
            Request::RichPresence { pairs } => {
                // "connect" is how friends join the game ("Invite to game").
                let connect = pairs.iter().find(|(k, _)| k.eq_ignore_ascii_case("connect")).map(|(_, v)| v.clone()).filter(|v| !v.is_empty());
                _sink(Event::GameConnect { app_id, connect });
                crate::ipc::rich_presence(&conn, &pairs);
                let _ = reply.send(Reply::Ok);
            }
            Request::CurrentPlayers => {
                tokio::spawn(async move {
                    let count = crate::ipc::current_players(&conn, app_id).await;
                    let _ = reply.send(Reply::Players { count });
                });
            }
            Request::AuthTicket { identity } => {
                let auth = self.auth.clone();
                tokio::spawn(async move {
                    if !identity.is_empty() {
                        tracing::info!("game {app_id} wants a web API ticket for {identity}");
                    }
                    let r = match crate::ipc::auth_ticket(&conn, &auth, app_id, pid).await {
                        Ok((ticket, crc, seq)) => Reply::Ticket { ticket, crc, seq },
                        Err(message) => Reply::Err { message },
                    };
                    let _ = reply.send(r);
                });
            }
            Request::AuthTicketWait { seq } => {
                let auth = self.auth.clone();
                tokio::spawn(async move {
                    let ok = crate::ipc::wait_ack(&auth, seq).await;
                    let _ = reply.send(if ok { Reply::Ok } else { Reply::Err { message: "Steam didn't confirm the ticket".into() } });
                });
            }
            Request::CancelTicket { crc } => {
                crate::ipc::cancel_ticket(&conn, &self.auth, crc);
                let _ = reply.send(Reply::Ok);
            }
            Request::BeginAuth { steam_id, ticket } => {
                let auth = self.auth.clone();
                tokio::spawn(async move {
                    let (response, owner) = crate::ipc::begin_auth(&conn, &auth, app_id, pid, steam_id, &ticket).await;
                    let _ = reply.send(Reply::AuthResult { response, owner });
                });
            }
            Request::EndAuth { steam_id } => {
                crate::ipc::end_auth(&conn, &self.auth, app_id, steam_id);
                let _ = reply.send(Reply::Ok);
            }
            Request::Poll => {
                let _ = reply.send(Reply::Events { events: Vec::new() });
            }
            Request::LobbyCreate { kind, max_members } => {
                let name = self.my_name();
                let sink = _sink.clone();
                tokio::spawn(async move {
                    let (eresult, lobby) = crate::ipc::lobby_create(&conn, app_id, kind, max_members, &name).await;
                    tracing::info!("game {app_id} created lobby {lobby}: result {eresult}");
                    if eresult == eresult::OK {
                        crate::ipc::lobby_refresh(&conn, app_id, lobby);
                        sink(Event::GameLobby { app_id, lobby: Some(lobby) });
                    }
                    let _ = reply.send(Reply::LobbyCreated { eresult, lobby });
                });
            }
            Request::LobbyJoin { lobby } => {
                let name = self.my_name();
                let sink = _sink.clone();
                tokio::spawn(async move {
                    let id = lobby;
                    let (response, lobby) = crate::ipc::lobby_join(&conn, app_id, lobby, &name).await;
                    // EChatRoomEnterResponse 1 = success.
                    if response == 1 {
                        sink(Event::GameLobby { app_id, lobby: Some(id) });
                    }
                    let _ = reply.send(Reply::LobbyJoined { response, lobby });
                });
            }
            Request::LobbyLeave { lobby } => {
                _sink(Event::GameLobby { app_id, lobby: None });
                crate::ipc::lobby_leave(&conn, app_id, lobby);
                let _ = reply.send(Reply::Ok);
            }
            Request::LobbyList { filters, count } => {
                tokio::spawn(async move {
                    let lobbies = crate::ipc::lobby_list(&conn, app_id, &filters, count).await;
                    let _ = reply.send(Reply::LobbyList { lobbies });
                });
            }
            Request::LobbySetData { lobby, member, data, max_members, kind, flags } => {
                tokio::spawn(async move {
                    let eresult = crate::ipc::lobby_set_data(&conn, app_id, me, lobby, member, &data, max_members, kind, flags).await;
                    let _ = reply.send(Reply::Result { eresult });
                });
            }
            Request::LobbyRefresh { lobby } => {
                crate::ipc::lobby_refresh(&conn, app_id, lobby);
                let _ = reply.send(Reply::Ok);
            }
            Request::LobbyChat { lobby, data } => {
                crate::ipc::lobby_chat(&conn, app_id, lobby, 0, &data);
                let _ = reply.send(Reply::Ok);
            }
            Request::LobbySetOwner { lobby, owner } => {
                crate::ipc::lobby_set_owner(&conn, app_id, lobby, owner);
                let _ = reply.send(Reply::Ok);
            }
            Request::LobbyInvite { lobby, user } => {
                crate::ipc::lobby_invite(&conn, app_id, lobby, user);
                let _ = reply.send(Reply::Ok);
            }
            Request::Signal { to, data, lobby } => {
                crate::ipc::signal(&conn, app_id, me, to, &data, lobby);
                let _ = reply.send(Reply::Ok);
            }
            Request::LbFind { name, create, sort, display } => {
                tokio::spawn(async move {
                    let _ = reply.send(crate::ipc::lb_find(&conn, app_id, &name, create, sort, display).await);
                });
            }
            Request::LbEntries { lb, request, start, end, users } => {
                tokio::spawn(async move {
                    let _ = reply.send(crate::ipc::lb_entries(&conn, app_id, lb, request, start, end, &users).await);
                });
            }
            Request::LbUpload { lb, method, score, details } => {
                tokio::spawn(async move {
                    let _ = reply.send(crate::ipc::lb_upload(&conn, app_id, lb, method, score, &details).await);
                });
            }
            Request::GlobalPercentages => {
                tokio::spawn(async move {
                    let list = crate::ipc::global_percentages(&conn, app_id).await;
                    let _ = reply.send(Reply::Percentages { list });
                });
            }
            Request::Avatar { steam_id, size } => {
                // Default avatar for players we have no persona data for.
                let hash = self.personas.get(&steam_id).and_then(|p| p.avatar_hash.clone()).unwrap_or_else(|| "fef49e7fa7e1997310d705b2a6158ff8dc1cdfeb".into());
                tokio::spawn(async move {
                    let r = match crate::ipc::avatar(&hash, size).await {
                        Some((width, height, rgba)) => Reply::Image { width, height, rgba },
                        None => Reply::Err { message: "avatar unavailable".into() },
                    };
                    let _ = reply.send(r);
                });
            }
            Request::UgcQuery(q) => {
                tokio::spawn(async move {
                    let _ = reply.send(crate::game_ugc::query(&conn, app_id, &q).await);
                });
            }
            Request::UgcSubscribed => {
                tokio::spawn(async move {
                    let _ = reply.send(Reply::UgcIds { ids: crate::game_ugc::subscribed(&conn, app_id, me).await });
                });
            }
            Request::UgcSubscribe { id, list, on } => {
                tokio::spawn(async move {
                    let _ = reply.send(Reply::Result { eresult: crate::game_ugc::subscribe(&conn, app_id, id, list, on).await });
                });
            }
            Request::UgcVote { id, up } => {
                tokio::spawn(async move {
                    let _ = reply.send(Reply::Result { eresult: crate::game_ugc::vote(&conn, id, up).await });
                });
            }
            Request::UgcGetVote { id } => {
                tokio::spawn(async move {
                    let _ = reply.send(crate::game_ugc::get_vote(&conn, id).await);
                });
            }
            Request::Inventory(op) => {
                tokio::spawn(async move {
                    let _ = reply.send(crate::game_inventory::run(&conn, app_id, me, op).await);
                });
            }
            Request::ItemDefs => {
                let (refresh, cache) = (self.refresh_token.clone(), self.web.clone());
                tokio::spawn(async move {
                    // The web session is the fallback for the digest.
                    let token = crate::market::web(&conn, me, &refresh, &cache).await.ok().map(|w| w.access_token.clone());
                    let _ = reply.send(crate::game_inventory::item_defs(&conn, app_id, token).await);
                });
            }
            Request::InputConfig => {
                // Steam's own folder holds the player's Steam Input choices.
                let root = self
                    .steam_root
                    .clone()
                    .or_else(|| crate::steam_registry::string(crate::steam_registry::STEAM, "SteamPath").map(|p| std::path::PathBuf::from(p.replace('/', "\\"))))
                    .unwrap_or_default();
                let dir = self.launched_dirs.get(&app_id).cloned().unwrap_or_default();
                tokio::spawn(async move {
                    let _ = reply.send(crate::input_config::config(&conn, app_id, me, &root, &dir).await);
                });
            }
            Request::Overlay { dialog, target } => {
                _sink(Event::GameOverlay { app_id, dialog, target });
                let _ = reply.send(Reply::Ok);
            }
            Request::GameInvite { friend, connect } => {
                // Official clients drop invite markup from other clients; a
                // steam://run link arrives as a normal, clickable message.
                self.send_message(friend, invite_link(app_id, &connect), _sink);
                let _ = reply.send(Reply::Ok);
            }
            Request::ServerList { filter, max } => {
                tokio::spawn(async move {
                    let _ = reply.send(crate::game_servers::list(&conn, app_id, &filter, max).await);
                });
            }
            Request::PromoItems => {
                tokio::spawn(async move {
                    let _ = reply.send(crate::game_inventory::promo_items(&conn, app_id, me).await);
                });
            }
            Request::UgcDownload { id } => {
                let dir = self.launched_dirs.get(&app_id).cloned().unwrap_or_default();
                let cell = self.download_cell.unwrap_or(self.cell_id);
                tokio::spawn(async move {
                    let _ = reply.send(crate::game_ugc::download(&conn, app_id, me, id, &dir, cell).await);
                });
            }
            Request::Http { method, url, headers, params, body, timeout_ms } => {
                tokio::spawn(async move {
                    let _ = reply.send(crate::ipc::http_request(method, &url, &headers, &params, body, timeout_ms).await);
                });
            }
            Request::EncryptedTicket { data } => {
                tokio::spawn(async move {
                    let r = match crate::ipc::encrypted_ticket(&conn, app_id, &data).await {
                        Ok(data) => Reply::Bytes { data },
                        Err(message) => Reply::Err { message },
                    };
                    let _ = reply.send(r);
                });
            }
            Request::NetworkingCert { public_key } => {
                tokio::spawn(async move {
                    let _ = reply.send(crate::ipc::networking_cert(&conn, app_id, &public_key).await);
                });
            }
            Request::Rendezvous { to, data } => {
                crate::ipc::rendezvous(&conn, app_id, me, to, &data);
                let _ = reply.send(Reply::Ok);
            }
            // A game server has its own sign-in and connection to Steam.
            req @ (Request::GsLogOn { .. }
            | Request::GsLogOff
            | Request::GsUpdate(_)
            | Request::GsBeginAuth { .. }
            | Request::GsEndAuth { .. }
            | Request::GsUserStats { .. }
            | Request::GsStoreStats { .. }
            | Request::GsNetworkingCert { .. }
            | Request::GsRendezvous { .. }) => self.game_servers.call(&self.ipc, app_id, &token, pid, req, reply),
        }
    }

    pub(super) fn my_name(&self) -> String {
        self.personas.get(&self.me).map(|p| p.name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| self.account.clone())
    }

    /// What a game learns about the player at start-up.
    pub(super) fn ipc_session(&self, app_id: AppId) -> crate::ipc::protocol::Session {
        use crate::ipc::protocol::Session;
        let install_dir = self.launched_dirs.get(&app_id).cloned().unwrap_or_default();
        let (language, beta, build_id) = crate::ipc::manifest_info(app_id, &install_dir);
        let ui_language = crate::ipc::steam_ui_language().unwrap_or_else(|| "english".into());
        let me = self.personas.get(&self.me);
        // A Windows game under Wine (Steam Play) reads Mac folders as Wine's `Z:` drive.
        let wine = crate::compat::SUPPORTED && crate::compat::installed_platform(app_id, &install_dir).is_some();
        let path = |p: &std::path::Path| if wine { crate::compat::windows_path(p) } else { p.to_string_lossy().into_owned() };
        let steam_root = self.steam_root.clone().unwrap_or_else(|| store::config_dir().join("steam"));
        Session {
            app_id,
            steam_id: self.me,
            account: self.account.clone(),
            persona_name: me
                .map(|p| p.name.clone())
                .filter(|n| !n.is_empty())
                .or_else(|| store::find(&self.account).map(|a| a.persona_name).filter(|n| !n.is_empty()))
                .unwrap_or_else(|| self.account.clone()),
            country: self.country.clone(),
            game_language: language.unwrap_or_else(|| "english".into()),
            ui_language,
            level: 0,
            owned: self.apps.keys().copied().collect(),
            dlc: self.apps.values().filter(|a| a.parent == Some(app_id)).map(|a| (a.app_id, a.name.clone())).collect(),
            friends: self.friends.iter().map(|(id, rel)| self.game_friend(*id, *rel)).collect(),
            install_dir: path(&install_dir),
            steam_root: path(&steam_root),
            build_id,
            beta,
            stats: None,
            offline: self.link != Link::Online,
        }
    }
}

/// EFriendRelationship number.
pub(super) fn relationship_code(r: Relationship) -> u32 {
    match r {
        Relationship::None => 0,
        Relationship::Blocked => 1,
        Relationship::RequestRecipient => 2,
        Relationship::Friend => 3,
        Relationship::RequestInitiator => 4,
        Relationship::Ignored => 5,
        Relationship::Other(v) => v,
    }
}

/// A process of a launch loaded our steamclient: the DLL path goes back
/// once none has for `launch::LOADED_GRACE`, or `launch::NEXT_GRACE` after
/// a second one (a launcher's game).
pub(super) fn dll_loaded(token: &str, pid: u32) {
    launch::swap_hello(token, pid);
    let token = token.to_string();
    tokio::spawn(async move {
        tokio::time::sleep(launch::NEXT_GRACE).await;
        launch::swap_settle(&token);
        tokio::time::sleep(launch::LOADED_GRACE - launch::NEXT_GRACE).await;
        launch::swap_settle(&token);
    });
}

/// "+connect_lobby <id>" in a connect string or command line → the lobby.
pub(super) fn lobby_of(connect: &str) -> u64 {
    let mut words = connect.split_whitespace();
    while let Some(w) = words.next() {
        if w == "+connect_lobby" {
            return words.next().and_then(|id| id.parse().ok()).unwrap_or(0);
        }
    }
    0
}

/// `steam://run/<app>//<args>`: Steam starts the game with these arguments.
pub(super) fn invite_link(app_id: AppId, connect: &str) -> String {
    let args: String = connect
        .bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-_.~+".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect();
    format!("steam://run/{app_id}//{args}")
}

#[cfg(test)]
mod invite_tests {
    #[test]
    fn connect_strings() {
        assert_eq!(super::lobby_of("+connect_lobby 109775243904435019"), 109775243904435019);
        assert_eq!(super::lobby_of("-dev +connect 1.2.3.4"), 0);
        assert_eq!(super::invite_link(477160, "+connect_lobby 5"), "steam://run/477160//+connect_lobby%205");
    }
}
