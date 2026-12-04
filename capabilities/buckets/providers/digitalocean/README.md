# pigeon-buckets-digitalocean

DigitalOcean Spaces as a source: connections, their read-only check, and the run's source.

Component `buckets.digitalocean`, layer 2 (Provider), using `buckets` and `buckets.s3`. Ported
from the platform's `cloud/digitalocean_spaces.rs`.

- `Source { region, bucket, prefix }`: `validate` (`REGIONS`), `endpoint`, `bind`.
- The connection check, in two calls the host makes: `key_lookup_url` (with the team's token)
  and `check_key` (the key asked about, exactly one grant, `read` on the bucket); `probe` (a
  signed one-key listing of the prefix) and `check_probe` (the listing stayed in scope).
- Tools, with fixtures: `bind`, `probe`, `check`.
