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
}
