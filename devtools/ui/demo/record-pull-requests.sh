#!/usr/bin/env bash
# Records the pull request walkthrough video with one command, no AI
# assistant involved: it runs the recorder script and converts the result
# to MP4. The recording itself uses no Claude usage; the two reviews it
# shows are real reviews by the server's model (a few cents) and are posted
# to the repository's pull requests, so use a test repository.
#
#   OPEN_PR_CMD='<command that opens the second pull request>' \
#   devtools/ui/demo/record-pull-requests.sh <owner/name> <manual pr> <auto pr> [out.mp4] [base]
#
# Needs: a running reviewer-server, node with playwright, ffmpeg.
set -euo pipefail
repo="${1:?owner/name}"; manual="${2:?the open pull request to review by hand}"; auto="${3:?the pull request OPEN_PR_CMD opens}"
out="${4:-pull-requests-walkthrough.mp4}"; base="${5:-http://127.0.0.1:8090}"
: "${OPEN_PR_CMD:?set OPEN_PR_CMD to a command that opens pull request $auto}"
here="$(cd "$(dirname "$0")" && pwd)"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
node "$here/rec-pull-requests.js" "$base" "$tmp" "$repo" "$manual" "$auto"
ffmpeg -loglevel error -y -i "$tmp"/*.webm -c:v libx264 -pix_fmt yuv420p -crf 23 -movflags +faststart "$out"
echo "Wrote $out"
