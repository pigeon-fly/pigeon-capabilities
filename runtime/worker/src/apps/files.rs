//! The files a release writes over the app's source before it is built: the `ios` template's.

use pigeon_apps::Release;
use pigeon_ios::AppBuild;

/// A file, by its path under `capabilities/apps/templates/ios/app/`.
pub type File = (String, Vec<u8>);

/// The files of release `r`, of Apple's team `team_id` and a space whose console is at `origin`,
/// with the icon's bytes.
pub fn rendered_files(
    r: &Release,
    team_id: &str,
    origin: &str,
    icon: Vec<u8>,
) -> Result<Vec<File>, String> {
    let files = pigeon_ios::render(&AppBuild {
        space: r.space.clone(),
        name: r.name.clone(),
        bundle_id: r.bundle_id.clone(),
        team_id: team_id.to_owned(),
        version: r.version.clone(),
        build: r.build_number.ok_or("the release has no build number")?,
        source: r.source.clone(),
        origin: r.sign_in.then(|| origin.to_owned()),
        sign_in: r.sign_in,
        push: r.push,
        accent: Some(r.accent.clone()),
        icon,
    })
    .map_err(|p| p.to_string())?;
    Ok(files.into_iter().map(|f| (f.path, f.bytes)).collect())
}
