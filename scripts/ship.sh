#!/usr/bin/env bash
# The release train's two hops (Nick, 2026-11-25): dev -> staging -> the
# default branch, in all four repositories (docs/PARITY.md).
#
#   make staging  (scripts/ship.sh --staging)  the four dev tips, checked,
#                 go to each repository's staging branch. Production is
#                 untouched; the staging site and its relay, where they
#                 are set up, then serve the staging branches
#                 (scripts/staging-site.sh).
#   make ship     (scripts/ship.sh)  the four staging tips, checked, go to
#                 the default branches (production); the relay is deployed
#                 and live is shown to do what staging does, feature by
#                 feature. Nick runs it; nothing else promotes into a
#                 default branch.
#
# "The candidate" below is the tip being promoted: dev's for make staging,
# staging's for make ship. make ship never takes anything from dev: what
# has not been through make staging is named and left where it is.
#
#   scripts/ship.sh             check the candidate, ask, promote, deploy,
#                               wait for live, check live, report
#   scripts/ship.sh --staging   check dev's tips and promote them to
#                               staging (no question, no deploy, no live
#                               half; --dry-run checks only)
#   scripts/ship.sh --dry-run   the candidate half only: nothing promoted
#   scripts/ship.sh --yes       no question before promoting
#   scripts/ship.sh --live-only the live half only (after a ship whose
#                               live check you want again)
#   scripts/ship.sh --report    the report again from target/ship/ (runs
#                               nothing, opens no pull request)
#
# Ship refuses to start unless the scripts and the checker it runs from this
# checkout are origin/dev's (SHIP_LOCAL_SCRIPTS=1 runs local copies).
#
# Steps:
#   0. playground (make staging): when the canvas has changed since dev's
#      committed page was built, the page is rebuilt at the dev tip
#      (scripts/build-playground.sh, with the relay stack's DemoUrl and
#      DemoDesignUrl, or HELMSMAN_FREE_CHAT_URL / HELMSMAN_DESIGN_URL when
#      set) and merged into dev by a pull request before anything is
#      checked. Without this the site kept a page six days old through a
#      ship (2026-11-21). --dry-run only says the page is stale. make ship
#      builds nothing: a stale page on staging refuses it (make staging).
#   1. candidate: scripts/compat.sh --candidate (the four tips against
#      each other's contracts, and their CI), then `helmsman-compat parity`
#      on the box compat built there, and scripts/parity-tabs.py on the
#      candidate's committed playground (what master will serve), with the
#      tabs only a box's page has (Help) on that box serving its own canvas.
#   2. promote: each repository whose candidate commit (compat.sh's
#      target/compat/train.txt) is ahead of the branch it goes to gets a
#      ship/<stamp> branch at that commit and a pull request from it into
#      staging (make staging) or the default branch (make ship), merged (a
#      merge commit). What lands after the candidate was checked is neither
#      promoted nor in the way. make staging then deploys the staging
#      relay (agent-relay's `make deploy-staging` at its staging branch)
#      and publishes the staging site, and ends there. For make ship,
#      agent-relay is then deployed from a
#      throwaway worktree at main (`make deploy`, which keeps the stack's
#      settings), so the relay that is live is the one that was checked.
#   3. live: scripts/live-state.sh --at each candidate commit until every
#      row but the try box says live (the site's Pages build takes minutes), then parity on a box
#      built at the new master held to the candidate's docs/FEATURES.md, and the
#      tabs on the public site (the box-only ones on that box).
#   4. report: target/ship/report.md, every feature with its candidate and
#      live outcome. A feature that passed on the candidate and fails live
#      is a regression: the report names it and a draft pull request
#      reverting helmsman's promotion is opened on master for Nick to
#      merge or close. Nothing is ever force-pushed or reset.
#
# Needs: what scripts/compat.sh needs (cargo, git, gh signed in, the
# sibling checkouts), Playwright's Chromium for python3, trunk and the aws
# CLI for a playground rebuild, and for the relay
# deploy what ../agent-relay/scripts/deploy.sh needs (AWS credentials,
# SAM, cargo-lambda). Run it from a real terminal: a box that reads the
# LAN is not involved, but the relay deploy and gh may ask for things.
# Exit: 0 shipped and live matches (make staging: promoted), 1 a check failed or live regressed,
# 2 something could not run, 3 Nick said no.
set -uo pipefail
cd "$(dirname "$0")/.."
ROOT=$(pwd)
MAIN=$(cd "$(git rev-parse --git-common-dir)/.." && pwd)
REPOS=${COMPAT_REPOS:-$(dirname "$MAIN")}
OUT=$ROOT/target/ship
SITE=${HELMSMAN_SITE:-https://helmsman.advin.io}
DRY=0 YES=0 LIVE_ONLY=0 REPORT_ONLY=0 STAGING=0
for a in "$@"; do
  case "$a" in
    --dry-run) DRY=1 ;;
    --yes) YES=1 ;;
    --staging) STAGING=1 ;;
    --live-only) LIVE_ONLY=1 ;;
    --report) REPORT_ONLY=1 ;;
    -h|--help) sed -n '2,58p' "$0"; exit 0 ;;
    *) echo "ship.sh: unknown argument $a (--help)" >&2; exit 2 ;;
  esac
