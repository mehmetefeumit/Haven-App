//! Writes an upgrade fixture from this tree's code: run it at a release tag
//! (`docs/LAUNCH_GATE.md`, "Upgrade from the previous release's state").
//!
//! `cargo run --example upgrade_fixture -- <new directory>`

#[path = "../tests/upgrade_world/mod.rs"]
mod upgrade_world;

#[tokio::main(flavor = "current_thread", start_paused = true)]
async fn main() {
    let out = std::env::args_os()
        .nth(1)
        .expect("usage: upgrade_fixture <new directory>");
    let _time = upgrade_world::hold_time();
    upgrade_world::build(std::path::Path::new(&out)).await;
}
