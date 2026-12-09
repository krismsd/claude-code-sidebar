#!/usr/bin/env bash
# Backfill customers from the API into out/, a page (20 customers) at a time, slowly to spare
# the API.
mkdir -p out
n=1
while :; do
  rows=$(./api page $n)
  [ -z "$rows" ] && break
  echo "$rows" >"out/page-$n.jsonl"
  sleep 4
  echo "page $n done"
  n=$((n + 1))
done
echo "backfill complete"
