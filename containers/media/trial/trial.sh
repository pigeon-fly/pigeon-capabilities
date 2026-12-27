#!/usr/bin/env bash
# The media container's trial (README.md): up, results, down. Needs Docker and Node.
set -euo pipefail
cd "$(dirname "$0")"

NAME=pigeon-container-trial
wrangler() { npx --yes wrangler@4.177.0 "$@"; }
call() { curl -fsS -m 30 -X "$1" -H "x-trial-key: $KEY" "$URL$2"; }
load() {
  [ -f .trial ] || { echo "No trial here: run ./trial.sh up first." >&2; exit 1; }
  # Two lines: the Worker's address, the trial's own key.
  URL=$(sed -n 1p .trial)
  KEY=$(sed -n 2p .trial)
}

case "${1:-}" in
  up)
    [ ! -f .trial ] || { echo "A trial is up already: ./trial.sh results, or down." >&2; exit 1; }
    docker info >/dev/null 2>&1 || { echo "Docker is not running." >&2; exit 1; }
    KEY=$(openssl rand -hex 16)
    wrangler r2 bucket create "$NAME" || echo "(going on: the bucket may be there from an earlier try)"
    wrangler deploy --var "TRIAL_KEY:$KEY" | tee .deploy.log
    URL=$(grep -Eo 'https://[^ ]+\.workers\.dev' .deploy.log | head -1)
    rm -f .deploy.log
    [ -n "$URL" ] || { echo "Deployed, but no workers.dev address was printed." >&2; exit 1; }
    (umask 077; printf '%s\n%s\n' "$URL" "$KEY" > .trial)
    # A new address takes a little while to answer.
    for _ in $(seq 30); do
      if call POST "/run?gb=${2:-6}" 2>/dev/null; then
        echo
        echo "Started. Look at it in about 15 minutes: ./trial.sh results"
        exit 0
      fi
      sleep 4
    done
    echo "The Worker did not answer yet. Try again: ./trial.sh start" >&2
    exit 1
    ;;
  start) load; call POST "/run?gb=${2:-6}"; echo ;;
  results) load; call GET /results; echo ;;
  down)
    load
    call POST /clean && echo
    # Deletes the Worker, its Durable Object and its container application; it asks first.
    wrangler delete --name "$NAME"
    wrangler r2 bucket delete "$NAME"
    rm -f .trial
    echo "Left, if anything, for you to check and delete:"
    wrangler containers list
    wrangler containers images list
    ;;
  *) echo "usage: ./trial.sh up [GB, 6 by default] | start | results | down" >&2; exit 2 ;;
esac
