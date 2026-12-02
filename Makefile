# Canonical entry points for humans, agents and CI (see AGENTS.md).
SHELL := /bin/bash
.DEFAULT_GOAL := help

# Apple Silicon only (target hardware). On the command line so Swift package
# targets follow too; a project.yml setting would only cover the app's targets.
XCODE_FLAGS := -project Aitvaras.xcodeproj -scheme Aitvaras \
	-skipMacroValidation -skipPackagePluginValidation ARCHS=arm64

.PHONY: sweep help setup test core design tokens catalog project app e2e ui live record-agents release privacy rules commits check smoke install clean

help: ## List targets
	@grep -E '^[a-z-]+:.*## ' $(MAKEFILE_LIST) | awk -F':.*## ' '{printf "  %-10s %s\n", $$1, $$2}'

setup: ## Install the git hooks and the private denylist template (once per clone)
	scripts/install-hooks.sh
	@echo "Hooks enabled. Commit author: $$(git config user.email)"

test: ## Package tests, serial like CI (the suite has timing tests that fail in parallel)
	swift test --no-parallel; s=$$?; scripts/sweep-test-leftovers.sh; exit $$s

sweep: ## Stop processes that test runs left behind (runs after every test target)
	scripts/sweep-test-leftovers.sh

project: ## Generate Aitvaras.xcodeproj from project.yml
	xcodegen generate --quiet

# Full logs go to <derived data>/build.log; failures print the errors.
define xcodebuild_logged
	@mkdir -p $(2); xcodebuild $(XCODE_FLAGS) -configuration $(1) -derivedDataPath $(2) build \
		> $(2)/build.log 2>&1 \
		&& tail -1 $(2)/build.log \
		|| { grep -E ' error: |error: |BUILD FAILED' $(2)/build.log | sort -u | head -40; \
		     echo "Full log: $(2)/build.log"; exit 1; }
endef

app: project ## Debug app build into .build-xcode
	$(call xcodebuild_logged,Debug,.build-xcode)

# Real clicks and real window screenshots. A separate bundle id keeps XCUITest
# away from a running installed app. Screenshots land in .build-e2e/screenshots.
e2e: project ## Real-app UI tests with an isolated profile and bundle id
	scripts/run-e2e.sh $(E2E_FILTER); s=$$?; scripts/sweep-test-leftovers.sh; exit $$s

# The same real app and real CLIs, driven from inside its own process: no permission,
# no password, and the mouse and keyboard stay yours.
ui: ## Real-app chat scenario with no system permission
	scripts/run-self-drive.sh $(UI_SCENARIO)

# Real CLIs on the real login. Runs from a launchd-style environment on purpose,
# because a GUI app gets none of the shell's variables. Spends a little usage.
# Re-records the agent fixtures from the installed CLIs in the recording profile
# (docs/TESTING.md, "Re-recording agent fixtures"). Spends a little usage on the
# cheapest models. AGENT=claude|codex|all, SCENARIO=<name> for one.
record-agents: ## Re-record agent CLI fixtures (recording profile, cheapest models)
	cd core && cargo run -q -p aitvaras-testkit --bin aitvaras-record -- $(or $(AGENT),all) $(SCENARIO)
	for f in core/crates/aitvaras-testkit/fixtures/*/*.jsonl; do scripts/check-privacy.sh --text < "$$f" >/dev/null || { echo "privacy check failed: $$f"; exit 1; }; done
	cd core && INSTA_UPDATE=always cargo nextest run -p aitvaras-agents
	@echo "Review the fixture and snapshot changes with git diff before committing."

live: ## Live provider checks against the installed CLIs
	swift build --build-tests -q
	env -i HOME="$$HOME" USER="$$USER" LOGNAME="$$USER" SHELL="$$SHELL" TMPDIR="$$TMPDIR" LANG=en_US.UTF-8 \
		PATH=/usr/bin:/bin:/usr/sbin:/sbin AITVARAS_LIVE_AGENTS=1 \
		"$$(xcrun -f swift)" test --skip-build --no-parallel --filter AgentLiveTests; \
		s=$$?; scripts/sweep-test-leftovers.sh; exit $$s

release: project ## Release app build into .build/DerivedData
	$(call xcodebuild_logged,Release,.build/DerivedData)

privacy: ## Privacy and secret sweep over tracked files
	scripts/check-privacy.sh

rules: ## Hard rules a script can check (cloud endpoints, mail sending, edited migrations)
	scripts/check-rules.sh

commits: ## Check commit metadata on this branch against origin/main
	scripts/check-commits.sh origin/main..HEAD

# The Rust workspace of the rewrite, as the CI "Core (Rust)" job runs it.
# cargo-nextest and cargo-deny are used when installed (cargo install
# cargo-nextest cargo-deny); otherwise plain cargo test runs and deny is skipped.
core: ## Rust core: format, lint, tests, licenses/advisories
	cd core && cargo fmt --all --check
	cd core && cargo clippy --workspace --all-targets --locked -- -D warnings
	cd core && if command -v cargo-nextest >/dev/null; then cargo nextest run --workspace --locked; else cargo test --workspace --locked; fi
	cd core && if command -v cargo-deny >/dev/null; then cargo deny --locked check; else echo "cargo-deny not installed; skipped (CI runs it)"; fi

# The design system (design/README.md): tokens, generated code, contrast,
# motion choreography and the composer sizing tests. npm ci runs only when
# design/node_modules is missing.
DESIGN_DEPS := cd design && { [ -d node_modules ] || npm ci --silent --no-audit --no-fund; }

design: ## Design system: generated code up to date, contrast, motion, tests
	$(DESIGN_DEPS) && node scripts/build.mjs --check && node --test test/*.test.mjs

tokens: ## Regenerate design/generated from design/tokens
	$(DESIGN_DEPS) && node scripts/build.mjs

catalog: ## Serve the design catalog with save-back at http://127.0.0.1:4600/catalog/
	$(DESIGN_DEPS) && node scripts/catalog-server.mjs

check: privacy rules core design test ## Everything except the app build (before every commit)

smoke: check app ## check + app build (before PRs touching App/ or project.yml)

install: ## Release build installed to /Applications
	scripts/build-release.sh

clean: ## Remove build products
	rm -rf .build .build-xcode
