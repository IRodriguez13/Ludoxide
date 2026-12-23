//! The download queue.

use super::*;

impl Online {
    pub(super) fn with_progress(&self, app_id: AppId, f: impl FnOnce(&depot::Progress)) {
        if let Some((id, p)) = &self.active {
            if *id == app_id {
                f(p);
            }
        }
    }

    pub(super) fn in_update_hours(&self) -> bool {
        let local = unix_now() as i64 + crate::market::utc_offset();
        crate::download::in_hours(self.update_hours, (local.rem_euclid(86_400) / 3600) as u8)
    }

    /// Outside the hours picked for automatic updates, set a running one
    /// aside (it goes back in the queue and keeps what it downloaded); once
    /// they begin, start the ones waiting.
    pub(super) fn keep_update_hours(&mut self, sink: &Sink, done: &mpsc::UnboundedSender<(AppId, Result<String, String>)>) {
        if self.in_update_hours() {
            if self.active.is_none() && self.queue.iter().any(|q| q.auto) {
                self.pump(sink, done);
            }
        } else if let (Some((_, p)), Some(req), None) = (&self.active, &self.active_req, &self.set_aside)
            && req.auto
        {
            p.stop.store(true, std::sync::atomic::Ordering::Relaxed);
            self.set_aside = Some(req.clone());
        }
    }

    /// Start the next queued download if nothing is running.
    pub(super) fn pump(&mut self, sink: &Sink, done: &mpsc::UnboundedSender<(AppId, Result<String, String>)>) {
        // The queue is reported after the next game leaves it, so the one
        // that's downloading isn't also listed as "queued".
        if self.active.is_some() || self.link != Link::Online || !self.apps_fresh {
            sink(Event::DownloadQueue(self.queue.iter().map(|q| q.app_id).collect()));
            return;
        }
        let in_hours = self.in_update_hours();
        let next = crate::download::take_next(&mut self.queue, in_hours);
        sink(Event::DownloadQueue(self.queue.iter().map(|q| q.app_id).collect()));
        let Some(req) = next else { return };
        let app_id = req.app_id;
        let Some(app) = self.apps.get(&app_id).cloned() else {
            let _ = done.send((app_id, Err("Your library is still loading. Try again in a moment.".into())));
            return;
        };
        self.active_req = Some(req.clone());
        let dest = req.library.join("steamapps").join("common").join(if app.install_dir.is_empty() { &app.name } else { &app.install_dir });
        let progress = std::sync::Arc::new(depot::Progress::default());
        progress.limit_kbps.store(self.limit_kbps, std::sync::atomic::Ordering::Relaxed);
        progress.concurrency.store(self.concurrency, std::sync::atomic::Ordering::Relaxed);
        self.active = Some((app_id, progress.clone()));
        let owned: std::collections::HashSet<AppId> = self.apps.keys().copied().collect();
        let (conn, cell, me, done, sink2) = (self.conn.clone(), self.download_cell.unwrap_or(self.cell_id), self.me, done.clone(), sink.clone());
        let host = self.download_host.clone();

        // Progress ticker: speed over a sliding window, ~2 updates per second.
        let (p2, sink3) = (progress.clone(), sink.clone());
        tokio::spawn(async move {
            // (time, bytes from the network, bytes on disk)
            let mut samples: std::collections::VecDeque<(std::time::Instant, u64, u64)> = Default::default();
            loop {
                tokio::time::sleep(Duration::from_millis(500)).await;
                let now = std::time::Instant::now();
                let net = p2.downloaded.load(std::sync::atomic::Ordering::Relaxed);
                // Real writes only: files found complete aren't disk activity.
                let disk = p2.written.load(std::sync::atomic::Ordering::Relaxed);
                samples.push_back((now, net, disk));
                while samples.len() > 10 {
                    samples.pop_front();
                }
                let (speed, disk_speed) = match (samples.front(), samples.back()) {
                    (Some(a), Some(b)) if b.0 > a.0 => {
                        let secs = (b.0 - a.0).as_secs_f64();
                        (((b.1 - a.1) as f64 / secs) as u64, (b.2.saturating_sub(a.2) as f64 / secs) as u64)
                    }
                    _ => (0, 0),
                };
                // Checked before sending: once a download has ended (failed
                // included), a late "Downloading" tick must not cover the result.
                if p2.ended.load(std::sync::atomic::Ordering::Relaxed) {
                    break;
                }
                let mut status = crate::download::status(app_id, &p2, speed);
                status.install_dir = Some(dest.clone());
                status.disk_speed = disk_speed;
                sink3(Event::Download(status));
                if p2.phase() == depot::Phase::Done || p2.cancel.load(std::sync::atomic::Ordering::Relaxed) {
                    break;
                }
            }
        });
        tokio::spawn(async move {
            let ended = progress.clone();
            let result = crate::download::run(conn, app, owned, req, cell, host, me, progress).await;
            ended.ended.store(true, std::sync::atomic::Ordering::Relaxed);
            let msg = result.map(|r| {
                format!(
                    "{} MB downloaded, {} MB reused, {} files unchanged",
                    r.downloaded_bytes / 1_048_576,
                    r.reused_bytes / 1_048_576,
                    r.skipped
                )
            });
            if let Err(e) = &msg {
                tracing::warn!("download {app_id} failed: {e}");
            }
            let _ = sink2;
            let _ = done.send((app_id, msg));
        });
    }

    /// Unfinished downloads (running first, then the queue), per account.
    pub(super) fn downloads_path(&self) -> std::path::PathBuf {
        store::config_dir().join(format!("downloads-{}.json", self.me))
    }

    pub(super) fn save_downloads(&self) {
        let list: Vec<&crate::download::InstallRequest> = self.active_req.iter().chain(self.queue.iter()).collect();
        let path = self.downloads_path();
        if list.is_empty() {
            let _ = std::fs::remove_file(&path);
        } else if let Ok(text) = serde_json::to_string_pretty(&list) {
            let _ = store::write_private(&path, text.as_bytes());
        }
    }

    pub(super) fn restore_downloads(&mut self, sink: &Sink, done: &mpsc::UnboundedSender<(AppId, Result<String, String>)>) {
        let Ok(text) = std::fs::read_to_string(self.downloads_path()) else { return };
        let Ok(list) = serde_json::from_str::<Vec<crate::download::InstallRequest>>(&text) else { return };
        for req in list {
            let busy = self.active.as_ref().is_some_and(|a| a.0 == req.app_id) || self.queue.iter().any(|q| q.app_id == req.app_id);
            if !busy && self.apps.contains_key(&req.app_id) {
                tracing::info!("resuming the download of {}", req.app_id);
                store::remember_library(&req.library);
                self.queue.push_back(req);
            }
        }
        self.pump(sink, done);
        self.save_downloads();
    }
}
