# pigeon-git-rebase

A branch's changed paths laid onto a main that moved, one whole path at a time.

Component `git.rebase`, layer 2 (Part). Ported from the platform's `pigeon_core::rebase`:
`changes` (paths that differ between two commits), `apply` (a tree with changes applied,
reusing untouched subtrees), `tree`, `merge_base`, `parents`, and `commit` (the rebased commit
keeps the original author line and message byte for byte).

Tools: `merge_base`, `changes` (reads). Problems: `git.rebase.invalid`, `git.rebase.missing`.
