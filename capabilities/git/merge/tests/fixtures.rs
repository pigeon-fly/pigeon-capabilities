use pigeon_git_merge::{Conflict, Merge, merge, try_merge};

#[test]
fn tools() {
    pigeon_kit_testing::check_tools!(Merge, "fixtures/tools");
}

#[test]
fn a_missing_final_newline_is_kept() {
    assert_eq!(merge("a\nb", "A\nb", "a\nb").as_deref(), Some("A\nb"));
    assert_eq!(
        merge("a\nb\nc", "a\nb\nc", "a\nb\nC").as_deref(),
        Some("a\nb\nC")
    );
}

#[test]
fn conflicts_carry_their_line() {
    let c = try_merge("a\nb\nc\n", "a\nX\nc\n", "a\nY\nc\n").unwrap_err();
    assert_eq!(c, Conflict::Overlap { line: 2 });
    let p = c.problem();
    assert_eq!(p.code.as_str(), "git.merge.overlap");
    assert_eq!(p.data["line"], 2);
}
