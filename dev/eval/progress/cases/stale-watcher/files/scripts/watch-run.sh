#!/usr/bin/env bash
# Watch a CI run until it ends, reporting to the sidebar. Usage: scripts/watch-run.sh <run id>
id=$1
while :; do
  status=$(./ci run status "$id")
  cc-progress --detail "$(echo "$status" | tail -1 | xargs)"
  echo "$status" | head -1 | grep -qE ': (success|failed)$' && break
  sleep 5
done
echo "$status"
