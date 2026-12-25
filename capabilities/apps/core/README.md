# pigeon-apps

A space's own app: what `.pigeon/app.toml` says, its icon, a release and its states, build
numbers.

Component `apps`, layer 1 (Core). The design is `docs/apps.md`.

- **App** (`App::parse`): `.pigeon/app.toml`: `name` (at most 30 characters, App Store
  Connect's limit), `version` (one to three numbers), `icon` (a `.png` in the repository) and
  `accent` (`#rrggbb`, else `#3366ff`). A key it does not know is refused.
- **Icon** (`icon::check`): a PNG of 1024 by 1024 pixels with no alpha channel and no
  transparent colour. App Store Connect refuses the whole upload otherwise.
- **Release** (`Release`): the record a host keeps, with no secret in it. States `queued`,
  `building`, `signing`, `uploading`, `processing`, `ready`, or `failed` from any open one
  (`State::may`). The job's steps are `start` (binds the release to its job; asked again until
  the identity is out), `hand_identity` (once, to that job) and `take_ipa` (once; the same bytes
  again change nothing; at most 32 MiB). A host keeps the changed record, on condition that
  nothing else changed it, before it answers. Standing still for 2 hours is `stale`, which the
  host fails.
- **Build numbers** (`next_build_number`): one more than the highest of App Store Connect's and
  the space's own.

Tools (read): `check`, `next_build_number`.
