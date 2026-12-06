//! The platform's own look, for the pages it draws itself rather than from a site's files: the
//! console (`web.console`'s host page) and the gate (`web.routes::gate`). The tokens are those
//! of `web`'s theme ([`crate::config::TOKENS`]' names), with one pink accent, light and dark by
//! the browser's preference; the type is Inter where the system has it, a monospace face for
//! ids, digests and commands, and nothing is fetched (both pages' content policies are
//! `default-src 'none'`).
//!
//! [`look_css!`] is the rules as a literal, so a page's own style sheet can be one `concat!`
//! constant; [`LOOK_CSS`] is the same text.

/// The look's custom properties and base rules, as a string literal for `concat!`.
#[macro_export]
macro_rules! look_css {
    () => {
        ":root{color-scheme:light dark;--font:Inter,system-ui,-apple-system,\"Segoe UI\",Roboto,sans-serif;--font-mono:\"JetBrains Mono\",ui-monospace,SFMono-Regular,Menlo,Consolas,monospace;--radius:6px;--radius-sm:3px;\
--accent:#B03A6A;--accent-ink:#FFFFFF;--accent-line:#E9B7CC;--accent-soft:#FBEAF1;--bg:#FFFFFF;--card:#FFFFFF;--raised:#FAF9FB;--sunk:#F6F5F7;--hover:#F3F1F5;\
--fg:#1D1B21;--fg-2:#47434F;--muted:#6E6A76;--line:#E4E2E8;--line-strong:#CFCCD6;--dot:#D5D1DB;--green:#2F7A4F;--orange:#A9521D}\n\
@media (prefers-color-scheme:dark){:root{--accent:#E07FA8;--accent-ink:#1A0F14;--accent-line:#6A3550;--accent-soft:#2B1821;--bg:#141418;--card:#18181D;--raised:#1D1D23;--sunk:#101013;--hover:#212128;\
--fg:#ECEAE6;--fg-2:#C3C0C8;--muted:#98949F;--line:#2A2A31;--line-strong:#3B3B44;--dot:#34333D;--green:#6CCB93;--orange:#E28B4E}}\n\
*,*::before,*::after{box-sizing:border-box}\n\
html{background:var(--bg);color:var(--fg);font:400 13px/1.5 var(--font)}\n\
body{margin:0}\n\
a{color:var(--accent)}\n\
code,kbd,output{font-family:var(--font-mono)}\n\
button,input{font:inherit;color:inherit}\n\
:focus-visible{outline:2px solid var(--accent);outline-offset:2px}\n\
.sr{position:absolute;width:1px;height:1px;overflow:hidden;clip:rect(0 0 0 0);white-space:nowrap}\n\
.dots{background-color:var(--bg);background-image:radial-gradient(circle,var(--dot) 1.6px,transparent 2.2px);background-size:16px 16px}\n\
.label{margin:0;font-size:11px;font-weight:500;letter-spacing:.06em;text-transform:uppercase;color:var(--muted)}\n\
.btn{display:inline-flex;align-items:center;justify-content:center;gap:8px;min-height:32px;padding:0 12px;border-radius:var(--radius);border:1px solid var(--line-strong);background:var(--card);color:var(--fg);font-size:12px;font-weight:500;line-height:1;cursor:pointer;text-decoration:none}\n\
.btn:hover{border-color:var(--accent);background:var(--hover)}\n\
.btn-primary{border-color:var(--accent);background:var(--accent);color:var(--accent-ink)}\n\
.btn-primary:hover{background:var(--accent);filter:brightness(1.06)}\n\
.btn-big{min-height:44px;padding:0 16px;font-size:13px}\n\
.chip{display:inline-flex;align-items:center;gap:6px;height:20px;padding:0 8px;border-radius:999px;border:1px solid var(--line);font-size:10.5px;font-weight:500;color:var(--fg-2);background:var(--card);white-space:nowrap}\n\
.chip::before{content:\"\";width:6px;height:6px;border-radius:50%;background:var(--muted)}\n\
.chip.ok::before{background:var(--green)}.chip.accent::before{background:var(--accent)}\n\
.chip.warn{border-color:var(--orange);color:var(--orange)}.chip.warn::before{background:var(--orange)}\n\
.tag{font:400 11px/1 var(--font-mono);color:var(--muted);border:1px solid var(--line);border-radius:var(--radius-sm);padding:3px 5px;background:var(--raised);white-space:nowrap}\n\
.frame{border:1px dashed var(--line-strong);border-radius:var(--radius);background:repeating-linear-gradient(135deg,transparent 0 7px,var(--line) 7px 8px),var(--raised);padding:8px}\n\
.card{background:var(--card);border:1px solid var(--line);border-radius:var(--radius);padding:16px}\n"
    };
}

/// The look's rules: [`look_css!`]'s text.
pub const LOOK_CSS: &str = look_css!();

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_look_names_only_theme_tokens_and_fetches_nothing() {
        for t in [
            "bg", "card", "raised", "sunk", "hover", "line", "fg", "muted", "accent",
        ] {
            assert!(crate::config::TOKENS.contains(&t), "{t}");
            assert!(LOOK_CSS.contains(&format!("--{t}:")), "{t}");
        }
        assert!(LOOK_CSS.contains("prefers-color-scheme:dark"));
        assert!(!LOOK_CSS.contains("url(") && !LOOK_CSS.contains("@import"));
    }
}
