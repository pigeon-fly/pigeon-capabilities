//! The files a release writes over the app's source before it is built.

use pigeon_apps::Release;
use serde_json::json;

/// A file, by its path under `capabilities/apps/templates/ios/app/`.
pub type File = (String, Vec<u8>);

/// SEAM (docs/apps.md, `ios@1`): the files of release `r` of a space whose console is at
/// `origin`, with the icon's bytes. The one place the Worker renders the app: replace its body
/// with the `ios` template's `render`, which takes the same values. Until then, the app's
/// settings and its icon alone.
pub fn rendered_files(r: &Release, origin: &str, icon: Vec<u8>) -> Result<Vec<File>, String> {
    let build = r.build_number.ok_or("the release has no build number")?;
    let settings = json!({
        "contract": 1,
        "space": r.space,
        "name": r.name,
        "version": r.version,
        "build": build,
        "source": r.source,
        "origin": r.sign_in.then_some(origin),
        "sign_in": r.sign_in,
        "push": r.push,
    });
    let settings = serde_json::to_vec_pretty(&settings).map_err(|e| e.to_string())?;
    Ok(vec![
        ("Pigeon/Pigeon.json".to_owned(), settings),
        (
            "Pigeon/Assets.xcassets/AppIcon.appiconset/AppIcon.png".to_owned(),
            icon,
        ),
    ])
}
