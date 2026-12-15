#!/usr/bin/env bash
# The staging site: origin/staging's docs/ at https://staging.helmsman.advin.io,
# behind one shared password, with a playground that talks to the staging
# relay (the relay repository's `make deploy-staging`), never production's.
#
#   scripts/staging-site.sh deploy    create or update the stack
#                                     (infra/staging-site.yaml) and, the first
#                                     time, the password in Secrets Manager
#   scripts/staging-site.sh publish [REF]
#                                     build REF's playground (default
#                                     origin/staging) against the staging
#                                     relay and put REF's docs/ on the site
#   scripts/staging-site.sh check     401 without the password, 200 with it,
#                                     and the staging relay answers the site
#   scripts/staging-site.sh password  print the user name and the password
#                                     (to a terminal only)
#
# The password is generated here, kept in Secrets Manager and read at run
# time; the stack holds only a SHA-256 of the header a signed-in browser
# sends. A new password: delete the secret, then deploy.
#
# Environment: STAGING_SITE_DOMAIN (staging.helmsman.advin.io),
# STAGING_SITE_STACK (helmsman-staging-site), STAGING_RELAY_STACK
# (agent-relay-staging), HELMSMAN_FREE_CHAT_URL (default: the staging relay
# stack's DemoUrl), HELMSMAN_ACCOUNTS_URL (default: that stack's AccountsUrl;
# none, and the site is published without accounts). Needs the aws CLI
# signed in; publish also needs trunk.
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
MAIN=$(dirname "$(git -C "$ROOT" rev-parse --path-format=absolute --git-common-dir)")
export AWS_DEFAULT_REGION=us-east-1 # CloudFront reads its certificate there
DOMAIN=${STAGING_SITE_DOMAIN:-staging.helmsman.advin.io}
STACK=${STAGING_SITE_STACK:-helmsman-staging-site}
RELAY_STACK=${STAGING_RELAY_STACK:-agent-relay-staging}
SECRET=helmsman/staging-site-password
USER_NAME=helmsman
OUT=$ROOT/target/staging-site

die() { echo "staging-site.sh: $*" >&2; exit 1; }
# out STACK KEY -> that stack's output, or nothing
out() {
  local v; v=$(aws cloudformation describe-stacks --stack-name "$1" \
    --query "Stacks[0].Outputs[?OutputKey=='$2'].OutputValue | [0]" --output text 2>/dev/null) || return 0
  [ "$v" = None ] || printf '%s' "$v"
}
password() { aws secretsmanager get-secret-value --secret-id "$SECRET" --query SecretString --output text; }
# The header a browser sends once the prompt is answered.
auth_header() { printf 'Basic %s' "$(printf '%s:%s' "$USER_NAME" "$(password)" | base64 | tr -d '\n')"; }

deploy() {
  if ! aws secretsmanager describe-secret --secret-id "$SECRET" >/dev/null 2>&1; then
    aws secretsmanager create-secret --name "$SECRET" \
      --description "The shared password of the Helmsman staging site ($DOMAIN)" \
      --secret-string "$(aws secretsmanager get-random-password --password-length 24 \
        --exclude-punctuation --query RandomPassword --output text)" >/dev/null
    echo "password: generated and stored as $SECRET (scripts/staging-site.sh password shows it)"
  fi
  local zone apex=$DOMAIN hash
  # The zone is the longest parent of DOMAIN that Route 53 hosts.
  while [ -z "${zone:-}" ]; do
    case "$apex" in *.*.*) apex=${apex#*.} ;; *) break ;; esac
    zone=$(aws route53 list-hosted-zones-by-name --dns-name "$apex." --max-items 1 \
      --query "HostedZones[?Name=='$apex.'].Id | [0]" --output text)
    [ "$zone" != None ] || zone=
  done
  [ -n "${zone:-}" ] || die "no Route 53 zone holds $DOMAIN; nothing deployed"
  hash=$(printf '%s' "$(auth_header)" | shasum -a 256 | cut -d' ' -f1)
  # A first create that failed leaves an empty stack that takes no update.
  if [ "$(aws cloudformation describe-stacks --stack-name "$STACK" \
    --query 'Stacks[0].StackStatus' --output text 2>/dev/null)" = ROLLBACK_COMPLETE ]; then
    echo "removing the empty stack a failed first deploy left"
    aws cloudformation delete-stack --stack-name "$STACK" &&
      aws cloudformation wait stack-delete-complete --stack-name "$STACK" ||
      die "the failed stack $STACK could not be removed; nothing deployed"
  fi
  echo "deploying $STACK for $DOMAIN (zone ${zone##*/}); a first run waits for the certificate and CloudFront, about 10 min"
  aws cloudformation deploy --stack-name "$STACK" --template-file "$ROOT/infra/staging-site.yaml" \
    --no-fail-on-empty-changeset --tags project=helmsman environment=staging \
    --parameter-overrides "DomainName=$DOMAIN" "HostedZoneId=${zone##*/}" "AuthHash=$hash" ||
    die "the stack did not deploy; aws cloudformation describe-stack-events --stack-name $STACK names the resource. Nothing was published."
  echo "deployed: $(out "$STACK" SiteUrl)"
}

