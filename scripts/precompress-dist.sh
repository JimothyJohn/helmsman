#!/usr/bin/env bash
# Writes .gz (gzip -9) and, when the brotli CLI exists, .br (quality 11)
# siblings of the .wasm and .js files (the box sends a page's HTML itself) in a trunk dist dir, for the
# box to send to a browser whose Accept-Encoding allows them (api/ui.rs).
# A sibling that would not be smaller than the file is not kept.
#
# Usage: scripts/precompress-dist.sh DIST_DIR   (after patch-wasm-size.sh:
# the siblings must be of the final files)
set -euo pipefail
dist="${1:?usage: precompress-dist.sh DIST_DIR}"
have_br=0
command -v brotli >/dev/null && have_br=1
[ "$have_br" = 1 ] || echo "no brotli CLI: writing .gz only" >&2
find "$dist" -maxdepth 1 -type f \( -name '*.wasm' -o -name '*.js' \) | while read -r f; do
    rm -f "$f.gz" "$f.br"
    size=$(wc -c <"$f")
    gzip -9 -n -c "$f" >"$f.gz"
    [ "$(wc -c <"$f.gz")" -lt "$size" ] || rm -f "$f.gz"
    if [ "$have_br" = 1 ]; then
        brotli -q 11 -c "$f" >"$f.br"
        [ "$(wc -c <"$f.br")" -lt "$size" ] || rm -f "$f.br"
    fi
done
ls -l "$dist" | grep -E '\.(gz|br)$' || true
