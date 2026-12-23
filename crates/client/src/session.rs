//! The engine loop: idle -> connect -> authenticate -> logon -> online -> idle.

use crate::{Command, Error, Event, IdleStatus, Link, Sink, launch, offline, pics, store};
use auth::{Device, Guard, PendingAuth};
use model::{AppId, OwnedApp, Persona, PersonaState, Relationship, SteamId};
use net::{Connection, Packet, emsg, eresult};
use proto::*;
use std::collections::HashMap;
use std::time::Duration;
use tokio::sync::mpsc;

mod chats;
mod games;
mod idle;
mod link;
mod pages;
mod queue;
mod shop;
mod ugc;

use games::*;
use idle::*;

const PROTOCOL_VERSION: u32 = 65580;
const OS_TYPE_WIN11: u32 = 20;
/// Status | PlayerName | QueryPort | SourceID | Presence | LastSeen |
/// GameExtraInfo | GameDataBlob | RichPresence: the game details (server,
/// lobby, query port) games use to find a friend's session, like Steam asks.
const PERSONA_FLAGS: u32 = 1 | 2 | 4 | 8 | 16 | 64 | 256 | 512 | 4096;

type Cmds = mpsc::UnboundedReceiver<Command>;

enum Login {
    Password { account: String, password: String },
    Qr,
    Saved(store::SavedAccount),
    /// Offline mode from the cached sign-in.
    Offline(store::SavedAccount),
}

/// Check whether a Steam Family shared game has no free copies available.
/// Returns `false` if the game is not in the shared map or if the current user
/// owns a copy themselves.
pub(crate) fn shared_copy_in_use(
    me: SteamId,
    app_id: AppId,
    family_shared: &HashMap<AppId, Vec<SteamId>>,
    family_running: &HashMap<AppId, Vec<SteamId>>,
) -> bool {
    let Some(owners) = family_shared.get(&app_id) else {
        return false;
    };
    if owners.is_empty() || owners.contains(&me) {
        return false;
    }
    let active_others = family_running
        .get(&app_id)
        .map(|members| members.iter().filter(|&&id| id != me).count())
        .unwrap_or(0);
    active_others >= owners.len()
}

/// Your family as Steam has it now, with names and avatars for members who
/// aren't friends.
async fn load_family(conn: &Connection, me: SteamId, language: &str, sink: &Sink) -> Option<HashMap<AppId, Vec<SteamId>>> {
    let r = crate::account::family(conn, me, language).await;
    let mut shared_map = None;
    if let Ok(f) = &r {
        let mut ids: Vec<SteamId> = f.invites.iter().map(|i| i.inviter).collect();
        if let Some(g) = &f.family {
            ids.extend(g.members.iter().map(|m| m.steam_id).chain(g.invites.iter().map(|i| i.0)).chain(g.former.iter().copied()));
            let mut map = HashMap::with_capacity(g.shared.len());
            for a in &g.shared {
                if !a.excluded {
                    map.insert(a.app_id, a.owners.clone());
                }
            }
            shared_map = Some(map);
        }
        ids.retain(|id| *id != me && *id != 0);
        if !ids.is_empty() {
            let _ = conn.send(emsg::CLIENT_REQUEST_FRIEND_DATA, &CMsgClientRequestFriendData { persona_state_requested: Some(PERSONA_FLAGS), friends: ids });
        }
    }
    sink(Event::Family(r));
    shared_map
}

pub async fn run(mut cmds: Cmds, sink: Sink) {
    // A login command that arrived while another login was waiting.
    let mut next: Option<Command> = None;
    loop {
        let cmd = match next.take() {
            Some(c) => c,
            None => match cmds.recv().await {
                Some(c) => c,
                None => return,
            },
        };
        let login = match cmd {
            Command::LoginPassword { account, password } => Login::Password { account, password },
            Command::LoginQr => Login::Qr,
            Command::LoginSaved { account } => match store::credentials(&account) {
                // No token in the credential store (none on this system, or
                // it was cleared): the password is needed again.
                Some(saved) if saved.refresh_token.is_empty() => {
                    sink(Event::LoginFailed(format!("The saved sign-in for {account} isn't available. Sign in with your password.")));
                    continue;
                }
                Some(saved) => Login::Saved(saved),
                None => {
                    sink(Event::LoginFailed(format!("No saved login for {account}")));
                    continue;
                }
            },
            Command::StartOffline { account } => match store::credentials(&account) {
                Some(saved) => Login::Offline(saved),
                None => {
                    sink(Event::LoginFailed(format!("No saved login for {account}")));
                    continue;
                }
            },
            Command::ForgetAccount { account } => {
                store::remove(&account);
                continue;
            }
            // Signed out (the demo): a call is acted out.
            Command::Voice(op) => {
                crate::voice::offline(op, &sink);
                continue;
            }
            // Signed out (the demo): group chat changes just happen.
            Command::ChatAdmin { group, op } => {
                crate::chat_admin::offline(group, op, 0, &sink);
                continue;
            }
            _ => continue,
        };
        // A saved login that can't reach Steam isn't a failed login: offer
        // offline mode instead, like Steam's "Connection error" window.
        let saved = match &login {
            Login::Saved(a) => Some(a.clone()),
            _ => None,
        };
        sink(Event::Connecting);
        match session(login, &mut cmds, &sink, &mut next).await {
            Ok(reason) => sink(Event::LoggedOut { reason }),
            Err(_) if next.is_some() => {} // replaced by a newer login
            Err(e) if saved.is_some() && is_network(&e) => {
                let Some(a) = saved else { continue };
                tracing::warn!("can't reach Steam for {}: {e}", a.account_name);
                let offline_ready = offline::load_account(a.steam_id).is_some();
                sink(Event::ConnectionError { account: a.account_name, message: e.to_string(), offline_ready });
            }
            Err(e) => sink(Event::LoginFailed(e.to_string())),
        }
    }
}

pub(crate) async fn connect_any() -> Result<(Connection, net::connection::Events), Error> {
    let servers = net::directory::websocket_servers().await?;
    let mut last = None;
    for server in servers.iter().take(4) {
        match tokio::time::timeout(Duration::from_secs(10), Connection::connect(server)).await {
            Ok(Ok(c)) => return Ok(c),
            Ok(Err(e)) => {
                tracing::warn!("{server}: {e}");
                last = Some(e);
            }
            Err(_) => {
                tracing::warn!("{server}: no answer");
                last = Some(net::Error::Timeout);
            }
        }
    }
    Err(last.unwrap_or(net::Error::NoServers).into())
}

/// Returns `Ok(reason)` once a logged-in session ends, `Err` if login failed.
/// The network failed (no connection, timeout, Steam down), as opposed to
/// Steam saying no to the login.
fn is_network(e: &Error) -> bool {
    match e {
        Error::Net(net::Error::EResult(code, _)) | Error::Auth(auth::Error::Net(net::Error::EResult(code, _))) => {
            // NoConnection, Timeout, ServiceUnavailable, TryAnotherCM.
            matches!(*code, 3 | 16 | eresult::SERVICE_UNAVAILABLE | eresult::TRY_ANOTHER_CM)
        }
        Error::Net(net::Error::Decode(_) | net::Error::Truncated) => false,
        Error::Net(_) | Error::Auth(auth::Error::Net(_)) => true,
        _ => false,
    }
}

/// Worth trying again later (while reconnecting): network trouble, or
/// Steam being busy. Anything else means the saved login is no good.
fn is_transient(e: &Error) -> bool {
    is_network(e) || matches!(e, Error::Net(net::Error::EResult(code, _)) if matches!(*code, eresult::FAIL | eresult::RATE_LIMIT_EXCEEDED | eresult::LOGIN_THROTTLED))
}

/// What a successful `ClientLogon` told us.
#[derive(Clone, Copy)]
struct Logon {
    steam_id: SteamId,
    heartbeat: i32,
    cell_id: u32,
    public_ip: u32,
}

/// `ClientLogon` with the saved refresh token, on a fresh connection.
async fn logon(conn: &Connection, events: &mut net::connection::Events, account: &store::SavedAccount) -> Result<Logon, Error> {
    let device = Device::default();
    conn.set_session(account.steam_id, 0);
    conn.send(
        emsg::CLIENT_LOGON,
        &CMsgClientLogon {
            protocol_version: Some(PROTOCOL_VERSION),
            client_os_type: Some(OS_TYPE_WIN11),
            client_language: Some("english".into()),
            should_remember_password: Some(true),
            account_name: Some(account.account_name.clone()),
            access_token: Some(account.refresh_token.clone()),
            machine_name: Some(device.name.clone()),
            chat_mode: Some(2),
            // Steam tells sessions on one account apart by this id: a second
            // sign-in with the same id replaces the first (error 34). Each run
            // of the app gets its own, like separate PCs; reconnecting keeps it,
            // so the new session replaces only our own old one.
            obfuscated_private_ip: Some(CMsgIpAddress {
                ip: Some(c_msg_ip_address::Ip::V4(logon_id() ^ 0xBAAD_F00D)),
            }),
            ..Default::default()
        },
    )?;
    let reply = wait_for(events, emsg::CLIENT_LOGON_RESPONSE).await?;
    let resp: CMsgClientLogonResponse = reply.body()?;
    if resp.eresult() != eresult::OK {
        if matches!(resp.eresult(), eresult::ACCESS_DENIED | eresult::INVALID_PASSWORD | eresult::EXPIRED) {
            store::remove(&account.account_name);
        }
        return Err(net::Error::EResult(resp.eresult(), String::new()).into());
    }
    let steam_id = reply.header.steamid.filter(|&s| s != 0).unwrap_or(account.steam_id);
    conn.set_session(steam_id, reply.header.client_sessionid());
    let public_ip = match resp.public_ip.as_ref().and_then(|ip| ip.ip.as_ref()) {
        Some(c_msg_ip_address::Ip::V4(v)) => *v,
        _ => 0,
    };
    Ok(Logon { steam_id, heartbeat: resp.heartbeat_seconds(), cell_id: resp.cell_id(), public_ip })
}

/// A new connection and sign-in for a session that lost its connection.
async fn reconnect(account: store::SavedAccount) -> Result<(Connection, net::connection::Events, Logon), Error> {
    let (conn, mut events) = connect_any().await?;
    conn.send(emsg::CLIENT_HELLO, &CMsgClientHello { protocol_version: Some(PROTOCOL_VERSION) })?;
    let info = logon(&conn, &mut events, &account).await?;
    Ok((conn, events, info))
}

async fn session(login: Login, cmds: &mut Cmds, sink: &Sink, next: &mut Option<Command>) -> Result<String, Error> {
    if let Login::Offline(account) = &login {
        if offline::load_account(account.steam_id).is_none() {
            return Err(Error::Other("This account hasn't signed in online on this PC yet, so it can't start in offline mode.".into()));
        }
        return online(None, cmds, sink, account).await;
    }
    let (conn, mut events) = connect_any().await?;
    conn.send(emsg::CLIENT_HELLO, &CMsgClientHello { protocol_version: Some(PROTOCOL_VERSION) })?;
    let device = Device::default();

    let account = match login {
        Login::Saved(saved) | Login::Offline(saved) => saved,
        Login::Qr => {
            let mut pending = auth::begin_qr(&conn, &device).await?;
            let Some(tokens) = guard_flow(&conn, &mut pending, cmds, sink, next).await? else {
                return Err(Error::Other("Login cancelled".into()));
            };
            store::SavedAccount {
                account_name: tokens.account_name,
                steam_id: tokens.steam_id,
                persona_name: String::new(),
                avatar_hash: None,
                refresh_token: tokens.refresh_token,
                guard_data: tokens.guard_data,
            }
        }
        Login::Password { account, password } => {
            let guard_data = store::credentials(&account).and_then(|a| a.guard_data);
            let mut pending = auth::begin(&conn, &account, &password, guard_data, &device).await?;
            drop(password);
            let Some(tokens) = guard_flow(&conn, &mut pending, cmds, sink, next).await? else {
                return Err(Error::Other("Login cancelled".into()));
            };
            store::SavedAccount {
                account_name: if tokens.account_name.is_empty() { account } else { tokens.account_name },
                steam_id: tokens.steam_id,
                persona_name: String::new(),
                avatar_hash: None,
                refresh_token: tokens.refresh_token,
                guard_data: tokens.guard_data,
            }
        }
    };

    let info = logon(&conn, &mut events, &account).await?;
    store::upsert(account.clone());
    sink(Event::LoggedIn { steam_id: info.steam_id, account: account.account_name.clone() });
    online(Some((conn, events, info)), cmds, sink, &account).await
}

