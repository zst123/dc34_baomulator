#!/usr/bin/env bash
# Serve the Baomulator web build locally.
cd "$(dirname "$0")/web"
PORT="${1:-8000}"
echo "Serving Baomulator at http://localhost:${PORT}"
python3 -m http.server "${PORT}"
