//! Workshop items.

use super::*;

impl Online {
    pub(super) fn unsubscribe(&self, app_id: AppId, file_id: u64, sink: &Sink) {
        let (conn, sink) = (self.conn.clone(), sink.clone());
        tokio::spawn(async move {
            let r: Result<CPublishedFileUnsubscribeResponse, _> = conn
                .call(
                    "PublishedFile.Unsubscribe#1",
                    &CPublishedFileUnsubscribeRequest { publishedfileid: Some(file_id), list_type: Some(1), appid: Some(app_id as i32), notify_client: Some(true) },
                )
                .await;
            sink(Event::WorkshopUnsubscribed { file_id, result: r.map(|_| ()).map_err(|e| e.to_string()) });
        });
    }

    #[allow(clippy::too_many_arguments)]
    #[allow(clippy::too_many_arguments)]
    pub(super) fn workshop_query(&self, request_id: u64, app_id: AppId, query_type: u32, page: u32, search: String, days: u32, tags: Vec<String>, sink: &Sink) {
        let (conn, sink) = (self.conn.clone(), sink.clone());
        tokio::spawn(async move {
            let req = CPublishedFileQueryFilesRequest {
                query_type: Some(if search.trim().is_empty() { query_type } else { 12 }),
                page: Some(page.max(1)),
                numperpage: Some(30),
                creator_appid: Some(app_id),
                appid: Some(app_id),
                search_text: Some(search).filter(|s| !s.trim().is_empty()),
                days: Some(days).filter(|d| *d > 0),
                return_previews: Some(true),
                return_short_description: Some(true),
                return_vote_data: Some(true),
                return_tags: Some(true),
                requiredtags: tags,
                match_all_tags: Some(true),
                ..Default::default()
            };
            match conn.call::<_, CPublishedFileQueryFilesResponse>("PublishedFile.QueryFiles#1", &req).await {
                Ok(r) => {
                    let items = r
                        .publishedfiledetails
                        .iter()
                        .map(|d| model::WorkshopEntry {
                            id: d.publishedfileid(),
                            title: d.title().to_string(),
                            preview: Some(d.preview_url().to_string()).filter(|p| !p.is_empty()),
                            description: d.short_description().to_string(),
                            size: d.file_size(),
                            subscriptions: d.subscriptions() as u64,
                            favorited: d.favorited() as u64,
                            updated: d.time_updated() as u64,
                            votes_up: d.vote_data.as_ref().map(|v| v.votes_up()).unwrap_or(0),
                            votes_down: d.vote_data.as_ref().map(|v| v.votes_down()).unwrap_or(0),
                            tags: d.tags.iter().filter(|t| !t.adminonly()).map(|t| t.tag().to_string()).filter(|t| !t.is_empty()).collect(),
                        })
                        .collect();
                    sink(Event::WorkshopResults { request_id, total: r.total() as u64, items });
                }
                Err(e) => sink(Event::StoreError(e.to_string())),
            }
        });
    }

    pub(super) fn workshop_subscribe(&self, app_id: AppId, file_id: u64, sink: &Sink) {
        let (conn, sink, me, cell, root) = (self.conn.clone(), sink.clone(), self.me, self.download_cell.unwrap_or(self.cell_id), self.steam_root.clone());
        tokio::spawn(async move {
            let r: Result<CPublishedFileSubscribeResponse, _> = conn
                .call(
                    "PublishedFile.Subscribe#1",
                    &CPublishedFileSubscribeRequest { publishedfileid: Some(file_id), list_type: Some(1), appid: Some(app_id as i32), notify_client: Some(true), include_dependencies: Some(true) },
                )
                .await;
            let ok = r.is_ok();
            sink(Event::WorkshopSubscribed { file_id, result: r.map(|_| ()).map_err(|e| e.to_string()) });
            // Like Steam: an installed game gets the item right away.
            if ok {
                sync_installed(conn, me, cell, root, app_id, vec![file_id], sink).await;
            }
        });
    }

    /// Download `items` (or every subscribed item) for an installed game.
    pub(super) fn sync_workshop(&self, app_id: AppId, items: Vec<u64>, sink: &Sink) {
        let (conn, sink, me, cell, root) = (self.conn.clone(), sink.clone(), self.me, self.download_cell.unwrap_or(self.cell_id), self.steam_root.clone());
        tokio::spawn(sync_installed(conn, me, cell, root, app_id, items, sink));
    }
}

/// Workshop downloads for a game, if it's installed (found in the Steam libraries).
pub(super) async fn sync_installed(conn: Connection, me: SteamId, cell: u32, root: Option<std::path::PathBuf>, app_id: AppId, items: Vec<u64>, sink: Sink) {
    let library = tokio::task::spawn_blocking(move || store::load_local(root).ok().and_then(|l| l.games.into_iter().find(|g| g.app_id == app_id)).map(|g| g.library)).await.ok().flatten();
    let Some(library) = library else { return };
    let result = crate::workshop::sync(&conn, me, app_id, &library, cell, items).await;
    sink(Event::WorkshopSync { app_id, result });
}
