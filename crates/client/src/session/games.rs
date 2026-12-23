//! Starting games.

use super::*;

impl Online {
    /// What Steam Cloud needs for this game, if it uses the cloud.
    pub(super) fn cloud_target(&self, app_id: AppId, install_dir: &std::path::Path) -> Option<crate::cloud::Target> {
        let config = self.apps.get(&app_id)?.cloud.clone()?;
        Some(crate::cloud::Target { app_id, steam_id: self.me, install_dir: install_dir.to_path_buf(), steam_root: self.steam_root.clone(), config: Some(config), cell_id: self.cell_id })
    }

    pub(super) fn launch(
        &mut self,
        app_id: AppId,
        dir: &std::path::Path,
        args: &crate::LaunchArgs,
        sink: &Sink,
        exit_tx: &mpsc::UnboundedSender<AppId>,
    ) {
        if let Err(e) = launch::safe_connect_args(&args.connect) {
            sink(Event::Error(e));
            return;
        }
        let Some(app) = self.apps.get(&app_id) else {
            sink(Event::Error("Library is still loading, try again in a moment".into()));
            return;
        };
        if shared_copy_in_use(self.me, app_id, &self.family_shared, &self.family_running) {
            sink(Event::Error(format!("All shared copies of {} are currently in use.", app.name)));
            return;
        }
        if self.running.contains_key(&app_id) {
            sink(Event::Error(format!("{} is already running", app.name)));
            return;
        }
        tracing::info!("{} starts through the official Steam client", app.name);
        // We only follow along: telling Steam it's being played and syncing
        // its saves are its client's.
        self.running.insert(app_id, dir.to_path_buf());
        let (tx, sink, args) = (exit_tx.clone(), sink.clone(), args.clone());
        tokio::task::spawn_blocking(move || {
            let started = || sink(Event::GameStarted { app_id });
            if let Err(e) = launch::run_through_steam(app_id, &args, started) {
                sink(Event::Error(e));
            }
            let _ = tx.send(app_id);
        });
    }
}