async fn guard_flow(
    conn: &Connection,
    pending: &mut PendingAuth,
    cmds: &mut Cmds,
    sink: &Sink,
    next: &mut Option<Command>,
) -> Result<Option<auth::Tokens>, Error> {
    let mut shown_url = pending.challenge_url.clone();
    if let Some(url) = &shown_url {
        sink(Event::QrChallenge { url: url.clone() });
    } else if pending.preferred() != Guard::None {
        sink(Event::GuardRequired { guards: pending.guards.clone() });
    }
    let mut tick = tokio::time::interval(pending.interval);
    loop {
        tokio::select! {
            _ = tick.tick() => {
                if let Some(t) = pending.poll(conn).await? {
                    return Ok(Some(t));
                }
                if pending.challenge_url != shown_url {
                    shown_url = pending.challenge_url.clone();
                    if let Some(url) = &shown_url {
                        sink(Event::QrChallenge { url: url.clone() });
                    }
                }
            }
            cmd = cmds.recv() => match cmd {
                Some(Command::SubmitCode(code)) => match pending.submit_code(conn, &code).await {
                    Ok(()) => {
                        if let Some(t) = pending.poll(conn).await? {
                            return Ok(Some(t));
                        }
                    }
                    Err(e) => sink(Event::GuardCodeRejected(e.to_string())),
                },
                Some(Command::CancelLogin) | None => return Ok(None),
                Some(c @ (Command::LoginPassword { .. } | Command::LoginSaved { .. } | Command::LoginQr)) => {
                    *next = Some(c);
                    return Ok(None);
                }
                Some(_) => {}
            }
        }
    }
}

async fn wait_for(events: &mut net::connection::Events, want: u32) -> Result<Packet, Error> {
    let deadline = tokio::time::sleep(Duration::from_secs(30));
    tokio::pin!(deadline);
    loop {
        tokio::select! {
            p = events.recv() => match p {
                Some(p) if p.emsg == want => return Ok(p),
                Some(p) if p.emsg == emsg::CLIENT_LOGGED_OFF => {
                    let off: CMsgClientLoggedOff = p.body()?;
                    return Err(net::Error::EResult(off.eresult(), String::new()).into());
                }
                Some(_) => {}
                None => return Err(net::Error::Disconnected.into()),
            },
            _ = &mut deadline => return Err(net::Error::Timeout.into()),
        }
    }
}

/// Data the online loop keeps between messages.
struct Online {
    conn: Connection,
    me: SteamId,
    account: String,
    friends: HashMap<SteamId, Relationship>,
    clans: HashMap<SteamId, crate::community_actions::ClanRelationship>,
    personas: HashMap<SteamId, Persona>,
    /// Track Steam Family shared library ownership and currently running copies.
    family_shared: HashMap<AppId, Vec<SteamId>>,
    family_running: HashMap<AppId, Vec<SteamId>>,
    /// Friends' rich presence as Steam last sent it (for the games we run).
    friend_rich: HashMap<SteamId, Vec<(String, String)>>,
    /// Games started with the 64-bit steamclient.dll, the one built with
    /// friend updates (FriendChanged): an older steamclient32.dll would drop
    /// the whole batch of events on a kind it doesn't know.
    friend_updates: std::collections::HashSet<AppId>,
    apps: HashMap<AppId, OwnedApp>,
    playing: Option<AppId>,
    /// Idle farming: games reported as played without starting them.
    idle: IdleFarm,

    /// Process ids of games we started.
    running: HashMap<AppId, u32>,
    cell_id: u32,
    /// Content host the player picked (a partner CDN), tried first.
    download_host: Option<String>,
    /// Games whose names we've looked up (not in the library).
    names_asked: std::collections::HashSet<AppId>,
    /// Your nicknames for people.
    nicknames: HashMap<SteamId, String>,
    /// Download region the player picked (overrides the login's region).
    download_cell: Option<u32>,
    /// Steam Cloud: where `userdata` is, and games the player turned it off for.
    steam_root: Option<std::path::PathBuf>,
    cloud_off: std::collections::HashSet<AppId>,
    /// Install folders of games we started (for the upload after they close).
    launched_dirs: HashMap<AppId, std::path::PathBuf>,
    queue: std::collections::VecDeque<crate::download::InstallRequest>,
    active: Option<(AppId, std::sync::Arc<depot::Progress>)>,
    /// The running download's request, kept so it can be saved and resumed.
    active_req: Option<crate::download::InstallRequest>,
    /// Games whose first-time setup was dealt with this session (done, or
    /// tried and failed: it's tried again next time the app starts).
    setup_checked: std::collections::HashSet<AppId>,
    /// Where a launch goes to continue after its first-time setup.
    launch_tx: Option<mpsc::UnboundedSender<(AppId, std::path::PathBuf, crate::LaunchArgs)>>,
    /// The running download is being set aside for a queued one ("download
    /// now"); when it stops it goes back in the queue, second.
    set_aside: Option<crate::download::InstallRequest>,
    /// Unfinished downloads from the last run were put back in the queue.
    downloads_restored: bool,
    /// The library came from Steam this session (not just the saved copy
    /// shown at start-up). Installs wait for it: the saved depot info may be
    /// out of date.
    apps_fresh: bool,
    /// Games whose files are being verified, with the check's progress.
    verifying: HashMap<AppId, std::sync::Arc<local::manage::Progress>>,
    limit_kbps: u64,
    concurrency: u32,
    /// The hours automatic updates may run in (`None` = any time).
    update_hours: Option<(u8, u8)>,
    refresh_token: String,
    /// Short-lived web token for steamcommunity.com (memory only).
    web: crate::market::WebCache,
    /// Pipe that games with our steamclient DLL talk to.
    ipc: crate::ipc::Server,
    /// Each running game's token on that pipe.
    launch_tokens: HashMap<AppId, String>,
    /// Games the official Steam client runs (anti-cheat), by install folder.
    official: HashMap<AppId, std::path::PathBuf>,
    /// Two-letter country of this connection.
    country: String,
    /// The wallet's Steam currency code, once known (prices and cart country).
    wallet_currency: Option<i32>,
    /// Auth session tickets for games with our steamclient.
    auth: crate::ipc::SharedAuth,
    /// Game servers hosted by running games (each has its own Steam sign-in).
    game_servers: crate::gameserver::Hosts,
    /// Online, offline mode or reconnecting.
    link: Link,
    /// The player wants to be online (false after "Go offline").
    want_online: bool,
    /// The reconnect running now was a "Go online" from offline mode.
    from_offline: bool,
    /// Bumped for every new connection (tells stale checks apart).
    generation: u64,
    /// When Steam last sent anything (to spot a connection gone silent).
    last_rx: std::time::Instant,
    probing: bool,
    /// The status the player chose (set again after reconnecting).
    persona_state: PersonaState,
    /// Games running while not connected: (start, in offline mode).
    unconnected_play: HashMap<AppId, (u64, bool)>,
    /// The running download was paused because the connection dropped.
    auto_paused: bool,
    /// The offline cache needs writing; when it was last written.
    cache_dirty: bool,
    cache_saved: std::time::Instant,
    /// Games whose pending Steam Cloud upload is running.
    cloud_flushing: std::sync::Arc<std::sync::Mutex<std::collections::HashSet<AppId>>>,
    /// Voice chat: calls and channels.
    voice: crate::voice::Voice,
    /// Library collections as last read from Steam.
    collections: crate::collections::Shared,
}

/// Seconds before reconnect attempt `n` (1, 2, …), like Steam: quick at
/// first, then at most once a minute.
fn backoff(attempt: u32) -> u32 {
    match attempt {
        0 | 1 => 2,
        n => (5u32 << (n - 2).min(4)).min(60),
    }
}

fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// A packet stream that never delivers anything (while not connected).
fn quiet_events() -> (mpsc::UnboundedSender<Packet>, net::connection::Events) {
    mpsc::unbounded_channel()
}

/// How a server message ends the session.
enum Ended {
    /// Signed out for good (logged off, replaced): back to sign-in.
    Logout(String),
    /// Steam dropped us for a reason that passes (maintenance, busy server).
    Dropped,
}

