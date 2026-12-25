//! Writes the example app's files into `app/`, where they are checked in:
//! `cargo run -p pigeon-ios --example example`. `tests/render.rs` fails when they are out of
//! date.
//!
//! A developer's tool on their own machine, not part of the crate: the crate writes no files.
#![allow(clippy::disallowed_methods)]

#[path = "../tests/common/mod.rs"]
mod common;

use std::path::Path;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let app = Path::new(env!("CARGO_MANIFEST_DIR")).join("app");
    for file in pigeon_ios::render(&common::example()).map_err(|p| p.to_string())? {
        let at = app.join(&file.path);
        if let Some(folder) = at.parent() {
            std::fs::create_dir_all(folder)?;
        }
        std::fs::write(at, file.bytes)?;
    }
    Ok(())
}
