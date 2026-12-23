//! Compiles the vendored Steam .proto files with a pure-Rust compiler (protox),
//! so no `protoc` install is needed. To support a new message, drop its .proto
//! file into ./protos (from github.com/SteamTracking/Protobufs, `steam/`) and
//! add it below. The web UI's (`webui/`) go in the `proto-webui` crate.

/// Client/CM protocol (flat module at the crate root).
const FILES: &[&str] = &[
    "steammessages_base.proto",
    "enums_clientserver.proto",
    "steammessages_clientserver_login.proto",
    "steammessages_clientserver.proto",
    "steammessages_clientserver_2.proto",
    "steammessages_clientserver_friends.proto",
    "steammessages_clientserver_appinfo.proto",
    "steammessages_auth.steamclient.proto",
    "steammessages_friendmessages.steamclient.proto",
    "steammessages_player.steamclient.proto",
    "content_manifest.proto",
    "steammessages_store.steamclient.proto",
    "steammessages_publishedfile.steamclient.proto",
    "steammessages_contentsystem.steamclient.proto",
    "steammessages_econ.steamclient.proto",
    "steammessages_cloud.steamclient.proto",
    "steammessages_inventory.steamclient.proto",
    "steammessages_clientserver_gameservers.proto",
    "steammessages_gameservers.steamclient.proto",
    "steammessages_credentials.steamclient.proto",
    "steammessages_chat.steamclient.proto",
];

fn main() {
    println!("cargo:rerun-if-changed=protos");
    let fds = protox::compile(FILES, ["protos"]).expect("compile protos");
    prost_build::Config::new().compile_fds(fds).expect("generate rust from protos");
}