done
# FROM: the branch whose tips are the candidate. make staging has no live
# half, so the flags that only run or reprint it are refused.
if [ "$STAGING" = 1 ]; then
  FROM=dev
  [ "$LIVE_ONLY" = 0 ] && [ "$REPORT_ONLY" = 0 ] || { echo "ship.sh: --staging has no live half (--live-only and --report belong to make ship)" >&2; exit 2; }
else
  FROM=staging
fi
mkdir -p "$OUT"
say() { printf '\n== %s\n' "$*"; }
die() { echo "ship.sh: $*" >&2; exit 2; }

# Ship runs these from this checkout, so they must be dev's. On 2026-11-21
# two runs used an old ship.sh: the checkout was behind dev, then on master.
# Refused rather than pulled: the checkout may hold someone else's work.
# SHIP_LOCAL_SCRIPTS=1 runs local copies (for changing ship itself).
SHIP_FILES="Makefile scripts/ship.sh scripts/compat.sh scripts/live-state.sh scripts/parity-tabs.py scripts/build-playground.sh scripts/staging-site.sh infra/staging-site.yaml crates/helmsman-compat"
if [ "$REPORT_ONLY" = 0 ] && [ "${SHIP_LOCAL_SCRIPTS:-0}" != 1 ]; then
  git -C "$ROOT" fetch -q origin dev || die "fetching helmsman's dev failed"
  # shellcheck disable=SC2086 # SHIP_FILES is a list of paths
  stale=$(git -C "$ROOT" diff --name-only origin/dev -- $SHIP_FILES)
  if [ -n "$stale" ]; then
    echo "ship.sh: this checkout's ship differs from origin/dev ($(git -C "$ROOT" rev-parse --abbrev-ref HEAD) at $(git -C "$ROOT" rev-parse --short=12 HEAD)):" >&2
    printf '  %s\n' $stale >&2
    echo "ship.sh: nothing done. Update it and run again:  git -C $ROOT checkout dev && git -C $ROOT pull --ff-only && make -C $ROOT $([ "$STAGING" = 1 ] && echo staging || echo ship)" >&2
    exit 2
  fi
fi

default_of() {
  case "$1" in
    helmsman|helmsman-hardware) echo master ;;
    *) echo main ;;
  esac
}
src_of() { [ "$1" = helmsman ] && echo "$MAIN" || echo "$REPOS/$1"; }
slug() { git -C "$(src_of "$1")" remote get-url origin | sed -E 's#(git@github.com:|https://github.com/)##; s#\.git$##'; }
# base_of REPO -> the branch this run promotes into
base_of() { [ "$STAGING" = 1 ] && echo staging || default_of "$1"; }
REPOS_ALL="helmsman agent-relay helmsman-devices helmsman-hardware"
TRAIN=$ROOT/target/compat/train.txt
# candidate REPO -> the commit compat.sh checked for it (empty without a run)
candidate() { awk -v r="$1" '$1 == r { print $2 }' "$TRAIN" 2>/dev/null; }

