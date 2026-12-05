//! Bakes a space into the Worker when the build is given one (`PIGEON_BAKED_RECORD` and
//! `PIGEON_BAKED_SETTINGS`, paths to the space's `.pigeon/space.toml` and
//! `.pigeon/host.toml`): for a Worker uploaded by a host that does not bind `PIGEON_SPACE`.
//! A released bundle bakes nothing.

use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-env-changed=PIGEON_BAKED_RECORD");
    println!("cargo:rerun-if-env-changed=PIGEON_BAKED_SETTINGS");
    let out = PathBuf::from(std::env::var("OUT_DIR").expect("out dir")).join("baked.json");
    let text = match (
        std::env::var("PIGEON_BAKED_RECORD"),
        std::env::var("PIGEON_BAKED_SETTINGS"),
    ) {
        (Ok(r), Ok(s)) => {
            println!("cargo:rerun-if-changed={r}");
            println!("cargo:rerun-if-changed={s}");
            let record = std::fs::read_to_string(&r).expect("PIGEON_BAKED_RECORD");
            let settings = std::fs::read_to_string(&s).expect("PIGEON_BAKED_SETTINGS");
            serde_json::json!({"record": record, "settings": settings}).to_string()
        }
        _ => String::new(),
    };
    std::fs::write(out, text).expect("write baked.json");
}