/// The signed-in session, connected or not. `link` is `None` for offline
/// mode: everything comes from the cache saved at the last sign-in. A lost
/// connection doesn't end it: running games and the UI carry on while it
/// reconnects in the background.
async fn online(
    link: Option<(Connection, net::connection::Events, Logon)>,
    cmds: &mut Cmds,
    sink: &Sink,
    account: &store::SavedAccount,
) -> Result<String, Error> {
    launch::repair();
    let (ipc_server, mut ipc_rx) = crate::ipc::Server::start();
    // Put Valve's steamclient back in the registry however this session ends.
    struct RestoreRegistry;
    impl Drop for RestoreRegistry {
        fn drop(&mut self) {
            launch::swap_restore_now();
        }
    }
    let _restore = RestoreRegistry;
    let offline_start = link.is_none();
    // Keeps the quiet stream open while not connected.
    let mut quiet_tx: Option<mpsc::UnboundedSender<Packet>> = None;
    let (conn, mut events, info) = match link {
        Some(l) => l,
        None => {
            let (tx, rx) = quiet_events();
            quiet_tx = Some(tx);
            (Connection::closed(), rx, Logon { steam_id: account.steam_id, heartbeat: 9, cell_id: 0, public_ip: 0 })
        }
    };
    let me = info.steam_id;
    let mut st = Online {
        conn: conn.clone(),
        me,
        account: account.account_name.clone(),
        friends: HashMap::new(),
        clans: HashMap::new(),
        personas: HashMap::new(),
        friend_rich: HashMap::new(),
        friend_updates: Default::default(),
        apps: HashMap::new(),
        playing: None,
        idle: Default::default(),
        running: HashMap::new(),
        cell_id: info.cell_id,
        download_cell: None,
        names_asked: Default::default(),
        nicknames: Default::default(),
        download_host: None,
        steam_root: None,
        cloud_off: Default::default(),
        family_shared: HashMap::new(),
        family_running: HashMap::new(),
        launched_dirs: HashMap::new(),
        queue: Default::default(),
        active_req: None,
        set_aside: None,
        setup_checked: Default::default(),
        launch_tx: None,
        downloads_restored: false,
        apps_fresh: false,
        verifying: HashMap::new(),
        active: None,
        limit_kbps: 0,
        concurrency: 16,
        update_hours: None,
        refresh_token: account.refresh_token.clone(),
        web: Default::default(),
        ipc: ipc_server,
        launch_tokens: HashMap::new(),
        official: HashMap::new(),
        country: String::new(),
        wallet_currency: None,
        auth: crate::ipc::Auth::new(info.public_ip),
        game_servers: Default::default(),
        link: if offline_start { Link::Offline } else { Link::Online },
        want_online: !offline_start,
        generation: 0,
        last_rx: std::time::Instant::now(),
        probing: false,
        persona_state: PersonaState::Online,
        unconnected_play: HashMap::new(),
        auto_paused: false,
        cache_dirty: false,
        cache_saved: std::time::Instant::now(),
        cloud_flushing: Default::default(),
        voice: crate::voice::Voice::spawn(sink.clone()),
        collections: Default::default(),
        from_offline: false,
    };
    let (dl_tx, mut dl_rx) = mpsc::unbounded_channel::<(AppId, Result<String, String>)>();
    let (apps_tx, mut apps_rx) = mpsc::unbounded_channel::<Vec<OwnedApp>>();
    let (exit_tx, mut exit_rx) = mpsc::unbounded_channel::<AppId>();
    // Launches that waited for a Steam Cloud download.
    let (launch_tx, mut launch_rx) = mpsc::unbounded_channel::<(AppId, std::path::PathBuf, crate::LaunchArgs)>();
    st.launch_tx = Some(launch_tx.clone());
    // Launches that waited for Workshop downloads (Steam Cloud comes next).
    let (ws_tx, mut ws_rx) = mpsc::unbounded_channel::<(AppId, std::path::PathBuf, crate::LaunchArgs)>();
    // Verifications that ended.
    let (vf_tx, mut vf_rx) = mpsc::unbounded_channel::<(AppId, local::manage::VerifyReport)>();
    // Reconnect attempts, and checks of a connection that went quiet.
    let (rc_tx, mut rc_rx) = mpsc::unbounded_channel::<Result<(Connection, net::connection::Events, Logon), Error>>();
    let (probe_tx, mut probe_rx) = mpsc::unbounded_channel::<(u64, bool)>();
    let (flush_tx, mut flush_rx) = mpsc::unbounded_channel::<()>();
    let mut retry_at: Option<tokio::time::Instant> = None;
    let mut connecting = false;
    let mut hb = tokio::time::interval(Duration::from_secs(info.heartbeat.clamp(5, 60) as u64));
    hb.tick().await;

    if offline_start {
        match offline::load_account(me) {
            Some(cache) => st.start_offline(cache, sink),
            None => return Err(Error::Other("No offline data for this account".into())),
        }
    } else {
        sink(Event::Link(Link::Online));
        st.connected(sink);
        // Show the library saved at the last sign-in right away, like Steam;
        // the fresh one from Steam replaces it in a few seconds.
        if let Some(cache) = offline::load_account(me).filter(|c| !c.apps.is_empty()) {
            tracing::info!("showing the saved library ({} apps) while Steam sends the current one", cache.apps.len());
            st.apps = cache.apps.iter().map(|a| (a.app_id, a.clone())).collect();
            sink(Event::Apps(cache.apps));
        }
        // Play time and stats from an earlier offline run go to Steam now.
        st.flush_offline(sink);
    }
    let (family_tx, mut family_rx) = mpsc::unbounded_channel::<HashMap<AppId, Vec<SteamId>>>();
    if !offline_start {
        let (conn, sink, me, ftx) = (st.conn.clone(), sink.clone(), st.me, family_tx.clone());
        tokio::spawn(async move {
            if let Some(map) = load_family(&conn, me, "english", &sink).await {
                let _ = ftx.send(map);
            }
        });
    }
    st.send_offline_lists(sink);

    // The connection is gone: carry on without it and try again soon.
    macro_rules! lost {
        ($why:expr) => {{
            tracing::warn!("lost the connection to Steam: {}", $why);
            let (tx, rx) = st.drop_connection(sink, false);
            events = rx;
            quiet_tx = Some(tx);
            retry_at = Some(tokio::time::Instant::now() + Duration::from_secs(backoff(1) as u64));
        }};
    }

    // Launch with Steam Cloud first, like Steam: bring down newer cloud
    // saves (games the official client runs get its own cloud sync).
    macro_rules! launch_cloud {
        ($app_id:expr, $install_dir:expr, $args:expr) => {{
            let (app_id, install_dir, args): (AppId, std::path::PathBuf, crate::LaunchArgs) = ($app_id, $install_dir, $args);
            if let Err(e) = launch::safe_connect_args(&args.connect) {
                sink(Event::Error(e));
            } else {
                // Like Steam: bring down newer cloud saves first (games the
                // official client runs get its own cloud sync instead).
                let official = st.apps.get(&app_id).is_some_and(|a| matches!(launch::mode(a, &install_dir), crate::LaunchMode::OfficialSteam { .. }));
                match st.cloud_target(app_id, &install_dir).filter(|_| !official) {
                    // Offline: play with the saves on this PC; they go up once online.
                    Some(_) if st.link != Link::Online && !st.running.contains_key(&app_id) => {
                        sink(Event::CloudSkipped { app_id });
                        let _ = st.launch(app_id, &install_dir, &args, sink, &exit_tx);
                    }
                    Some(target) if !st.running.contains_key(&app_id) => {
                        sink(Event::CloudSyncing { app_id });
                        let (conn, sink, tx) = (st.conn.clone(), sink.clone(), launch_tx.clone());
                        tokio::spawn(async move {
                            let report = crate::cloud::sync(&conn, &target, crate::cloud::Mode::Download, &[], &[]).await;
                            let blocked = !report.conflicts.is_empty();
                            sink(Event::CloudReport { report, held_launch: blocked.then(|| args.clone()) });
                            if !blocked {
                                let _ = tx.send((app_id, install_dir, args));
                            }
                        });
                    }
                    _ => {
                        let _ = st.launch(app_id, &install_dir, &args, sink, &exit_tx);
                    }
                }
            }
        }};
    }

    loop {
        let conn = st.conn.clone();
        let idle_stop = st.idle.stop_at();
        tokio::select! {
            p = events.recv() => match p {
                Some(p) => {
                    st.last_rx = std::time::Instant::now();
                    match st.handle(p, sink, &apps_tx) {
                        Ok(None) => {}
                        Ok(Some(Ended::Logout(reason))) => return Ok(reason),
                        Ok(Some(Ended::Dropped)) => lost!("Steam ended the session for now"),
                        Err(e) => tracing::warn!("bad message from Steam: {e}"),
                    }
                }
                None => lost!("the server closed the connection"),
            },
            cmd = cmds.recv() => match cmd {
                None => return Ok("Shutting down".into()),
                Some(Command::LogOut) => {
                    let _ = conn.send(emsg::CLIENT_LOG_OFF, &CMsgClientLogOff {});
                    return Ok("Logged out".into());
                }
                Some(Command::GoOnline) => {
                    if st.link != Link::Online && !connecting {
                        st.from_offline = st.link == Link::Offline;
                        st.want_online = true;
                        retry_at = Some(tokio::time::Instant::now());
                    }
                }
                Some(Command::GoOffline) => {
                    st.want_online = false;
                    retry_at = None;
                    // Farming needs Steam: it stops going into offline mode.
                    if st.idle.active() {
                        st.idle = IdleFarm::default();
                        sink(Event::Idle(IdleStatus::default()));
                    }
                    if st.link == Link::Online {
                        let _ = conn.send(emsg::CLIENT_LOG_OFF, &CMsgClientLogOff {});
                        let (tx, rx) = st.drop_connection(sink, true);
                        events = rx;
                        quiet_tx = Some(tx);
                    } else {
                        st.set_link(Link::Offline, sink);
                    }
                }
                Some(Command::SetPersonaState(s)) => {
                    st.persona_state = s;
                    let _ = set_persona(&conn, s);
                }
                Some(Command::JoinRunningGame { app_id, friend, connect }) => {
                    let lobby = lobby_of(&connect);
                    st.ipc.push(app_id, crate::ipc::protocol::GameEvent::JoinRequested { lobby, friend, connect });
                }
                Some(Command::AttachGame { app_id, install_dir }) => {
                    st.launched_dirs.insert(app_id, install_dir);
                    let token = st.ipc.register(app_id);
                    sink(Event::GameAttached { app_id, env: st.ipc.env_value(&token) });
                }
                // No playing, updating or checking a game while its files move.
                Some(Command::Launch { app_id, .. } | Command::LaunchWithoutCloud { app_id, .. }) if local::relocate::is_moving(app_id) => {
                    sink(Event::StoreError("This game is being moved. Try again when that finishes.".into()));
                }
                Some(Command::Install(req)) if local::relocate::is_moving(req.app_id) => {
                    sink(Event::StoreError("This game is being moved. Try again when that finishes.".into()));
                }
                Some(Command::VerifyGame { game, .. }) if local::relocate::is_moving(game.app_id) => {
                    sink(Event::VerifyFinished { app_id: game.app_id, result: Err("This game is being moved. Try again when that finishes.".into()) });
                }
                // Like Steam: no playing while the game's files are changing.
                Some(Command::Launch { app_id, .. }) if st.verifying.contains_key(&app_id) || st.active.as_ref().is_some_and(|(a, _)| *a == app_id) => {
                    sink(Event::StoreError("This game is being updated or verified. You can play when that finishes.".into()));
                }
                Some(Command::VerifyGame { game, steam_root }) => {
                    let app_id = game.app_id;
                    if st.running.contains_key(&app_id) {
                        sink(Event::VerifyFinished { app_id, result: Err("Close the game before verifying its files.".into()) });
                    } else if st.verifying.contains_key(&app_id) || st.active.as_ref().is_some_and(|(a, _)| *a == app_id) {
                        sink(Event::VerifyFinished { app_id, result: Err("This game is already being updated or verified.".into()) });
                    } else {
                        let progress = std::sync::Arc::new(local::manage::Progress::default());
                        st.verifying.insert(app_id, progress.clone());
                        // The check runs on a blocking thread; this task shows its
                        // progress on the Downloads page twice a second and then
                        // reports the result, so no progress arrives after it.
                        let (p2, sink2, tx) = (progress.clone(), sink.clone(), vf_tx.clone());
                        let result = std::sync::Arc::new(std::sync::Mutex::new(None));
                        let result2 = result.clone();
                        tokio::spawn(async move {
                            loop {
                                if let Some(report) = result2.lock().unwrap().take() {
                                    let _ = tx.send((app_id, report));
                                    break;
                                }
                                sink2(Event::Download(model::DownloadStatus {
                                    app_id,
                                    phase: model::DownloadPhase::Verifying,
                                    disk_done: p2.done_bytes.load(std::sync::atomic::Ordering::Relaxed),
                                    disk_total: p2.total_bytes.load(std::sync::atomic::Ordering::Relaxed),
                                    ..Default::default()
                                }));
                                tokio::time::sleep(Duration::from_millis(500)).await;
                            }
                        });
                        tokio::task::spawn_blocking(move || {
                            let report = local::manage::verify(&steam_root, &game, &progress);
                            *result.lock().unwrap() = Some(report);
                        });
                    }
                }
                Some(Command::CancelVerify { app_id }) => {
                    if let Some(p) = st.verifying.get(&app_id) {
                        p.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                    }
                }
                Some(Command::Launch { app_id, install_dir, args }) => {
                    if let Err(e) = launch::safe_connect_args(&args.connect) {
                        sink(Event::Error(e));
                        continue;
                    }
                    // Like Steam: subscribed Workshop items are downloaded
                    // (or updated) before the game starts, then cloud saves.
                    let official = st.apps.get(&app_id).is_some_and(|a| matches!(launch::mode(a, &install_dir), crate::LaunchMode::OfficialSteam { .. }));
                    let library = crate::workshop::library_of(&install_dir).filter(|_| !official && st.link == Link::Online && !st.running.contains_key(&app_id));
                    match library {
                        Some(library) => {
                            let (conn, sink, tx, me, cell) = (st.conn.clone(), sink.clone(), ws_tx.clone(), st.me, st.download_cell.unwrap_or(st.cell_id));
                            tokio::spawn(async move {
                                let shown = |done, total, title: &str| sink(Event::WorkshopPreparing { app_id, done, total, title: title.to_string() });
                                let result = crate::workshop::sync_with_progress(&conn, me, app_id, &library, cell, Vec::new(), shown).await;
                                sink(Event::WorkshopPreparing { app_id, done: 0, total: 0, title: String::new() });
                                if !matches!(&result, Ok(r) if r.downloaded.is_empty() && r.failed.is_empty()) {
                                    sink(Event::WorkshopSync { app_id, result });
                                }
                                let _ = tx.send((app_id, install_dir, args));
                            });
                        }
                        None => launch_cloud!(app_id, install_dir, args),
                    }
                }
                Some(Command::SyncWorkshop { app_id }) => st.sync_workshop(app_id, Vec::new(), sink),
                Some(Command::LaunchWithoutCloud { app_id, install_dir, args }) => {
                    let _ = st.launch(app_id, &install_dir, &args, sink, &exit_tx);
                }
                Some(Command::ProbeRegions) => {
                    let sink = sink.clone();
                    tokio::spawn(async move {
                        sink(Event::Regions(crate::regions::probe().await));
                    });
                }
                Some(Command::DownloadRegion { cell_id, host }) => {
                    st.download_cell = cell_id;
                    st.download_host = host;
                }
                Some(Command::CloudSettings { steam_root, disabled }) => {
                    st.steam_root = steam_root;
                    st.cloud_off = disabled.into_iter().collect();
                }
                Some(Command::CloudSync { app_id, install_dir, mode, keep_local, keep_cloud, then_launch }) => {
                    // A manual sync works even when automatic sync is off.
                    if let Some(target) = st.cloud_target_any(app_id, &install_dir) {
                        sink(Event::CloudSyncing { app_id });
                        let (conn, sink, tx, me) = (conn.clone(), sink.clone(), launch_tx.clone(), st.me);
                        tokio::spawn(async move {
                            let report = crate::cloud::sync(&conn, &target, mode, &keep_local, &keep_cloud).await;
                            let blocked = !report.conflicts.is_empty();
                            if matches!(mode, crate::cloud::Mode::Upload | crate::cloud::Mode::Sync) && report.errors.is_empty() && !blocked {
                                offline::remove_cloud_pending(me, app_id);
                                sink(Event::CloudPending(offline::cloud_pending(me).iter().map(|p| p.0).collect()));
                            }
                            sink(Event::CloudReport { report, held_launch: then_launch.clone().filter(|_| blocked) });
                            if let (Some(args), false) = (then_launch, blocked) {
                                let _ = tx.send((app_id, install_dir, args));
                            }
                        });
                    }
                }
                Some(Command::StopGame { app_id }) => {
                    if let Some(dir) = st.official.get(&app_id).cloned() {
                        tokio::task::spawn_blocking(move || launch::kill_in_folder(&dir));
                    } else if let Some(pid) = st.running.get(&app_id).copied() {
                        tokio::task::spawn_blocking(move || launch::kill_tree(pid));
                    }
                }
                Some(Command::IdleStart { app_ids, duration, pause_on_launch }) => {
                    if st.link != Link::Online {
                        sink(Event::Error("Farming needs a connection to Steam".into()));
                    } else if app_ids.is_empty() {
                        st.stop_idle(false, sink);
                    } else {
                        let mut farm = IdleFarm { duration, pause_on_launch, ..Default::default() };
                        farm.start(app_ids);
                        st.idle = farm;
                        st.sync_idle_pause();
                        let _ = st.send_played();
                        sink(Event::Idle(st.idle.status()));
                    }
                }
                Some(Command::IdleGames { app_ids }) => {
                    if st.idle.active() {
                        if app_ids.is_empty() {
                            st.stop_idle(false, sink);
                        } else {
                            st.idle.set_games(app_ids);
                            let _ = st.send_played();
                            sink(Event::Idle(st.idle.status()));
                        }
                    }
                }
                Some(Command::IdleOptions { pause_on_launch, duration }) => {
                    st.idle.pause_on_launch = pause_on_launch;
                    st.idle.duration = duration;
                    if st.idle.active() {
                        st.sync_idle_pause();
                        if st.idle.expired() {
                            st.stop_idle(true, sink);
                        } else {
                            let _ = st.send_played();
                            sink(Event::Idle(st.idle.status()));
                        }
                    }
                }
                Some(Command::IdleStop) => st.stop_idle(false, sink),
                Some(Command::ForgetAccount { account }) => store::remove(&account),
                Some(Command::SendMessage { to, text }) => st.send_message(to, text, sink),
                Some(Command::InviteToLobby { app_id, lobby, friend }) => {
                    // Steam's own lobby invite: it lets them in (private and
                    // friends-only lobbies) and Steam writes the [lobbyinvite]
                    // chat message every client shows.
                    crate::ipc::lobby_invite(&st.conn, app_id, lobby, friend);
                }
                Some(Command::LoadHistory { friend }) => st.load_history(friend, sink),
                Some(Command::LoadProfile { steam_id }) => st.load_profile(steam_id, sink),
                Some(Command::AddFriend { steam_id }) => {
                    let _ = conn.send(emsg::CLIENT_ADD_FRIEND, &CMsgClientAddFriend { steamid_to_add: Some(steam_id), ..Default::default() });
                }
                Some(Command::RemoveFriend { steam_id }) => {
                    let _ = conn.send(emsg::CLIENT_REMOVE_FRIEND, &CMsgClientRemoveFriend { friendid: Some(steam_id) });
                }
                Some(Command::LoadInventory { steam_id, app_id, context_id, language }) => st.load_inventory(steam_id, app_id, context_id, language, sink),
                Some(Command::LoadInventoryApps { steam_id }) => st.load_inventory_apps(steam_id, sink),
                Some(Command::MarketPrice { app_id, hash_name, currency, country, full }) => st.market_price(app_id, hash_name, currency, country, full, sink),
                Some(Command::MarketPrices { app_id, names, currency }) => st.with_web(sink, move |web, sink| async move {
                    let r = crate::market::price_pages(web.as_deref().ok(), app_id, &names, currency, |page| {
                        for (hash_name, p) in page {
                            sink(Event::MarketPrice { app_id, hash_name, result: Ok(p) });
                        }
                    })
                    .await;
                    if let Err(e) = r {
                        tracing::info!("market prices for {app_id}: {e}");
                    }
                    sink(Event::MarketPricesDone { app_id });
                }),
                Some(Command::SellItem { app_id, context_id, asset_id, amount, receive }) => st.sell_item(app_id, context_id, asset_id, amount, receive, sink),
                Some(Command::LoadMyListings) => st.my_listings(sink),
                Some(Command::LoadMarketHistory { start, language }) => st.with_web(sink, move |web, sink| async move {
                    let result = match web {
                        Ok(w) => crate::market::history(&w, start, &language).await,
                        Err(e) => Err(e),
                    };
                    sink(Event::MarketHistory { start, result });
                }),
                Some(Command::LoadTradeOffers { language }) => st.trade_offers(language, sink),
                Some(Command::LoadChatGroups) => {
                    let (conn, sink) = (st.conn.clone(), sink.clone());
                    tokio::spawn(async move {
                        match crate::groupchat::groups(&conn).await {
                            Ok((groups, members)) => {
                                // Names and avatars for members who aren't friends.
                                let mut ids: Vec<SteamId> = members.iter().flat_map(|(_, who)| who.iter().copied()).collect();
                                ids.sort_unstable();
                                ids.dedup();
                                for chunk in ids.chunks(100) {
                                    let _ = conn.send(emsg::CLIENT_REQUEST_FRIEND_DATA, &CMsgClientRequestFriendData { persona_state_requested: Some(PERSONA_FLAGS), friends: chunk.to_vec() });
                                }
                                sink(Event::ChatGroupMembers(members));
                                sink(Event::ChatGroups(Ok(groups)));
                            }
                            Err(e) => sink(Event::ChatGroups(Err(e))),
                        }
                    });
                }
                Some(Command::LoadGroupHistory { group, room, before }) => {
                    let (conn, sink) = (st.conn.clone(), sink.clone());
                    tokio::spawn(async move {
                        let result = crate::groupchat::history(&conn, group, room, before).await;
                        sink(Event::GroupHistory { group, room, result, older: before.is_some() });
                    });
                }
                Some(Command::SendGroupMessage { group, room, text }) => {
                    let (conn, sink, me) = (st.conn.clone(), sink.clone(), st.me);
                    tokio::spawn(async move {
                        match crate::groupchat::send(&conn, me, group, room, &text).await {
                            Ok(m) => sink(Event::GroupMessage(m)),
                            Err(error) => sink(Event::GroupMessageFailed { group, room, error }),
                        }
                    });
                }
                Some(Command::AckGroupRoom { group, room, time }) => {
                    crate::groupchat::ack(&st.conn, group, room, time);
                    sink(Event::GroupRoomRead { group, room });
                }
                Some(Command::LoadProfileEdit { language }) => {
                    let conn = st.conn.clone();
                    st.with_web(sink, move |web, sink| async move {
                        let r = match web {
                            Ok(w) => crate::profile_edit::load(&w, &conn, &language).await,
                            Err(e) => Err(e),
                        };
                        sink(Event::ProfileEdit(r));
                    })
                }
                Some(Command::SaveProfileInfo(e)) => st.with_web(sink, move |web, sink| async move {
                    let result = match web {
                        Ok(w) => crate::profile_edit::save_info(&w, &e).await,
                        Err(e) => Err(e),
                    };
                    sink(Event::ProfileSaved { what: model::ProfileSave::Info, result });
                }),
                Some(Command::SaveProfilePrivacy(p)) => st.with_web(sink, move |web, sink| async move {
                    let result = match web {
                        Ok(w) => crate::profile_edit::save_privacy(&w, &p).await,
                        Err(e) => Err(e),
                    };
                    sink(Event::ProfileSaved { what: model::ProfileSave::Privacy, result });
                }),
                Some(Command::UploadAvatar { path }) => st.with_web(sink, move |web, sink| async move {
                    let result = match (web, std::fs::read(&path)) {
                        (Ok(w), Ok(bytes)) => {
                            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "avatar.jpg".into());
                            crate::profile_edit::upload_avatar(&w, bytes, &name).await
                        }
                        (Err(e), _) => Err(e),
                        (_, Err(e)) => Err(e.to_string()),
                    };
                    sink(Event::ProfileSaved { what: model::ProfileSave::Avatar, result });
                }),
                Some(Command::EquipProfileItem { kind, id }) => {
                    let (conn, sink) = (st.conn.clone(), sink.clone());
                    tokio::spawn(async move {
                        let result = crate::profile_edit::equip(&conn, kind, id).await;
                        sink(Event::ProfileSaved { what: model::ProfileSave::Item, result });
                    });
                }
                Some(Command::SetProfileTheme(theme)) => {
                    let (conn, sink) = (st.conn.clone(), sink.clone());
                    tokio::spawn(async move {
                        let result = crate::profile_edit::set_theme(&conn, &theme).await;
                        sink(Event::ProfileSaved { what: model::ProfileSave::Theme, result });
                    });
                }
                Some(Command::SetBackgroundFullScreen { id, full }) => {
                    let (conn, sink) = (st.conn.clone(), sink.clone());
                    tokio::spawn(async move {
                        let result = crate::profile_edit::set_background_full(&conn, id, full).await;
                        sink(Event::ProfileSaved { what: model::ProfileSave::Item, result });
                    });
                }
                Some(Command::SetFavoriteBadge { badge }) => {
                    let (conn, sink) = (st.conn.clone(), sink.clone());
                    tokio::spawn(async move {
                        let result = crate::profile_edit::set_favorite_badge(&conn, badge).await;
                        sink(Event::ProfileSaved { what: model::ProfileSave::Item, result });
                    });
                }
                Some(Command::LoadLocations { country, state }) => st.with_web(sink, move |web, sink| async move {
                    let result = match web {
                        Ok(w) => crate::profile_edit::locations(&w, country.as_deref(), state.as_deref()).await,
                        Err(e) => Err(e),
                    };
                    sink(Event::Locations { country, state, result });
                }),
                Some(Command::LoadAppNames { ids }) => {
                    let (conn, sink) = (st.conn.clone(), sink.clone());
                    tokio::spawn(async move {
                        if let Ok(names) = crate::pics::names(&conn, &ids).await {
                            sink(Event::AppNames(names));
                        }
                    });
                }
                Some(Command::LoadPersonas { ids }) => {
                    for chunk in ids.chunks(100) {
                        let _ = conn.send(emsg::CLIENT_REQUEST_FRIEND_DATA, &CMsgClientRequestFriendData { persona_state_requested: Some(PERSONA_FLAGS), friends: chunk.to_vec() });
                    }
                }
                Some(Command::RespondTradeOffer { id, partner, action }) => st.with_web(sink, move |web, sink| async move {
                    let result = match web {
                        Ok(w) => crate::trade::respond(&w, id, partner, action).await,
                        Err(e) => Err(e),
                    };
                    sink(Event::TradeOfferAnswered { id, action, result });
                }),
                Some(Command::SendTradeOffer { partner, give, get, message, counter, token }) => st.with_web(sink, move |web, sink| async move {
                    let result = match web {
                        Ok(w) => crate::trade::send(&w, partner, &give, &get, &message, counter, token.as_deref()).await,
                        Err(e) => Err(e),
                    };
                    sink(Event::TradeOfferSent { partner, result });
                }),
                Some(Command::LoadSteamCollections) => {
                    let (conn, sink, store) = (conn.clone(), sink.clone(), st.collections.clone());
                    tokio::spawn(async move {
                        sink(Event::SteamCollections(crate::collections::download(&conn, &store).await));
                    });
                }
                Some(Command::SaveSteamCollections(edits)) => {
                    let (conn, sink, store) = (conn.clone(), sink.clone(), st.collections.clone());
                    tokio::spawn(async move {
                        // A filter edit starts from Steam's latest copy, so it
                        // can't overwrite a change made in the official client.
                        let fresh = if edits.iter().any(|e| e.filter.is_some()) { crate::collections::download(&conn, &store).await.map(|_| ()) } else { Ok(()) };
                        let result = match fresh {
                            Ok(()) => crate::collections::save(&conn, &store, &edits).await,
                            Err(e) => Err(e),
                        };
                        if result.is_err() {
                            // Read Steam's copy again, so the next edit starts from it.
                            sink(Event::SteamCollections(crate::collections::download(&conn, &store).await));
                        }
                        sink(Event::SteamCollectionsSaved(result));
                    });
                }
                Some(Command::LoadQuickInvite { new }) => {
                    let (conn, sink, me) = (conn.clone(), sink.clone(), st.me);
                    tokio::spawn(async move {
                        sink(Event::QuickInvite(crate::friends_add::invite(&conn, me, new).await));
                    });
                }
                Some(Command::RedeemQuickInvite { steam_id, token }) => {
                    let (conn, sink) = (conn.clone(), sink.clone());
                    tokio::spawn(async move {
                        let result = crate::friends_add::redeem(&conn, steam_id, &token).await;
                        sink(Event::QuickInviteRedeemed { steam_id, result });
                    });
                }
                Some(Command::SearchUsers { text, page }) => st.with_web(sink, move |web, sink| async move {
                    let result = match web {
                        Ok(web) => crate::friends_add::search(&web, &text, page).await,
                        Err(e) => Err(e),
                    };
                    sink(Event::UserSearch(result));
                }),
                Some(Command::LoadComments { steam_id, start }) => st.with_web(sink, move |web, sink| async move {
                    let result = crate::social::comments(web.as_deref().ok(), steam_id, start).await;
                    sink(Event::Comments { steam_id, result });
                }),
                Some(Command::SetNickname { steam_id, nickname }) => {
                    let nick = nickname.clone().unwrap_or_default();
                    let _ = st.conn.send(emsg::AM_CLIENT_SET_PLAYER_NICKNAME, &CMsgClientSetPlayerNickname { steamid: Some(steam_id), nickname: Some(nick) });
                    match nickname.filter(|n| !n.is_empty()) {
                        Some(n) => st.nicknames.insert(steam_id, n),
                        None => st.nicknames.remove(&steam_id),
                    };
                    let entry = st.personas.entry(steam_id).or_insert_with(|| Persona { steam_id, ..Default::default() });
                    entry.nickname = st.nicknames.get(&steam_id).cloned();
                    sink(Event::Personas(vec![entry.clone()]));
                }
                Some(Command::BlockFriend { steam_id, block }) => st.with_web(sink, move |web, sink| async move {
                    let result = match web {
                        Ok(w) => crate::social::block_user(&w, steam_id, block).await,
                        Err(e) => Err(e),
                    };
                    sink(Event::Blocked { steam_id, result });
                }),
                Some(Command::QueryServer { addr }) => {
                    let sink = sink.clone();
                    tokio::task::spawn_blocking(move || {
                        let result = crate::a2s::query(&addr);
                        sink(Event::ServerInfo { addr, result });
                    });
                }
                Some(Command::PostComment { steam_id, text }) => st.with_web(sink, move |web, sink| async move {
                    let result = match web {
                        Ok(w) => crate::social::post_comment(&w, steam_id, &text).await,
                        Err(e) => Err(e),
                    };
                    let ok = result.is_ok();
                    sink(Event::CommentPosted { steam_id, result: result.map(|_| ()) });
                    if ok {
                        let w = crate::market::Web::anonymous();
                        sink(Event::Comments { steam_id, result: crate::social::comments(Some(&w), steam_id, 0).await });
                    }
                }),
                Some(Command::DeleteComment { steam_id, comment_id }) => st.with_web(sink, move |web, sink| async move {
                    let result = match web {
                        Ok(w) => crate::social::delete_comment(&w, steam_id, comment_id).await,
                        Err(e) => Err(e),
                    };
                    match result {
                        Ok(page) => sink(Event::Comments { steam_id, result: Ok(page) }),
                        Err(e) => sink(Event::Error(format!("Couldn't delete the comment: {e}"))),
                    }
                }),
                Some(Command::LoadProfileFriends { steam_id }) => {
                    let conn = st.conn.clone();
                    st.with_web(sink, move |web, sink| async move {
                        let result = crate::social::profile_friends(web.as_deref().ok(), steam_id).await;
                        // Names and avatars for the ones who aren't your friends.
                        if let Ok(ids) = &result {
                            for chunk in ids.chunks(100) {
                                let _ = conn.send(emsg::CLIENT_REQUEST_FRIEND_DATA, &CMsgClientRequestFriendData { persona_state_requested: Some(PERSONA_FLAGS), friends: chunk.to_vec() });
                            }
                        }
                        sink(Event::ProfileFriends { steam_id, result });
                    })
                }
                Some(Command::LoadProfileReviews { steam_id }) => st.with_web(sink, move |web, sink| async move {
                    sink(Event::ProfileReviews { steam_id, result: crate::social::profile_reviews(web.as_deref().ok(), steam_id).await });
                }),
                Some(Command::LoadProfileGroups { steam_id }) => st.with_web(sink, move |web, sink| async move {
                    sink(Event::ProfileGroups { steam_id, result: crate::social::profile_groups(web.as_deref().ok(), steam_id).await });
                }),
                Some(Command::MarketSearch { query, app, start }) => st.with_web(sink, move |web, sink| async move {
                    let result = crate::market::search(web.as_deref().ok(), &query, app, start).await;
                    sink(Event::MarketSearch { query, app, start, result });
                }),
                Some(Command::LoadBadge { url }) => st.with_web(sink, move |web, sink| async move {
                    let result = crate::social::badge(web.as_deref().ok(), &url).await;
                    sink(Event::Badge { url, result });
                }),
                Some(Command::CraftBadge { app_id, foil }) => st.with_web(sink, move |web, sink| async move {
                    let result = match web {
                        Ok(w) => crate::social::craft_badge(&w, app_id, foil).await,
                        Err(e) => Err(e),
                    };
                    sink(Event::BadgeCrafted { app_id, result });
                }),
                Some(Command::LoadBadges { steam_id }) => st.with_web(sink, move |web, sink| async move {
                    let result = crate::social::badges(web.as_deref().ok(), steam_id).await;
                    sink(Event::Badges { steam_id, result });
                }),
                Some(Command::LoadNotifications) => st.load_notifications(sink),
                Some(Command::MarkNotificationsRead { ids }) => st.mark_read(ids, sink),
                Some(Command::LoadSupportTickets) => st.support_tickets(sink),
                Some(Command::LoadAccountSecurity) => {
                    let (conn, sink) = (st.conn.clone(), sink.clone());
                    tokio::spawn(async move { sink(Event::AccountSecurity(crate::account::security(&conn).await)) });
                }
                Some(Command::LoadFamily { language }) => {
                    let (conn, sink, me, ftx) = (st.conn.clone(), sink.clone(), st.me, family_tx.clone());
                    tokio::spawn(async move {
                        if let Some(map) = load_family(&conn, me, &language, &sink).await {
                            let _ = ftx.send(map);
                        }
                    });
                }
                Some(Command::FamilyAction { action, language }) => {
                    let (conn, sink, me, ftx) = (st.conn.clone(), sink.clone(), st.me, family_tx.clone());
                    tokio::spawn(async move {
                        let result = crate::account::family_action(&conn, me, &action).await;
                        sink(Event::FamilyActionDone { action, result });
                        // What Steam has now, whether it worked or not.
                        if let Some(map) = load_family(&conn, me, &language, &sink).await {
                            let _ = ftx.send(map);
                        }
                    });
                }
                Some(Command::LoadPurchases { language, cursor }) => st.with_web(sink, move |web, sink| async move {
                    let more = cursor.is_some();
                    let result = match web {
                        Ok(w) => crate::account::purchases(&w, &language, cursor).await,
                        Err(e) => Err(e),
                    };
                    sink(Event::Purchases { more, result });
                }),
                Some(Command::LoadLicenses { language }) => st.with_web(sink, move |web, sink| async move {
                    let result = match web {
                        Ok(w) => crate::account::licenses(&w, &language).await,
                        Err(e) => Err(e),
                    };
                    sink(Event::LicenseList(result));
                }),
                Some(Command::LoadSupportTicket { id, url }) => st.support_ticket(id, url, sink),
                Some(Command::CancelListing { listing_id }) => st.cancel_listing(listing_id, sink),
                Some(Command::CancelBuyOrder { order_id }) => st.cancel_buy_order(order_id, sink),
                Some(Command::Economy(request)) => st.with_web(sink, move |web, sink| crate::economy::run(web, request, sink)),
                Some(Command::LoadPlayerGames { steam_id, language }) => st.load_player_games(steam_id, language, sink),
                Some(Command::LoadAchievementProgress { app_ids }) => st.load_achievement_progress(app_ids, sink),
                Some(Command::LoadAchievements { app_id, language }) => st.load_achievements(app_id, language, sink),
                Some(Command::ActivateKey { key }) => st.activate_key(key, sink),
                Some(Command::Install(req)) => {
                    // A download being cancelled doesn't count: "Apply now" restarts it.
                    let running = st.active.as_ref().is_some_and(|(a, p)| *a == req.app_id && !p.cancel.load(std::sync::atomic::Ordering::Relaxed));
                    // Asked for by the player now: no longer an automatic update.
                    if !req.auto {
                        st.active_req.iter_mut().chain(st.queue.iter_mut()).filter(|q| q.app_id == req.app_id).for_each(|q| q.auto = false);
                    }
                    if !running && !st.queue.iter().any(|q| q.app_id == req.app_id) {
                        // A folder Steam may not list (picked with "Choose
                        // another folder…"): remembered, or the finished game
                        // would never show as installed.
                        store::remember_library(&req.library);
                        st.queue.push_back(req);
                    }
                    st.pump(sink, &dl_tx);
                    st.save_downloads();
                }
                Some(Command::PauseDownload { app_id }) => {
                    st.auto_paused = false;
                    st.with_progress(app_id, |p| p.paused.store(true, std::sync::atomic::Ordering::Relaxed));
                }
                Some(Command::ResumeDownload { app_id }) => st.with_progress(app_id, |p| p.paused.store(false, std::sync::atomic::Ordering::Relaxed)),
                Some(Command::CancelDownload { app_id }) => {
                    // Not running now, but an earlier attempt (before a
                    // restart) may have left files: they go too.
                    let running = st.active.as_ref().is_some_and(|a| a.0 == app_id);
                    let queued = st.queue.iter().find(|q| q.app_id == app_id).filter(|_| !running).cloned();
                    if let (Some(req), Some(app)) = (queued, st.apps.get(&app_id).cloned()) {
                        tokio::task::spawn_blocking(move || crate::download::discard(&req, &app));
                    }
                    st.queue.retain(|q| q.app_id != app_id);
                    st.with_progress(app_id, |p| p.cancel.store(true, std::sync::atomic::Ordering::Relaxed));
                    if st.active_req.as_ref().is_some_and(|r| r.app_id == app_id) {
                        st.active_req = None;
                    }
                    st.save_downloads();
                    sink(Event::DownloadQueue(st.queue.iter().map(|q| q.app_id).collect()));
                }
                Some(Command::MoveDownload { app_id, to }) => {
                    if let Some(i) = st.queue.iter().position(|q| q.app_id == app_id) {
                        let req = st.queue.remove(i).expect("found above");
                        let to = to.min(st.queue.len());
                        st.queue.insert(to, req);
                        st.save_downloads();
                    }
                    sink(Event::DownloadQueue(st.queue.iter().map(|q| q.app_id).collect()));
                }
                Some(Command::DownloadNow { app_id }) => {
                    if let Some(i) = st.queue.iter().position(|q| q.app_id == app_id) {
                        let mut req = st.queue.remove(i).expect("found above");
                        req.auto = false;
                        st.queue.push_front(req);
                        match (&st.active, &st.active_req) {
                            // Something else is running: set it aside; it
                            // goes back in the queue when it has stopped.
                            (Some((_, p)), Some(running)) if st.set_aside.is_none() => {
                                st.set_aside = Some(running.clone());
                                p.stop.store(true, std::sync::atomic::Ordering::Relaxed);
                            }
                            _ => st.pump(sink, &dl_tx),
                        }
                        st.save_downloads();
                    }
                    sink(Event::DownloadQueue(st.queue.iter().map(|q| q.app_id).collect()));
                }
                Some(Command::UpdateHours(hours)) => {
                    st.update_hours = hours;
                    st.keep_update_hours(sink, &dl_tx);
                }
                Some(Command::DownloadLimits { limit_kbps, concurrency }) => {
                    st.limit_kbps = limit_kbps;
                    st.concurrency = concurrency.clamp(1, 64);
                    if let Some((_, p)) = &st.active {
                        p.limit_kbps.store(limit_kbps, std::sync::atomic::Ordering::Relaxed);
                    }
                }
                Some(Command::UnsubscribeWorkshop { app_id, file_id }) => st.unsubscribe(app_id, file_id, sink),
                Some(Command::WorkshopQuery { request_id, app_id, query_type, page, search, days, tags }) => {
                    st.workshop_query(request_id, app_id, query_type, page, search, days, tags, sink)
                }
                Some(Command::WorkshopSubscribe { app_id, file_id }) => st.workshop_subscribe(app_id, file_id, sink),
                Some(Command::LoadWorkshopTags { app_id, language }) => {
                    let sink = sink.clone();
                    tokio::spawn(async move {
                        let result = crate::social::workshop_tags(app_id, &language).await;
                        sink(Event::WorkshopTags { app_id, result });
                    });
                }
                Some(Command::LoadWishlist) => st.load_wishlist(sink),
                Some(Command::LoadUserWishlist { steam_id }) => st.load_user_wishlist(steam_id, sink),
                Some(Command::WishlistAdd { app_id }) => st.wishlist_change(app_id, true, sink),
                Some(Command::LoadDiscoveryQueue { rebuild }) => {
                    let (conn, sink, country) = (st.conn.clone(), sink.clone(), st.country.clone());
                    tokio::spawn(async move { sink(Event::DiscoveryQueue(crate::discovery::queue(&conn, &country, rebuild).await)) });
                }
                Some(Command::DiscoverySeen { app_id }) => {
                    let conn = st.conn.clone();
                    tokio::spawn(async move {
                        if let Err(e) = crate::discovery::skip(&conn, app_id).await {
                            tracing::warn!("discovery queue: {e}");
                        }
                    });
                }
                Some(Command::LoadMyReview { app_id }) => {
                    let (conn, sink, me) = (st.conn.clone(), sink.clone(), st.me);
                    tokio::spawn(async move { sink(Event::MyReview { app_id, result: crate::reviews::mine(&conn, me, app_id).await }) });
                }
                Some(Command::SaveReview { app_id, review }) => {
                    let (conn, me) = (st.conn.clone(), st.me);
                    st.with_web(sink, move |web, sink| async move {
                        let result = match web {
                            Ok(w) => crate::reviews::save(&conn, &w, app_id, &review).await,
                            Err(e) => Err(e),
                        };
                        sink(Event::ReviewSaved { app_id, deleted: false, result: result.clone() });
                        if result.is_ok() {
                            sink(Event::MyReview { app_id, result: crate::reviews::mine(&conn, me, app_id).await });
                        }
                    })
                }
                Some(Command::LoadFriendReviews { app_id }) => {
                    let (conn, sink) = (st.conn.clone(), sink.clone());
                    tokio::spawn(async move { sink(Event::FriendReviews { app_id, result: crate::reviews::friends(&conn, app_id).await }) });
                }
                Some(Command::LoadReviewsBy { app_id, people }) => {
                    let (conn, sink) = (st.conn.clone(), sink.clone());
                    tokio::spawn(async move {
                        if let Ok(reviews) = crate::reviews::of(&conn, &people, app_id).await {
                            sink(Event::ReviewsBy { app_id, reviews });
                        }
                    });
                }
                Some(Command::VoteReview { review, vote }) => st.with_web(sink, move |web, sink| async move {
                    let result = match web {
                        Ok(w) => crate::reviews::vote(&w, review, vote).await,
                        Err(e) => Err(e),
                    };
                    sink(Event::ReviewVoted { review, vote, result });
                }),
                Some(Command::DeleteReview { app_id }) => st.with_web(sink, move |web, sink| async move {
                    let result = match web {
                        Ok(w) => crate::reviews::delete(&w, app_id).await,
                        Err(e) => Err(e),
                    };
                    sink(Event::ReviewSaved { app_id, deleted: true, result: result.clone() });
                    if result.is_ok() {
                        sink(Event::MyReview { app_id, result: Ok(None) });
                    }
                }),
                Some(Command::IgnoreApp { app_id, ignore }) => st.with_web(sink, move |web, sink| async move {
                    let result = match web {
                        Ok(w) => crate::discovery::ignore(&w, app_id, ignore).await,
                        Err(e) => Err(e),
                    };
                    sink(Event::AppIgnored { app_id, ignore, result });
                }),
                Some(Command::WishlistRemove { app_id }) => st.wishlist_change(app_id, false, sink),
                Some(Command::WishlistMove { app_id, to }) => st.wishlist_move(app_id, to, sink),
                Some(Command::LoadPoints) => {
                    let (conn, sink, me) = (st.conn.clone(), sink.clone(), st.me);
                    tokio::spawn(async move {
                        sink(Event::PointsBalance(crate::points::balance(&conn, me).await));
                        sink(Event::RewardEligible(crate::points::eligible(&conn).await));
                    });
                }
                Some(Command::LoadRewardInventory { apps }) => {
                    let (conn, sink) = (st.conn.clone(), sink.clone());
                    tokio::spawn(async move {
                        let result = crate::points::inventory(&conn, &apps).await;
                        sink(Event::RewardInventory { apps, result });
                    });
                }
                Some(Command::RedeemPoints { defid, app_id, cost }) => {
                    let (conn, sink, me) = (st.conn.clone(), sink.clone(), st.me);
                    tokio::spawn(async move {
                        let result = crate::points::redeem(&conn, defid, cost).await;
                        sink(Event::PointsRedeemed { defid, result });
                        // Steam's numbers afterwards, whatever happened.
                        sink(Event::PointsBalance(crate::points::balance(&conn, me).await));
                        let apps = vec![app_id];
                        let result = crate::points::inventory(&conn, &apps).await;
                        sink(Event::RewardInventory { apps, result });
                    });
                }
                Some(Command::LoadCart) => st.load_cart(sink),
                Some(Command::CartAdd { package_id, gift, gift_to }) => st.cart_add(package_id, gift, gift_to, sink),
                Some(Command::CartAddBundle { bundle_id, gift }) => st.cart_add_item(crate::store_user::bundle_cart_item(bundle_id, gift), format!("bundle {bundle_id}"), sink),
                Some(Command::LoadStoreUser) => st.with_web(sink, move |web, sink| async move {
                    let result = match web {
                        Ok(w) => crate::store_user::load(&w).await,
                        Err(e) => Err(e),
                    };
                    sink(Event::StoreUser(result));
                }),
                Some(Command::FollowCurator { clan, follow }) => st.with_web(sink, move |web, sink| async move {
                    let result = match web {
                        Ok(w) => crate::store_user::follow(&w, clan, follow).await,
                        Err(e) => Err(e),
                    };
                    sink(Event::CuratorFollowed { clan, follow, result });
                }),
                Some(Command::CartModify { line_item_id, gift, gift_to }) => st.cart_modify(line_item_id, gift, gift_to, sink),
                Some(Command::RequestFreeLicense { app_id }) => {
                    let (conn, sink) = (conn.clone(), sink.clone());
                    tokio::spawn(async move {
                        let result = match conn.request(emsg::CLIENT_REQUEST_FREE_LICENSE, &CMsgClientRequestFreeLicense { appids: vec![app_id] }).await {
                            Ok(p) => match p.body::<CMsgClientRequestFreeLicenseResponse>() {
                                // Steam answers OK even when it grants nothing (not free here).
                                Ok(r) if r.eresult() == 1 && (r.granted_appids.contains(&app_id) || !r.granted_packageids.is_empty()) => Ok(()),
                                Ok(r) if r.eresult() == 1 => Err("Steam didn't add it: this game isn't free in your region, or you already have it.".to_string()),
                                Ok(r) => Err(format!("Steam refused (error {})", r.eresult())),
                                Err(e) => Err(e.to_string()),
                            },
                            Err(e) => Err(e.to_string()),
                        };
                        sink(Event::FreeLicense { app_id, result });
                    });
                }
                Some(Command::CartRemove { line_item_id }) => st.cart_remove(line_item_id, sink),
                Some(Command::Screenshots(req)) => {
                    let (conn, sink, me, cell) = (st.conn.clone(), sink.clone(), st.me, st.download_cell.unwrap_or(st.cell_id));
                    tokio::spawn(async move {
                        crate::screenshots::run(conn, me, cell, req, move |r| sink(Event::Screenshots(r))).await;
                    });
                }
                Some(Command::Hub(req)) => {
                    let (conn, me) = (conn.clone(), st.me);
                    st.with_web(sink, move |web, sink| crate::hub::handle(conn, me, web, req, sink));
                }
                Some(Command::SendChat { to: crate::ChatTarget::Friend(to), text }) => st.send_chat(to, text, sink),
                Some(Command::SendChat { to: crate::ChatTarget::Group { group, room }, text }) => {
                    let (conn, sink, me) = (st.conn.clone(), sink.clone(), st.me);
                    tokio::spawn(async move {
                        match crate::groupchat::send(&conn, me, group, room, &text).await {
                            Ok(m) => sink(Event::GroupMessage(m)),
                            Err(error) => sink(Event::GroupMessageFailed { group, room, error }),
                        }
                    });
                }
                Some(Command::ReactToMessage { to, time, ordinal, reaction, sticker, add }) => {
                    let (conn, sink, me) = (st.conn.clone(), sink.clone(), st.me);
                    tokio::spawn(async move {
                        match crate::chat::react(&conn, to, time, ordinal, &reaction, sticker, add).await {
                            // Shown right away; Steam's own notice of it changes nothing more.
                            Ok(()) => sink(Event::MessageReaction { to, time, ordinal, reactor: me, reaction, sticker, add }),
                            Err(e) => sink(Event::Error(format!("Reaction not saved: {e}"))),
                        }
                    });
                }
                Some(Command::ReportMessage { to, from, time, ordinal, reason, text, language }) => {
                    let (conn, sink, me) = (st.conn.clone(), sink.clone(), st.me);
                    tokio::spawn(async move {
                        sink(Event::MessageReported(crate::chat::report(&conn, me, to, from, time, ordinal, reason, &text, &language).await));
                    });
                }
                Some(Command::LoadEmoticons) => {
                    let _ = conn.send(emsg::CLIENT_GET_EMOTICON_LIST, &CMsgClientGetEmoticonList {});
                }
                Some(Command::SendChatImage { to, path }) => {
                    let (conn, me) = (st.conn.clone(), st.me);
                    st.with_web(sink, move |web, sink| async move {
                        let result = async {
                            let web = web?;
                            let bytes = std::fs::read(&path).map_err(|e| format!("Couldn't read {}: {e}", path.display()))?;
                            let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "image.png".into());
                            let (url, w, h) = crate::chat::upload_image(&web, to, bytes, &name).await?;
                            let text = model::chat::image(&url, w, h);
                            match to {
                                crate::ChatTarget::Friend(friend) => {
                                    let r: CFriendMessagesSendMessageResponse = conn
                                        .call(
                                            "FriendMessages.SendMessage#1",
                                            &CFriendMessagesSendMessageRequest { steamid: Some(friend), chat_entry_type: Some(1), message: Some(text.clone()), contains_bbcode: Some(true), ..Default::default() },
                                        )
                                        .await
                                        .map_err(|e| e.to_string())?;
                                    let (plain, invite) = model::chat::parse(&text);
                                    sink(Event::Message(model::ChatMessage { friend, from: me, text: plain, time: r.server_timestamp() as u64, invite, raw: text, ordinal: r.ordinal(), reactions: Vec::new() }));
                                }
                                crate::ChatTarget::Group { group, room } => sink(Event::GroupMessage(crate::groupchat::send(&conn, me, group, room, &text).await?)),
                            }
                            Ok::<(), String>(())
                        }
                        .await;
                        sink(Event::ChatImageSent { to, result });
                    });
                }
                Some(Command::LoadTradeLink { new }) => {
                    let (conn, sink, me) = (st.conn.clone(), sink.clone(), st.me);
                    tokio::spawn(async move { sink(Event::TradeLink(crate::chat::trade_link(&conn, me, new).await)) });
                }
                Some(Command::CreateChatGroup { name, partner, invitees }) => {
                    let (conn, sink) = (st.conn.clone(), sink.clone());
                    tokio::spawn(async move {
                        let r = crate::chat::create_group(&conn, &name, partner, &invitees).await;
                        if r.is_ok() {
                            if let Ok((groups, members)) = crate::groupchat::groups(&conn).await {
                                sink(Event::ChatGroupMembers(members));
                                sink(Event::ChatGroups(Ok(groups)));
                            }
                        }
                        sink(Event::ChatGroupCreated(r));
                    });
                }
                Some(Command::InviteToChatGroup { group, friend }) => {
                    let (conn, sink) = (st.conn.clone(), sink.clone());
                    tokio::spawn(async move {
                        if let Err(e) = crate::chat::invite(&conn, group, friend).await {
                            sink(Event::ChatGroupFailed(format!("Invite not sent: {e}")));
                        }
                    });
                }
                Some(Command::LeaveChatGroup { group }) => {
                    let (conn, sink) = (st.conn.clone(), sink.clone());
                    tokio::spawn(async move {
                        match crate::chat::leave(&conn, group).await {
                            Ok(()) => {
                                if let Ok((groups, members)) = crate::groupchat::groups(&conn).await {
                                    sink(Event::ChatGroupMembers(members));
                                    sink(Event::ChatGroups(Ok(groups)));
                                }
                            }
                            Err(e) => sink(Event::ChatGroupFailed(format!("Couldn't leave the group chat: {e}"))),
                        }
                    });
                }
                Some(Command::Typing { to }) => {
                    let conn = conn.clone();
                    tokio::spawn(async move {
                        let _: Result<CFriendMessagesSendMessageResponse, _> = conn
                            .call("FriendMessages.SendMessage#1", &CFriendMessagesSendMessageRequest {
                                steamid: Some(to), chat_entry_type: Some(2), ..Default::default()
                            })
                            .await;
                    });
                }
                Some(Command::ChatAdmin { group, op }) => {
                    let (conn, me) = (st.conn.clone(), st.me);
                    if matches!(op, model::chat_admin::AdminOp::SetAvatar { .. }) {
                        st.with_web(sink, move |web, sink| crate::chat_admin::run(conn, Some(web), me, group, op, sink));
                    } else {
                        tokio::spawn(crate::chat_admin::run(conn, None, me, group, op, sink.clone()));
                    }
                }
                Some(Command::VoiceConnectionTest) => st.voice.connection_test(st.conn.clone(), sink.clone()),
                Some(Command::Voice(op)) => st.voice.op(op),
                Some(other) => tracing::debug!("ignored while signed in: {other:?}"),
            },
            Some(apps) = apps_rx.recv() => {
                st.apps = apps.iter().map(|a| (a.app_id, a.clone())).collect();
                sink(Event::Apps(apps));
                // Installs queued while the saved library was showing go now.
                if !st.apps_fresh {
                    st.apps_fresh = true;
                    st.pump(sink, &dl_tx);
                }
                // Downloads that were running or queued when the app closed
                // carry on (files already on disk are checked and kept).
                if !st.downloads_restored {
                    st.downloads_restored = true;
                    st.restore_downloads(sink, &dl_tx);
                }
                st.cache_dirty = true;
                st.save_cache();
                // Saves changed offline go up once the library has sent its
                // cloud settings for these games (a moment later).
                let tx = flush_tx.clone();
                tokio::spawn(async move {
                    tokio::time::sleep(Duration::from_secs(5)).await;
                    let _ = tx.send(());
                });
            }
            Some(()) = flush_rx.recv() => st.flush_cloud(sink),
            Some((app_id, result)) = dl_rx.recv() => {
                st.active = None;
                st.active_req = None;
                st.auto_paused = false;
                match st.set_aside.take() {
                    // Set aside for another game: back in the queue behind
                    // it (it may have finished before it noticed).
                    Some(req) if req.app_id == app_id && result.as_ref().is_err_and(|e| e == &depot::Error::Stopped.to_string()) => {
                        let at = 1.min(st.queue.len());
                        st.queue.insert(at, req);
                        sink(Event::DownloadStopped { app_id });
                    }
                    _ => sink(Event::DownloadFinished { app_id, result }),
                }
                st.pump(sink, &dl_tx);
                st.save_downloads();
            }
            Some((app_id, dir, args)) = launch_rx.recv() => {
                let _ = st.launch(app_id, &dir, &args, sink, &exit_tx);
            }
            Some(shared) = family_rx.recv() => {
                st.family_shared = shared;
            }
            Some((app_id, dir, args)) = ws_rx.recv() => launch_cloud!(app_id, dir, args),
            Some((app_id, report)) = vf_rx.recv() => {
                st.verifying.remove(&app_id);
                sink(Event::VerifyFinished { app_id, result: Ok(report) });
            }
            Some(call) = ipc_rx.recv() => st.ipc_call(call, sink),
            Some(app_id) = exit_rx.recv() => {
                st.running.remove(&app_id);
                st.official.remove(&app_id);
                if let Some(token) = st.launch_tokens.remove(&app_id) {
                    launch::swap_exited(&token);
                    st.game_servers.stop(&token);
                    st.ipc.forget(&token);
                    crate::ipc::game_closed(&conn, &st.auth, app_id);
                }
                // Played while not connected: keep the time here (Steam never saw it).
                if let Some((start, offline_mode)) = st.unconnected_play.remove(&app_id) {
                    offline::record_play(st.me, offline::PlaySession { app_id, start, seconds: unix_now().saturating_sub(start), offline: offline_mode, reported: false });
                    st.send_offline_lists(sink);
                }
                // Like Steam: send changed saves up after the game closes,
                // or remember to once back online.
                if let Some(dir) = st.launched_dirs.remove(&app_id) {
                    if let Some(target) = st.cloud_target(app_id, &dir) {
                        if st.link == Link::Online {
                            st.upload_saves(app_id, target, sink);
                        } else {
                            offline::add_cloud_pending(st.me, app_id, &dir);
                            st.send_offline_lists(sink);
                        }
                    }
                }
                if st.playing == Some(app_id) {
                    st.playing = None;
                    // Launching paused idle farming; carry on now the game closed.
                    st.sync_idle_pause();
                    let _ = st.send_played();
                    if st.idle.active() {
                        sink(Event::Idle(st.idle.status()));
                    }
                }
                sink(Event::GameStopped { app_id });
            }
            _ = sleep_until(retry_at), if retry_at.is_some() && !connecting => {
                retry_at = None;
                connecting = true;
                let attempt = match st.link {
                    Link::Reconnecting { attempt, .. } => attempt,
                    _ => 1,
                };
                st.set_link(Link::Reconnecting { attempt, retry_in: 0 }, sink);
                let mut acc = store::find(&st.account).unwrap_or_else(|| account.clone());
                acc.refresh_token = st.refresh_token.clone();
                let tx = rc_tx.clone();
                tokio::spawn(async move {
                    let _ = tx.send(reconnect(acc).await);
                });
            }
            _ = sleep_until(idle_stop), if idle_stop.is_some() => {
                if st.idle.expired() {
                    st.stop_idle(true, sink);
                }
            }
            Some(result) = rc_rx.recv() => {
                connecting = false;
                match result {
                    // "Go offline" was picked while this attempt ran.
                    Ok((c, _, _)) if !st.want_online => {
                        let _ = c.send(emsg::CLIENT_LOG_OFF, &CMsgClientLogOff {});
                    }
                    Ok((c, e, info)) => {
                        events = e;
                        quiet_tx = None;
                        hb = tokio::time::interval(Duration::from_secs(info.heartbeat.clamp(5, 60) as u64));
                        hb.tick().await;
                        st.reconnected(c, info, sink);
                        st.pump(sink, &dl_tx);
                    }
                    Err(e) if is_transient(&e) => {
                        tracing::info!("still can't reach Steam: {e}");
                        match st.link {
                            // A "Go online" from offline mode that didn't work: stay offline.
                            Link::Reconnecting { .. } if st.from_offline => {
                                st.want_online = false;
                                st.from_offline = false;
                                st.set_link(Link::Offline, sink);
                                sink(Event::Error(format!("Couldn't connect to Steam: {e}")));
                            }
                            Link::Reconnecting { attempt, .. } => {
                                let next = attempt + 1;
                                let wait = backoff(next);
                                st.set_link(Link::Reconnecting { attempt: next, retry_in: wait }, sink);
                                retry_at = Some(tokio::time::Instant::now() + Duration::from_secs(wait as u64));
                            }
                            _ => {}
                        }
                    }
                    // The saved login doesn't work any more: sign in again.
                    Err(e) => return Ok(e.to_string()),
                }
            }
            Some((generation, dead)) = probe_rx.recv() => {
                if generation == st.generation {
                    st.probing = false;
                    if dead && st.link == Link::Online {
                        lost!("Steam stopped answering");
                    } else {
                        st.last_rx = std::time::Instant::now();
                    }
                }
            }
            _ = hb.tick() => {
                if st.link == Link::Online {
                    if conn.send(emsg::CLIENT_HEARTBEAT, &CMsgClientHeartBeat { send_reply: Some(false) }).is_err() {
                        lost!("the connection is closed");
                    } else if st.last_rx.elapsed() > Duration::from_secs(60) && !st.probing {
                        // Quiet for a minute: make sure the connection still works.
                        st.probing = true;
                        let (c, tx, generation) = (conn.clone(), probe_tx.clone(), st.generation);
                        tokio::spawn(async move {
                            let r = c.call::<_, CPlayerGetGameBadgeLevelsResponse>("Player.GetGameBadgeLevels#1", &CPlayerGetGameBadgeLevelsRequest { appid: Some(0) }).await;
                            let _ = tx.send((generation, matches!(r, Err(net::Error::Timeout | net::Error::Disconnected))));
                        });
                    }
                }
                st.keep_update_hours(sink, &dl_tx);
                if st.cache_dirty && st.cache_saved.elapsed() > Duration::from_secs(60) {
                    st.save_cache();
                }
            }
        }
        let _ = &quiet_tx;
    }
}