# page_stale REF -> 0 when the canvas changed after the commit that last
# wrote REF's docs/playground (the question scripts/live-state.sh asks).
page_stale() {
  local page; page=$(git -C "$MAIN" log -1 --format=%H "$1" -- docs/playground)
  [ -n "$page" ] && ! git -C "$MAIN" diff --quiet "$page" "$1" -- \
    crates/helmsman-canvas crates/helmsman-iec crates/helmsman-diagram crates/helmsman-sim
}
# stack_out KEY -> the relay stack's output KEY, or nothing
stack_out() {
  local v; v=$(aws cloudformation describe-stacks --stack-name agent-relay \
    --query "Stacks[0].Outputs[?OutputKey=='$1'].OutputValue | [0]" --output text 2>/dev/null)
  [ "$v" = None ] || printf '%s' "$v"
}
# wait_merged URL MINUTES -> 0 once the pull request merged; 1 closed or timed out
wait_merged() {
  local st
  for _ in $(seq 1 $(($2 * 4))); do
    st=$(gh pr view "$1" --json state --jq .state 2>/dev/null)
    [ "$st" = MERGED ] && return 0
    [ "$st" = CLOSED ] && return 1
    sleep 15
  done
  return 1
}

if [ "$REPORT_ONLY" = 1 ]; then
  H_DEV=$(git -C "$MAIN" rev-parse origin/staging); H_LIVE=$(git -C "$MAIN" rev-parse origin/master)
  DEV_DIR=$ROOT/target/compat/src/helmsman@${H_DEV:0:12}
  FEATURES=$DEV_DIR/docs/FEATURES.md
  [ -f "$FEATURES" ] || die "--report needs a run's checkout of staging at $DEV_DIR"
else
# ---- 1. candidate ----------------------------------------------------------

python3 -I -c 'import playwright' 2>/dev/null || die "needs Playwright for python3 (pip install playwright; python3 -m playwright install chromium)"
gh auth status >/dev/null 2>&1 || die "gh is not signed in"

# ---- 0. the playground -----------------------------------------------------

if [ "$LIVE_ONLY" = 0 ] && [ "$STAGING" = 0 ]; then
  git -C "$MAIN" fetch -q origin staging dev || die "fetching helmsman failed"
  if page_stale origin/staging; then
    [ "$DRY" = 1 ] || die "staging's playground page is older than its canvas; make staging rebuilds it and promotes it"
    say "playground: staging's page is older than its canvas; make staging rebuilds it"
  fi
