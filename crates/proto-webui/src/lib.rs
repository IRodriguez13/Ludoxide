//! Services the Steam web UI uses: cart, wishlist, store query. Reached as
//! `proto::webui`; a crate of its own because these files redefine some client
//! types, and so both halves build at the same time.

#![allow(clippy::all, non_camel_case_types, non_snake_case)]

include!(concat!(env!("OUT_DIR"), "/_.rs"));
