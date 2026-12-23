//! Losing the connection, playing without it and catching up afterwards.

use super::*;

impl Online {
    pub(super) fn set_link(&mut self, link: Link, sink: &Sink) {
        if self.link != link {
            self.link = link;
            sink(Event::Link(link));
        }
    }

    /// Stop using the connection: it dropped, or the player chose "Go offline".
    /// Games keep running; their time from now on is kept here.
    pub(super) fn drop_connection(&mut self, sink: &Sink, offline_mode: bool) -> (mpsc::UnboundedSender<Packet>, net::connection::Events) {
        if self.cache_dirty {
            self.save_cache();
        }
        self.conn = Connection::closed();
        self.voice.disconnected();
        self.generation += 1;
        self.probing = false;
        self.from_offline = false;
        let now = unix_now();
        for app in self.running.keys() {
            if !self.official.contains_key(app) {
                self.unconnected_play.entry(*app).or_insert((now, offline_mode));
            }
        }
        // Downloads wait for the connection (Steam pauses them too).
        if let Some((_, p)) = &self.active {
            if !p.paused.swap(true, std::sync::atomic::Ordering::Relaxed) {
                self.auto_paused = true;
            }
        }
        self.set_link(if offline_mode { Link::Offline } else { Link::Reconnecting { attempt: 1, retry_in: backoff(1) } }, sink);
        quiet_events()
    }

    /// Signed in again on a new connection: same session for the UI.
    pub(super) fn reconnected(&mut self, conn: Connection, info: Logon, sink: &Sink) {
        tracing::info!("reconnected to Steam");
        self.conn = conn;
        self.generation += 1;
        self.last_rx = std::time::Instant::now();
        self.probing = false;
        self.from_offline = false;
        self.me = info.steam_id;
        self.cell_id = info.cell_id;
        self.auth = crate::ipc::Auth::new(info.public_ip);
        self.web = Default::default();
        let now = unix_now();
        for (app_id, (start, offline_mode)) in std::mem::take(&mut self.unconnected_play) {
            offline::record_play(self.me, offline::PlaySession { app_id, start, seconds: now.saturating_sub(start), offline: offline_mode, reported: false });
        }
        self.set_link(Link::Online, sink);
        sink(Event::LoggedIn { steam_id: self.me, account: self.account.clone() });
        self.connected(sink);
        if self.auto_paused {
            self.auto_paused = false;
            if let Some((_, p)) = &self.active {
                p.paused.store(false, std::sync::atomic::Ordering::Relaxed);
            }
        }
        self.flush_offline(sink);
        self.flush_cloud(sink);
        self.send_offline_lists(sink);
    }

    /// The games Steam should show us playing now: the game we launched
    /// and the idle-farmed ones (unless a launch paused them).
    pub(super) fn played_ids(&self) -> Vec<AppId> {
        let mut ids = Vec::new();
        if let Some(app) = self.playing {
            ids.push(app);
        }
        if self.idle.paused_for.is_none() {
            for g in &self.idle.games {
                if !ids.contains(&g.app_id) {
                    ids.push(g.app_id);
                }
            }
        }
        ids
    }

    /// Tell Steam what we're playing now.
    pub(super) fn send_played(&self) -> Result<(), Error> {
        games_played(&self.conn, &self.played_ids())
    }

    /// Pause farming while a launched game runs ("Pause when I launch a
    /// game"), or carry on when it closes or the option is off.
    pub(super) fn sync_idle_pause(&mut self) {
        if !self.idle.active() {
            return;
        }
        match self.playing {
            Some(app) if self.idle.pause_on_launch => {
                if self.idle.paused_for != Some(app) {
                    self.idle.pause(app);
                }
            }
            _ => {
                if self.idle.paused_for.is_some() {
                    self.idle.resume();
                }
            }
        }
    }

    /// Stop idle farming (a launched game stays playing).
    pub(super) fn stop_idle(&mut self, timed_out: bool, sink: &Sink) {
        if !self.idle.active() {
            return;
        }
        self.idle = IdleFarm::default();
        let _ = self.send_played();
        sink(Event::Idle(IdleStatus { timed_out, ..Default::default() }));
    }