elif [ "$LIVE_ONLY" = 0 ]; then
  git -C "$MAIN" fetch -q origin dev || die "fetching helmsman failed"
  if ! page_stale origin/dev; then
    :
  elif [ "$DRY" = 1 ]; then
    say "playground: dev's page is older than its canvas; a real run rebuilds it first"
  else
    say "playground: dev's page is older than its canvas; rebuilding it at the dev tip"
    command -v trunk >/dev/null || die "the playground rebuild needs trunk (cargo install trunk --locked)"
    free=${HELMSMAN_FREE_CHAT_URL-$(stack_out DemoUrl)}
    design=${HELMSMAN_DESIGN_URL-$(stack_out DemoDesignUrl)}
    # None until the production relay serves accounts: the page is then
    # built without them, as before.
    accounts=${HELMSMAN_ACCOUNTS_URL-$(stack_out AccountsUrl)}
    [ -n "$free" ] || die "no free chat address (the relay stack's DemoUrl, or HELMSMAN_FREE_CHAT_URL): the page would ask visitors for a key"
    br=site/playground-$(date -u +%Y%m%d%H%M); wt=$MAIN/.claude/worktrees/$(echo "$br" | tr '/' '-')
    git -C "$MAIN" worktree add -q -b "$br" "$wt" origin/dev || die "a worktree for $br failed"
    echo "  build at $(git -C "$wt" rev-parse --short=12 HEAD) (free chat ${free%/}${design:+, design ${design%/}}${accounts:+, accounts ${accounts%/}}; $OUT/playground.log)"
    (cd "$wt" && HELMSMAN_FREE_CHAT_URL=$free HELMSMAN_DESIGN_URL=$design HELMSMAN_ACCOUNTS_URL=$accounts scripts/build-playground.sh) >"$OUT/playground.log" 2>&1 ||
      { tail -20 "$OUT/playground.log" >&2; die "the playground build failed ($OUT/playground.log); worktree left at $wt"; }
    git -C "$wt" add docs/playground
    if git -C "$wt" diff --cached --quiet; then
      echo "  the build came out the same as dev's page"
    else
      git -C "$wt" commit -q -m "site: rebuild the playground at the dev tip (make staging)" &&
        # The page carries a 7 MB wasm; the default HTTP buffer drops it ("unexpected disconnect").
        git -C "$wt" -c http.postBuffer=524288000 push -q -u origin "$br" || die "pushing $br failed; worktree left at $wt"
      url=$(gh pr create --repo "$(slug helmsman)" --base dev --head "$br" \
        --title "site: rebuild the playground at the dev tip" \
        --body "make staging: the canvas changed after dev's committed page was built, so master would serve an old page. Built by scripts/build-playground.sh; auto-merge takes it in once CI is green." 2>&1 | tail -1)
      case "$url" in https://*) echo "  $url" ;; *) die "opening the playground pull request failed: $url" ;; esac
      wait_merged "$url" 40 || die "$url did not merge in 40 min; nothing promoted"
    fi
    git -C "$MAIN" worktree remove "$wt" && git -C "$MAIN" branch -q -D "$br"
    git -C "$MAIN" fetch -q origin dev
    page_stale origin/dev && die "dev's page is stale again: the canvas changed while the rebuild merged; run make staging again"
  fi
fi

if [ "$LIVE_ONLY" = 0 ]; then
  say "candidate: contracts and CI at the $FROM tips (scripts/compat.sh --candidate)"
  scripts/compat.sh --candidate --helmsman "origin/$FROM" --relay "origin/$FROM" \
    --devices "origin/$FROM" --hardware "origin/$FROM"
  st=$?
  [ "$st" = 0 ] || { echo "ship.sh: the candidate's contracts or CI are not green (target/compat/report.md); nothing promoted" >&2; exit "$st"; }
fi

# The checkouts and the box compat made at the candidate: the commits it
# checked, which a --live-only run takes from the last ship's train.
# (H_DEV and DEV_DIR keep their names from when the candidate was always dev.)
H_DEV=$(candidate helmsman)
[ -n "$H_DEV" ] || { [ "$LIVE_ONLY" = 1 ] && H_DEV=$(git -C "$MAIN" rev-parse "origin/$FROM"); }
[ -n "$H_DEV" ] || die "compat.sh left no train ($TRAIN)"
DEV_DIR=$ROOT/target/compat/src/helmsman@${H_DEV:0:12}
[ -d "$DEV_DIR" ] || { mkdir -p "$ROOT/target/compat/src"; git clone -q --shared --no-checkout "$MAIN" "$DEV_DIR" && git -C "$DEV_DIR" checkout -q --detach "$H_DEV"; } || die "no checkout of $FROM at $DEV_DIR"
FEATURES=$DEV_DIR/docs/FEATURES.md
[ -f "$FEATURES" ] || die "$FROM ($H_DEV) has no docs/FEATURES.md"
(cargo build -q --locked -p helmsman-compat) || die "building helmsman-compat failed"
CHECK=$ROOT/target/debug/helmsman-compat

# build_box SHA LABEL -> the box binary at that commit (as compat.sh builds it)
build_box() {
  local dir=$ROOT/target/compat/src/helmsman@${1:0:12} target=$ROOT/target/compat/build/helmsman-$2
  [ -d "$dir/.git" ] || { git clone -q --shared --no-checkout "$MAIN" "$dir" && git -C "$dir" checkout -q --detach "$1"; } || return 1
  echo "  build helmsman-plc at ${1:0:12} ($2)" >&2
  (cd "$dir" && CARGO_TARGET_DIR="$target" cargo build -q --locked -p helmsman-plc >"$OUT/build-$2.log" 2>&1) || { tail -20 "$OUT/build-$2.log" >&2; return 1; }
  echo "$target/debug/helmsman-plc"
}

