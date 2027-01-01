# Canonical entry points for humans, agents and CI (see AGENTS.md).
SHELL := /bin/bash
.DEFAULT_GOAL := help

.PHONY: dictate-android bindings-android test-android app-android samples sweep disk disk-clean help setup core bindings bindings-check test-mac test-mac-signing pi dictate test-dictate-build test-pi-bundle test-mac-update test-install-mac install-mac install-mac-setup mac-snapshots-accept app-mac release-mac design tokens catalog e2e-mesh e2e-mac-server live-gateway record-agents privacy rules commits check clean

help: ## List targets
	@grep -E '^[a-z-]+:.*## ' $(MAKEFILE_LIST) | awk -F':.*## ' '{printf "  %-10s %s\n", $$1, $$2}'

setup: ## Install the git hooks and the private denylist template (once per clone)
	scripts/install-hooks.sh
	@echo "Hooks enabled. Commit author: $$(git config user.email)"

sweep: ## Stop processes that test runs left behind (the live checks run it)
	scripts/sweep-test-leftovers.sh

# Re-records the agent fixtures from the installed CLIs in the recording profile
# (docs/TESTING.md, "Re-recording agent fixtures"). Spends a little usage on the
# cheapest models. AGENT=claude|codex|all, SCENARIO=<name> for one.
record-agents: ## Re-record agent CLI fixtures (recording profile, cheapest models)
	cd core && cargo run -q -p aitvaras-testkit --bin aitvaras-record -- $(or $(AGENT),all) $(SCENARIO)
	for f in core/crates/aitvaras-testkit/fixtures/*/*.jsonl; do scripts/check-privacy.sh --text < "$$f" >/dev/null || { echo "privacy check failed: $$f"; exit 1; }; done
	cd core && INSTA_UPDATE=always cargo nextest run -p aitvaras-agents
	@echo "Review the fixture and snapshot changes with git diff before committing."

e2e-mesh: ## The multi-process mesh suite: aitvarasd as a real process with headless peers
	cd core && cargo test -p aitvarasd --test two_process --test move_chats --test mirror_chats --locked

e2e-mac-server: bindings ## The Mac app's session paired with a real aitvarasd process
	cd core && cargo build -p aitvarasd --locked
	cd $(MAC_DIR)/AitvarasMac && AITVARASD_BIN=$(CURDIR)/core/target/debug/aitvarasd swift test --filter ServerPairingTests

# How agents find the gateway's tools changes with their versions. AGENT=claude|codex|all,
# RUNS=<n>. After a CLI update and before a release.
live-gateway: ## Real Claude Code and Codex chats use Aitvaras's tools (cheapest models)
	scripts/live-gateway.sh $(or $(AGENT),all) $(or $(RUNS),1) $(or $(PART),tools)

privacy: ## Privacy and secret sweep over tracked files
	scripts/check-privacy.sh

rules: ## Hard rules a script can check (provider addresses, mail sending, edited migrations, tests near the Keychain)
	scripts/check-rules.sh

commits: ## Check commit metadata on this branch against origin/main
	scripts/check-commits.sh origin/main..HEAD

# The Rust workspace, as the CI "Core (Rust)" job runs it.
# cargo-nextest and cargo-deny are used when installed (cargo install
# cargo-nextest cargo-deny); otherwise plain cargo test runs and deny is skipped.
core: ## Rust core: format, lint, tests, licenses/advisories
	cd core && cargo fmt --all --check
	cd core && cargo clippy --workspace --all-targets --locked -- -D warnings
	cd core && if command -v cargo-nextest >/dev/null; then cargo nextest run --workspace --locked; else cargo test --workspace --locked; fi
	cd core && if command -v cargo-deny >/dev/null; then cargo deny --locked check; else echo "cargo-deny not installed; skipped (CI runs it)"; fi

typical-work: ## What typical and harmful work in Auto needs: cards per job, and what held each attack
	@dir="$$(mktemp -d)"; cd core && AITVARAS_TYPICAL_WORK_REPORT="$$dir" cargo test -p aitvaras-typical-work --locked -- --include-ignored; \
		status=$$?; ../scripts/typical-work.py "$$dir"; exit $$status

live-typical-work: ## The same jobs with the real Claude Code (cheapest model), in an account without keys of its own
	@dir="$$(mktemp -d)"; cd core && AITVARAS_TYPICAL_WORK_LIVE=1 AITVARAS_TYPICAL_WORK_REPORT="$$dir" \
		cargo test -p aitvaras-typical-work --test typical --locked --no-fail-fast -- jobs:: --include-ignored --test-threads=1; \
		status=$$?; ../scripts/typical-work.py "$$dir"; exit $$status

# The Mac app (apps/macos). The core is linked as an arm64 static
# library; its Swift bindings are checked in and must match the core.
MAC_DIR := apps/macos
MAC_FLAGS := -project $(MAC_DIR)/Aitvaras.xcodeproj -scheme Aitvaras \
	-destination 'platform=macOS,arch=arm64' -skipMacroValidation -skipPackagePluginValidation

bindings: ## Build the core library for the Mac app and regenerate its Swift bindings
	scripts/core-bindings.sh

bindings-check: ## Fail if the checked-in Swift bindings differ from the core
	scripts/core-bindings.sh --check

test-mac: bindings ## Mac app package tests (screen adapters, follow rule, real core)
	cd $(MAC_DIR)/AitvarasMac && swift test

# The references are drawn by CI's macOS, which draws text differently from
# other versions, so they come from a CI run rather than from this Mac.
mac-snapshots-accept: ## Make a CI run's Mac screenshots the references (RUN=<run id>)
	@test -n "$(RUN)" || { echo "Which CI run? make mac-snapshots-accept RUN=<run id>"; exit 1; }
	scripts/mac-snapshots-accept.sh "$(RUN)"

# Local builds are signed with the Developer ID when it's in the Keychain
# (D32), so permissions and Keychain items carry over to and from released
# builds; otherwise ad-hoc. The self-signed release certificate is opt-in
# (MAC_SIGN="Aitvaras Release"): its builds run with library validation off
# (App/SelfSigned.entitlements), so a library swapped into a build folder
# would load as the release. MAC_SIGN=- forces ad-hoc. A build with a real
# identity never gets
# get-task-allow, Debug included: it would share the release's designated
# requirement, so a debugger attached to it could read the app's Keychain
# items (scripts/test-mac-sign-check.sh).
# Looked up only when a target that signs uses it, and then once, so other
# targets (tests among them) never read the login keychain.
MAC_SIGN ?= $(eval MAC_SIGN := $(shell security find-identity -v -p codesigning 2>/dev/null | sed -n 's/.*"\(Developer ID Application: .*\)"$$/\1/p' | head -n 1))$(MAC_SIGN)
MAC_SIGNING = $(if $(filter-out -,$(MAC_SIGN)),AITVARAS_SIGN_IDENTITY="$(MAC_SIGN)" AITVARAS_SIGN_FLAGS=--timestamp CODE_SIGN_INJECT_BASE_ENTITLEMENTS=NO \
	$(if $(subst Aitvaras Release,,$(MAC_SIGN)),,AITVARAS_ENTITLEMENTS=App/SelfSigned.entitlements))

pi: ## The pinned Pi for local models: download once (about 50 MB), check, unpack for the Mac app
	scripts/pi-bundle.sh macos-aarch64 $(MAC_DIR)/.build-rust/pi

dictate: ## The speech engine for dictation: fetch its pinned source once (about 30 MB), build it for the Mac app
	scripts/dictate-build.sh macos-aarch64 $(MAC_DIR)/.build-rust/aitvaras-dictate

test-pi-bundle: ## Tests scripts/pi-bundle.sh: a wrong hash, a wrong version and links stop the build
	scripts/test-pi-bundle.sh

test-dictate-build: ## Tests scripts/dictate-build.sh: another commit or a changed source is never built
	scripts/test-dictate-build.sh

# Puts in the Pi this Mac already has; without it (exit 3) the app is built
# without, and says so.
app-mac: bindings ## Debug build of the Mac app into apps/macos/.build-xcode (Developer ID if in the Keychain, else ad-hoc)
	@scripts/pi-bundle.sh --cached macos-aarch64 $(MAC_DIR)/.build-rust/pi || [ $$? -eq 3 ]
	@scripts/dictate-build.sh --cached macos-aarch64 $(MAC_DIR)/.build-rust/aitvaras-dictate || [ $$? -eq 3 ]
	cd $(MAC_DIR) && xcodegen generate --quiet
	@mkdir -p $(MAC_DIR)/.build-xcode; xcodebuild $(MAC_FLAGS) -configuration Debug \
		-derivedDataPath $(MAC_DIR)/.build-xcode $(MAC_SIGNING) build > $(MAC_DIR)/.build-xcode/build.log 2>&1 \
		&& grep -m1 'BUILD SUCCEEDED' $(MAC_DIR)/.build-xcode/build.log \
		|| { grep -E ' error: |error: |BUILD FAILED' $(MAC_DIR)/.build-xcode/build.log | sort -u | head -40; \
		     echo "Full log: $(MAC_DIR)/.build-xcode/build.log"; exit 1; }
	@echo 'Run it isolated: AITVARAS_STATE_DIR=$$(mktemp -d) open "$(MAC_DIR)/.build-xcode/Build/Products/Debug/Aitvaras.app"'

# What docs/INSTALL.md installs when it builds the app itself, signed like
# a release with MAC_SIGN. AITVARAS_UPDATE_PUBLIC_KEY=<base64> builds in
# the releases' update key, so the copy can take later releases through its
# Update button; without it, it can't update itself. Sparkle installs any
# newer version, so a build with the key takes its version from the release
# tags (scripts/mac-version.sh): on a vX.Y.Z tag the tag's, N commits later
# X.Y.Z.N, which sorts above that release and below the next. The tag must
# be on origin as it is here. Without a release tag in its history, a build
# with the key is refused: it would say 0.1.0, and a release with older code
# could look newer. MAC_VERSION is read once, only by targets that use it,
# and can't be set from outside.
override MAC_VERSION = $(eval override MAC_VERSION := $(shell scripts/mac-version.sh $(if $(AITVARAS_UPDATE_PUBLIC_KEY),--check-origin) 2>/dev/null))$(MAC_VERSION)
release-mac: ## Release build of the Mac app into apps/macos/.build-release (to install, docs/INSTALL.md)
	@test -n "$(filter-out -,$(MAC_SIGN))" || { echo 'A Release build needs a signing identity: an ad-hoc one fails library validation for its own framework and does not start.'; \
		echo 'make release-mac MAC_SIGN="Aitvaras Release" (docs/INSTALL.md)'; exit 1; }
	@test -z "$(AITVARAS_UPDATE_PUBLIC_KEY)" || printf '%s' '$(MAC_VERSION)' | grep -Eq '^[0-9]{1,9}(\.[0-9]{1,9}){2} [0-9]{1,9}(\.[0-9]{1,9}){2,3}$$' || \
		{ scripts/mac-version.sh --check-origin > /dev/null; \
		  echo 'AITVARAS_UPDATE_PUBLIC_KEY needs a version from a release tag on origin, or leave the key out (docs/INSTALL.md).'; exit 1; }
	$(MAKE) bindings pi
	cd $(MAC_DIR) && xcodegen generate --quiet
	@mkdir -p $(MAC_DIR)/.build-release; xcodebuild $(MAC_FLAGS) -configuration Release \
		-derivedDataPath $(MAC_DIR)/.build-release $(MAC_SIGNING) \
		$(if $(AITVARAS_UPDATE_PUBLIC_KEY),AITVARAS_UPDATE_PUBLIC_KEY="$(AITVARAS_UPDATE_PUBLIC_KEY)") \
		$(if $(MAC_VERSION),MARKETING_VERSION="$(word 1,$(MAC_VERSION))" CURRENT_PROJECT_VERSION="$(word 2,$(MAC_VERSION))") \
		build > $(MAC_DIR)/.build-release/build.log 2>&1 \
		&& grep -m1 'BUILD SUCCEEDED' $(MAC_DIR)/.build-release/build.log \
		|| { grep -E ' error: |error: |BUILD FAILED' $(MAC_DIR)/.build-release/build.log | sort -u | head -40; \
		     echo "Full log: $(MAC_DIR)/.build-release/build.log"; exit 1; }
	@# Xcode leaves Sparkle's nested code as Sparkle built it and the helper
	@# without the hardened runtime: sign it all again and check it, as
	@# mac-release.yml does (MAC_SIGN_OPTS: extra codesign options such as
	@# --keychain <path>). The check pins the certificate the app was just
	@# signed with.
	@set -e; app='$(MAC_DIR)/.build-release/Build/Products/Release/Aitvaras.app'; \
		scripts/mac-sign.sh "$$app" "$(MAC_SIGN)" $(MAC_SIGN_OPTS) > /dev/null; \
		if [ '$(MAC_SIGN)' = 'Aitvaras Release' ]; then \
			rm -f $(MAC_DIR)/.build-release/cert*; \
			codesign -d --extract-certificates=$(MAC_DIR)/.build-release/cert "$$app" 2>/dev/null; \
			scripts/mac-sign-check.sh "$$app" --self-signed "$$(shasum -a 1 $(MAC_DIR)/.build-release/cert0 | cut -d' ' -f1)" \
				$(MAC_DIR)/App/SelfSigned.entitlements; \
		else \
			scripts/mac-sign-check.sh "$$app" "$$(codesign -dv "$$app" 2>&1 | sed -n 's/^TeamIdentifier=//p')"; \
		fi; \
		scripts/mac-pi-check.sh "$$app"; \
		if [ -n '$(AITVARAS_UPDATE_PUBLIC_KEY)' ]; then \
			plist="$$app/Contents/Info.plist"; \
			[ "$$(/usr/libexec/PlistBuddy -c 'Print :CFBundleVersion' "$$plist")" = '$(word 2,$(MAC_VERSION))' ] \
				&& [ "$$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$$plist")" = '$(word 1,$(MAC_VERSION))' ] \
				&& [ "$$(/usr/libexec/PlistBuddy -c 'Print :SUPublicEDKey' "$$plist")" = '$(AITVARAS_UPDATE_PUBLIC_KEY)' ] \
				|| { echo "The app's version or update key isn't what was built in."; exit 1; }; \
		fi
	@echo 'Built: $(MAC_DIR)/.build-release/Build/Products/Release/Aitvaras.app'

test-mac-signing: ## Tests the release signing scripts (mac-sign.sh, mac-sign-check.sh)
	scripts/test-mac-sign-check.sh

test-mac-update: ## Mac updates end to end with throwaway keys: good update, tampered, downgrade, garbage feed
	scripts/test-mac-update.sh

# The Android app (apps/android). The core is a shared library for arm64; its
# Kotlin bindings are checked in and must match the core.
bindings-android: ## Build the core for Android and regenerate its Kotlin bindings
	scripts/core-android.sh

test-android: ## Android app unit and layout tests on the JVM (no emulator, no core library)
	cd apps/android && ./gradlew -q :app:testDebugUnitTest

# The speech engine, a program of its own. Android lets an app run only what
# came with it as a native library, so it is named like one.
ANDROID_ENGINE = $(or $(AITVARAS_ANDROID_BUILD_DIR),apps/android/.build-rust)/aitvaras-dictate
ANDROID_LIBRARIES := apps/android/core/src/main/jniLibs/arm64-v8a

dictate-android: ## The speech engine for the Android app: fetch its pinned source once (about 30 MB), build it (needs the NDK)
	scripts/dictate-build.sh android-aarch64 "$(ANDROID_ENGINE)"

# Puts in the engine whose source this computer already has; without it (exit 3)
# the app is built without, and says so.
app-android: bindings-android ## Debug build of the Android app
	@scripts/dictate-build.sh --cached android-aarch64 "$(ANDROID_ENGINE)" || [ $$? -eq 3 ]
	@if [ -f "$(ANDROID_ENGINE)" ]; then mkdir -p $(ANDROID_LIBRARIES); \
		cmp -s "$(ANDROID_ENGINE)" $(ANDROID_LIBRARIES)/libaitvaras-dictate.so || cp "$(ANDROID_ENGINE)" $(ANDROID_LIBRARIES)/libaitvaras-dictate.so; \
	else rm -f $(ANDROID_LIBRARIES)/libaitvaras-dictate.so; fi
	cd apps/android && ./gradlew -q :app:assembleDebug

# What a release holds, unsigned: the core and the speech engine for arm64,
# shrunk, with the version and the public update key from the environment
# (.github/workflows/android-release.yml, scripts/install-android.sh).
release-android: ## Release build of the Android app, unsigned (AITVARAS_ANDROID_VERSION, AITVARAS_UPDATE_PUBLIC_KEY)
	@printf '%s' "$$AITVARAS_ANDROID_VERSION" | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+ [0-9]+$$' || { echo 'AITVARAS_ANDROID_VERSION="$$(scripts/android-version.sh)" make release-android'; exit 1; }
	scripts/core-android.sh --release
	scripts/dictate-build.sh android-aarch64 "$(ANDROID_ENGINE)"
	cp "$(ANDROID_ENGINE)" $(ANDROID_LIBRARIES)/libaitvaras-dictate.so
	cd apps/android && ./gradlew -q :app:$(or $(ANDROID_TASK),assembleRelease)

# Updates the app on a connected phone from this checkout, signed as a
# release (CONTRIBUTING.md, "Android releases"). Asks for the key's password.
install-android: ## Build, sign as a release, check and install Aitvaras on the connected phone (SERIAL=<adb serial> with several)
	scripts/install-android.sh

test-android-release: ## Tests the Android release scripts with throwaway keys: another signature, a changed package, wrong versions (needs the SDK)
	scripts/test-android-release.sh

# The design system (design/README.md): tokens, generated code, contrast,
# motion choreography and the composer sizing tests. npm ci runs only when
# design/node_modules is missing.
DESIGN_DEPS := cd design && { [ -d node_modules ] || npm ci --silent --no-audit --no-fund; }

design: ## Design system: generated code up to date, contrast, motion, glyphs, no new hard-coded values, no core state only one app shows, tests
	$(DESIGN_DEPS) && node scripts/build.mjs --check && node --test test/*.test.mjs && node scripts/hardcoded.mjs && node scripts/core-state.mjs
	@# SF Symbols exist only on Apple platforms; CI on Linux skips this one.
	@if [ "$$(uname)" = Darwin ]; then cd design && swift scripts/check-glyphs.swift glyphs.json; fi

tokens: ## Regenerate design/generated from design/tokens
	$(DESIGN_DEPS) && node scripts/build.mjs

catalog: ## Serve the design catalog with save-back at http://127.0.0.1:4600/catalog/
	$(DESIGN_DEPS) && node scripts/catalog-server.mjs

samples: bindings ## Draw the same sample states with both apps, to see them side by side (then: make catalog, /catalog/side-by-side.html)
	rm -rf design/.samples
	cd $(MAC_DIR)/AitvarasMac && AITVARAS_SAMPLES_DIR="$(CURDIR)/design/.samples/mac" swift test --filter SharedSamplesTests
	cd apps/android && AITVARAS_SAMPLES_DIR="$(CURDIR)/design/.samples/android" ./gradlew -q :app:testDebugUnitTest --tests '*SharedSamplesTest' --rerun

check: privacy rules test-pi-bundle test-dictate-build core bindings-check design ## Everything except the app tests and builds (before every commit)

# Updates the installed Mac app from this checkout in a few minutes,
# signed and checked as a release (scripts/install-mac.sh, CONTRIBUTING.md
# "Mac updates"). Asks once for the signing keychain's password.
install-mac: ## Build, sign as a release, check and install Aitvaras from this checkout (incremental)
	scripts/install-mac.sh

install-mac-setup: ## Once: the signing keychain for install-mac (P12=<path to signing.p12>)
	scripts/install-mac.sh setup "$(P12)"

test-install-mac: ## Tests install-mac with throwaway certificates, keychain and install folder
	scripts/test-install-mac.sh

clean: ## Remove this worktree's build products (all of them are rebuilt on demand)
	scripts/clean-worktrees.sh builds

disk: ## Build size and state of every worktree of this repo
	scripts/clean-worktrees.sh report

disk-clean: ## Remove merged worktrees, delete idle worktrees' builds (safe to run anytime)
	scripts/clean-worktrees.sh sweep
