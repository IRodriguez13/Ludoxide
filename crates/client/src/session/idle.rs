//! Idle farming.

use super::*;

/// Idle farming: the games reported as played without a process, with how
/// long each has gone and the stop-after timer. Time only counts while
/// running (not paused for a launched game).
#[derive(Default)]
pub(super) struct IdleFarm {
    pub(super) games: Vec<IdleGame>,
    /// Active seconds banked before the current run.
    pub(super) elapsed: u64,
    /// When the current run's timing started (`None` while paused or empty).
    pub(super) since: Option<std::time::Instant>,
    pub(super) duration: Option<u64>,
    pub(super) pause_on_launch: bool,
    /// The launched game that paused farming, while it runs.
    pub(super) paused_for: Option<AppId>,
}

pub(super) struct IdleGame {
    pub(super) app_id: AppId,
    /// Seconds banked before the current run.
    pub(super) seconds: u64,
    /// When this game's current run started (`None` while paused).
    pub(super) since: Option<std::time::Instant>,
}

impl IdleFarm {
    pub(super) fn active(&self) -> bool {
        !self.games.is_empty()
    }

    /// Bank the time since timing started without stopping it.
    pub(super) fn bank(&mut self, now: std::time::Instant) {
        let Some(t) = self.since else { return };
        self.elapsed += now.saturating_duration_since(t).as_secs();
        self.since = Some(now);
        for g in &mut self.games {
            if let Some(gs) = g.since.replace(now) {
                g.seconds += now.saturating_duration_since(gs).as_secs();
            }
        }
    }

    /// Start a fresh session: every game's timer is at 0.
    pub(super) fn start(&mut self, app_ids: Vec<AppId>) {
        let now = std::time::Instant::now();
        self.games.clear();
        for id in app_ids {
            if self.games.iter().any(|g| g.app_id == id) {
                continue;
            }
            self.games.push(IdleGame { app_id: id, seconds: 0, since: Some(now) });
        }
        if !self.games.is_empty() {
            self.elapsed = 0;
            self.since = Some(now);
            self.paused_for = None;
        }
    }

    /// Swap the farmed games without resetting the ones that stay; new
    /// ones start at 0.
    pub(super) fn set_games(&mut self, app_ids: Vec<AppId>) {
        if app_ids.is_empty() {
            self.games.clear();
            return;
        }
        let now = std::time::Instant::now();
        self.bank(now);
        let old = std::mem::take(&mut self.games);
        let running = self.since.is_some();
        for id in app_ids {
            if self.games.iter().any(|g| g.app_id == id) {
                continue;
            }
            let seconds = old.iter().find(|g| g.app_id == id).map_or(0, |g| g.seconds);
            self.games.push(IdleGame { app_id: id, seconds, since: running.then_some(now) });
        }
    }

    /// Stop timing for a launched game (keeps the games and their seconds).
    pub(super) fn pause(&mut self, app_id: AppId) {
        let now = std::time::Instant::now();
        if let Some(t) = self.since.take() {
            self.elapsed += now.saturating_duration_since(t).as_secs();
            for g in &mut self.games {
                if let Some(gs) = g.since.take() {
                    g.seconds += now.saturating_duration_since(gs).as_secs();
                }
            }
        }
        self.paused_for = Some(app_id);
    }

    /// Carry on timing where it paused.
    pub(super) fn resume(&mut self) {
        if self.games.is_empty() || self.paused_for.is_none() {
            return;
        }
        let now = std::time::Instant::now();
        self.paused_for = None;
        self.since = Some(now);
        for g in &mut self.games {
            g.since = Some(now);
        }
    }

    pub(super) fn elapsed_now(&self) -> u64 {
        let now = std::time::Instant::now();
        self.elapsed + self.since.map_or(0, |t| now.saturating_duration_since(t).as_secs())
    }

    /// The stop-after timer has run out (and timing is running).
    pub(super) fn expired(&self) -> bool {
        self.since.is_some() && self.duration.is_some_and(|d| self.elapsed_now() >= d)
    }

    /// When the stop-after timer runs out, while timing is running.
    pub(super) fn stop_at(&self) -> Option<tokio::time::Instant> {
        if self.since.is_none() {
            return None;
        }
        let left = self.duration?.saturating_sub(self.elapsed_now());
        Some(tokio::time::Instant::now() + Duration::from_secs(left))
    }

    pub(super) fn status(&self) -> IdleStatus {
        let now = std::time::Instant::now();
        let extra = self.since.map_or(0, |t| now.saturating_duration_since(t).as_secs());
        IdleStatus {
            games: self
                .games
                .iter()
                .map(|g| {
                    let more = g.since.map_or(0, |t| now.saturating_duration_since(t).as_secs());
                    (g.app_id, g.seconds + more)
                })
                .collect(),
            elapsed: self.elapsed + extra,
            duration: self.duration,
            paused_for: self.paused_for,
            pause_on_launch: self.pause_on_launch,
            timed_out: false,
        }
    }
}
