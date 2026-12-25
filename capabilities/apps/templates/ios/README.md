# pigeon-ios

The iOS app template: the SwiftUI shell, its CI, and the files that make it one space's app
([docs/apps.md](../../../../docs/apps.md)).

Component `ios`, layer 3 (Template). A space never forks the shell: it gives data, and
`render` turns that into the few files that differ.

| Folder | Holds |
|---|---|
| `src/` | the pure crate: `render`, `check_icon` |
| `app/` | the app: SwiftUI, no third-party packages, iOS 18 and later, iPhone and iPad |
| `ci/` | `check.sh` (build, test, open), `release.sh` (one release), `pipeline.yml` (Buildkite) |

## The files of one app

`render(&AppBuild)` checks everything and answers files to write over `app/`:

| File | Holds |
|---|---|
| `Pigeon/Pigeon.json` | what the app reads at start: space, name, version, build, source, origin, `sign_in`, `push` |
| `project.yml` | the name, ids, version and entitlements, over the shared `base.yml` |
| `Pigeon/Assets.xcassets/…` | the icon (as the app icon, and as a picture the app draws), the accent |

`project.yml` is written as JSON, which is YAML too, so a name cannot change its structure. A
name with `$` (Xcode expands it), a control character or an invisible one is refused. The
associated domains come only with `sign_in`, `aps-environment` only with `push`, and `push` needs
`sign_in`. Without `sign_in` the app has no origin at all.

`check_icon(&[u8])`: a whole PNG, 1024x1024, no alpha channel or transparent colour, at most
4 MiB.

The files checked in under `app/` are the example's (`tests/common/mod.rs`), so CI builds the
shell with no space. After changing `render` or the example:

```sh
cargo run -p pigeon-ios --example example
```

## The app

- **`sign_in = false`**: the icon, name, version and build. No network call.
- **`sign_in = true`**: OAuth with PKCE in the system's browser sheet, an https callback, tokens
  in the keychain (this device only) and one refresh at a time (`TokenKeeper`). Then the
  manifest's areas and panels, each panel's blocks drawn as SwiftUI (`Blocks.swift`), and
  Approvals, where each approval asks for the passkey over that card's challenge. The app stops
  if the digest to be signed is not the one it showed.
- **`push = true`**: asks once to notify, and registers the device. A tap opens Approvals at the
  card the notification names.

The server's words are drawn as they are: no format, tone rule or field path is in Swift. The one
exception is a moment the contract gives only as a number (a card's times, a timeline's), shown
in the person's locale. A block type the app does not know says "Update the app to see this".

`Pigeon/Generated/` is written by `cargo xtask swift`.

## Working on it

There is no Swift compiler on Linux; the `ios` workflow builds every change on a Mac. On one,
with Xcode 26: `ci/check.sh`, and look at `app/build/screenshots/`. For Xcode itself, install
XcodeGen 2.44, then `cd app && xcodegen generate --no-env && open Pigeon.xcodeproj`.

What the tests hold: every contract fixture decodes (`capabilities/web/console/fixtures/contract/`),
every block draws, PKCE against RFC 7636, one refresh for many calls.

## Releasing

`ci/release.sh` runs as a Buildkite job a space's Worker started, and speaks the job's calls in
docs/apps.md. It builds unsigned before it asks for the signing key, keeps the key in a temporary
keychain, and removes all of it on exit, also when it fails; then it tells the Worker which step
failed. Traps it steps around:

- An export keeps only the entitlements already in the app's signature, and an unsigned archive
  has none: the app is first signed without a key (`codesign --sign -`) with its entitlements,
  and the signed app is checked for them.
- `security` reads the `.p12` of the system's LibreSSL, not a newer OpenSSL's.
- App Store Connect refuses an iPad app without all four orientations, and an icon with an alpha
  channel, opaque or not.
- iOS ends sign-in as "cancelled" when the origin's association file does not name the app, so
  the app always shows the system's code.

App Store Connect may mail a warning (ITMS-90078) about pushes for an app without them, as the
shell has the code for them. It does not stop a release.