# build_ui SHA LABEL -> the box's canvas build at that commit (make canvas-web
# there), for the tabs only a box's page has: the playground has no Help tab.
build_ui() {
  local dir=$ROOT/target/compat/src/helmsman@${1:0:12} target=$ROOT/target/compat/build/helmsman-$2
  echo "  build the box's canvas at ${1:0:12} ($2)" >&2
  (cd "$dir" && CARGO_TARGET_DIR="$target" scripts/canvas-web.sh >"$OUT/ui-$2.log" 2>&1) || { tail -20 "$OUT/ui-$2.log" >&2; return 1; }
  echo "$dir/target/canvas-dist"
}

# The relays. The candidate's agent journeys run on the stub model behind
# the relay compat.sh built at agent-relay's candidate (never a stale local
# build); live's on the deployed relay, found as compat.sh --live finds it.
RELAY_DEV=$ROOT/target/compat/build/agent-relay-dev/debug/agent-relay-local
LIVE_URL=${COMPAT_LIVE_URL:-$(grep -oE 'https://[a-z0-9.-]+\.on\.aws' "$HOME/github/helmsman-try/scratch/run-box.sh" 2>/dev/null | head -1)}
LIVE_TOKEN=${COMPAT_LIVE_TOKEN:-$HOME/github/helmsman-try/scratch/relay-token}

# parity LABEL BOX AGENT-ARGS... -> target/ship/LABEL.json and .txt; its exit status
parity() {
  local label=$1 box=$2; shift 2
  "$CHECK" parity --box "$box" --helmsman "$DEV_DIR" --manifest "$FEATURES" "$@" \
    --work "$OUT/work-$label" --json "$OUT/$label.json" >"$OUT/$label.txt" 2>&1
  local st=$?
  cat "$OUT/$label.txt"
  return "$st"
}

# tabs LABEL ARGS... -> target/ship/LABEL-tabs.txt; its exit status
tabs() {
  local label=$1; shift
  python3 -I scripts/parity-tabs.py "$@" --out "$OUT/tabs-$label" >"$OUT/$label-tabs.txt" 2>&1
  local st=$?
  cat "$OUT/$label-tabs.txt"
  return "$st"
}

if [ "$LIVE_ONLY" = 0 ]; then
  say "candidate: feature journeys on a box built at $FROM (${H_DEV:0:12})"
  BOX_DEV=$(build_box "$H_DEV" dev) || die "building the box at $FROM failed ($OUT/build-dev.log)"
  [ -x "$RELAY_DEV" ] || die "no relay built at agent-relay's $FROM tip ($RELAY_DEV): compat.sh builds it"
  parity candidate "$BOX_DEV" --relay-bin "$RELAY_DEV"; c1=$?
  say "candidate: every tab on $FROM's playground page, and the box-only ones on its box's page"
  UI_DEV=$(build_ui "$H_DEV" dev) || die "building the box's canvas at $FROM failed ($OUT/ui-dev.log)"
  tabs candidate --dist "$DEV_DIR/docs" --path /playground --box "$BOX_DEV" --box-ui "$UI_DEV"; c2=$?
  if [ "$c1" != 0 ] || [ "$c2" != 0 ]; then
    echo "ship.sh: a feature fails on the candidate itself; fix it on dev first$([ "$STAGING" = 1 ] || echo ", then make staging"). Nothing promoted." >&2
    exit 1
  fi
fi

# ---- 2. promote ------------------------------------------------------------

ahead() { gh api "repos/$(slug "$1")/compare/$(base_of "$1")...$(candidate "$1")" --jq .ahead_by 2>/dev/null; }
# waiting REPO -> commits on dev that staging lacks (make ship leaves them)
waiting() { gh api "repos/$(slug "$1")/compare/staging...dev" --jq .ahead_by 2>/dev/null; }

