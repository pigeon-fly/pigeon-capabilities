# pigeon-git-history

A repository's whole history rewritten to take strings out of it, as a plan the owner approves.

Component `git.history`, layer 2 (Part): the `Store` that reads a whole pack on demand with a
bounded cache, `Rules`, `rewrite`, `PackWriter`, and `parse_map`, `refusal`, `plan` (a
`git.history.rewrite` subject naming commits, counts and digests, never a string of the map),
`main_against`, `apply_steps`, `stale_deletes`, `updated`.

Tools: `plan` (read); `rewrite` (write, effects `Overwrite` and `Delete`: destructive, so only
the person approves it). Applying (pushes, the backup) is the host's.
