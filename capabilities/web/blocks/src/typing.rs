//! The hero's typed words, in CSS alone: each word is a run of one-letter spans whose size
//! follows `--c`, the count of letters typed, and each word has its own keyframes that type it,
//! hold it, delete it, then hand over to the next word, in one shared cycle. A caret follows
//! the last letter. Every word is also stacked, hidden, in one grid cell, so the slot is always
//! as wide as the longest word and nothing after it moves.
//!
//! No script and no inline style: the keyframes and each letter's index are written to the
//! page's own stylesheet ([`css`]), the markup ([`html`]) only names classes. With reduced
//! motion the first word stands still and the caret is gone (`blocks.css`). Screen readers read
//! the first word once.

use pigeon_web::html::esc;

/// Milliseconds to type one letter.
pub const TYPE_MS: u32 = 85;
/// Milliseconds to delete one letter.
pub const DELETE_MS: u32 = 45;
/// Milliseconds a typed word stays.
pub const HOLD_MS: u32 = 2400;

fn pct(ms: u32, total: u32) -> String {
    let p = f64::from(ms) * 100.0 / f64::from(total);
    let s = format!("{p:.4}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    format!("{s}%")
}

fn lens(words: &[String]) -> Vec<u32> {
    words.iter().map(|w| w.chars().count() as u32).collect()
}

/// The slot's class: `ty<id>`, `id` the block's place on its page.
pub fn class(id: usize) -> String {
    format!("ty{id}")
}

/// The slot's markup for `words`, in this order.
pub fn html(words: &[String], id: usize) -> String {
    let mut o = format!("<span class=\"typed {}\">", class(id));
    if let Some(first) = words.first() {
        o.push_str(&format!("<span class=\"sr\">{}</span>", esc(first)));
    }
    o.push_str("<span class=\"stack\" aria-hidden=\"true\">");
    for w in words {
        o.push_str(&format!("<em class=\"z\">{}</em>", esc(w)));
    }
    for (k, w) in words.iter().enumerate() {
        o.push_str(&format!("<em class=\"w w{k}\">"));
        for c in w.chars() {
            o.push_str(&format!("<i>{}</i>", esc(&c.to_string())));
        }
        o.push_str("</em>");
    }
    o.push_str("</span></span>");
    o
}

/// The slot's rules for the page's stylesheet: the cycle, each word's keyframes, and each
/// letter's index (`--j`) up to the longest word.
pub fn css(words: &[String], id: usize) -> String {
    let lens = lens(words);
    let spans: Vec<u32> = lens
        .iter()
        .map(|n| n * TYPE_MS + HOLD_MS + n * DELETE_MS)
        .collect();
    let total: u32 = spans.iter().sum::<u32>().max(1);
    // Start with the first word just typed, as if it had been there all along.
    let delay = lens.first().map_or(0, |n| n * TYPE_MS);
    let c = class(id);
    let mut css = format!(".{c} .w{{animation-duration:{total}ms;animation-delay:-{delay}ms}}\n");
    let longest = lens.iter().copied().max().unwrap_or(0);
    for j in 0..longest {
        css.push_str(&format!(".{c} .w i:nth-child({}){{--j:{j}}}\n", j + 1));
    }
    let mut start = 0u32;
    for (k, n) in lens.iter().copied().enumerate() {
        let typed = start + n * TYPE_MS;
        let held = typed + HOLD_MS;
        let end = held + n * DELETE_MS;
        // `--on` shows the caret for the word's whole turn; `--c` counts its letters.
        let on = start.saturating_add(1).min(end);
        let off = end.saturating_add(1).min(total);
        css.push_str(&format!(
            "@keyframes {c}-{k}{{0%{{--c:0;--on:0}}{s}{{--c:0;--on:0}}{on}{{--c:0;--on:1}}{t}{{--c:{n};--on:1}}{h}{{--c:{n};--on:1}}{e}{{--c:0;--on:1}}{off}{{--c:0;--on:0}}100%{{--c:0;--on:0}}}}\n.{c} .w{k}{{animation-name:{c}-{k}}}\n",
            s = pct(start, total),
            on = pct(on, total),
            t = pct(typed, total),
            h = pct(held, total),
            e = pct(end, total),
            off = pct(off, total),
        ));
        start = end;
    }
    css
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markup_names_classes_and_holds_no_style() {
        let words = vec!["mail".to_owned(), "a<b".to_owned()];
        let h = html(&words, 0);
        assert!(!h.contains("style"));
        assert!(h.contains("<span class=\"sr\">mail</span>"));
        assert!(h.contains("<em class=\"w w1\"><i>a</i><i>&lt;</i><i>b</i></em>"));
        let c = css(&words, 0);
        assert!(c.contains(".ty0 .w i:nth-child(4){--j:3}"));
        assert!(!c.contains("nth-child(5)"));
        assert!(c.contains("@keyframes ty0-1{"));
        // 4 and 3 letters: (4+3)*(85+45) + 2*2400.
        assert!(c.contains("animation-duration:5710ms;animation-delay:-340ms"));
    }
}