if [ "$LIVE_ONLY" = 0 ]; then
  say "the promotion"
  TODO=""
  for r in $REPOS_ALL; do
    n=$(ahead "$r")
    [ -n "$n" ] || die "GitHub did not say how far $r's $FROM is ahead of $(base_of "$r") (has $r a staging branch?)"
    printf '  %-18s %s is %s commits ahead of %s\n' "$r" "$(candidate "$r" | cut -c1-12)" "$n" "$(base_of "$r")"
    [ "$n" = 0 ] || TODO="$TODO $r"
    if [ "$STAGING" = 0 ]; then
      w=$(waiting "$r"); [ "${w:-0}" = 0 ] || printf '  %-18s (dev holds %s more that staging lacks: not shipped; make staging takes them)\n' "" "$w"
    fi
  done
  if [ -z "$TODO" ]; then
    echo "  nothing to promote"
  elif [ "$DRY" = 1 ]; then
    echo "ship.sh: --dry-run; the candidate is green and nothing was promoted"
    exit 0
  else
    if [ "$YES" = 0 ] && [ "$STAGING" = 0 ]; then
      # Read from the terminal itself, after dropping anything typed ahead
      # during the long checks, with carriage returns and spaces taken off:
      # on 2026-11-21 a typed "ship" was refused after `gh run watch` had
      # run in the same command line. Whole seconds: macOS's bash is 3.2.
      while IFS= read -r -t 1 -n 4096 _ </dev/tty 2>/dev/null; do :; done
      printf '\nPromote%s to their default branches and deploy the relay? Type ship: ' "$TODO"
      IFS= read -r answer </dev/tty || answer=""
      answer=${answer//[$'\r\t ']/}
      [ "$answer" = ship ] || { printf 'ship.sh: not promoted (read %q)\n' "$answer"; exit 3; }
    fi
    stamp=$(date -u +%Y-%m-%dT%H%MZ)
    for r in $TODO; do
      s=$(slug "$r"); base=$(base_of "$r"); sha=$(candidate "$r"); br=ship/$(echo "$stamp" | tr -d ':-')
      # A branch at the checked commit, so a merge into $FROM since is not promoted with it.
      gh api "repos/$s/git/refs" -f ref="refs/heads/$br" -f sha="$sha" >/dev/null || die "creating $br at ${sha:0:12} in $s failed"
      url=$(gh pr create --repo "$s" --base "$base" --head "$br" --title "Promote $FROM to $base ($stamp)" \
        --body "make $([ "$STAGING" = 1 ] && echo staging || echo ship): the candidate ${sha:0:12} from $FROM, contracts, CI and parity green on it." 2>&1 | tail -1)
      case "$url" in https://*) ;; *) die "opening the $r promotion failed: $url" ;; esac
      echo "  $r: $url (${sha:0:12})"
      gh pr merge "$url" --merge >/dev/null 2>&1 || gh pr merge "$url" --merge --auto >/dev/null 2>&1 || die "merging $url failed"
      # staging requires the PR's own checks (gate), so its merge waits for a CI run.
      wait_merged "$url" 60 || die "$url did not merge in 60 min"
      gh api -X DELETE "repos/$s/git/refs/heads/$br" >/dev/null 2>&1 || true
      echo "$r $(gh pr view "$url" --json mergeCommit --jq .mergeCommit.oid)" >>"$OUT/promoted.txt"
    done
    case "$STAGING $TODO " in
      "0 "*" agent-relay "*)
        say "deploy the relay from main"
        rel=$(src_of agent-relay); wt=$rel/.claude/worktrees/ship-main
        git -C "$rel" fetch -q origin main || die "fetching agent-relay failed"
        git -C "$rel" worktree add -q --detach "$wt" origin/main || die "a worktree of agent-relay at main failed"
        # The deploy's gate runs the relay's tests, which open more sockets
        # than a fresh macOS terminal allows (256 files): 17 of them failed
        # "Too many open files" on 2026-11-22 while CI passed the same commit.
        (cd "$wt" && { ulimit -n 8192 2>/dev/null || true; } && make deploy) >"$OUT/relay-deploy.log" 2>&1; d=$?
        git -C "$rel" worktree remove --force "$wt"
        [ "$d" = 0 ] || { tail -30 "$OUT/relay-deploy.log" >&2; die "the relay deploy failed ($OUT/relay-deploy.log); helmsman is promoted, the relay is not"; }
        ;;
    esac
  fi
