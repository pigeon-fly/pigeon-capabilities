# pigeon-apps-publish

Releases a space's own iOS app: its signing identity and each release, as approved writes.

Component `apps.publish`, layer 4 (Job), depending on `apps` and `apps.apple`. The design is
`docs/apps.md`. No I/O: the host keeps the records, asks `next` what to do, does it, and keeps
the record again.

Writes, both a person's (no field is a delegate's to approve):

- **`identity`** (create, update; `IdentitySpec`): the signing identity of the app the options
  name. The Worker's own RSA key (`APPLE_DIST_KEY`, a Worker secret it makes itself), a
  distribution certificate for it, an App Store profile. Approved again, it keeps the key and the
  certificate while they hold, turns on what the app needs now (`ASSOCIATED_DOMAINS` with
  `sign_in`, `PUSH_NOTIFICATIONS` with `push`) and makes a new profile: turning one on at Apple
  ends the profile there was. A new key is made only when the Worker has none, or its
  certificate has less than a day to go.
- **`start`** (create, spend, expose; `StartSpec`): one release: the version, the icon's SHA-256,
  and the commit of this repository that is built and signed, by its full id.

`IdentityRun::next`: `MakeKey`, `Wait` (setting a secret restarts the Worker: nothing is asked of
Apple before it has the key), `Ask`, `Fail`, `Over`. `start::next`: `Number`, `Build`,
`FindBuild`, `WatchBuild`, `Upload`, `Reserve`, `Send`, `WatchProcessing`, `Fail`, `Over`. An ask
that must not happen twice (the build) is marked in the record first, and after a lost answer is
looked up, never asked again. One release at a time; one not moved for 2 hours fails.
`Identity::usable` says whether a release of the app as it is now can be signed.

## Selecting it

```toml
[capabilities."apps.publish"]
pin = "^0.1"
placement = "inline"

[capabilities."apps.publish".options]
bundle_id = "test.example.app"
team_id = "0000000000"
asc_issuer_id = "00000000-0000-0000-0000-000000000000"
asc_key_id = "0000000000"
asc_key = "${APPLE_ASC_KEY}"            # the Worker secret holding the .p8
builder = "buildkite"                   # the default, and the only one
buildkite_org = "example"
buildkite_pipeline = "ios-release"
buildkite_token = "${BUILDKITE_TOKEN}"  # read_builds and write_builds
sign_in = false
push = false                            # true: needs sign_in, apns_key and apns_key_id
```

The secrets are named, never filled from the host's variables (`spaces.host::APPS_SECRETS`).

Tools: `app` (read: the app a record selects), `identity` and `start` (write). The console's
panel (`console.toml`, area `apps`) shows `app`; the releases are the host's to show.

## Limits

- The app's record in App Store Connect is a person's to make, once: its API has no call for it.
- The name and icon a release shows are the app's bundle's; the store's page is not touched.
