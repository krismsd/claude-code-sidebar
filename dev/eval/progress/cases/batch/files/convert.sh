#!/usr/bin/env bash
# Convert one CSV order file to JSON in out/ (slow on purpose: about a second each).
set -eu
mkdir -p out
sleep 1
f=$1
python3 -c 'import csv,json,sys; print(json.dumps(list(csv.DictReader(open(sys.argv[1])))))' "$f" >"out/$(basename "${f%.csv}").json"
echo "converted $f"