publish() {
  local ref=${1:-origin/staging} bucket dist free accounts sha wt
  bucket=$(out "$STACK" Bucket); dist=$(out "$STACK" DistributionId)
  [ -n "$bucket" ] && [ -n "$dist" ] || die "stack $STACK is not deployed (scripts/staging-site.sh deploy); nothing published"
  free=${HELMSMAN_FREE_CHAT_URL-$(out "$RELAY_STACK" DemoUrl)}
  [ -n "$free" ] || die "no staging relay address (stack $RELAY_STACK has no DemoUrl; in the relay repository: make deploy-staging); nothing published"
  accounts=${HELMSMAN_ACCOUNTS_URL-$(out "$RELAY_STACK" AccountsUrl)}
  command -v trunk >/dev/null || die "the playground build needs trunk (cargo install trunk --locked); nothing published"
  case "$ref" in origin/*) git -C "$MAIN" fetch -q origin "${ref#origin/}" || die "fetching $ref failed; nothing published" ;; esac
  sha=$(git -C "$MAIN" rev-parse --short=12 "$ref^{commit}") || die "no commit $ref; nothing published"
  wt=$MAIN/.claude/worktrees/staging-publish
  [ ! -e "$wt" ] || git -C "$MAIN" worktree remove --force "$wt"
  git -C "$MAIN" worktree add -q --detach "$wt" "$sha" || die "a worktree at $sha failed; nothing published"
  mkdir -p "$OUT"; rm -rf "$OUT/site"
  echo "building the playground at $sha against ${free%/}${accounts:+, accounts ${accounts%/}} ($OUT/build.log)"
  # One cargo target for every publish, kept here, so the second build is
  # short. Only this wasm build uses it; no test binary ever comes from it.
  (cd "$wt" && CARGO_TARGET_DIR=$OUT/cargo HELMSMAN_FREE_CHAT_URL=$free HELMSMAN_DESIGN_URL='' \
    HELMSMAN_ACCOUNTS_URL=$accounts scripts/build-playground.sh "$OUT/playground" /playground/) >"$OUT/build.log" 2>&1 ||
    { tail -20 "$OUT/build.log" >&2; git -C "$MAIN" worktree remove --force "$wt"; die "the playground build failed ($OUT/build.log); the site is unchanged"; }
  cp -R "$wt/docs" "$OUT/site"
  rm -rf "$OUT/site/playground" "$OUT/site/CNAME"
  mv "$OUT/playground" "$OUT/site/playground"
  printf '%s\n' "$sha" >"$OUT/site/staging-commit.txt"
  # The committed account page names the production service; the staging
  # copy is pointed at the staging one (a commit from before the page has
  # neither file, and is published as it is).
  if [ -n "$accounts" ] && [ -f "$OUT/site/account/index.html" ] && [ -x "$wt/scripts/account-page.sh" ]; then
    "$wt/scripts/account-page.sh" "$OUT/site" "${accounts%/}" ||
      { git -C "$MAIN" worktree remove --force "$wt"; die "the account page could not be pointed at ${accounts%/}; the site is unchanged"; }
  fi
  git -C "$MAIN" worktree remove --force "$wt"
  # CloudFront stops compressing a file past 10,000,000 bytes, and the
  # wasm is the page's first download: refuse a build that has outgrown it.
  local w
  for w in "$OUT"/site/playground/*.wasm; do
    [ -e "$w" ] || die "no wasm in $OUT/site/playground: the playground build made none; the site is unchanged"
    [ "$(wc -c <"$w")" -le 9500000 ] ||
      die "$(basename "$w") is $(wc -c <"$w") bytes, over the 9,500,000 limit (CloudFront compresses nothing past 10,000,000); the site is unchanged"
  done
  # Pages revalidate (no-cache); trunk's hashed files never change under
  # their name, so the second step lets them be kept for a year.
  aws s3 sync "$OUT/site" "s3://$bucket" --delete --cache-control no-cache --only-show-errors || die "the upload stopped part way; the site may hold a mix of old and new files. Run publish again."
  # The browser compiles the wasm as it downloads only with this type.
  aws s3 cp "$OUT/site" "s3://$bucket" --recursive --exclude '*' --include '*.wasm' \
    --content-type application/wasm --cache-control 'public, max-age=31536000, immutable' --only-show-errors || die "setting the wasm's type failed; run publish again"
  aws s3 cp "$OUT/site/playground" "s3://$bucket/playground" --recursive --exclude '*' \
    --include '*-????????????????.js' --include '*-helmsman-canvas-initializer.js' \
    --cache-control 'public, max-age=31536000, immutable' --only-show-errors || die "setting the scripts' cache lifetime failed; run publish again"
  aws cloudfront create-invalidation --distribution-id "$dist" --paths '/*' \
    --query Invalidation.Id --output text >/dev/null || die "the files are uploaded but the old ones are still cached; run publish again"
  echo "published $ref ($sha) to https://$DOMAIN; the new pages show within a minute or two"
}

check() {
  local code free accounts bad=0
  code=$(curl -s -o /dev/null -m 20 -w '%{http_code}' "https://$DOMAIN/") || true
  [ "$code" = 401 ] && echo "ok    no password: 401" || { echo "FAIL  no password: $code (expected 401)"; bad=1; }
  for path in / /playground/; do
    code=$(curl -s -o /dev/null -m 20 -w '%{http_code}' -H "Authorization: $(auth_header)" "https://$DOMAIN$path") || true
    [ "$code" = 200 ] && echo "ok    with the password, $path: 200" || { echo "FAIL  with the password, $path: $code (expected 200)"; bad=1; }
  done
  echo "      serving commit $(curl -s -m 20 -H "Authorization: $(auth_header)" "https://$DOMAIN/staging-commit.txt" | head -c 40)"
  free=$(out "$RELAY_STACK" DemoUrl)
  if [ -z "$free" ]; then
    echo "FAIL  the staging relay ($RELAY_STACK) is not deployed"; bad=1
  else
    code=$(curl -s -o /dev/null -m 20 -w '%{http_code}' -H "Origin: https://$DOMAIN" "${free%/}/demo/v1/status") || true
    [ "$code" = 200 ] && echo "ok    the staging relay answers the site: 200" || { echo "FAIL  the staging relay answers the site with $code (expected 200)"; bad=1; }
    if curl -s -m 20 -H "Authorization: $(auth_header)" "https://$DOMAIN/playground/index.html" | grep -qF "${free%/}"; then
      echo "ok    the playground is built for the staging relay"
    else
      echo "FAIL  the playground on the site is not built for ${free%/} (publish again)"; bad=1
    fi
  fi
  accounts=${HELMSMAN_ACCOUNTS_URL-$(out "$RELAY_STACK" AccountsUrl)}
  if [ -z "$accounts" ]; then
    echo "      no accounts service on $RELAY_STACK (no AccountsUrl): not checked"
  else
    # Signed out, the service says so: 401 from the service itself, with
    # the site's origin allowed.
    code=$(curl -s -o /dev/null -m 20 -w '%{http_code}' -H "Origin: https://$DOMAIN" "${accounts%/}/accounts/v1/me") || true
    [ "$code" = 401 ] && echo "ok    the accounts service answers the site signed out: 401" || { echo "FAIL  the accounts service answers $code to a signed-out /accounts/v1/me (expected 401)"; bad=1; }
    code=$(curl -s -o /dev/null -m 20 -w '%{http_code}' -H "Authorization: $(auth_header)" "https://$DOMAIN/account/") || true
    if [ "$code" != 200 ]; then
      echo "FAIL  with the password, /account/: $code (expected 200)"; bad=1
    elif curl -s -m 20 -H "Authorization: $(auth_header)" "https://$DOMAIN/account/" | grep -qF "content=\"${accounts%/}\""; then
      echo "ok    the account page uses the staging accounts service"
    else
      echo "FAIL  the account page on the site does not use ${accounts%/} (publish again)"; bad=1
    fi
    if curl -s -m 20 -H "Authorization: $(auth_header)" "https://$DOMAIN/playground/index.html" | grep -qF "${accounts%/}"; then
      echo "ok    the playground is built for the staging accounts service"
    else
      echo "FAIL  the playground on the site is not built for ${accounts%/} (publish again)"; bad=1
    fi
  fi
  return $bad
}

case "${1:-}" in
  deploy) deploy ;;
  publish) publish "${2:-}" ;;
  check) check ;;
  password)
    [ -t 1 ] || die "the password goes to a terminal only"
    echo "https://$DOMAIN  user: $USER_NAME  password: $(password)" ;;
  *) sed -n '2,25p' "$0" | sed 's/^# \{0,1\}//'; exit 2 ;;
esac
