//! Messages and their history.

use super::*;

impl Online {
    /// Send a message written as Steam's markup; Steam turns slash commands
    /// (`/flip`, `/code …`) into theirs and answers with the result.
    pub(super) fn send_chat(&self, to: SteamId, text: String, sink: &Sink) {
        let (conn, sink, me) = (self.conn.clone(), sink.clone(), self.me);
        tokio::spawn(async move {
            let r: Result<CFriendMessagesSendMessageResponse, _> = conn
                .call(
                    "FriendMessages.SendMessage#1",
                    &CFriendMessagesSendMessageRequest { steamid: Some(to), chat_entry_type: Some(1), message: Some(text.clone()), contains_bbcode: Some(true), ..Default::default() },
                )
                .await;
            match r {
                Ok(r) => {
                    let raw = if r.modified_message().is_empty() { text } else { r.modified_message().to_string() };
                    let (plain, invite) = model::chat::parse(&raw);
                    sink(Event::Message(model::ChatMessage { friend: to, from: me, text: plain, time: r.server_timestamp() as u64, invite, raw, ordinal: r.ordinal(), reactions: Vec::new() }))
                }
                Err(e) => sink(Event::Error(format!("Message not sent: {e}"))),
            }
        });
    }

    pub(super) fn send_message(&self, to: SteamId, text: String, sink: &Sink) {
        let (conn, sink, me) = (self.conn.clone(), sink.clone(), self.me);
        tokio::spawn(async move {
            let r: Result<CFriendMessagesSendMessageResponse, _> = conn
                .call(
                    "FriendMessages.SendMessage#1",
                    &CFriendMessagesSendMessageRequest {
                        steamid: Some(to),
                        chat_entry_type: Some(1),
                        message: Some(text.clone()),
                        contains_bbcode: Some(false),
                        ..Default::default()
                    },
                )
                .await;
            match r {
                Ok(r) => {
                    let raw = if r.modified_message().is_empty() { text.clone() } else { r.modified_message().to_string() };
                    let (text, invite) = model::chat::parse(&raw);
                    sink(Event::Message(model::ChatMessage { friend: to, from: me, text, time: r.server_timestamp() as u64, invite, raw, ordinal: r.ordinal(), reactions: Vec::new() }))
                }
                Err(e) => sink(Event::Error(format!("Message not sent: {e}"))),
            }
        });
    }

    pub(super) fn load_history(&self, friend: SteamId, sink: &Sink) {
        let (conn, sink, me) = (self.conn.clone(), sink.clone(), self.me);
        tokio::spawn(async move {
            let r: Result<CFriendMessagesGetRecentMessagesResponse, _> = conn
                .call(
                    "FriendMessages.GetRecentMessages#1",
                    &CFriendMessagesGetRecentMessagesRequest {
                        steamid1: Some(me),
                        steamid2: Some(friend),
                        count: Some(50),
                        most_recent_conversation: Some(false),
                        // With markup, so invites keep their game and lobby.
                        bbcode_format: Some(true),
                        ..Default::default()
                    },
                )
                .await;
            let base = me & 0xFFFF_FFFF_0000_0000;
            match r {
                Ok(r) => {
                    let mut messages: Vec<model::ChatMessage> = r
                        .messages
                        .iter()
                        .map(|m| {
                            let (text, invite) = model::chat::parse(m.message());
                            model::ChatMessage {
                                friend,
                                from: base | m.accountid() as u64,
                                text,
                                time: m.timestamp() as u64,
                                invite,
                                raw: m.message().to_string(),
                                ordinal: m.ordinal(),
                                reactions: crate::chat::friend_reactions(&m.reactions, me),
                            }
                        })
                        .collect();
                    messages.sort_by_key(|m| (m.time, m.ordinal));
                    sink(Event::History { friend, messages });
                }
                Err(e) => tracing::warn!("chat history: {e}"),
            }
        });
    }
}