fi

if [ "$STAGING" = 1 ]; then
  echo
  # The staging site and its relay (scripts/staging-site.sh) follow the
  # staging branches. Production is untouched: they are their own stacks.
  if [ "$DRY" = 1 ]; then
    echo "ship.sh: a real run would now put staging on the staging site."
  elif ! aws cloudformation describe-stacks --stack-name "${STAGING_SITE_STACK:-helmsman-staging-site}" >/dev/null 2>&1; then
    echo "ship.sh: staging holds the candidate in every repository. The staging site is not set up here (scripts/staging-site.sh deploy), so nothing is deployed."
    exit 0
  else
    say "deploy the staging relay and publish the staging site"
    rel=$(src_of agent-relay); wt=$rel/.claude/worktrees/ship-staging
    git -C "$rel" fetch -q origin staging || die "fetching agent-relay failed; staging is promoted, the staging site is not updated"
    if git -C "$rel" show origin/staging:Makefile | grep -q '^deploy-staging:'; then
      git -C "$rel" worktree add -q --detach "$wt" origin/staging || die "a worktree of agent-relay at staging failed; staging is promoted, the staging site is not updated"
      (cd "$wt" && { ulimit -n 8192 2>/dev/null || true; } && make deploy-staging) >"$OUT/relay-staging-deploy.log" 2>&1; d=$?
      git -C "$rel" worktree remove --force "$wt"
      [ "$d" = 0 ] || { tail -30 "$OUT/relay-staging-deploy.log" >&2; die "the staging relay deploy failed ($OUT/relay-staging-deploy.log); staging is promoted, the staging site is not updated"; }
    else
      echo "  agent-relay's staging has no deploy-staging yet: the staging relay stays as it is"
    fi
    scripts/staging-site.sh publish || die "staging is promoted; the staging site was not published"
    scripts/staging-site.sh check || die "staging is promoted and published, but the staging site fails its check"
  fi
  echo "ship.sh: staging holds the candidate in every repository$([ "$DRY" = 1 ] || echo ", and the staging site serves it"). make ship takes staging to production."
  exit 0
fi

# ---- 3. live ---------------------------------------------------------------

say "waiting for live (scripts/live-state.sh at the candidate; the try box is not part of it)"
AT=""
for r in helmsman agent-relay helmsman-devices; do
  c=$(candidate "$r"); [ -n "$c" ] && AT="$AT --at $r=$c"
done
live=0
for _ in $(seq 1 40); do
  # shellcheck disable=SC2086 # AT is a list of words
  scripts/live-state.sh $AT >"$OUT/live-state.txt" 2>&1
  if ! grep -v 'try box' "$OUT/live-state.txt" | grep -q -E '^(NOT LIVE|unknown) '; then live=1; break; fi
  sleep 30
done
cat "$OUT/live-state.txt"
[ "$live" = 1 ] || die "not live after 20 min (above); check again with scripts/ship.sh --live-only"

say "live: feature journeys on a box built at master, held to the candidate's features"
git -C "$MAIN" fetch -q origin master
H_LIVE=$(git -C "$MAIN" rev-parse origin/master)
BOX_LIVE=$(build_box "$H_LIVE" live) || die "building the box at master failed ($OUT/build-live.log)"
[ -n "$LIVE_URL" ] && [ -r "$LIVE_TOKEN" ] || die "live parity needs the deployed relay: COMPAT_LIVE_URL and a readable COMPAT_LIVE_TOKEN ($LIVE_TOKEN)"
parity live "$BOX_LIVE" --url "$LIVE_URL" --token "$LIVE_TOKEN"
say "live: every tab on $SITE/playground/, and the box-only ones on master's box's page"
UI_LIVE=$(build_ui "$H_LIVE" live) || die "building the box's canvas at master failed ($OUT/ui-live.log)"
tabs live --site "$SITE" --box "$BOX_LIVE" --box-ui "$UI_LIVE"

