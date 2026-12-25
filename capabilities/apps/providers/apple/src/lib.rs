//! `apps.apple`: App Store Connect. Its token ([`token::token`]), its requests and what is read
//! from each answer ([`api`], [`upload`]), the distribution certificate's request ([`csr`]),
//! the archive's export options and the site's association file. Pure: the host sends, and
//! signs with the RSA key.
//!
//! It never revokes, deletes or changes what App Store Connect holds.
#![forbid(unsafe_code)]

pub mod api;
pub mod codes;
pub mod csr;
pub mod der;
pub mod token;
pub mod upload;

use pigeon_kit::declare::code;
use pigeon_kit::machine::{args, output, unknown_tool};
use pigeon_kit::{Declaration, Env, Problems, Pure, tool};
use serde::Deserialize;
use serde_json::{Value, json};

/// The component's name.
pub const NAME: &str = "apps.apple";

/// The one path of a space's origin that opens in its app: the sign-in's callback.
pub const CALLBACK: &str = "/_pigeon/oauth/callback";

/// Whether `s` is a bundle id: letters, digits and `-` in at least two parts with dots.
pub fn valid_bundle_id(s: &str) -> bool {
    s.len() <= 155
        && s.contains('.')
        && s.split('.')
            .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
}

/// Whether `s` is a team's or a key's id: ten capitals and digits.
pub fn valid_ten(s: &str) -> bool {
    s.len() == 10
        && s.bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
}

/// `/.well-known/apple-app-site-association` for the app: its passkeys (`webcredentials`) and
/// the sign-in's callback alone (`applinks`).
pub fn association(team_id: &str, bundle_id: &str) -> Value {
    let app = format!("{team_id}.{bundle_id}");
    json!({
        "applinks": { "details": [
            { "appIDs": [app], "components": [{ "/": CALLBACK }] }
        ] },
        "webcredentials": { "apps": [app] },
    })
}

/// The options `xcodebuild -exportArchive` takes: signed by hand with this team, certificate
/// and profile, written to a folder and not uploaded, its numbers left alone.
pub fn export_options(team_id: &str, bundle_id: &str, profile_uuid: &str) -> String {
    let (team, bundle, profile) = (xml(team_id), xml(bundle_id), xml(profile_uuid));
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\">\n<dict>\n\
         \t<key>method</key>\n\t<string>app-store-connect</string>\n\
         \t<key>destination</key>\n\t<string>export</string>\n\
         \t<key>teamID</key>\n\t<string>{team}</string>\n\
         \t<key>signingStyle</key>\n\t<string>manual</string>\n\
         \t<key>signingCertificate</key>\n\t<string>Apple Distribution</string>\n\
         \t<key>provisioningProfiles</key>\n\t<dict>\n\
         \t\t<key>{bundle}</key>\n\t\t<string>{profile}</string>\n\t</dict>\n\
         \t<key>manageAppVersionAndBuildNumber</key>\n\t<false/>\n\
         \t<key>uploadSymbols</key>\n\t<false/>\n\
         </dict>\n</plist>\n"
    )
}

fn xml(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// What `apps.apple` is: its tools and problems.
pub fn declaration() -> Declaration {
    let mut d = Declaration::new(
        NAME,
        "App Store Connect: its token, requests and answers, the certificate request, export options and the association file.",
        pigeon_kit::version!(),
    )
    .depends("apps", "^0.1")
    .tool(
        tool("association")
            .read()
            .describe("The site's apple-app-site-association for an app: its passkeys and the sign-in's callback alone.")
            .input(json!({"type": "object", "properties": {
                "team_id": {"type": "string"}, "bundle_id": {"type": "string"}},
                "required": ["team_id", "bundle_id"]})),
    )
    .tool(
        tool("export_options")
            .read()
            .describe("The plist xcodebuild -exportArchive takes for an app, a team and a profile.")
            .input(json!({"type": "object", "properties": {
                "team_id": {"type": "string"}, "bundle_id": {"type": "string"},
                "profile_uuid": {"type": "string"}},
                "required": ["team_id", "bundle_id", "profile_uuid"]})),
    );
    for (c, summary) in codes::ALL {
        d = d.problem(code(c.clone()).summary(*summary));
    }
    d
}

/// `apps.apple`'s tools.
pub struct Tools;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AppArgs {
    team_id: String,
    bundle_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ExportArgs {
    team_id: String,
    bundle_id: String,
    profile_uuid: String,
}

impl Pure for Tools {
    fn declaration() -> Declaration {
        declaration()
    }

    fn call(_env: &Env, name: &str, input: &Value) -> Result<Value, Problems> {
        match name {
            "association" => {
                let a: AppArgs = args(input)?;
                output(&json!({ "file": association(&a.team_id, &a.bundle_id) }))
            }
            "export_options" => {
                let a: ExportArgs = args(input)?;
                output(&json!({
                    "plist": export_options(&a.team_id, &a.bundle_id, &a.profile_uuid) }))
            }
            other => Err(unknown_tool(&declaration(), other)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn its_declaration_checks() {
        let problems = pigeon_kit::declare::check(&declaration());
        assert!(problems.is_empty(), "{problems}");
    }

    #[test]
    fn ids_are_apples_shapes() {
        for (s, ok) in [
            ("test.example.app", true),
            ("test.example-2.App", true),
            ("example", false),
            ("test..app", false),
            ("test.ex ample", false),
            ("test.example.*", false),
            ("", false),
        ] {
            assert_eq!(valid_bundle_id(s), ok, "{s}");
        }
        assert!(valid_ten("0A00000000"));
        assert!(!valid_ten("0a00000000") && !valid_ten("0A"));
    }

    #[test]
    fn a_value_cannot_leave_its_plist_string() {
        let p = export_options("T", "a.b</string><key>x</key>", "u");
        assert!(!p.contains("<key>x</key>"));
    }
}
