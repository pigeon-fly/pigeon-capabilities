#!/usr/bin/env bash
# Builds the media image and pushes it to your Cloudflare account's own registry, then prints the
# digest for the space's settings. Needs Docker, Node and your wrangler login. It changes nothing
# else: the Worker starts the image only once a proposal that names its digest is approved.
#
# With more than one Cloudflare account, set CLOUDFLARE_ACCOUNT_ID to the space's.
set -euo pipefail
cd "$(dirname "$0")"

docker info >/dev/null 2>&1 || { echo "Docker is not running." >&2; exit 1; }

# The name pigeon looks for (`spaces.host`'s MEDIA_REPOSITORY).
IMAGE="pigeon-media:$(date -u +%Y%m%d-%H%M%S)"

# One plain image, without a provenance index around it: its digest is what is pinned and started.
docker build --platform linux/amd64 --provenance=false --sbom=false -t "$IMAGE" .

LOG=$(mktemp)
trap 'rm -f "$LOG"' EXIT
npx --yes wrangler@4.177.0 containers push "$IMAGE" | tee "$LOG"
PUSHED=$(grep -Eo "registry\.cloudflare\.com/[0-9a-f]{32}/$IMAGE" "$LOG" | tail -1 || true)
[ -n "$PUSHED" ] || { echo "wrangler did not say where it pushed the image." >&2; exit 1; }

DIGEST=$(docker image inspect --format '{{join .RepoDigests "\n"}}' "$PUSHED" \
  | grep -F "${PUSHED%:*}@" | grep -Eo 'sha256:[0-9a-f]{64}' | head -1 || true)
[ -n "$DIGEST" ] || { echo "Pushed, but Docker names no digest for $PUSHED." >&2; exit 1; }

cat <<MSG

Pushed. Check that the account above is the space's, then give the settings
(.pigeon/host.toml) this image:

[media]
image = "$DIGEST"
MSG
