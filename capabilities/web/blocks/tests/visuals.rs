//! Every picture renders, with no script and no `style` attribute.

use pigeon_web_blocks::{Block, Context, check, render};

const PAGE: &str = r#"
[[block]]
type = "steps"
style = "connected"
[[block.steps]]
wide = true
title = "Set up"
visual = { kind = "setup", apps = ["App A"], more = "+ any", ask = "Set it up", checks = [{ title = "Signed in", text = "Passkey" }], note = "A note" }
[[block.steps]]
title = "Add"
visual = { kind = "files", files = [{ type = "PDF", name = "a.pdf" }], caption = "Drop here" }
[[block.steps]]
title = "Ask"
visual = { kind = "chat", ask = "What changed?", answer = "One thing", rows = [{ date = "1 Jan", text = "A <transfer>", amount = "$1", flags = ["New"] }], more = "+1", checked_label = "Checked", checked = ["a.pdf"], next = ["More"] }
[[block.steps]]
title = "Report"
visual = { kind = "report", title = "Report", tag = "PDF", rows = [{ date = "1 Jan", text = "A row", ref = "1" }], sources = [{ ref = "1", text = "a.pdf" }] }

[[block]]
type = "tiles"
[[block.tiles]]
title = "Merge"
visual = { kind = "merge", label = "Merging", sources = ["a", "b", "c", "d"], caption = "one" }
[[block.tiles]]
title = "Search"
visual = { kind = "search", query = "x", matches = "1", types = [{ label = "PDF", count = "1" }] }
[[block.tiles]]
title = "Anomaly"
visual = { kind = "anomaly", label = "Bars", values = [1, 1, 9, 1], note = "9× usual" }
[[block.tiles]]
title = "Layering"
visual = { kind = "layering", label = "Lanes", lanes = ["A", "B", "C"], from = "9", to = "8", skimmed = "1" }
[[block.tiles]]
title = "Log"
visual = { kind = "log", entries = [{ time = "09:12", text = "Done", status = "Completed", done = true }] }
[[block.tiles]]
title = "Vault"
visual = { kind = "vault", title = "Space", chips = ["Only you"], mark = "/mark.webp" }
[[block.tiles]]
title = "Excuses"
visual = { kind = "excuses", label = "Excuses", cap = 10, cap_label = "ten", access = "then", before = [1, 2], after = [2, 3, 4], excuses = [{ month = 2, amount = 5, text = "one", note = "a note" }, { month = 3, amount = 1, text = "two" }] }
"#;

#[derive(serde::Deserialize)]
struct Page {
    block: Vec<Block>,
}

#[test]
fn every_kind_renders_without_style_or_script() {
    let page: Page = toml::from_str(PAGE).expect("blocks");
    let mut html = String::new();
    for b in &page.block {
        let problems = check(b);
        assert!(problems.is_empty(), "{problems}");
        html.push_str(&render(b, &Context::default()).expect("renders"));
    }
    for class in [
        "s0card", "drop", "mchat", "mrep", "s-a", "find", "bar hot", "mny", "log", "vault", "x2",
    ] {
        assert!(html.contains(&format!("class=\"{class}\"")), "no {class}");
    }
    assert_eq!(html.matches("<div class=\"fv\">").count(), 11);
    assert!(html.contains("A &lt;transfer&gt;"));
    for needle in ["style=", "<script", "<style", "javascript:"] {
        assert!(!html.contains(needle), "{needle}");
    }
}