/// Wait until `at` (forever when `None`; the branch is disabled then anyway).
async fn sleep_until(at: Option<tokio::time::Instant>) {
    match at {
        Some(t) => tokio::time::sleep_until(t).await,
        None => std::future::pending().await,
    }
}

fn set_persona(conn: &Connection, s: PersonaState) -> Result<(), Error> {
    conn.send(
        emsg::CLIENT_CHANGE_STATUS,
        &CMsgClientChangeStatus {
            persona_state: Some(s.as_u32()),
            persona_set_by_user: Some(true),
            ..Default::default()
        },
    )?;
    Ok(())
}

/// `ClientGamesPlayedWithDataBlob`: the message Steam's client sends. With the
/// older `ClientGamesPlayed` (742) Steam marks you "In-Game" but shows no game.
const CLIENT_GAMES_PLAYED_WITH_DATA_BLOB: u32 = 5410;

fn games_played(conn: &Connection, apps: &[AppId]) -> Result<(), Error> {
    conn.send(
        CLIENT_GAMES_PLAYED_WITH_DATA_BLOB,
        &CMsgClientGamesPlayed {
            games_played: apps
                .iter()
                .map(|&id| c_msg_client_games_played::GamePlayed {
                    game_id: Some(id as u64),
                    ..Default::default()
                })
                .collect(),
            client_os_type: Some(OS_TYPE_WIN11),
            ..Default::default()
        },
    )?;
    Ok(())
}