    /// What a fresh connection needs: our status, the game we're in, level
    /// and notifications. Steam sends licenses, friends and personas itself.
    pub(super) fn connected(&self, sink: &Sink) {
        self.voice.set_connection(self.conn.clone(), self.me);
        let _ = set_persona(&self.conn, self.persona_state);
        let played = self.played_ids();
        if !played.is_empty() {
            let _ = games_played(&self.conn, &played);
        }
        let (conn, sink2) = (self.conn.clone(), sink.clone());
        tokio::spawn(async move {
            let r: Result<CPlayerGetGameBadgeLevelsResponse, _> = conn.call("Player.GetGameBadgeLevels#1", &CPlayerGetGameBadgeLevelsRequest { appid: Some(0) }).await;
            if let Ok(r) = r {
                sink2(Event::Level(r.player_level()));
            }
        });
        self.load_notifications(sink);
    }

    /// Offline mode: the library and friends as they were at the last sign-in.
    pub(super) fn start_offline(&mut self, cache: offline::AccountCache, sink: &Sink) {
        tracing::info!("starting {} in offline mode ({} apps from {})", self.account, cache.apps.len(), cache.saved);
        self.apps = cache.apps.iter().map(|a| (a.app_id, a.clone())).collect();
        self.friends = cache.friends.iter().copied().collect();
        self.country = cache.country.clone();
        for mut p in cache.personas {
            // Nobody's status is known offline.
            p.state = PersonaState::Offline;
            p.game_app_id = None;
            p.game_name = None;
            p.rich_status = None;
            self.personas.insert(p.steam_id, p);
        }
        let saved = store::find(&self.account);
        let name = Some(cache.persona_name.clone()).filter(|n| !n.is_empty()).or_else(|| saved.as_ref().map(|a| a.persona_name.clone())).unwrap_or_else(|| self.account.clone());
        let avatar = cache.avatar_hash.clone().or_else(|| saved.and_then(|a| a.avatar_hash));
        self.personas.insert(self.me, Persona { steam_id: self.me, name: name.clone(), state: PersonaState::Offline, avatar_hash: avatar, ..Default::default() });
        sink(Event::Link(Link::Offline));
        sink(Event::LoggedIn { steam_id: self.me, account: self.account.clone() });
        sink(Event::AccountInfo { persona_name: name, country: cache.country });
        sink(Event::Apps(cache.apps));
        sink(Event::Friends(self.friends.iter().map(|(k, v)| (*k, *v)).collect()));
        sink(Event::Personas(self.personas.values().cloned().collect()));
    }

    /// Offline play time and waiting cloud uploads, for the UI.
    pub(super) fn send_offline_lists(&self, sink: &Sink) {
        sink(Event::OfflinePlaytime(offline::playtime_totals(&offline::play_sessions(self.me))));
        sink(Event::CloudPending(offline::cloud_pending(self.me).into_iter().map(|p| p.0).collect()));
    }

    /// Write the offline cache (only from live data).
    pub(super) fn save_cache(&mut self) {
        if self.link != Link::Online || self.apps.is_empty() {
            return;
        }
        self.cache_dirty = false;
        self.cache_saved = std::time::Instant::now();
        let saved = store::find(&self.account);
        let me = self.personas.get(&self.me);
        let cache = offline::AccountCache {
            steam_id: self.me,
            account: self.account.clone(),
            persona_name: me.map(|p| p.name.clone()).filter(|n| !n.is_empty()).or_else(|| saved.as_ref().map(|a| a.persona_name.clone())).unwrap_or_default(),
            avatar_hash: me.and_then(|p| p.avatar_hash.clone()).or_else(|| saved.and_then(|a| a.avatar_hash)),
            country: self.country.clone(),
            apps: self.apps.values().cloned().collect(),
            friends: self.friends.iter().map(|(k, v)| (*k, *v)).collect(),
            personas: self
                .friends
                .keys()
                .filter_map(|id| self.personas.get(id))
                .map(|p| Persona { steam_id: p.steam_id, name: p.name.clone(), avatar_hash: p.avatar_hash.clone(), last_logoff: p.last_logoff, ..Default::default() })
                .collect(),
            saved: unix_now(),
        };
        tokio::task::spawn_blocking(move || offline::save_account(&cache));
    }

