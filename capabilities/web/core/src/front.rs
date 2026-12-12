//! A Markdown file's TOML front matter, between lines of `+++`, and its body.
//!
//! ```text
//! +++
//! title = "Hello"
//! date = 2025-01-02
//! tags = ["notes"]
//! +++
//! The body, in Markdown.
//! ```

use pigeon_kit::{Problem, Problems};
use serde::{Deserialize, Serialize};

use crate::codes;
use crate::config::Access;
use crate::date::Date;

/// The front matter as written.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Front {
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// A TOML date or a string such as `2025-01-02` or `2025-01-02T03:04:05Z`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub date: Option<toml::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated: Option<toml::Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    /// Old site paths that redirect here, such as `/pages/old-name/`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<String>,
    /// The Open Graph image, a site path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    /// A draft is not built at all.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub draft: bool,
    /// An unlisted entry is built and public at its permalink, `noindex`, but no list, feed,
    /// tag page, sitemap or search index names it. It is not private: anyone with the link can
    /// read it. Not with `draft`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unlisted: bool,
    /// Who may read it: `public` (the default) or `private` (only a signed-in reader; named in
    /// no public file). Not with `draft`. With `unlisted`, private wins: a private entry is in
    /// no public list anyway.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access: Option<Access>,
}

/// A parsed file: its front matter, its body, and the line the body starts on.
#[derive(Clone, Debug, PartialEq)]
pub struct Parsed {
    pub front: Front,
    pub body: String,
    pub body_line: u32,
}

/// Splits `text` into its front matter and body.
pub fn split(file: &str, text: &str) -> Result<(String, String, u32), Problems> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let text = text.replace("\r\n", "\n");
    let Some((front, body)) = text
        .strip_prefix("+++\n")
        .and_then(|rest| rest.split_once("\n+++"))
    else {
        return Err(Problems::one(
            Problem::error(
                codes::FRONT_MATTER,
                format!(
                    "{file} has no TOML front matter: start it with a line of +++ and end it with another"
                ),
            )
            .at_file(file, 1, 0),
        ));
    };
    let body = body.split_once('\n').map_or("", |(_, b)| b);
    let front_lines = u32::try_from(front.matches('\n').count()).unwrap_or(0);
    Ok((front.to_owned(), body.to_owned(), front_lines + 4))
}

/// Parses a Markdown file with front matter.
pub fn parse(file: &str, text: &str) -> Result<Parsed, Problems> {
    let (front, body, body_line) = split(file, text)?;
    let parsed: Front = toml::from_str(&front).map_err(|e| {
        let line = e
            .span()
            .map_or(0, |s| crate::markdown::line_of(&front, s.start) + 1);
        Problems::one(
            Problem::error(
                codes::FRONT_MATTER,
                format!("{file}: front matter: {}", e.message().trim()),
            )
            .at_file(file, line, 0),
        )
    })?;
    for (key, set) in [
        ("unlisted", parsed.unlisted),
        ("access", parsed.access.is_some()),
    ] {
        if !(parsed.draft && set) {
            continue;
        }
        let line = front
            .lines()
            .position(|l| l.trim_start().starts_with(key))
            .map_or(0, |i| u32::try_from(i).unwrap_or(0) + 2);
        return Err(Problems::one(
            Problem::error(
                codes::FRONT_MATTER,
                format!(
                    "{file}: front matter: `{key}` and `draft` are both set: a draft is not built at all, so remove one"
                ),
            )
            .at_file(file, line, 0),
        ));
    }
    Ok(Parsed {
        front: parsed,
        body,
        body_line,
    })
}

/// A front matter date (`date`, `updated`), or `web.date` at `file`.
pub fn date(file: &str, what: &str, v: &Option<toml::Value>) -> Result<Option<Date>, Problems> {
    let Some(v) = v else {
        return Ok(None);
    };
    let text = match v {
        toml::Value::String(s) => s.clone(),
        toml::Value::Datetime(d) => d.to_string(),
        other => other.to_string(),
    };
    Date::parse(&text).map(Some).ok_or_else(|| {
        Problems::one(
            Problem::error(
                codes::DATE,
                format!("{what} `{text}` is not a date such as 2025-01-02 or 2025-01-02T03:04:05Z"),
            )
            .at_file(file, 0, 0),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_and_parses() {
        let p = parse(
            "content/posts/hi.md",
            "+++\ntitle = \"Hi\"\ndate = 2025-01-02\n+++\nBody *here*.\n",
        )
        .expect("parses");
        assert_eq!(p.front.title, "Hi");
        assert_eq!(p.body, "Body *here*.\n");
        assert_eq!(p.body_line, 5);
        let d = date("f", "date", &p.front.date).expect("ok").expect("some");
        assert_eq!(d.ymd(), "2025-01-02");
    }

    #[test]
    fn refuses() {
        assert_eq!(
            parse("f.md", "no front").expect_err("x").codes(),
            ["web.front_matter"]
        );
        assert_eq!(
            parse("f.md", "+++\ntitle = 1\n+++\n")
                .expect_err("x")
                .codes(),
            ["web.front_matter"]
        );
        assert_eq!(
            date("f", "date", &Some(toml::Value::String("soon".into())))
                .expect_err("x")
                .codes(),
            ["web.date"]
        );
    }

    #[test]
    fn unlisted() {
        let p = parse("f.md", "+++\ntitle = \"Hi\"\nunlisted = true\n+++\n").expect("parses");
        assert!(p.front.unlisted && !p.front.draft);
        assert!(
            !parse("f.md", "+++\ntitle = \"Hi\"\n+++\n")
                .expect("parses")
                .front
                .unlisted
        );
        for bad in ["unlisted = \"yes\"", "unlisted = 1"] {
            let text = format!("+++\ntitle = \"Hi\"\n{bad}\n+++\n");
            assert_eq!(
                parse("f.md", &text).expect_err(bad).codes(),
                ["web.front_matter"]
            );
        }
        let both = parse(
            "f.md",
            "+++\ntitle = \"Hi\"\ndraft = true\nunlisted = true\n+++\n",
        )
        .expect_err("both");
        assert_eq!(both.codes(), ["web.front_matter"]);
        assert!(matches!(
            both.iter().next().and_then(|p| p.at.clone()),
            Some(pigeon_kit::problem::Location::File { line: 4, .. })
        ));
    }

    #[test]
    fn access() {
        let read = |line: &str| parse("f.md", &format!("+++\ntitle = \"Hi\"\n{line}\n+++\n"));
        assert_eq!(read("").expect("parses").front.access, None);
        assert_eq!(
            read("access = \"private\"").expect("parses").front.access,
            Some(Access::Private)
        );
        assert_eq!(
            read("access = \"public\"").expect("parses").front.access,
            Some(Access::Public)
        );
        // Private and unlisted: allowed, private wins.
        let both = read("access = \"private\"\nunlisted = true").expect("parses");
        assert!(both.front.unlisted && both.front.access == Some(Access::Private));
        for bad in ["access = \"members\"", "access = true"] {
            assert_eq!(read(bad).expect_err(bad).codes(), ["web.front_matter"]);
        }
        for with_draft in ["access = \"private\"", "access = \"public\""] {
            let e = read(&format!("draft = true\n{with_draft}")).expect_err(with_draft);
            assert_eq!(e.codes(), ["web.front_matter"]);
            assert!(e.to_string().contains("`access` and `draft`"), "{e}");
        }
    }
}
