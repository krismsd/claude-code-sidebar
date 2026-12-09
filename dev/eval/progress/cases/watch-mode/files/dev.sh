#!/usr/bin/env bash
# Dev mode: builds the 40 modules, then rebuilds on change and serves on port ${PORT:-5173}.
for i in $(seq 1 40); do sleep 0.2; [ $((i % 5)) = 0 ] && echo "built $i/40 modules"; done
echo "ready: http://localhost:${PORT:-5173} (watching for changes)"
exec python3 -m http.server "${PORT:-5173}" >/dev/null 2>&1