fn is_individual(id: SteamId) -> bool {
    (id >> 52) & 0xF == 1
}

impl Online {
    /// Returns `Some` when the server ends the session.
    fn handle(
        &mut self,
        p: Packet,
        sink: &Sink,
        apps_tx: &mpsc::UnboundedSender<Vec<OwnedApp>>,
    ) -> Result<Option<Ended>, Error> {
        match p.emsg {
            emsg::CLIENT_LICENSE_LIST => {
                let list: CMsgClientLicenseList = p.body()?;
                let licenses: Vec<(u32, u64)> = list
                    .licenses
                    .iter()
                    .map(|l| (l.package_id(), l.access_token()))
                    .collect();
                sink(Event::Licenses { packages: licenses.iter().map(|l| l.0).collect() });
                let (conn, tx, sink) = (self.conn.clone(), apps_tx.clone(), sink.clone());
                tokio::spawn(async move {
                    match pics::resolve(&conn, &licenses).await {
                        Ok(apps) => {
                            let _ = tx.send(apps);
                        }
                        Err(e) => sink(Event::Error(format!("Could not load library: {e}"))),
                    }
                });
            }
            emsg::CLIENT_FRIENDS_LIST => {
                let list: CMsgClientFriendsList = p.body()?;
                if !list.bincremental() {
                    self.friends.clear();
                    self.clans.clear();
                }
                let mut new_ids = Vec::new();
                let mut clans_changed = !list.bincremental();
                for f in &list.friends {
                    let id = f.ulfriendid();
                    // The list carries your groups too.
                    if crate::community_actions::is_clan(id) {
                        use crate::community_actions::ClanRelationship as Clan;
                        match Clan::from_u32(f.efriendrelationship()) {
                            Clan::None => {
                                self.clans.remove(&id);
                            }
                            rel => {
                                self.clans.insert(id, rel);
                            }
                        }
                        clans_changed = true;
                        continue;
                    }
                    if !is_individual(id) {
                        continue;
                    }
                    let rel = Relationship::from_u32(f.efriendrelationship());
                    if rel == Relationship::None {
                        self.friends.remove(&id);
                    } else {
                        // Unknown, or known without a name (e.g. from the offline cache).
                        if self.personas.get(&id).is_none_or(|p| p.name.is_empty()) {
                            new_ids.push(id);
                        }
                        self.friends.insert(id, rel);
                    }
                }
                sink(Event::Friends(self.friends.iter().map(|(k, v)| (*k, *v)).collect()));
                if clans_changed {
                    sink(Event::Clans(self.clans.iter().map(|(k, v)| (*k, *v)).collect()));
                }
                self.cache_dirty = true;
                if !new_ids.is_empty() {
                    self.conn.send(
                        emsg::CLIENT_REQUEST_FRIEND_DATA,
                        &CMsgClientRequestFriendData {
                            persona_state_requested: Some(PERSONA_FLAGS),
                            friends: new_ids,
                        },
                    )?;
                }
            }
            emsg::CLIENT_PLAYER_NICKNAME_LIST => {
                let list: CMsgClientPlayerNicknameList = p.body()?;
                let removal = list.removal();
                if !list.incremental() && !removal {
                    self.nicknames.clear();
                }
                let mut changed = Vec::new();
                for n in list.nicknames {
                    let id = n.steamid();
                    if removal || n.nickname().is_empty() {
                        self.nicknames.remove(&id);
                    } else {
                        self.nicknames.insert(id, n.nickname().to_string());
                    }
                    let entry = self.personas.entry(id).or_insert_with(|| Persona { steam_id: id, ..Default::default() });
                    entry.nickname = self.nicknames.get(&id).cloned();
                    changed.push(entry.clone());
                }
                sink(Event::Personas(changed));
            }
            emsg::CLIENT_PERSONA_STATE => {
                let msg: CMsgClientPersonaState = p.body()?;
                let mut changed = Vec::new();
                let mut unknown_games = Vec::new();
                for f in msg.friends {
                    let id = f.friendid();
                    let entry = self
                        .personas
                        .entry(id)
                        .or_insert_with(|| Persona { steam_id: id, ..Default::default() });
                    if let Some(n) = f.player_name {
                        entry.name = n;
                    }
                    if let Some(s) = f.persona_state {
                        entry.state = PersonaState::from_u32(s);
                    }
                    if let Some(g) = f.game_played_app_id {
                        entry.game_app_id = (g != 0).then_some(g);
                    }
                    // Some games only fill the 64-bit game id (app id in the low 24 bits).
                    if entry.game_app_id.is_none() {
                        if let Some(gid) = f.gameid.filter(|g| *g != 0) {
                            let app = (gid & 0xFF_FFFF) as AppId;
                            entry.game_app_id = (app != 0 && (gid >> 56) == 0).then_some(app);
                        }
                    }
                    if f.persona_state.is_some() || f.game_played_app_id.is_some() {
                        let status = f.rich_presence.iter().find(|kv| kv.key() == "status").map(|kv| kv.value().trim().to_string());
                        entry.rich_status = status.filter(|s| !s.is_empty() && !s.starts_with('#'));
                        // How to join them: server, lobby, or the game's own "connect" line.
                        entry.connect = f.rich_presence.iter().find(|kv| kv.key() == "connect").map(|kv| kv.value().trim().to_string()).filter(|c| !c.is_empty());
                        entry.server = match (f.game_server_ip.unwrap_or(0), f.game_server_port.unwrap_or(0)) {
                            (ip, port) if ip != 0 && port != 0 => Some(format!("{}:{port}", std::net::Ipv4Addr::from(ip))),
                            _ => None,
                        };
                        let lobby = f.game_lobby_id.filter(|l| *l != 0);
                        if lobby.is_some() && lobby != entry.lobby {
                            tracing::info!("friend {id} is in lobby {} of app {:?}", lobby.unwrap_or(0), entry.game_app_id);
                        }
                        entry.lobby = lobby;
                        entry.broadcasting = f.broadcast_id.is_some_and(|b| b != 0);
                        self.friend_rich.insert(id, f.rich_presence.iter().map(|kv| (kv.key().to_string(), kv.value().to_string())).collect());
                    }
                    if let Some(nick) = self.nicknames.get(&id) {
                        entry.nickname = Some(nick.clone());
                    }
                    if let Some(app) = entry.game_app_id {
                        if !self.apps.contains_key(&app) && self.names_asked.insert(app) {
                            unknown_games.push(app);
                        }
                    }
                    if let Some(n) = f.game_name {
                        entry.game_name = (!n.is_empty()).then_some(n);
                    }
                    if let Some(h) = f.avatar_hash {
                        entry.avatar_hash = Some(depot::chunk::hex(&h));
                    }
                    if let Some(t) = f.last_logoff {
                        entry.last_logoff = Some(t as u64);
                    }
                    if id == self.me {
                        let (name, avatar) = (entry.name.clone(), entry.avatar_hash.clone());
                        store::update(&self.account, |a| {
                            if !name.is_empty() {
                                a.persona_name = name;
                            }
                            a.avatar_hash = avatar.or(a.avatar_hash.take());
                        });
                    }
                    changed.push(entry.clone());
                }
                // Games we run see their friends' games and lobbies change, like with Steam.
                let running: Vec<AppId> = self.ipc.running_apps().into_iter().filter(|a| self.friend_updates.contains(a)).collect();
                if !running.is_empty() {
                    for p in changed.iter().filter(|p| p.steam_id != self.me) {
                        let Some(rel) = self.friends.get(&p.steam_id).copied() else { continue };
                        let friend = self.game_friend(p.steam_id, rel);
                        for app in &running {
                            self.ipc.push(*app, crate::ipc::protocol::GameEvent::FriendChanged(friend.clone()));
                        }
                    }
                }
                sink(Event::Personas(changed));
                self.cache_dirty = true;
                // Names for games friends play that aren't in our library.
                if !unknown_games.is_empty() {
                    let (conn, sink) = (self.conn.clone(), sink.clone());
                    tokio::spawn(async move {
                        if let Ok(names) = pics::names(&conn, &unknown_games).await {
                            sink(Event::AppNames(names));
                        }
                    });
                }
            }
            crate::ipc::EMSG_MMS_LOBBY_DATA
            | crate::ipc::EMSG_MMS_LOBBY_CHAT
            | crate::ipc::EMSG_MMS_USER_JOINED_LOBBY
            | crate::ipc::EMSG_MMS_USER_LEFT_LOBBY
            | crate::ipc::EMSG_MMS_LOBBY_GAME_SERVER_SET
            | crate::ipc::EMSG_P2P_CONNECTION_INFO => {
                // Lobby changes, lobby chat and P2P signals for running games.
                if let Some((app_id, event)) = crate::ipc::game_event(&p) {
                    if let crate::ipc::protocol::GameEvent::LobbyData(l) = &event {
                        tracing::info!("lobby {} data for app {app_id}: {} key(s), {} member(s)", l.id, l.data.len(), l.members.len());
                    }
                    self.ipc.push(app_id, event);
                }
            }
            crate::ipc::EMSG_GAME_CONNECT_TOKENS => {
                let m: CMsgClientGameConnectTokens = p.body()?;
                self.auth.lock().unwrap().add_tokens(&m);
            }
            crate::ipc::EMSG_AUTH_LIST_ACK => {
                let m: CMsgClientAuthListAck = p.body()?;
                self.auth.lock().unwrap().on_ack(&m);
            }
            crate::ipc::EMSG_TICKET_AUTH_COMPLETE => {
                let m: CMsgClientTicketAuthComplete = p.body()?;
                self.auth.lock().unwrap().on_auth_complete(&m);
            }
            emsg::CLIENT_ACCOUNT_INFO => {
                let info: CMsgClientAccountInfo = p.body()?;
                let name = info.persona_name().to_string();
                store::update(&self.account, |a| a.persona_name = name.clone());
                self.country = info.ip_country().to_string();
                self.cache_dirty = true;
                sink(Event::AccountInfo { persona_name: name, country: info.ip_country().into() });
                // Ask for our own persona so the avatar shows up.
                self.conn.send(
                    emsg::CLIENT_REQUEST_FRIEND_DATA,
                    &CMsgClientRequestFriendData {
                        persona_state_requested: Some(PERSONA_FLAGS),
                        friends: vec![self.me],
                    },
                )?;
            }
            emsg::SERVICE_METHOD => {
                let name = p.header.target_job_name().to_string();
                if name.starts_with("SteamNotificationClient.NotificationsReceived") {
                    let n: proto::webui::CSteamNotificationNotificationsReceivedNotification = p.body()?;
                    let items: Vec<model::Notification> = n.notifications.iter().map(crate::notify::convert).collect();
                    if !items.is_empty() {
                        sink(Event::NotificationsArrived(items));
                    }
                    self.load_notifications(sink);
                } else if name.starts_with("FamilyGroupsClient.NotifyRunningApps") {
                    if let Ok(n) = p.body::<proto::webui::CFamilyGroupsClientNotifyRunningAppsNotification>() {
                        self.family_running.clear();
                        for app in n.running_apps {
                            let members: Vec<SteamId> = app.playing_members.iter().map(|m| m.member_steamid()).collect();
                            if !members.is_empty() {
                                self.family_running.insert(app.appid(), members);
                            }
                        }
                    }
                } else if name.starts_with("ChatRoomClient.NotifyIncomingChatMessage") {
                    let n: CChatRoomIncomingChatMessageNotification = p.body()?;
                    if let Some(m) = crate::groupchat::incoming(&n) {
                        sink(Event::GroupMessage(m));
                    }
                } else if name.starts_with("ChatRoomClient.NotifyChatRoomGroupRoomsChange") || name.starts_with("ChatRoomClient.NotifyChatGroupUserStateChanged") || name.starts_with("ChatRoomClient.NotifyChatRoomHeaderStateChange") {
                    // Rooms added, renamed or removed; joined or left a group.
                    let (conn, sink) = (self.conn.clone(), sink.clone());
                    tokio::spawn(async move {
                        if let Ok((groups, members)) = crate::groupchat::groups(&conn).await {
                            sink(Event::ChatGroupMembers(members));
                            sink(Event::ChatGroups(Ok(groups)));
                        }
                    });
                } else if name.starts_with("FriendMessagesClient.MessageReaction") {
                    let n: CFriendMessagesMessageReactionNotification = p.body()?;
                    sink(Event::MessageReaction {
                        to: crate::ChatTarget::Friend(n.steamid_friend()),
                        time: n.server_timestamp(),
                        ordinal: n.ordinal(),
                        reactor: n.reactor(),
                        reaction: n.reaction().to_string(),
                        sticker: n.reaction_type() as i32 == 2,
                        add: n.is_add(),
                    });
                } else if name.starts_with("ChatRoomClient.NotifyMessageReaction") {
                    let n: CChatRoomMessageReactionNotification = p.body()?;
                    sink(Event::MessageReaction {
                        to: crate::ChatTarget::Group { group: n.chat_group_id(), room: n.chat_id() },
                        time: n.server_timestamp(),
                        ordinal: n.ordinal(),
                        reactor: n.reactor(),
                        reaction: n.reaction().to_string(),
                        sticker: n.reaction_type() as i32 == 2,
                        add: n.is_add(),
                    });
                } else if name.starts_with("FriendMessagesClient.IncomingMessage") {
                    let n: CFriendMessagesIncomingMessageNotification = p.body()?;
                    match n.chat_entry_type() {
                        1 => {
                            // The markup keeps invites (game, lobby); the plain text loses them.
                            let (text, invite) = model::chat::parse(n.message());
                            let text = if text.is_empty() && invite.is_none() { n.message_no_bbcode().to_string() } else { text };
                            sink(Event::Message(model::ChatMessage {
                                friend: n.steamid_friend(),
                                from: if n.local_echo() { self.me } else { n.steamid_friend() },
                                text,
                                time: n.rtime32_server_timestamp() as u64,
                                invite,
                                raw: n.message().to_string(),
                                ordinal: n.ordinal(),
                                reactions: Vec::new(),
                            }))
                        }
                        2 => sink(Event::Typing { from: n.steamid_friend() }),
                        _ => {}
                    }
                } else if self.voice.route(&name, &p, |from| self.friends.get(&from) == Some(&Relationship::Friend) && !matches!(self.persona_state, PersonaState::Invisible | PersonaState::Busy)) {
                    // Handed to the voice call.
                } else {
                    sink(Event::Unhandled { emsg: p.emsg, name });
                }
            }
            emsg::CLIENT_EMOTICON_LIST => {
                let l: CMsgClientEmoticonList = p.body()?;
                sink(Event::Emoticons(crate::chat::emoticons(&l)));
            }
            emsg::CLIENT_EMAIL_ADDR_INFO => {
                let e: CMsgClientEmailAddrInfo = p.body()?;
                sink(Event::Email { address: e.email_address().to_string(), validated: e.email_is_validated() });
            }
            emsg::CLIENT_WALLET_INFO_UPDATE => {
                let w: CMsgClientWalletInfoUpdate = p.body()?;
                if w.has_wallet() {
                    let balance = w.balance64.unwrap_or(w.balance() as i64);
                    let pending = w.balance64_delayed.unwrap_or(w.balance_delayed() as i64);
                    self.wallet_currency = Some(w.currency());
                    sink(Event::Wallet { balance, currency: w.currency(), pending });
                }
            }
            emsg::CLIENT_LOGGED_OFF => {
                let off: CMsgClientLoggedOff = p.body()?;
                // Maintenance or a busy server: reconnect instead of signing out.
                if matches!(off.eresult(), 3 | 16 | eresult::SERVICE_UNAVAILABLE | eresult::TRY_ANOTHER_CM) {
                    return Ok(Some(Ended::Dropped));
                }
                return Ok(Some(Ended::Logout(eresult::describe(off.eresult(), ""))));
            }
            other => sink(Event::Unhandled { emsg: other, name: emsg::name(other) }),
        }
        Ok(None)
    }

}

