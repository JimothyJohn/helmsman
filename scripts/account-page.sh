#!/usr/bin/env bash
# Point the account page at an accounts service: scripts/account-page.sh <docs dir> <accounts url>
# Rewrites the page's helmsman-accounts meta tag and the API host in its
# Content-Security-Policy, in <docs dir>/account/index.html, drops the
# loopback hosts (http://127.0.0.1:* and http://localhost:*) from it, and
# switches accounts on in <docs dir>/site.js (the line
# `window.HELMSMAN_ACCOUNTS = false;` becomes `= true;`; that line is the one
# switch, it makes the menus show Account and the page talk to the service).
# Run it on a copy of docs/ that is about to be published (staging); the
# committed site keeps accounts off until that line is changed in a commit.
# It also removes the page's `<meta name="robots" content="noindex">` line,
# which keeps the committed page (accounts off) out of search. Safe to run
# again with the same URL. Exits non-zero, and leaves both files
# as they were, if any replacement did not happen.
#
# The committed page keeps the loopback hosts in its CSP on purpose: local
# development reaches a service on this machine through them. They are
# harmless there, since they only let the page call the visitor's own
# computer, and the page only does so when it is itself served from
# localhost with a matching ?accounts= address. A deployed copy has them
# stripped here, so nothing but its own service is allowed.
set -euo pipefail
[ $# -eq 2 ] || { echo "usage: $0 <docs dir> <accounts url>" >&2; exit 2; }
page="${1%/}/account/index.html"
url="${2%/}"
[ -f "$page" ] || { echo "no account page at $page" >&2; exit 1; }
[[ $url =~ ^https://[A-Za-z0-9]([A-Za-z0-9.-]*[A-Za-z0-9])?(:[0-9]+)?$ ]] ||
    { echo "the accounts url must be https://host (no path): got '$2'" >&2; exit 2; }
tmp=$(mktemp "${TMPDIR:-/tmp}/account-page.XXXXXX")
trap 'rm -f "$tmp"' EXIT
# the old host is whatever the meta tag holds now
old=$(sed -n 's|.*<meta name="helmsman-accounts" content="\([^"]*\)".*|\1|p' "$page")
[ -n "$old" ] || { echo "$page has no helmsman-accounts meta tag" >&2; exit 1; }
grep -qE "connect-src 'self' $(printf '%s' "$old" | sed 's/[.[\*^$/]/\\&/g')[ ;]" "$page" || { echo "$page's connect-src does not name $old" >&2; exit 1; }
sed -e "s|<meta name=\"helmsman-accounts\" content=\"$old\"|<meta name=\"helmsman-accounts\" content=\"$url\"|" \
    -e "s|connect-src 'self' $old\([ ;]\)|connect-src 'self' $url\1|" \
    -e 's| http://127\.0\.0\.1:\*||' -e 's| http://localhost:\*||' \
    -e '/^<meta name="robots" content="noindex">$/d' "$page" >"$tmp"
grep -qF "<meta name=\"helmsman-accounts\" content=\"$url\"" "$tmp" || { echo "the meta tag was not changed" >&2; exit 1; }
grep -qF "connect-src 'self' $url" "$tmp" || { echo "the connect-src was not changed" >&2; exit 1; }
! grep -q 'name="robots"' "$tmp" || { echo "the noindex line is still in the page" >&2; exit 1; }
! grep -qE 'http://(127\.0\.0\.1|localhost):\*' "$tmp" || { echo "the loopback hosts are still in the connect-src" >&2; exit 1; }
js="${1%/}/site.js"
[ -f "$js" ] || { echo "no site.js at $js" >&2; exit 1; }
tmpjs=$(mktemp "${TMPDIR:-/tmp}/account-page.XXXXXX")
trap 'rm -f "$tmp" "$tmpjs"' EXIT
sed -e 's|^window\.HELMSMAN_ACCOUNTS = false;|window.HELMSMAN_ACCOUNTS = true;|' "$js" >"$tmpjs"
grep -qx 'window\.HELMSMAN_ACCOUNTS = true;' "$tmpjs" || { echo "accounts were not switched on in $js" >&2; exit 1; }
cat "$tmp" >"$page"
cat "$tmpjs" >"$js"
echo "$page now uses $url"
