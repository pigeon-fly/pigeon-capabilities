#!/usr/bin/env bash
# Captures the smart HTTP (protocol v1) exchanges `protocol`'s tests read, from local git's
# `git http-backend`: run from this folder; it writes the *.bin files beside it.
#
# Two bare repositories: `canonical` (main: A, B) and `work`, its fork, holding `feature`
# (C, a child of B) and `diverged` (D, a child of A). Every commit is Person B's, at fixed
# times, so the ids are the same on every run.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
export GIT_AUTHOR_NAME="Person B" GIT_AUTHOR_EMAIL="user@example.test"
export GIT_COMMITTER_NAME="Person B" GIT_COMMITTER_EMAIL="user@example.test"
export GIT_CONFIG_NOSYSTEM=1 HOME="$tmp"
git config --global init.defaultBranch main

at() { export GIT_AUTHOR_DATE="$1 +0000" GIT_COMMITTER_DATE="$1 +0000"; }
commit() { echo "$2" >"$1"; git add "$1"; git commit -q -m "$3"; git rev-parse HEAD; }

cd "$tmp"
git init -q src && cd src
at "2026-12-01T10:00:00"; A=$(commit a.txt one "A")
at "2026-12-01T11:00:00"; B=$(commit a.txt two "B")
git checkout -q -b feature
at "2026-12-01T12:00:00"; C=$(commit b.txt three "C")
git checkout -q -b diverged "$A"
at "2026-12-01T13:00:00"; D=$(commit c.txt four "D")
cd "$tmp"
git clone -q --bare --branch main --single-branch src canonical.git
git clone -q --bare src work.git
git -C canonical.git config http.receivepack true
git -C canonical.git config receive.denyCurrentBranch ignore
echo "A=$A B=$B C=$C D=$D" >"$here/ids.txt"

# One CGI request to `git http-backend`: method, repository, path, query, body file.
cgi() {
  local method=$1 repo=$2 path=$3 query=$4 body=${5:-/dev/null} type=${6:-}
  GIT_PROJECT_ROOT="$tmp" GIT_HTTP_EXPORT_ALL=1 REMOTE_USER=pigeon REMOTE_ADDR=127.0.0.1 \
    REQUEST_METHOD="$method" PATH_INFO="/$repo$path" QUERY_STRING="$query" \
    CONTENT_TYPE="$type" CONTENT_LENGTH=$(wc -c <"$body") \
    git http-backend <"$body" | sed -e '1,/^\r$/d'
}
# Its body alone (the CGI headers dropped), as bytes.
body() { cgi "$@" >"$tmp/out"; cat "$tmp/out"; }
# One pkt-line; `\0` in its text is a NUL.
pkt() {
  python3 -c 'import sys; s = sys.argv[1].encode().replace(b"\\0", b"\0")
sys.stdout.buffer.write(b"%04x" % (len(s) + 4) + s)' "$1"
}

body GET work.git /info/refs service=git-upload-pack >"$here/work-info-refs.bin"
body GET canonical.git /info/refs service=git-receive-pack >"$here/canonical-info-refs.bin"

# The upload-pack requests `protocol::upload_request` makes: feature's and diverged's tips,
# with main's tip as had.
for name in feature:$C diverged:$D; do
  tip=${name#*:}
  { pkt "want $tip side-band-64k ofs-delta no-progress agent=pigeon"$'\n'; printf 0000
    pkt "have $B"$'\n'; pkt "done"$'\n'; } >"$here/upload-${name%%:*}-request.bin"
  body POST work.git /git-upload-pack "" "$here/upload-${name%%:*}-request.bin" \
    application/x-git-upload-pack-request >"$here/upload-${name%%:*}-response.bin"
done

# The pack of the feature's answer, its side band taken apart (channel 1), for the push.
python3 - "$here/upload-feature-response.bin" "$tmp/feature.pack" <<'PY'
import sys
data = open(sys.argv[1], "rb").read()
i, out = 0, bytearray()
while i < len(data):
    n = int(data[i:i + 4], 16)
    if n == 0:
        i += 4
        continue
    line = data[i + 4:i + n]
    i += n
    if line[:1] == b"\x01":
        out += line[1:]
open(sys.argv[2], "wb").write(out)
PY

# The receive-pack requests `protocol::receive_request` makes: main moved from a stale old
# value (A) first, refused; then from B, taken.
push() {
  { pkt "$1 $C refs/heads/main\0report-status side-band-64k quiet agent=pigeon"$'\n'
    printf 0000; cat "$tmp/feature.pack"; } >"$here/$2-request.bin"
  body POST canonical.git /git-receive-pack "" "$here/$2-request.bin" \
    application/x-git-receive-pack-request >"$here/$2-response.bin"
}
push "$A" receive-stale
push "$B" receive-ok
test "$(git -C canonical.git rev-parse main)" = "$C"
