//! Compiles the vendored web UI .proto files (from
//! github.com/SteamTracking/Protobufs, `webui/`), like the `proto` crate does
//! for the client's. To support a new one, drop it into ./protos and add it.

const FILES: &[&str] = &["service_accountcart.proto", "service_wishlist.proto", "service_storequery.proto", "service_steamnotification.proto", "service_cloudconfigstore.proto", "service_familygroups.proto", "service_useraccount_invites.proto", "service_userreviews.proto", "service_loyaltyrewards.proto", "service_voicechat.proto", "service_webrtc.proto"];

fn main() {
    println!("cargo:rerun-if-changed=protos");
    let fds = protox::compile(FILES, ["protos"]).expect("compile protos");
    prost_build::Config::new().compile_fds(fds).expect("generate rust from protos");
}
