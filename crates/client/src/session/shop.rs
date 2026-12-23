//! Wishlist, cart and product keys.

use super::*;

impl Online {
    /// Someone's wishlist: the same service as yours, with their ID (Steam
    /// answers for public wishlists).
    pub(super) fn load_user_wishlist(&self, steam_id: SteamId, sink: &Sink) {
        let (conn, sink) = (self.conn.clone(), sink.clone());
        tokio::spawn(async move {
            use proto::webui::*;
            let result = match conn.call::<_, CWishlistGetWishlistResponse>("Wishlist.GetWishlist#1", &CWishlistGetWishlistRequest { steamid: Some(steam_id) }).await {
                Ok(r) => Ok(wishlist_in_order(&r.items)),
                Err(net::Error::EResult(code, _)) if code == eresult::ACCESS_DENIED => Err("private".to_string()),
                Err(e) => Err(e.to_string()),
            };
            sink(Event::UserWishlist { steam_id, result });
        });
    }

    pub(super) fn load_wishlist(&self, sink: &Sink) {
        let (conn, sink, me) = (self.conn.clone(), sink.clone(), self.me);
        tokio::spawn(async move {
            use proto::webui::*;
            match conn.call::<_, CWishlistGetWishlistResponse>("Wishlist.GetWishlist#1", &CWishlistGetWishlistRequest { steamid: Some(me) }).await {
                Ok(r) => sink(Event::Wishlist(wishlist_in_order(&r.items))),
                Err(e) => sink(Event::StoreError(e.to_string())),
            }
        });
    }

    /// Move a game in the wishlist's order the way Steam's wishlist page
    /// does: read the current priorities, renumber, send what changed.
    /// Steam's list is sent again afterwards either way.
    pub(super) fn wishlist_move(&self, app_id: AppId, to: usize, sink: &Sink) {
        let (conn, me) = (self.conn.clone(), self.me);
        self.with_web(sink, move |web, sink| async move {
            use proto::webui::*;
            let current = conn.call::<_, CWishlistGetWishlistResponse>("Wishlist.GetWishlist#1", &CWishlistGetWishlistRequest { steamid: Some(me) }).await;
            let saved = match (&web, &current) {
                (Ok(w), Ok(r)) => {
                    let ranked: Vec<crate::wishlist::Ranked> = r.items.iter().map(|i| crate::wishlist::Ranked { app_id: i.appid(), priority: i.priority(), added: i.date_added() as u64 }).collect();
                    crate::wishlist::reorder(w, &crate::wishlist::move_updates(&ranked, app_id, to)).await
                }
                (Err(e), _) => Err(e.clone()),
                (_, Err(e)) => Err(e.to_string()),
            };
            if let Err(e) = saved {
                tracing::warn!("wishlist order: {e}");
                sink(Event::StoreError("Couldn't save your wishlist's order. Try again in a moment.".into()));
            }
            if let Ok(r) = conn.call::<_, CWishlistGetWishlistResponse>("Wishlist.GetWishlist#1", &CWishlistGetWishlistRequest { steamid: Some(me) }).await {
                sink(Event::Wishlist(wishlist_in_order(&r.items)));
            }
        });
    }

    /// Add to or remove from the wishlist the way the store page does (Steam
    /// can refuse the wishlist service from a client), with the service as a
    /// fallback. Steam's list is sent again afterwards either way.
    pub(super) fn wishlist_change(&self, app_id: AppId, add: bool, sink: &Sink) {
        sink(Event::WishlistChanging { app_id, add });
        let (conn, me) = (self.conn.clone(), self.me);
        self.with_web(sink, move |web, sink| async move {
            use proto::webui::*;
            let via_web = match &web {
                Ok(w) => {
                    let url = format!("https://store.steampowered.com/api/{}", if add { "addtowishlist" } else { "removefromwishlist" });
                    match w.write(w.http.post(url).form(&[("sessionid", w.session_id.clone()), ("appid", app_id.to_string())])).await {
                        Ok(r) => r.json::<serde_json::Value>().await.ok().and_then(|v| v.get("success").and_then(|s| s.as_bool().or_else(|| s.as_i64().map(|n| n == 1)))).unwrap_or(false),
                        Err(_) => false,
                    }
                }
                Err(_) => false,
            };
            if !via_web {
                let r = if add {
                    conn.call::<_, CWishlistAddToWishlistResponse>("Wishlist.AddToWishlist#1", &CWishlistAddToWishlistRequest { appid: Some(app_id), navdata: None }).await.map(|_| ())
                } else {
                    conn.call::<_, CWishlistRemoveFromWishlistResponse>("Wishlist.RemoveFromWishlist#1", &CWishlistRemoveFromWishlistRequest { appid: Some(app_id) }).await.map(|_| ())
                };
                if let Err(e) = r {
                    tracing::warn!("wishlist {}: {e}", if add { "add" } else { "remove" });
                    sink(Event::StoreError(if add { "Couldn't add it to your wishlist. Try again in a moment.".into() } else { "Couldn't remove it from your wishlist. Try again in a moment.".into() }));
                }
            }
            if let Ok(r) = conn.call::<_, CWishlistGetWishlistResponse>("Wishlist.GetWishlist#1", &CWishlistGetWishlistRequest { steamid: Some(me) }).await {
                sink(Event::Wishlist(wishlist_in_order(&r.items)));
            }
        });
    }

