#!/usr/bin/env bash
# Copyright (c) 2026 Martin Schröder <info@swedishembedded.com>
#
# SPDX-License-Identifier: Apache-2.0
#
# Turns the demo pages that `make docs/shots` renders (crates/tui/src/app/demo_shots.rs)
# into lossless WebP pictures: headless Chromium takes each screenshot,
# ImageMagick (`magick`) or `cwebp` encodes it. Needs a Chromium or Chrome
# binary (CHROME=..., or found on PATH or in Playwright's browsers) and the
# DejaVu Sans Mono font, whose glyph widths the page geometry assumes.
#
#   scripts/shots.sh target/shots [name-filter]
set -euo pipefail

dir=${1:-target/shots}
filter=${2:-}
scale=${SCALE:-1}

find_chrome() {
    if [[ -n "${CHROME:-}" ]]; then echo "$CHROME"; return; fi
    for c in chromium chromium-browser google-chrome google-chrome-stable chrome-headless-shell; do
        if command -v "$c" >/dev/null 2>&1; then command -v "$c"; return; fi
    done
    local found
    # Playwright's own browsers, where PLAYWRIGHT_BROWSERS_PATH (or its
    # default cache) puts them.
    for found in "${PLAYWRIGHT_BROWSERS_PATH:-$HOME/.cache/ms-playwright}"/chromium*/chrome-linux*/chrome; do
        if [[ -x "$found" ]]; then echo "$found"; return; fi
    done
    echo "shots.sh: no Chromium found; set CHROME=/path/to/chrome" >&2
    exit 1
}

encode_webp() {
    if command -v magick >/dev/null 2>&1; then
        magick "$1" -define webp:lossless=true -define webp:method=6 "$2"
    elif command -v cwebp >/dev/null 2>&1; then
        cwebp -quiet -lossless -z 9 "$1" -o "$2"
    else
        echo "shots.sh: need ImageMagick (magick) or cwebp to write WebP" >&2
        exit 1
    fi
}

chrome=$(find_chrome)
count=0
for html in "$dir"/*.html; do
    name=$(basename "$html" .html)
    [[ -n "$filter" && "$name" != *"$filter"* ]] && continue
    # Names end in -<cols>x<rows>; a cell is 8.43 x 16 px, plus 12 px of padding.
    size=${name##*-}
    cols=${size%x*}
    rows=${size#*x}
    w=$(( (cols * 843 + 99) / 100 + 24 ))
    h=$(( rows * 16 + 24 ))
    "$chrome" --headless --no-sandbox --disable-gpu --hide-scrollbars \
        --force-device-scale-factor="$scale" --window-size="$w,$h" \
        --screenshot="$dir/$name.png" "file://$(realpath "$html")" >/dev/null 2>&1
    encode_webp "$dir/$name.png" "$dir/$name.webp"
    rm -f "$dir/$name.png"
    count=$((count + 1))
done
echo "$count WebP screenshots in $dir"
