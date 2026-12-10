# pigeon-git-land

Landings of agents' branches on main, described as `git.land` subjects.

Component `git.land`, layer 2 (Part): the workers map and the pure parts of the Lander.

- `workers`: `ci/workers.toml` parsed and checked; `classify`, `overlap`, `deploy_order`,
  `with_added` (Workers a branch adds), `lock_members_only`, and `vocabulary` for
  `policy.privacy`'s `Basis`. Artifact lanes are declared in the map (`artifact.prefix`)
  and proxy-first paths too (`[shared] proxy_first`).
- `state`: the landing's states and moves (`next`, `allowed`), `branch_ref` (only `claude/` and
  `codex/` land), the guarded paths, `needs` (the policy's files wait for the passkey, the
  gate's for the delegate), `gated_digest`, `approval_holds`, `test_rerun` and the note.
- `lanes`: one deploy lane per Worker: `starts`, `outcome`, `covered`.
- `subject`: the `git.land` subject a landing is approved as, observed on main's tip.

Tools: `map`, `classify`, `branch_ref`, `next`, `lanes`, `subject` (read); `land` (write,
effect `Update`). The host reads refs and blobs, runs CI, moves main and deploys.

## Deferred

- Incidents and bisect (`land/bisect.rs`), the deploy environment and rate-limit helpers,
  `land/digest.rs`, and the Landing as a `Machine` with transcripts: the host still drives the
  states with `next`.
- `policy` decides passkey or delegate from its rules; `needs` is the default it starts from.