    /// The country the cart prices in: the wallet's (like Steam's client),
    /// else where Steam sees us. Steam needs it to add anything.
    pub(super) fn cart_country(&self) -> Option<String> {
        model::store_country(self.wallet_currency, &self.country).map(|c| c.to_uppercase())
    }

    pub(super) fn load_cart(&self, sink: &Sink) {
        let (conn, sink, country) = (self.conn.clone(), sink.clone(), self.cart_country());
        tokio::spawn(async move {
            use proto::webui::*;
            match conn.call::<_, CAccountCartGetCartResponse>("AccountCart.GetCart#1", &CAccountCartGetCartRequest { user_country: country }).await {
                Ok(r) => sink(Event::Cart(cart_lines(r.cart))),
                Err(e) => sink(Event::StoreError(e.to_string())),
            }
        });
    }

    pub(super) fn cart_add(&self, package_id: u32, gift: bool, gift_to: Option<SteamId>, sink: &Sink) {
        use proto::webui::*;
        let gift = gift || gift_to.is_some();
        let item = CAccountCartAddItemsToCartRequestItemToAdd {
            packageid: Some(package_id),
            gift_info: gift_to.map(|id| CartGiftInfo { accountid_giftee: Some(model::account_id(id) as i32), ..Default::default() }),
            flags: Some(AccountCartLineItemFlags { is_gift: Some(gift), is_private: None }),
            ..Default::default()
        };
        self.cart_add_item(item, format!("package {package_id}"), sink);
    }

    pub(super) fn cart_add_item(&self, item: proto::webui::CAccountCartAddItemsToCartRequestItemToAdd, what: String, sink: &Sink) {
        let (conn, sink, country) = (self.conn.clone(), sink.clone(), self.cart_country());
        tokio::spawn(async move {
            use proto::webui::*;
            let req = CAccountCartAddItemsToCartRequest { user_country: country, items: vec![item], ..Default::default() };
            match conn.call::<_, CAccountCartAddItemsToCartResponse>("AccountCart.AddItemsToCart#1", &req).await {
                Ok(r) => {
                    let lines = cart_lines(r.cart);
                    // Steam can answer "OK" without adding anything: check.
                    let added = !r.line_item_ids.is_empty() && lines.iter().any(|l| r.line_item_ids.contains(&l.line_item_id));
                    if !added {
                        tracing::warn!("cart: {what} not added (line items {:?})", r.line_item_ids);
                        sink(Event::StoreError("Steam didn't add it to your cart. It may not be sold in your region, or gifting it isn't allowed.".into()));
                    }
                    sink(Event::Cart(lines));
                }
                Err(e) => sink(Event::StoreError(format!("Couldn't add it to your cart: {e}"))),
            }
        });
    }

