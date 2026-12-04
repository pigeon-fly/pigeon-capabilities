//! What the host answers the console's runtime script with, as HTML drawn here so the script
//! only places it: the space switcher, the cards waiting, and the revoke form (the third
//! write). Script-free; the runtime script finds the forms by `data-pigeon-form`.

use pigeon_web::html::esc;
use pigeon_web_blocks::forms::{ApprovalCard, approval_card};

use crate::spaces::Choice;

/// The space switcher: each space and how the console reaches it, the current one marked.
pub fn switcher(choices: &[Choice], current: &str) -> String {
    let mut o =
        String::from("<nav class=\"switcher\" aria-label=\"Spaces\" data-pigeon-switcher><ul>\n");
    for c in choices {
        let here = c.space == current;
        o.push_str(&format!(
            "<li{}><a href=\"?space={}\" data-space=\"{}\"{}>{}</a> <span class=\"muted\">{}</span></li>\n",
            if here { " class=\"current\"" } else { "" },
            esc(&c.space),
            esc(&c.space),
            if here { " aria-current=\"page\"" } else { "" },
            esc(&c.space),
            esc(&c.label)
        ));
    }
    o.push_str("</ul></nav>");
    o
}

/// The cards waiting for the person, across spaces, each naming its space.
pub fn approvals(cards: &[&ApprovalCard]) -> String {
    if cards.is_empty() {
        return "<p class=\"block muted\">Nothing waits for you.</p>".into();
    }
    cards
        .iter()
        .map(|c| approval_card(c))
        .collect::<Vec<_>>()
        .join("\n")
}

/// A grant, as the revoke form shows it.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Grant {
    pub space: String,
    pub id: String,
    /// The grant in words (`approvals.grants`' `describe`).
    pub summary: String,
}

/// The revoke form: the grant in words and one button. Revoking ends it at once.
pub fn revoke_form(g: &Grant) -> String {
    format!(
        "<form class=\"block form revoke-form\" data-pigeon-form=\"revoke\" data-space=\"{}\" data-grant=\"{}\">\n<p>{}</p>\n<p class=\"muted\">{}</p>\n<p class=\"actions\"><button type=\"submit\" class=\"button button-ghost\">Revoke with passkey</button></p>\n</form>",
        esc(&g.space),
        esc(&g.id),
        esc(&g.summary),
        esc(&g.space)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spaces::How;
    use pigeon_identity_membership::Role;

    #[test]
    fn drawn_escaped() {
        let c = Choice {
            space: "home-a".into(),
            how: How::ThisConsole,
            role: Role::Owner,
            tools: vec![],
            label: "this console".into(),
        };
        let s = switcher(&[c], "home-a");
        assert!(s.contains("aria-current=\"page\""));
        let f = revoke_form(&Grant {
            space: "home-a".into(),
            id: "g<1>".into(),
            summary: "An agent may start imports.".into(),
        });
        assert!(f.contains("data-pigeon-form=\"revoke\"") && f.contains("g&lt;1&gt;"));
        assert!(approvals(&[]).contains("Nothing waits"));
    }
}
