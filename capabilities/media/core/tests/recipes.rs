//! The recipes as they are recorded: a digest that moves needs a new version.

#[test]
fn a_recipe_changes_only_with_its_version() {
    let now: Vec<String> = pigeon_media::recipe::all()
        .iter()
        .map(|r| format!("{} v{} {}", r.name, r.version, r.digest().unwrap()))
        .collect();
    assert_eq!(
        now,
        [
            "video-h264-1080 v2 v1:e1620673328641a73afd72fc5b89364347120a13b4f356315d5fc5de9a7208d9",
            "audio-opus v1 v1:ecba0d95770735c8c25bfb8489003bd67c7879c5e1d80c34db9de6b29331d620",
            "audio-opus-mono v1 v1:11e723c44062ca4253aa8f59b80f85b1e1c8e817d82e7a0965264e2d82b54f14",
            "image-webp-2560 v1 v1:81b55a402dae70a3ca83ea7d30d3d51237bbfc4ee80f252438ee947573f5483b",
        ]
    );
}
