//! The console's two passkey-bound forms, as schemas and their static HTML (design.md, "The
//! three writes"): entering a secret into a capability's declared slot, and answering an
//! approval card. The HTML is script-free; the `console` variant's one runtime script (P4)
//! finds them by `data-pigeon-form`, runs the passkey ceremony over what each binds, and
//! posts. Without it, nothing is sent: the forms have no `action`.
//!
//! What is bound to the passkey: for a secret, the space, the capability, the slot and a hash
//! of the value (the value never leaves the page but to the host); for an approval, the card's
//! digest. Revoking a delegation is the third write and comes with delegation (P6).

use pigeon_kit::console::SecretSlot;
use pigeon_web::html::esc;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::data::tone;

/// A secret slot to fill, in one space.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SecretForm {
    pub space: String,
    /// The capability that declares the secret (`buckets.backblaze`).
    pub capability: String,
    pub slot: SecretSlot,
    /// The slot's state words (`set`, `missing`, `expires_soon`), never the value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
}

/// One change on a card: a dotted path, before and after. Sensitive fields arrive already
/// hidden (`approvals.cards`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CardChange {
    pub path: String,
    #[serde(default)]
    pub from: Value,
    #[serde(default)]
    pub to: Value,
}

/// An approval card, as `approvals.cards` words it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApprovalCard {
    pub id: String,
    pub space: String,
    pub title: String,
    /// The change in words, one line each.
    #[serde(default)]
    pub summary: Vec<String>,
    #[serde(default)]
    pub changes: Vec<CardChange>,
    /// What the passkey signs: the subject's digest (`v1:…`).
    pub digest: String,
    /// Whether anything it does is destructive (drawn as a warning).
    #[serde(default)]
    pub destructive: bool,
    /// For a two-party approval, the half this person answers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub half: Option<String>,
}

fn shown(v: &Value) -> String {
    match v {
        Value::Null => "–".into(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// The secret form: the slot's label, hint and state, a password field, and a button.
pub fn secret_form(f: &SecretForm) -> String {
    let id = format!("secret-{}-{}", f.capability.replace('.', "-"), f.slot.name);
    let mut o = format!(
        "<form class=\"block form secret-form\" data-pigeon-form=\"secret\" data-space=\"{}\" data-capability=\"{}\" data-slot=\"{}\" autocomplete=\"off\">\n",
        esc(&f.space),
        esc(&f.capability),
        esc(&f.slot.name)
    );
    o.push_str(&format!(
        "<label for=\"{}\">{}</label>\n",
        esc(&id),
        esc(&f.slot.label)
    ));
    if let Some(state) = &f.state {
        o.push_str(&format!(
            "<span class=\"state state-{}\">{}</span>\n",
            tone(state),
            esc(&state.replace('_', " "))
        ));
    }
    if !f.slot.hint.is_empty() {
        o.push_str(&format!(
            "<p class=\"hint muted\">{}</p>\n",
            esc(&f.slot.hint)
        ));
    }
    o.push_str(&format!(
        "<input id=\"{}\" name=\"value\" type=\"password\" required spellcheck=\"false\">\n",
        esc(&id)
    ));
    o.push_str(
        "<button type=\"submit\" class=\"button button-primary\">Save with passkey</button>\n",
    );
    o.push_str("</form>");
    o
}

/// The approval card: its title and space, the change in words and as a diff, the digest the
/// passkey signs, and approve and refuse.
pub fn approval_card(c: &ApprovalCard) -> String {
    let mut o = format!(
        "<form class=\"block form approval-card{}\" data-pigeon-form=\"approval\" data-approval=\"{}\" data-space=\"{}\" data-digest=\"{}\">\n",
        if c.destructive { " destructive" } else { "" },
        esc(&c.id),
        esc(&c.space),
        esc(&c.digest)
    );
    o.push_str(&format!(
        "<h3>{}</h3>\n<p class=\"muted\">{}{}</p>\n",
        esc(&c.title),
        esc(&c.space),
        c.half
            .as_ref()
            .map(|h| format!(" · {}", esc(h)))
            .unwrap_or_default()
    ));
    if c.destructive {
        o.push_str("<p class=\"state state-warn\">This removes or replaces something.</p>\n");
    }
    if !c.summary.is_empty() {
        o.push_str("<ul class=\"card-summary\">");
        for s in &c.summary {
            o.push_str(&format!("<li>{}</li>", esc(s)));
        }
        o.push_str("</ul>\n");
    }
    if !c.changes.is_empty() {
        o.push_str("<table class=\"card-diff\"><thead><tr><th scope=\"col\">What</th><th scope=\"col\">Before</th><th scope=\"col\">After</th></tr></thead><tbody>\n");
        for ch in &c.changes {
            o.push_str(&format!(
                "<tr><th scope=\"row\"><code>{}</code></th><td>{}</td><td>{}</td></tr>\n",
                esc(&ch.path),
                esc(&shown(&ch.from)),
                esc(&shown(&ch.to))
            ));
        }
        o.push_str("</tbody></table>\n");
    }
    o.push_str(&format!(
        "<p class=\"digest muted\"><code>{}</code></p>\n",
        esc(&c.digest)
    ));
    o.push_str("<p class=\"actions\"><button type=\"submit\" name=\"answer\" value=\"approve\" class=\"button button-primary\">Approve with passkey</button> <button type=\"submit\" name=\"answer\" value=\"refuse\" class=\"button button-ghost\">Refuse</button></p>\n");
    o.push_str("</form>");
    o
}