    /// Send a game's changed saves up; if that fails, try again once online.
    pub(super) fn upload_saves(&self, app_id: AppId, target: crate::cloud::Target, sink: &Sink) {
        if !self.cloud_flushing.lock().unwrap().insert(app_id) {
            return;
        }
        sink(Event::CloudSyncing { app_id });
        let (conn, sink, me, flushing) = (self.conn.clone(), sink.clone(), self.me, self.cloud_flushing.clone());
        tokio::spawn(async move {
            let dir = target.install_dir.clone();
            let report = crate::cloud::sync(&conn, &target, crate::cloud::Mode::Upload, &[], &[]).await;
            flushing.lock().unwrap().remove(&app_id);
            if report.errors.is_empty() && report.conflicts.is_empty() {
                offline::remove_cloud_pending(me, app_id);
            } else {
                // Not reachable, or the player must pick a side first.
                offline::add_cloud_pending(me, app_id, &dir);
            }
            sink(Event::CloudPending(offline::cloud_pending(me).into_iter().map(|p| p.0).collect()));
            sink(Event::CloudReport { report, held_launch: None });
        });
    }

    /// Upload the saves of games played while offline.
    pub(super) fn flush_cloud(&self, sink: &Sink) {
        // Needs the cloud settings of the library (and where userdata is).
        if self.link != Link::Online || self.apps.is_empty() || self.steam_root.is_none() {
            return;
        }
        for (app_id, dir) in offline::cloud_pending(self.me) {
            if self.running.contains_key(&app_id) {
                continue; // goes up when it closes
            }
            match self.cloud_target(app_id, &dir) {
                Some(t) => {
                    tracing::info!("uploading saves of {app_id} changed while offline");
                    self.upload_saves(app_id, t, sink);
                }
                // Cloud turned off for it, or no longer owned.
                None => offline::remove_cloud_pending(self.me, app_id),
            }
        }
    }

    /// Back online: send play time and game stats recorded while offline.
    pub(super) fn flush_offline(&self, sink: &Sink) {
        let (conn, sink, me) = (self.conn.clone(), sink.clone(), self.me);
        tokio::spawn(async move {
            let unsent: Vec<offline::PlaySession> = offline::play_sessions(me).into_iter().filter(|s| !s.reported).collect();
            if !unsent.is_empty() && offline::SEND_TO_STEAM {
                // What Steam's own client sends for time played while disconnected.
                let req = CPlayerRecordDisconnectedPlaytimeRequest {
                    play_sessions: unsent
                        .iter()
                        .map(|s| c_player_record_disconnected_playtime_request::PlayHistory {
                            appid: Some(s.app_id),
                            session_time_start: Some(s.start as u32),
                            seconds: Some(s.seconds.min(u32::MAX as u64) as u32),
                            offline: Some(s.offline),
                            owner: Some(model::account_id(me)),
                        })
                        .collect(),
                };
                match conn.call::<_, CPlayerRecordDisconnectedPlaytimeResponse>("Player.RecordDisconnectedPlaytime#1", &req).await {
                    Ok(_) => {
                        tracing::info!("sent {} offline play session(s) to Steam", unsent.len());
                        offline::mark_reported(me, &unsent);
                    }
                    Err(e) => tracing::warn!("offline play time not sent: {e}"),
                }
                sink(Event::OfflinePlaytime(offline::playtime_totals(&offline::play_sessions(me))));
            }
            if offline::SEND_TO_STEAM {
                for app_id in offline::stats_pending(me) {
                    send_offline_stats(&conn, me, app_id).await;
                }
            }
        });
    }
}

/// Send stats and achievements a game stored while offline.
pub(super) async fn send_offline_stats(conn: &Connection, me: SteamId, app_id: AppId) {
    let pending = offline::load_stats(me, app_id);
    if pending.pending.is_empty() && !pending.reset {
        return;
    }
    let current = match crate::ipc::user_stats(conn, app_id, me, "english").await {
        Ok(s) => s,
        Err(e) => return tracing::warn!("offline stats of {app_id} not sent: {e}"),
    };
    let values: Vec<(u32, u32)> = pending
        .pending
        .iter()
        .map(|(&id, &v)| match current.stats.iter().find(|s| s.id == id) {
            // Achievements unlocked elsewhere in the meantime stay unlocked.
            Some(s) if s.kind == 4 && !pending.reset => (id, v | s.value),
            _ => (id, v),
        })
        .collect();
    let (result, _) = crate::ipc::store_stats(conn, app_id, me, &values, current.crc, pending.reset).await;
    if result == eresult::OK {
        tracing::info!("sent {} stat(s) of {app_id} stored while offline", values.len());
        offline::stats_sent(me, app_id);
        if let Ok(fresh) = crate::ipc::user_stats(conn, app_id, me, "english").await {
            offline::remember_stats(me, app_id, &fresh);
        }
    } else {
        tracing::warn!("Steam didn't take the offline stats of {app_id}: result {result}");
    }
}
