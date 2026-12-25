# pigeon-apps-apple

App Store Connect: its token, requests and answers, the certificate request, export options and
the association file.

Component `apps.apple`, layer 2 (Provider), depending on `apps`. The design is `docs/apps.md`.
Pure: the host sends each `Ask` to `api::HOST` with the token, and signs with the RSA key.

- **Token** (`token::token`): ES256 with the team's `.p8` key, audience `appstoreconnect-v1`,
  10 minutes (App Store Connect takes at most 20).
- **Requests** (`api`, `upload`): `bundleIds`, `bundleIdCapabilities`, `certificates`
  (`DISTRIBUTION`, from a request), `profiles` (`IOS_APP_STORE`), `apps`, `builds`,
  `buildUploads` and `buildUploadFiles`. `api::answer` reads a status and body: a refusal keeps
  App Store Connect's own words (cut), and says when it is worth asking again. Nothing here
  revokes, deletes or changes what is there.
- **The certificate request** (`csr`): PKCS#10 for an RSA key. The host signs `csr::info`
  (RSASSA-PKCS1-v1_5, SHA-256); `csr::request` puts the signature on.
- **Keys** (`der`): PEM and just enough DER for a `.p8`'s scalar and an RSA key's public half.
  An error never shows any of the input.
- **Parts** (`upload::parts`): refused unless they are https `PUT`s or `POST`s covering the
  archive exactly once. They carry their own permission: the team's token is not sent with them.
- **Export options** (`export_options`): what `xcodebuild -exportArchive` takes.
- **The association file** (`association`): `webcredentials` for the app's passkeys, `applinks`
  for `/_pigeon/oauth/callback` alone.

Tools (read): `association`, `export_options`.

## Limits

- The app's record in App Store Connect cannot be made through its API: a person makes it once.
- A bundle id's filter matches prefixes, so answers are compared whole.
- The highest build number is read from the 200 newest builds.

## Unconfirmed

Not called live from here: the request and answer shapes are from App Store Connect's
documentation and an earlier implementation. In particular `GET /v1/apps/{id}/buildUploads`
(to find an upload whose answer was lost) and reading a reserved file's `uploadOperations`
again have not been seen answering.
