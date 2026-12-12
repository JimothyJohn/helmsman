#!/usr/bin/env bash
# Build the public ST playground (the canvas in playground mode) for the
# browser: crates/helmsman-canvas/playground.html -> OUT_DIR/index.html plus
# its .js loader and .wasm (wasm-opt -Oz through trunk).
#
# Usage: scripts/build-playground.sh [OUT_DIR] [PUBLIC_URL]
#   default OUT_DIR    docs/playground   (GitHub Pages serves master's docs/)
#   default PUBLIC_URL /playground/ (the site is at the root of helmsman.advin.io)
#   HELMSMAN_FREE_CHAT_URL=https://...  the free chat's address (the relay's
#     demo function, its DemoUrl output, no trailing slash): the Agent tab
#     sends there. Defaults to the relay's demo function that
#     scripts/canvas-serve.sh uses; set it empty for a page with no free
#     chat, whose Agent tab then says it is not available (no page asks for
#     a key). The script says which it built.
#   HELMSMAN_DESIGN_URL=https://...  the design entry's address (the relay's
#     DemoDesignUrl, no trailing slash): the Agent tab then offers "Design a
#     machine" while that entry says it is open. Unset: no design entry.
#   HELMSMAN_ACCOUNTS_URL=https://...  the accounts service's address (the
#     relay's accounts function, no trailing slash): the header offers Sign
#     in, the free chat then needs someone signed in, and programs, settings
#     and habits follow the person. Unset: no accounts, the page as before.
# Needs: trunk (`cargo install trunk --locked`); adds the wasm32 target.
# The built files are committed: Pages builds nothing, it serves docs/ as is,
# and nothing goes live until dev is merged to master.
set -euo pipefail
cd "$(dirname "$0")/.."
out="${1:-docs/playground}"
public_url="${2:-/playground/}"
command -v trunk >/dev/null || { echo "needs trunk: cargo install trunk --locked" >&2; exit 1; }
# The free chat's address goes into the page's code and into its
# Content-Security-Policy, so it must be an origin and nothing more.
free="${HELMSMAN_FREE_CHAT_URL-https://iup63z6bv5rz2fwtwexyw3pvoi0spenq.lambda-url.us-east-1.on.aws}"
free="${free%/}"
if [ -n "$free" ]; then
    if ! printf '%s' "$free" | grep -Eq '^https?://[A-Za-z0-9.-]+(:[0-9]+)?$'; then
        echo "HELMSMAN_FREE_CHAT_URL must be https://host (no path): got '$free'" >&2
        exit 1
    fi
    export HELMSMAN_FREE_CHAT_URL="$free"
fi
# The design entry is a second relay function with its own address: the
# same rules, and it opens the page's connect-src a second time.
design="${HELMSMAN_DESIGN_URL:-}"
design="${design%/}"
if [ -n "$design" ]; then
    if ! printf '%s' "$design" | grep -Eq '^https?://[A-Za-z0-9.-]+(:[0-9]+)?$'; then
        echo "HELMSMAN_DESIGN_URL must be https://host (no path): got '$design'" >&2
        exit 1
    fi
    export HELMSMAN_DESIGN_URL="$design"
fi
# The accounts service: the same rules again, a third connect-src origin.
accounts="${HELMSMAN_ACCOUNTS_URL:-}"
accounts="${accounts%/}"
if [ -n "$accounts" ]; then
    if ! printf '%s' "$accounts" | grep -Eq '^https?://[A-Za-z0-9.-]+(:[0-9]+)?$'; then
        echo "HELMSMAN_ACCOUNTS_URL must be https://host (no path): got '$accounts'" >&2
        exit 1
    fi
    export HELMSMAN_ACCOUNTS_URL="$accounts"
fi
rustup target add wasm32-unknown-unknown >/dev/null
# Smaller wasm for a public page (6.2 MB -> 4.7 MB on 2026-10-31), for this
# build only: the workspace's release profile (the box) is untouched.
export CARGO_PROFILE_RELEASE_LTO="${CARGO_PROFILE_RELEASE_LTO:-true}"
export CARGO_PROFILE_RELEASE_CODEGEN_UNITS="${CARGO_PROFILE_RELEASE_CODEGEN_UNITS:-1}"
export CARGO_PROFILE_RELEASE_OPT_LEVEL="${CARGO_PROFILE_RELEASE_OPT_LEVEL:-s}"
dist="$PWD/target/playground-dist"
rm -rf "$dist"
(cd crates/helmsman-canvas && trunk build --release --public-url "$public_url" --dist "$dist" playground.html)
# trunk names the page after its source; the site wants index.html.
if [ -f "$dist/playground.html" ]; then
    mv "$dist/playground.html" "$dist/index.html"
fi
test -f "$dist/index.html" || { echo "trunk produced no page in $dist" >&2; exit 1; }
ls "$dist"/*.wasm >/dev/null 2>&1 || { echo "trunk produced no .wasm in $dist" >&2; exit 1; }
./scripts/patch-wasm-size.sh "$dist"
# The page may connect to itself and to the free chat's origin (and the
# design entry's). It holds no key, so it gets no way to the model API.
key_csp="connect-src 'self';"
grep -qF "$key_csp" "$dist/index.html" \
    || { echo "the page's connect-src is not the one this script knows; update both" >&2; exit 1; }
connect="'self'"
[ -z "$free" ] || connect="$connect $free"
[ -z "$design" ] || connect="$connect $design"
[ -z "$accounts" ] || connect="$connect $accounts"
if [ "connect-src $connect;" != "$key_csp" ]; then
    sed -i.bak "s|$key_csp|connect-src $connect;|" "$dist/index.html"
    rm -f "$dist/index.html.bak"
    grep -qF "connect-src $connect;" "$dist/index.html" \
        || { echo "could not set the page's connect-src to $connect" >&2; exit 1; }
fi
for url in "$free" "$design" "$accounts"; do
    case "$url" in
        "" | https://*) ;;
        *) echo "warning: $url is not https; a page served over https cannot call it" >&2 ;;
    esac
done
if [ -n "$free" ]; then
    echo "Agent tab: the free chat at $free (the page may connect only there and to itself)"
else
    echo "Agent tab: no free chat (HELMSMAN_FREE_CHAT_URL is empty), so no agent unless a local proxy answers"
fi
if [ -n "$design" ]; then
    echo "Design entry: at $design (the page may also connect there)"
else
    echo "Design entry: none (HELMSMAN_DESIGN_URL is not set)"
fi
if [ -n "$accounts" ]; then
    echo "Accounts: at $accounts (the page may also connect there; the free chat needs someone signed in)"
else
    echo "Accounts: none (HELMSMAN_ACCOUNTS_URL is not set)"
fi
rm -rf "$out"
mkdir -p "$out"
cp -R "$dist"/. "$out"/
echo "playground built into $out (public URL $public_url):"
ls -l "$out"
du -sh "$out"