fi

# ---- 4. report -------------------------------------------------------------

# outcome FILE CHECK -> ok | FAIL | pending
outcome() {
  python3 -I - "$1" "$2" <<'PY'
import json, sys
try:
    rows = json.load(open(sys.argv[1]))
except Exception:
    print("missing"); sys.exit()
for r in rows:
    if r["check"] == sys.argv[2]:
        print("ok" if r["ok"] else "FAIL"); sys.exit()
print("pending")
PY
}
tab_outcome() { grep -q -E "^ok +tab:$2\$" "$1" 2>/dev/null && echo ok || echo FAIL; }

{
  echo "# make ship, $(date -u +%Y-%m-%dT%H:%MZ)"
  echo
  echo "candidate: helmsman staging ${H_DEV:0:12}; live: master ${H_LIVE:0:12}, $SITE"
  echo
  echo "| feature check | candidate | live |"
  echo "|---|---|---|"
} >"$OUT/report.md"
regress=""
for j in $(grep -o -E '^\| [^|]+ \| `[a-z0-9-]+`' "$FEATURES" | sed -E 's/.*`([a-z0-9-]+)`/\1/'); do
  c=$(outcome "$OUT/candidate.json" "parity/$j"); l=$(outcome "$OUT/live.json" "parity/$j")
  echo "| parity/$j | $c | $l |" >>"$OUT/report.md"
  [ "$c" = ok ] && [ "$l" != ok ] && regress="$regress parity/$j"
done
for t in $(grep -o -E '`tab:[a-z0-9-]+`' "$FEATURES" | tr -d '`' | sed 's/tab://' | sort -u); do
  c=$(tab_outcome "$OUT/candidate-tabs.txt" "$t"); l=$(tab_outcome "$OUT/live-tabs.txt" "$t")
  echo "| tab:$t | $c | $l |" >>"$OUT/report.md"
  [ "$c" = ok ] && [ "$l" != ok ] && regress="$regress tab:$t"
done
say "report ($OUT/report.md)"
cat "$OUT/report.md"

if [ -z "$regress" ]; then
  echo
  echo "ship.sh: live matches the candidate, feature by feature."
  exit 0
fi

echo
echo "ship.sh: REGRESSED on live:$regress"
[ "$REPORT_ONLY" = 1 ] && exit 1
merge=$(awk '$1 == "helmsman" { print $2 }' "$OUT/promoted.txt" 2>/dev/null | tail -1)
if [ -n "$merge" ]; then
  br=revert/ship-$(date -u +%Y%m%d%H%M)
  wt=$MAIN/.claude/worktrees/$(echo "$br" | tr '/' '-')
  git -C "$MAIN" worktree add -q -b "$br" "$wt" origin/master &&
    git -C "$wt" revert --no-edit -m 1 "$merge" >/dev/null &&
    git -C "$wt" -c http.postBuffer=524288000 push -q -u origin "$br" &&
    gh pr create --repo "$(slug helmsman)" --draft --base master --head "$br" \
      --title "Revert the promotion of $(git -C "$MAIN" log -1 --format=%cs "$merge"): live regressed" \
      --body "make ship found features that pass on the candidate and fail live:$regress. Report: target/ship/report.md in the checkout that ran it. Merge to take master back to before the promotion, or close and fix forward. Opened as a draft by scripts/ship.sh; nothing was reset or force-pushed." ||
    echo "ship.sh: opening the revert pull request failed; revert by hand: git revert -m 1 $merge on master" >&2
  git -C "$MAIN" worktree remove --force "$wt" 2>/dev/null
  # Pushed or not, the local branch is done with (one was left on 2026-11-21).
  git -C "$MAIN" branch -q -D "$br" 2>/dev/null
else
  echo "ship.sh: helmsman was not promoted by this run, so there is nothing of its to revert; the regression is in the relay, the device library or the site." >&2
fi
exit 1
