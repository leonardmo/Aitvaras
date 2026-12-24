//! `aitvaras-fake-tracker`: an MCP server with a browser sign-in on this
//! device, for trying the sign-in in the app by hand (docs/TESTING.md).
//! `aitvaras-fake-tracker key` takes a key instead: `Bearer example-key`.
//! Prints its address and runs until it's stopped, an hour at most.
#![allow(clippy::print_stdout)]

use aitvaras_testkit::tracker::World;

#[tokio::main]
async fn main() {
    let world = World::start().await;
    if std::env::args().nth(1).as_deref() == Some("key") {
        world.change(|b| {
            b.no_metadata = true;
            b.valid = vec!["example-key".into()];
        });
    }
    println!("{}", world.url());
    tokio::time::sleep(std::time::Duration::from_secs(3600)).await;
}
