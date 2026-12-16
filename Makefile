# Common dev tasks for Helmsman (Rust, cargo workspace). `make help` lists them.
# Each target is a thin wrapper over a script in ./scripts/ so CI and humans run
# the same thing.

.PHONY: help staging staging-site ship install-dev lint fmt test-unit test-integration test-all live-state live-smoke compat help-site help-site-check help-shots test-interop opener-up opener-down opener-logs rusty-image test-oracle test-plcopen-corpus canvas canvas-web canvas-smoke account-smoke canvas-serve playground playground-serve node-build node-clippy node-bench node-bench-check reclaim

help:  ## Show this help.
	@awk 'BEGIN{FS=":.*##"} /^[a-zA-Z_-]+:.*##/ { printf "  \033[1m%-18s\033[0m %s\n", $$1, $$2 }' $(MAKEFILE_LIST)

install-dev:  ## Install the toolchain components the gate needs (rustfmt, clippy).
	./scripts/install-dev.sh

lint:  ## rustfmt check, clippy (warnings denied), the no-box and wasm32 builds.
	./scripts/lint.sh

fmt:  ## Format the workspace in place.
	./scripts/fmt.sh

test-unit:  ## Library unit tests only.
	./scripts/test-unit.sh

test-integration:  ## Integration tests (property tests, loopback UDP).
	./scripts/test-integration.sh

test-all:  ## Everything, locked to Cargo.lock.
	./scripts/test-all.sh

live-state:  ## What a visitor can reach against what is on dev: site, relay, device library, try box (exit 1 when behind).
	./scripts/live-state.sh

live-smoke:  ## Drive the live public page headless as a first visit: drawn, moving, no console errors; screenshots in target/live-smoke (after a promotion).
	python3 -I scripts/live-smoke.py

compat:  ## The release train: helmsman, agent-relay, helmsman-devices and helmsman-hardware held to each other's contracts at dev and live (docs/COMPAT.md; ARGS=--live, --candidate).
	./scripts/compat.sh $(ARGS)

parity:  ## Every feature in docs/FEATURES.md walked on this checkout's box (docs/PARITY.md; ARGS=--relay-bin BIN for the agent journeys).
	cargo build -q --locked -p helmsman-plc
	cargo build -q --locked -p helmsman-compat
	./target/debug/helmsman-compat parity --box target/debug/helmsman-plc --helmsman . --work target/parity $(ARGS)

staging:  ## dev to staging: check the four dev tips (contracts, CI, every feature) and promote them to each repository's staging branch, then update the staging site and its relay; production is untouched (docs/PARITY.md; ARGS=--dry-run).
	./scripts/ship.sh --staging $(ARGS)

staging-site:  ## The password-protected staging site (CMD=deploy|publish|check|password; scripts/staging-site.sh).
	./scripts/staging-site.sh $(CMD)

ship:  ## staging to production: check the four staging tips, promote them to the default branches, deploy the relay and show live does what staging does (docs/PARITY.md; ARGS=--dry-run, --yes, --live-only).
	./scripts/ship.sh $(ARGS)

# ---- Interop targets --------------------------------------------------------

opener-up:  ## Build and start the OpENer adapter container (ports 44818 tcp/udp, 2222 udp).
	docker compose up -d --build opener

opener-down:  ## Stop and remove the OpENer container.
	docker compose down

opener-logs:  ## Tail the OpENer container.
	docker compose logs -f opener

test-interop:  ## Interop suite against HELMSMAN_OPENER_ADDR (default 127.0.0.1, i.e. the container).
	./scripts/test-interop.sh

# ---- Structured Text oracle -------------------------------------------------

rusty-image:  ## Build the pinned ruSTy compiler image (test oracle only, never linked).
	docker build -t helmsman/rusty:1.0.8 docker/rusty

test-oracle:  ## Differential test of the ST interpreter against ruSTy (needs Docker).
	./scripts/test-oracle.sh

test-plcopen-corpus:  ## PLCopen import against Beremiz/OpenPLC Editor example projects (fetched, hash-pinned).
	./scripts/plcopen-corpus.sh

# ---- Canvas -----------------------------------------------------------------

help-site:  ## Build docs/help/*.html from docs/help/*.md plus the generated keyboard and starters pages (needs pandoc).
	./scripts/build-help.sh

help-site-check:  ## Fail if docs/help/ is out of date with the code and the Markdown.
	./scripts/build-help.sh --check

help-shots:  ## Re-take docs/help/img/*.png from target/canvas-dist (make canvas-web first; needs Playwright's Chromium for python3).
	python3 -I scripts/help-shots.py target/canvas-dist docs/help/img

datasheet:  ## Render docs/datasheet.html to the one-page docs/helmsman-datasheet.pdf (needs Chrome or Chromium).
	./scripts/build-datasheet.sh

canvas:  ## Run the canvas (the simulation) as a native window.
	cargo run --release -p helmsman-canvas

canvas-web:  ## Build the canvas for the browser into target/canvas-dist (the box serves it: helmsman-plc --ui).
	./scripts/canvas-web.sh

canvas-smoke:  ## Drive target/canvas-dist headless: console errors, panics, a screenshot per step (make canvas-web first; BOX=1 also starts a loopback box; SKIPPER=1 also starts the stand-in Skipper (cargo build -p helmsman-plc -p helmsman-nodesim) and a box that programs it, and drives the Skipper page; BROWSER=chromium|firefox|webkit|all, NOGPU=1 forces software drawing).
	python3 -I scripts/canvas-smoke.py $(if $(BOX),--box,) $(if $(SKIPPER),--skipper,) $(if $(BROWSER),--browser $(BROWSER),) $(if $(NOGPU),--no-gpu,)

playground:  ## Build the public ST playground into docs/playground (commit it; Pages serves master's docs/).
	./scripts/build-playground.sh

playground-serve:  ## The playground on 127.0.0.1:8791 with Claude through a local proxy (needs ANTHROPIC_API_KEY).
	./scripts/playground-serve.sh

account-smoke:  ## Drive docs/account/ headless against a real accounts server (HELMSMAN_ACCOUNTS_RELAY_BIN=path to agent-relay-local; skipped with a printed line when unset; needs Playwright's Chromium for python3).
	python3 -I scripts/account-smoke.py

canvas-serve:  ## Serve the canvas on :8790 (all interfaces) with live rebuild.
	./scripts/canvas-serve.sh

node-build:  ## Build the edge node's firmware: ESP32-POE2 (esp toolchain) or NODE_BOARD=p4-eth (docs/EDGE.md).
	./scripts/node-build.sh

node-clippy:  ## Clippy the edge node's firmware with warnings denied.
	./scripts/node-build.sh clippy

node-bench:  ## The Skipper capacity ladder on the bench: loop times, scan times and heap from 2 to 16 devices (PERFORMANCE.md; NODE_TOKEN=..., ARGS="sim16 hammer", SECONDS_PER_RUNG=600). It switches the E1213's DO-00.
	./scripts/node-capacity-ladder.sh $(ARGS)

node-bench-check:  ## The same ladder held to its pass lines (scripts/node-capacity-baseline.json): exits 1 when a rung is worse than the baseline allows. Run it before a Skipper firmware release.
	BASELINE=scripts/node-capacity-baseline.json SECONDS_PER_RUNG=1800 ./scripts/node-capacity-ladder.sh $(ARGS)

reclaim:  ## Delete target/ in idle or merged worktrees (DRY_RUN=1 lists; HOURS=12; --install runs it daily).
	./scripts/reclaim-targets.sh
