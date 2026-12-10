# pigeon-git-merge

Three-way merges of text that never guess, and a branch as one patch.

Component `git.merge`, layer 2 (Part).

- `merge3`: diff3-style line merge (Myers diff, git's slide-down compaction) with two joins (the
  longer of nested insertions; with `union_insertions`, two balanced insertions) and its duplicate
  guard. Conflicts are typed and become `git.merge.*` problems.
- `patch`: changed files as one unified patch for `git apply --3way`; secrets, private keys,
  binaries, submodules, symlinks and large files are named in `skipped`, never dropped silently.

Tools: `merge3`, `patch`, `branch_ref` (reads).
