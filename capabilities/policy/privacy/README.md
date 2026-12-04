# pigeon-policy-privacy

The public mirror's boundary: a scan for space-identifying text, and the owner's private lists.

Component `policy.privacy`, layer 2 (Part). Ported from the platform's `pigeon_core::privacy`
and the pure parts of its `privacy` and `privacy_lists` capabilities.

- `scan`: `Rules` (the deny-list, derived at runtime from `Sources`, less the platform's
  `Vocabulary` and the owner's exempt list, plus their extra terms), the generic patterns
  (32-hex ids, emails, personal paths, session ids), and scans of a line, a text, a unified diff,
  a file change, a commit message (authorship exempt) and a pack's new commits. Findings name
  `file:line (kind)`, never the text.
- `sources`: a record's, people's and the host's ids sorted into fixed, named and word terms.
- `lists`: a change to the exempt or extra-terms list as a `Subject` on the list's digest; the
  term is the write's one sensitive field; `apply` checks it again when it runs.

Tools: `scan`, `add_check`, `propose`, `status` (reads); writes `exempt_set`, `terms_set`
(effect `Update`, sensitive `term`, nothing delegable: the floor keeps policy changes with the
person). Findings become `policy.privacy.finding` problems.

The deny-list is never written down. Fixtures use placeholder terms (`tenant-a`, `home-a`); the
generic patterns are tested with inputs built at run time, so no line here holds one.