    pub(super) fn cart_modify(&self, line_item_id: u64, gift: bool, gift_to: Option<SteamId>, sink: &Sink) {
        let (conn, sink, country) = (self.conn.clone(), sink.clone(), self.cart_country());
        tokio::spawn(async move {
            use proto::webui::*;
            let gift = gift || gift_to.is_some();
            let req = CAccountCartModifyLineItemRequest {
                line_item_id: Some(line_item_id),
                user_country: country,
                // No recipient (or "For my account") clears it.
                gift_info: Some(CartGiftInfo { accountid_giftee: Some(gift_to.map(|id| model::account_id(id) as i32).unwrap_or(0)), ..Default::default() }),
                flags: Some(AccountCartLineItemFlags { is_gift: Some(gift), is_private: None }),
                ..Default::default()
            };
            match conn.call::<_, CAccountCartModifyLineItemResponse>("AccountCart.ModifyLineItem#1", &req).await {
                Ok(r) => sink(Event::Cart(cart_lines(r.cart))),
                Err(e) => sink(Event::StoreError(format!("Couldn't change that cart item: {e}"))),
            }
        });
    }

    pub(super) fn cart_remove(&self, line_item_id: u64, sink: &Sink) {
        let (conn, sink, country) = (self.conn.clone(), sink.clone(), self.cart_country());
        tokio::spawn(async move {
            use proto::webui::*;
            match conn.call::<_, CAccountCartRemoveItemFromCartResponse>("AccountCart.RemoveItemFromCart#1", &CAccountCartRemoveItemFromCartRequest { line_item_id: Some(line_item_id), user_country: country }).await {
                Ok(r) => sink(Event::Cart(cart_lines(r.cart))),
                Err(e) => sink(Event::StoreError(e.to_string())),
            }
        });
    }

    pub(super) fn activate_key(&self, key: String, sink: &Sink) {
        let (conn, sink) = (self.conn.clone(), sink.clone());
        tokio::spawn(async move {
            let req = CStoreRegisterCdKeyRequest {
                activation_code: Some(key.trim().to_string()),
                purchase_platform: None,
                is_request_from_client: Some(true),
            };
            let result = match conn.call_packet("Store.RegisterCDKey#1", &req).await {
                Ok(p) => {
                    let body: CStoreRegisterCdKeyResponse = p.body().unwrap_or_default();
                    let detail = body.purchase_result_details();
                    let items: Vec<String> = body
                        .purchase_receipt_info
                        .as_ref()
                        .map(|r| r.line_items.iter().map(|l| l.line_item_description().to_string()).collect())
                        .unwrap_or_default();
                    if p.eresult() == eresult::OK && detail == 0 {
                        Ok(items)
                    } else {
                        Err(key_error(detail, p.eresult()))
                    }
                }
                Err(e) => Err(e.to_string()),
            };
            sink(Event::KeyActivated(result));
        });
    }
}

/// Steam's purchase result details for key activation (EPurchaseResultDetail).
pub(super) fn key_error(detail: i32, result: i32) -> String {
    match detail {
        9 => "You already own this product",
        13 => "This product isn't available in your region",
        14 => "That key isn't valid",
        15 => "That key has already been used",
        24 => "This needs a game you don't own (for example, the base game)",
        53 => "Too many attempts. Try again in an hour",
        54 => "You own something that prevents this activation",
        _ => return net::eresult::describe(result, &format!("purchase detail {detail}")),
    }
    .into()
}

pub(super) fn cart_lines(cart: Option<proto::webui::AccountCartContents>) -> Vec<model::CartLine> {
    cart.map(|c| {
        c.line_items
            .iter()
            .map(|l| model::CartLine {
                line_item_id: l.line_item_id(),
                package_id: l.packageid(),
                bundle_id: l.bundleid(),
                price: l.price_when_added.as_ref().map(|p| p.formatted_amount().to_string()).unwrap_or_default(),
                gift_to: l.gift_info.as_ref().map(|g| g.accountid_giftee() as u32).filter(|a| *a != 0),
                is_gift: l.flags.as_ref().is_some_and(|f| f.is_gift()) || l.gift_info.as_ref().is_some_and(|g| g.accountid_giftee() != 0),
            })
            .collect()
    })
    .unwrap_or_default()
}

/// The wishlist in its own order ("Your rank"), as (game, date added).
pub(super) fn wishlist_in_order(items: &[proto::webui::CWishlistGetWishlistResponseWishlistItem]) -> Vec<(AppId, u64)> {
    let mut ranked: Vec<crate::wishlist::Ranked> = items.iter().map(|i| crate::wishlist::Ranked { app_id: i.appid(), priority: i.priority(), added: i.date_added() as u64 }).collect();
    crate::wishlist::sort(&mut ranked);
    ranked.into_iter().map(|r| (r.app_id, r.added)).collect()
}
