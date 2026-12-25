//! The example app: what is checked in under `app/`, so CI builds the shell without a space.

use pigeon_ios::AppBuild;

pub fn example() -> AppBuild {
    AppBuild {
        space: "home-a".into(),
        name: "Example".into(),
        bundle_id: "test.example.app".into(),
        team_id: "0000000000".into(),
        version: "0.1.0".into(),
        build: 1,
        source: "0".repeat(40),
        origin: None,
        sign_in: false,
        push: false,
        accent: Some("#4e6eeb".into()),
        icon: include_bytes!("../../fixtures/example/icon.png").to_vec(),
    }
}
