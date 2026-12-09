# PR Marmot developer tasks. `make check` mirrors CI exactly.
#
# Fast targets (fmt/lint/test) cover the GPUI-free crates — prmarmot-core,
# prmarmot-local, prmarmot-cli — need no GPU/Metal, and are what CI runs.
# The GPUI binary (build/run/release) compiles Metal shaders and needs the Xcode
# Metal Toolchain locally — see CLAUDE.md.

.PHONY: help fmt fmt-check lint lint-all verify test build release run cli install capture shots check \
        ci fix hooks changelog unreleased bump features-check clean

help: ## Show this help
	@grep -E '^[a-zA-Z_-]+:.*?## .*$$' $(MAKEFILE_LIST) \
		| awk 'BEGIN {FS = ":.*?## "}; {printf "  \033[36m%-12s\033[0m %s\n", $$1, $$2}'

## ---- Quality gate (fast, no Metal — matches CI) ------------------------------

fmt: ## Format the whole workspace
	cargo fmt

fmt-check: ## Check formatting (CI mode)
	cargo fmt --check

# The crates that build without GPUI/Metal. `prmarmot-ffi` is here too: it is
# an iOS deliverable but it compiles and tests on any platform, and it is the
# only thing keeping the Swift boundary honest.
FAST_CRATES := -p prmarmot-core -p prmarmot-local -p prmarmot-cli -p prmarmot-ffi

# --locked, as in CI: the committed Cargo.lock is what gets checked. After
# editing a Cargo.toml, run `cargo update -w` (or any unlocked cargo command)
# once to bring the lockfile along.
lint: ## Clippy on core, local, and cli, warnings as errors (matches CI)
	cargo clippy --locked $(FAST_CRATES) --all-targets -- -D warnings
	# The iOS configuration by itself: ffi alone leaves core's and local's
	# `providers` feature off, which a build of all four crates never does.
	cargo clippy --locked -p prmarmot-ffi --all-targets -- -D warnings
	cargo clippy --locked -p prmarmot-core --no-default-features --features small-regex --all-targets -- -D warnings

test: ## Run the core spec + golden suite and the local/cli/ffi tests (matches CI)
	cargo test --locked $(FAST_CRATES)
	# The iOS build swaps the regex engine; run the same suite under it so the
	# two can never disagree about an issue-link pattern. `providers` stays on
	# here because the suite pins the desktop's provider wording too.
	cargo test --locked -p prmarmot-core --no-default-features --features small-regex,providers
	# And the iOS configuration by itself, without the other forges' wording:
	# ffi's own tests (core and local compiled as the iPad gets them), and core
	# without `providers`.
	cargo test --locked -p prmarmot-ffi
	cargo test --locked -p prmarmot-core --no-default-features --features small-regex --test without_providers

check: fmt-check lint test ## Full local gate — run before every commit/push

ci: check ## Alias: simulate CI locally

fix: ## Auto-fix formatting and the clippy lints that are auto-fixable
	cargo fmt
	cargo clippy $(FAST_CRATES) --fix --allow-dirty --allow-staged

## ---- GPUI binary (needs the Metal Toolchain locally) -------------------------

lint-all: ## Clippy on the ENTIRE workspace incl. the GPUI binary (Metal required)
	cargo clippy --all-targets -- -D warnings

verify: ## Full-workspace gate incl. the GPUI app (needs Metal) — what pre-push runs
	cargo fmt --all --check
	cargo clippy --all-targets -- -D warnings
	cargo test --workspace

build: ## Debug build of the app
	cargo build

release: ## Release build (LTO) — used for measurements and shipping
	cargo build --release

run: ## Run the debug app
	cargo run

cli: ## Build the terminal/agent CLI (no Metal) -> target/release/prmarmot-cli
	cargo build --release -p prmarmot-cli

capture: build ## Screenshot every demo scene, light and dark -> target/captures (macOS)
	scripts/capture.sh

shots: ## Windowless PNGs of the real views (no window, no focus) -> $$PRMARMOT_SHOTS_DIR or $$TMPDIR/prmarmot-shots
	cargo test -p prmarmot --features shots shots:: -- --test-threads=1 --nocapture  # PRMARMOT_SHOTS_READER=<fixture dir> adds the reader scenes

install: ## Release-build and install /Applications/prmarmot.app (where the cask puts it) + link ~/.local/bin/prmarmot-cli (refuses if running)
	@pgrep -f 'prmarmot.app/Contents/MacOS/prmarmot( |$$)' >/dev/null \
		&& { echo "prmarmot.app is running — quit it first (macOS SIGKILLs an app whose binary is swapped; this also protects a live memory-gate run)"; exit 1; } \
		|| true
	cargo build --release --workspace
	scripts/bundle-app.sh

## ---- Release notes / changelog -----------------------------------------------

changelog: ## Regenerate CHANGELOG.md from the commit history (git-cliff)
	git cliff --config cliff.toml -o CHANGELOG.md

unreleased: ## Print what's on main but not in the latest tag
	@git cliff --config cliff.toml --unreleased --strip all

bump: ## Set app + CLI version, Cargo.lock, CHANGELOG, FEATURES markers for a release commit: make bump V=X.Y.Z (no commit/tag)
	@test -n "$(V)" || { echo "usage: make bump V=X.Y.Z"; exit 2; }
	scripts/bump-version.sh $(V)

features-check: ## Fail when a release with Features in CHANGELOG.md is missing from FEATURES.md
	scripts/features-check.sh

## ---- Setup -------------------------------------------------------------------

hooks: ## Install the repo git hooks (pre-commit + commit-msg + pre-push)
	git config core.hooksPath .githooks
	@echo "core.hooksPath -> .githooks (pre-commit, commit-msg, pre-push active)"

clean: ## Remove build artifacts
	cargo clean
