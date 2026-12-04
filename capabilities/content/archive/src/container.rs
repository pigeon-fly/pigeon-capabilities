//! Document and package formats: zips kept whole, because their members are the format's own
//! parts, not files anyone stored. Decided by content first, from the archive's member names
//! and, when the first member is `mimetype`, its text; a name alone never is.
//!
//! Ported from the platform's `ingest/archive.rs` (`Container`, `classify`), over the names
//! the host's zip reader lists instead of the reader itself.

use serde::{Deserialize, Serialize};

/// A document or package format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Container {
    /// Open Packaging Conventions (`[Content_Types].xml` at the root): Office documents,
    /// `.vsix`, `.nupkg`, `.3mf`, `.xps`.
    Office,
    /// A first member `mimetype` holding a media type: OpenDocument, `.epub`.
    OpenDocument,
    /// Pages, Numbers and Keynote.
    Iwork,
    /// `.jar`, `.war`, `.ear`.
    Java,
    /// `.apk`, `.aab`.
    Android,
    /// `.ipa`.
    Ios,
    /// `.whl`.
    Wheel,
    /// `.xpi`, `.crx`.
    Browser,
}

/// Why a zip was kept whole rather than opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotOpenedReason {
    /// A document or package format: nothing was missed.
    DocumentContainer,
}

/// The `not_opened` note of a manifest line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotOpened {
    pub reason: NotOpenedReason,
    pub format: Container,
}

/// What [`classify`] found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Classified {
    pub container: Container,
    /// The format's media type, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mime: Option<String>,
    /// A document a person writes (kind `document`), not a software package (`archive`).
    pub document: bool,
}

/// The lowercase extension of the last segment of `name`, or empty.
pub fn extension(name: &str) -> String {
    let last = name.rsplit(['/', '\\']).next().unwrap_or(name);
    match last.rfind('.') {
        Some(i) if i > 0 => last[i + 1..].to_ascii_lowercase(),
        _ => String::new(),
    }
}

fn office_mime(ext: &str) -> Option<&'static str> {
    Some(match ext {
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "dotx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.template",
        "docm" => "application/vnd.ms-word.document.macroenabled.12",
        "dotm" => "application/vnd.ms-word.template.macroenabled.12",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "xltx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.template",
        "xlsm" => "application/vnd.ms-excel.sheet.macroenabled.12",
        "xltm" => "application/vnd.ms-excel.template.macroenabled.12",
        "xlsb" => "application/vnd.ms-excel.sheet.binary.macroenabled.12",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "potx" => "application/vnd.openxmlformats-officedocument.presentationml.template",
        "ppsx" => "application/vnd.openxmlformats-officedocument.presentationml.slideshow",
        "pptm" => "application/vnd.ms-powerpoint.presentation.macroenabled.12",
        "potm" => "application/vnd.ms-powerpoint.template.macroenabled.12",
        "ppsm" => "application/vnd.ms-powerpoint.slideshow.macroenabled.12",
        "vsdx" => "application/vnd.ms-visio.drawing",
        "3mf" => "model/3mf",
        "xps" => "application/oxps",
        _ => return None,
    })
}

/// A plausible media type held by a first member `mimetype`: `type/subtype` in lowercase
/// ASCII, at most 128 bytes.
pub fn mimetype_text(text: &str) -> Option<String> {
    if text.len() > 128 {
        return None;
    }
    let text = text.trim().to_ascii_lowercase();
    let (kind, sub) = text.split_once('/')?;
    let ok = |s: &str, extra: &str| {
        !s.is_empty()
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || extra.as_bytes().contains(&b))
    };
    (ok(kind, "-") && ok(sub, ".+-")).then_some(text)
}

/// Whether a zip named `name` with member `names` (in directory order) is a document or
/// package format. `first_mimetype` is the text of the first member when it is named
/// `mimetype`. Strong signatures (`[Content_Types].xml`, `mimetype`, `Index/Document.iwa`)
/// count whatever the name; weaker ones only with the format's extension.
pub fn classify(name: &str, names: &[String], first_mimetype: Option<&str>) -> Option<Classified> {
    let ext = extension(name);
    let has = |n: &str| names.iter().any(|m| m == n);
    let any = |f: &dyn Fn(&str) -> bool| names.iter().any(|m| f(m));
    let found = |container: Container, mime: Option<&str>, document: bool| {
        Some(Classified {
            container,
            mime: mime.map(str::to_string),
            document,
        })
    };
    if has("[Content_Types].xml") {
        let mime = office_mime(&ext).or_else(|| {
            [
                (
                    "word/document.xml",
                    "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
                ),
                (
                    "xl/workbook.xml",
                    "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
                ),
                (
                    "ppt/presentation.xml",
                    "application/vnd.openxmlformats-officedocument.presentationml.presentation",
                ),
            ]
            .into_iter()
            .find(|(part, _)| has(part))
            .map(|(_, mime)| mime)
        });
        let package = matches!(ext.as_str(), "nupkg" | "snupkg" | "vsix");
        return found(Container::Office, mime, !package);
    }
    if names.first().map(String::as_str) == Some("mimetype")
        && let Some(mime) = first_mimetype.and_then(mimetype_text)
    {
        return Some(Classified {
            container: Container::OpenDocument,
            mime: Some(mime),
            document: true,
        });
    }
    let iwork_mime = |ext: &str| match ext {
        "pages" => Some("application/vnd.apple.pages"),
        "numbers" => Some("application/vnd.apple.numbers"),
        "key" => Some("application/vnd.apple.keynote"),
        _ => None,
    };
    if has("Index/Document.iwa") {
        return found(Container::Iwork, iwork_mime(&ext), true);
    }
    match ext.as_str() {
        "pages" | "numbers" | "key"
            if ["index.xml", "index.xml.gz", "index.apxl", "index.apxl.gz"]
                .iter()
                .any(|n| has(n)) =>
        {
            found(Container::Iwork, iwork_mime(&ext), true)
        }
        "jar" | "war" | "ear" if has("META-INF/MANIFEST.MF") => {
            found(Container::Java, Some("application/java-archive"), false)
        }
        "apk" if has("AndroidManifest.xml") => found(
            Container::Android,
            Some("application/vnd.android.package-archive"),
            false,
        ),
        "aab" if has("BundleConfig.pb") || has("base/manifest/AndroidManifest.xml") => {
            found(Container::Android, None, false)
        }
        "ipa" if any(&|n| n.starts_with("Payload/")) => found(Container::Ios, None, false),
        "whl" if any(&|n| n.ends_with(".dist-info/WHEEL")) => found(Container::Wheel, None, false),
        "xpi" | "crx" if has("manifest.json") || has("install.rdf") => {
            let mime = (ext == "xpi").then_some("application/x-xpinstall");
            found(Container::Browser, mime, false)
        }
        _ => None,
    }
}
