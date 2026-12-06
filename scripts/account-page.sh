#!/usr/bin/env bash
# Point the account page at an accounts service: scripts/account-page.sh <docs dir> <accounts url>
# Rewrites the page's helmsman-accounts meta tag and the API host in its
# Content-Security-Policy, in <docs dir>/account/index.html, and drops the
# loopback hosts (http://127.0.0.1:* and http://localhost:*) the committed
# page allows for local development. Run it on a
# copy of docs/ that is about to be published (staging); the committed
# page keeps the production address. Safe to run again with the same URL.
# Exits non-zero, and leaves the file as it was, if either replacement
# did not happen.
set -euo pipefail
[ $# -eq 2 ] || { echo "usage: $0 <docs dir> <accounts url>" >&2; exit 2; }
page="${1%/}/account/index.html"
url="${2%/}"
[ -f "$page" ] || { echo "no account page at $page" >&2; exit 1; }
printf '%s' "$url" | grep -Eq '^https://[A-Za-z0-9.-]+(:[0-9]+)?$' ||
    { echo "the accounts url must be https://host (no path): got '$2'" >&2; exit 2; }
tmp=$(mktemp "${TMPDIR:-/tmp}/account-page.XXXXXX")
trap 'rm -f "$tmp"' EXIT
# the old host is whatever the meta tag holds now
old=$(sed -n 's|.*<meta name="helmsman-accounts" content="\([^"]*\)".*|\1|p' "$page")
[ -n "$old" ] || { echo "$page has no helmsman-accounts meta tag" >&2; exit 1; }
grep -qE "connect-src 'self' $(printf '%s' "$old" | sed 's/[.[\*^$/]/\\&/g')[ ;]" "$page" || { echo "$page's connect-src does not name $old" >&2; exit 1; }
sed -e "s|<meta name=\"helmsman-accounts\" content=\"$old\"|<meta name=\"helmsman-accounts\" content=\"$url\"|" \
    -e "s|connect-src 'self' $old\([ ;]\)|connect-src 'self' $url\1|" \
    -e 's| http://127\.0\.0\.1:\*||' -e 's| http://localhost:\*||' "$page" >"$tmp"
grep -qF "<meta name=\"helmsman-accounts\" content=\"$url\"" "$tmp" || { echo "the meta tag was not changed" >&2; exit 1; }
grep -qF "connect-src 'self' $url" "$tmp" || { echo "the connect-src was not changed" >&2; exit 1; }
! grep -qE 'http://(127\.0\.0\.1|localhost):\*' "$tmp" || { echo "the loopback hosts are still in the connect-src" >&2; exit 1; }
cat "$tmp" >"$page"
echo "$page now uses $url"