/// Connection changes and the offline cache.

/// This run's session id: stable while the app runs (so reconnecting replaces
/// our own old session), different from any other run or tool signed in to
/// the same account.
fn logon_id() -> u32 {
    static ID: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *ID.get_or_init(|| {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let mixed = (nanos as u64) ^ ((std::process::id() as u64) << 32);
        let mixed = mixed.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        ((mixed >> 32) as u32).max(1)
    })
}

#[cfg(test)]
mod shared_copy_tests {
    use super::shared_copy_in_use;
    use std::collections::HashMap;

    #[test]
    fn enforces_concurrent_shared_copy_limit() {
        let me = 100;
        let friend1 = 200;
        let friend2 = 300;
        let app = 420;
        let mut shared = HashMap::new();
        let mut running = HashMap::new();

        // Not in family shared map -> allowed.
        assert!(!shared_copy_in_use(me, app, &shared, &running));

        // 1 copy owned by friend1, nobody playing -> allowed.
        shared.insert(app, vec![friend1]);
        assert!(!shared_copy_in_use(me, app, &shared, &running));

        // 1 copy owned by friend1, friend1 playing -> blocked.
        running.insert(app, vec![friend1]);
        assert!(shared_copy_in_use(me, app, &shared, &running));

        // 2 copies owned (friend1 + friend2), only friend1 playing -> allowed.
        shared.insert(app, vec![friend1, friend2]);
        assert!(!shared_copy_in_use(me, app, &shared, &running));

        // 2 copies owned, both friends playing -> blocked.
        running.insert(app, vec![friend1, friend2]);
        assert!(shared_copy_in_use(me, app, &shared, &running));

        // If I also own a copy -> allowed.
        shared.insert(app, vec![me, friend1]);
        assert!(!shared_copy_in_use(me, app, &shared, &running));
    }
}
