CARGO   ?= cargo
# A toolchain wrapper for check/wasm when the wasm target lives in another
# rustup home, e.g. RUSTUP_RUN="env RUSTUP_HOME=$$HOME/.rustup rustup run stable".
RUSTUP_RUN ?=
# CARGO_HOME selects where registry caches, compiled crates, and binaries are
# stored.  ALL build paths (make, cargo, CI, agent) MUST use the same value
# or Cargo will see different absolute source paths in its fingerprint files
# and perform a full rebuild every time you switch.
#
# Rule: never override this with a different directory between invocations.
# This pins cargo's default (~/.cargo) so make, git hooks, CI and agent shells
# agree even when the caller's environment sets something else.
CARGO_HOME = $(HOME)/.cargo
export CARGO_HOME

# Wrap rustc with sccache when available for shared compilation caching across builds.
# Install with: cargo install sccache
# Override with: make RUSTC_WRAPPER=""  to disable.
ifneq ($(shell command -v sccache 2>/dev/null),)
export RUSTC_WRAPPER = sccache
endif

NPROC := $(shell nproc 2>/dev/null || sysctl -n hw.ncpu 2>/dev/null || echo 4)
# Builds and tests take at most 80% of the CPUs (at least one), so a full
# lane leaves the machine usable. Override with `make JOBS=<n>`.
ifndef JOBS
JOBS := $(shell n=$$(( $(NPROC) * 4 / 5 )); [ $$n -ge 1 ] && echo $$n || echo 1)
endif
# --locked: a build uses the committed Cargo.lock as it is and fails when it
# is stale, instead of resolving newer dependencies than CI tested.
# `make LOCKED=` lets cargo update the lock (after editing a manifest).
LOCKED ?= --locked
CARGO_FLAGS ?= $(LOCKED) --jobs $(JOBS)
# Every cargo call, and every script run from here, builds with JOBS jobs,
# and test binaries run as many tests at once.
export CARGO_BUILD_JOBS ?= $(JOBS)
export RUST_TEST_THREADS ?= $(JOBS)
# Tests never see the person's own sven: every test target runs with sven's
# configuration, data, cache and state directories under target/test-home,
# so no test can read or change the sign-in, stored keys, connector tokens or
# kept sessions, whatever it does by mistake. The top-level make empties it
# when a test target first needs it, so nothing carries over between runs
# and nothing piles up; `cargo clean` removes it with the rest of target/.
TEST_HOME_DIR := $(CURDIR)/target/test-home
TEST_HOME = $(eval TEST_HOME := $(TEST_HOME_DIR))$(if $(filter 0,$(MAKELEVEL)),$(shell rm -rf '$(TEST_HOME_DIR)' && mkdir -p '$(TEST_HOME_DIR)'))$(TEST_HOME)
test test/%: export XDG_CONFIG_HOME = $(TEST_HOME)/config
test test/%: export XDG_DATA_HOME = $(TEST_HOME)/data
test test/%: export XDG_CACHE_HOME = $(TEST_HOME)/cache
test test/%: export XDG_STATE_HOME = $(TEST_HOME)/state
VERSION := $(shell grep '^version' Cargo.toml | head -1 | sed 's/.*"\(.*\)".*/\1/')
TAG     := v$(VERSION)
DIST    ?= dist
DEB_OUT := target/debian
# The GitHub repository releases are built and published from, and the git
# remote that points there, found by its URL whatever it is called (a
# checkout may name it anything, and have private mirrors beside it).
# RELEASE_REMOTE=<name> on the command line overrides it.
RELEASE_REPO   ?= swedishembedded/sven
RELEASE_REMOTE ?= $(shell git remote -v | awk '$$3 == "(push)" && $$2 ~ /github\.com[:\/]$(subst /,\/,$(RELEASE_REPO))(\.git)?$$/ { print $$1; exit }')
# What a release bump runs first. Empty (`make release/patch RELEASE_TESTS=`)
# bumps and tags without them, for a tree whose tests already passed: the
# suites need a lot of memory and the bump itself changes only the version.
RELEASE_TESTS ?= test test/e2e/basic
# The static checks a release always runs, before its suites and also when
# RELEASE_TESTS is empty: minutes, not the suites' hour, and each has let a
# defect reach a tag when skipped (v9.0.0 shipped broken intra-doc links).
RELEASE_CHECKS ?= check/fmt check/gates check/arch check/clippy check/doc

# Every workspace package (root, crates, xtask, samples): one sed over the
# manifests, so adding a crate adds its build/crate/<package> and
# test/crate/<package> targets. The first `name =` after [package] is the
# package name.
# The steps of the tests: test-list.json names each step, its command and what
# it reads; scripts/test-steps.py runs one and writes its JUnit XML to
# .cache/junit/<step>/. A make variable that came from the environment is
# refused where a step reads it.
TEST_STEPS := python3 scripts/test-steps.py
TEST_STEP_TARGETS := $(addprefix test/step/,$(shell $(TEST_STEPS) steps 2>/dev/null))
command_line_only = $(foreach v,$(1),$(if $(filter environment%,$(origin $(v))),$(error $(v) came from the environment; give it on the command line: make $@ $(v)=...)))

CRATE_PACKAGES := $(shell sed -sn '/^\[package\]/,/^name *=/s/^name *= *"\(.*\)"/\1/p' Cargo.toml crates/*/Cargo.toml samples/*/*/Cargo.toml xtask/Cargo.toml)

# MAKE TARGETS (rule: .agents/rules/make-targets.md). A target is
# `make <concept>/<subconcept>/.../<action>`: concept first, verb last, one
# segment per directory level of a test or sample hierarchy, and every prefix
# is itself a target so `make <TAB>` descends one level at a time. Where a set
# follows from the tree (gates, e2e suites, crates, samples, papers) it is
# GENERATED as explicit targets by static pattern rules over a computed list -
# never `%` pattern rules, which bash completion cannot see - so adding a
# directory adds a target and nobody maintains a list. `make help` prints the
# tree from the ##@ section and ## doc lines; scripts/gates/check-make-targets.sh
# (check/gates/make-targets) enforces the naming. An area target is either the
# default action for its area (build, test, check, docs, benchmark, papers) or,
# where no default is safe or sensible (release, site, package, hooks, samples,
# test/crate, build/crate), only lists its children and does nothing else.

# ---------------------------------------------------------------------------
##@ Build and package
## Debug and release builds, one crate on demand, and the packages made from them.

## all - alias for build
all: build

## build - default: build/debug (debug build of the CLI + TUI)
build: build/debug

## build/debug - debug build (CLI + TUI)
build/debug:
	$(CARGO) build $(CARGO_FLAGS)

## build/release - optimised release build (CLI + TUI)
build/release:
	$(CARGO) build --release $(CARGO_FLAGS)

## build/profiling - the release build with symbols and line tables, for profilers (target/profiling/sven)
build/profiling:
	$(CARGO) build --profile profiling $(CARGO_FLAGS)

## build/wasm - the browser build of a sven session (sven-wasm), as a versioned
##   package in target/wasm-pkg: web/ for a page or Web Worker, node/ for
##   Node, each with a package.json naming the sven version, commit and
##   remote-control protocol it was built from. An embedding application
##   installs it from there, never from a copy. Needs the wasm32 target and
##   wasm-bindgen-cli matching the locked wasm-bindgen; RUSTUP_RUN as for
##   check/wasm.
build/wasm:
	$(RUSTUP_RUN) $(CARGO) build $(CARGO_FLAGS) -p sven-wasm --release --target wasm32-unknown-unknown --target-dir $(or $(CARGO_TARGET_DIR),target)/wasm
	@for flavour in web nodejs; do \
		dir=target/wasm-pkg/$$( [ $$flavour = nodejs ] && echo node || echo web ); \
		rm -rf $$dir && wasm-bindgen target/wasm/wasm32-unknown-unknown/release/sven_wasm.wasm \
			--out-dir $$dir --target $$flavour || exit 1; \
		python3 scripts/wasm-package.py $$dir $$flavour || exit 1; \
	done
	@echo "built target/wasm-pkg/web and target/wasm-pkg/node"

## build/loop - the npm package of sven's loop logic and loop views
##   (packages/loop, @swedishembedded/sven-loop): sven-loop-wasm for wasm32,
##   its wasm-bindgen glue, then the bundled ES modules in packages/loop/dist.
##   Installs the package's locked dependencies (npm ci) when they are
##   missing. Needs Node, the wasm32 target and wasm-bindgen-cli of the exact
##   version crates/loop-wasm pins; RUSTUP_RUN as for check/wasm.
LOOP_WASM = $(or $(CARGO_TARGET_DIR),target)/wasm/wasm32-unknown-unknown/release/sven_loop_wasm.wasm
LOOP_BINDGEN = $(shell sed -n 's/^wasm-bindgen *= *"=\(.*\)"/\1/p' crates/loop-wasm/Cargo.toml)
build/loop:
	@v=$$(wasm-bindgen --version 2>/dev/null | awk '{print $$2}'); [ "$$v" = "$(LOOP_BINDGEN)" ] || { \
		echo "build/loop: needs wasm-bindgen $(LOOP_BINDGEN) (found: $${v:-none}); run: cargo install wasm-bindgen-cli --version $(LOOP_BINDGEN) --locked" >&2; exit 1; }
	$(RUSTUP_RUN) $(CARGO) build $(CARGO_FLAGS) -p sven-loop-wasm --release --target wasm32-unknown-unknown --target-dir $(or $(CARGO_TARGET_DIR),target)/wasm
	rm -rf packages/loop/wasm && wasm-bindgen $(LOOP_WASM) --out-dir packages/loop/wasm --target web
	cd packages/loop && { [ -d node_modules ] || npm ci; } && node build.mjs

## install - install this checkout's sven from its Debian package; idempotent
##   As a user: builds the release package unless a current one exists and
##   unpacks it under PREFIX (default ~/.local), no sudo. Under `sudo make install`:
##   dpkg -i of the package already built, with nothing rebuilt (run it once as
##   yourself first). As root with no sudo (a container): builds it, then dpkg -i.
##   A different, remote install is scripts/install.sh.
install:
	@bash scripts/install-deb.sh --deb-dir $(DEB_OUT) --version $(VERSION) \
		--binary target/release/sven --make "$(MAKE)" $(if $(PREFIX),--prefix "$(PREFIX)")

## build/crate - lists the per-package build targets; builds nothing
build/crate:
	@bash scripts/make-help.sh build/crate

## build/crate/<package> - debug-build one workspace package (not part of `make build`)
BUILD_CRATE_TARGETS := $(addprefix build/crate/,$(CRATE_PACKAGES))
$(BUILD_CRATE_TARGETS): build/crate/%:
	$(CARGO) build -p $* $(CARGO_FLAGS)

## package - lists the package targets; builds nothing
package:
	@bash scripts/make-help.sh package

## package/dist - build release artifacts for the current platform into dist/
package/dist:
	@bash scripts/release-build.sh --out-dir $(DIST)

## package/deb - default: package/deb/release (output in target/debian/)
package/deb: package/deb/release

## package/deb/debug - build debug Debian package (no optimizations, fast build)
package/deb/debug: build
	@bash scripts/build-deb.sh --binary target/debug/sven --out-dir $(DEB_OUT)

## package/deb/release - build fully optimised release Debian package
package/deb/release: build/release
	@if command -v cargo-deb >/dev/null 2>&1; then \
		echo "Using cargo-deb..."; \
		mkdir -p target/completions; \
		target/release/sven completions bash > target/completions/sven.bash; \
		target/release/sven completions zsh  > target/completions/_sven; \
		target/release/sven completions fish > target/completions/sven.fish; \
		$(CARGO) deb --output $(DEB_OUT) $(CARGO_FLAGS); \
	else \
		echo "cargo-deb not found, using scripts/build-deb.sh..."; \
		bash scripts/build-deb.sh --out-dir $(DEB_OUT); \
	fi

# Checks every precondition (gh, its login, the tag checked out and on GitHub,
# a signing key) before the release build, so a missing one costs seconds.
# Earlier packages of this version are removed first: cargo-deb names its file
# with a Debian revision and build-deb.sh without, and package/deb/debug writes
# the release name, so only a fresh build may be the one that is published.
## package/loop - the npm package as a tarball in target/loop-pkg, stamped
##   with the workspace version (build/loop first); `npm publish` that file.
package/loop: build/loop
	rm -rf target/loop-pkg && mkdir -p target/loop-pkg/stage
	cp -r packages/loop/dist packages/loop/types packages/loop/README.md packages/loop/LICENSE target/loop-pkg/stage/
	node scripts/loop-package.mjs packages/loop/package.json target/loop-pkg/stage/package.json $(VERSION)
	cd target/loop-pkg/stage && npm pack --pack-destination .. --ignore-scripts
	@ls target/loop-pkg/*.tgz

## package/check/builtin-index - the given ARTIFACTS (.deb, .tar.gz or binaries) carry the same built-in content (SL-SPEC-011 BLT-3)
package/check/builtin-index:
	@[ -n "$(ARTIFACTS)" ] || { echo "error: name the artifacts: ARTIFACTS=\"a.deb b.tar.gz\"" >&2; exit 2; }
	bash scripts/check-builtin-index.sh $(ARTIFACTS)

## package/deb/publish - sign the release package and attach it to the GitHub release of v<version> (created if missing; an earlier upload is replaced); needs gh, a GnuPG key and the tag on GitHub (RELEASE_REMOTE, default the remote of RELEASE_REPO)
package/deb/publish:
	@[ -z "$(SUBDIRECTORY)" ] || { echo "error: publish from sven's own repository, not from one that contains it" >&2; exit 1; }
	@bash scripts/publish-deb.sh --check --version $(VERSION) --remote $(RELEASE_REMOTE)
	rm -f $(DEB_OUT)/sven_$(VERSION)[-_]*
	$(MAKE) package/deb/release
	bash scripts/check-builtin-index.sh target/release/sven $(DEB_OUT)/sven_$(VERSION)*_$$(dpkg --print-architecture).deb
	bash scripts/publish-deb.sh --version $(VERSION) --remote $(RELEASE_REMOTE) \
		$(DEB_OUT)/sven_$(VERSION)*_$$(dpkg --print-architecture).deb

# ---------------------------------------------------------------------------
##@ Verify
## Tests, static checks, formal models and benchmarks. Only `test`, `check` and
## `benchmark` run their default set; the other areas are opt-in.

## test - default: workspace unit + integration tests (cargo-nextest), doc tests, then test/features, test/gates
##   (test/e2e, test/harness, test/crate and test/formal are separate)
# --workspace is required: the root Cargo.toml defines both a [workspace] and
# its own [package] (the `sven` binary), so plain `cargo test` here tests
# ONLY that root package - every other crate's own unit tests (sven-core,
# sven-tui, sven-executors, ...) get compiled as library dependencies but
# their #[cfg(test)] modules never run. Confirmed: without --workspace this
# silently skipped 2800+ tests across 26 crates while still exiting 0.
# The unit step runs cargo-nextest with --workspace for the same reason, and the
# doc tests, which nextest does not run, are the doctest step.
test:
	@$(TEST_STEPS) run unit
	@$(TEST_STEPS) run doctest
	$(MAKE) test/features
	$(MAKE) test/gates
	$(MAKE) test/package

## test/features - the feature-off configurations' own tests (see check/features)
test/features:
	@for p in $(FEATURE_OFF_PACKAGES); do \
		echo "nextest -p $$p --no-default-features"; \
		$(CARGO) nextest run -p $$p --no-default-features $(CARGO_FLAGS) --status-level fail || exit 1; \
	done

## test/gates - self-tests of the text gates on scratch trees and Makefiles (bats, no build)
##   Proves the gates fail on bad input, not only pass on this tree.
test/gates:
	@$(TEST_STEPS) run gate-tests

## test/package - the specs of the release publishing script and the two install scripts, against scratch repositories, a fake gh, a fake GitHub and a fake make (bats, no build)
test/package:
	@$(TEST_STEPS) run package

## test/wasm - the portable tests compiled to wasm32 and run on a JavaScript
##   event loop (Node, through wasm-bindgen-test-runner): the kernel's
##   (sven-kernel tests/portable.rs) and a whole agent turn with a tool call
##   (sven-executors tests/portable_session.rs). The same bodies run natively
##   under `cargo test`, so a pass on both is parity. Then the JavaScript
##   face: build/wasm's Node build driving a session against a fake
##   OpenAI-compatible server (crates/wasm/tests/session.mjs). Needs the wasm32 target and wasm-bindgen-cli
##   matching the locked wasm-bindgen; RUSTUP_RUN as for check/wasm.
test/wasm:
	CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUNNER=wasm-bindgen-test-runner \
		$(RUSTUP_RUN) $(CARGO) test $(CARGO_FLAGS) -p sven-kernel --test portable --target wasm32-unknown-unknown --target-dir $(or $(CARGO_TARGET_DIR),target)/wasm
	CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUNNER=wasm-bindgen-test-runner \
		$(RUSTUP_RUN) $(CARGO) test $(CARGO_FLAGS) -p sven-executors --test portable_session --target wasm32-unknown-unknown --target-dir $(or $(CARGO_TARGET_DIR),target)/wasm
	$(MAKE) --no-print-directory build/wasm
	SVEN_WASM_PKG=target/wasm-pkg/node node --test crates/wasm/tests/session.mjs

## test/loop - the npm package's tests in Node (packages/loop/test): the
##   WebAssembly functions, the edit operations against a revision digest,
##   and the components rendered by React and by Preact
##   on a light DOM. Builds the package first (build/loop).
test/loop: build/loop
	cd packages/loop && node --test test/*.test.js

## perf/interaction - SL-SPEC-004 PERF-1: the time to apply one answer's
##   journal entries to a conversation of 10,000 entries (IM-6, bound 16 ms),
##   natively; writes a sven.interaction/1 result to OUT (default
##   target/perf/interaction-native.json). The root's perf framework compares
##   it with a baseline (config/performance.yaml of the repository).
perf/interaction:
	mkdir -p $(dir $(or $(OUT),target/perf/interaction-native.json))
	$(CARGO) run $(LOCKED) --release -q -p sven-interaction --example apply_batch -- $(abspath $(or $(OUT),target/perf/interaction-native.json))

## perf/footprint - the release binary's size, and the wall time and peak
##   memory of `sven --version` and of one headless turn on the mock model, each
##   in an empty home (scripts/perf-footprint.py, `sven.footprint/1`; SL-SPEC-011
##   BLT-5); BIN defaults to target/release/sven, OUT to
##   target/perf/footprint.json, RUNS to 15. Builds the binary first.
perf/footprint: build/release
	python3 scripts/perf-footprint.py --binary $(or $(BIN),target/release/sven) --out $(abspath $(or $(OUT),target/perf/footprint.json)) --runs $(or $(RUNS),15)

## perf/interaction/wasm - perf/interaction through the WebAssembly build in
##   Node (packages/loop/bench/apply-batch.mjs); OUT defaults to
##   target/perf/interaction-wasm.json. Builds the package first (build/loop).
perf/interaction/wasm: build/loop
	mkdir -p $(dir $(or $(OUT),target/perf/interaction-wasm.json))
	cd packages/loop && node bench/apply-batch.mjs $(abspath $(or $(OUT),target/perf/interaction-wasm.json))

## test/wasm/browser - the web build in a real browser: a module Web Worker
##   runs a session, and a tool of its own, against a fake model on the same
##   origin (crates/wasm/tests/browser.mjs, which drives Chrome over its
##   DevTools protocol; no package needed). CHROME names a Chrome or
##   Chromium binary; RUSTUP_RUN as for check/wasm.
test/wasm/browser:
	@test -n "$(CHROME)" || { echo "CHROME names a Chrome or Chromium binary" >&2; exit 1; }
	$(MAKE) --no-print-directory build/wasm
	CHROME="$(CHROME)" SVEN_WASM_PKG=target/wasm-pkg/web node --test crates/wasm/tests/browser.mjs

## test/list - the steps of the tests as JSON (test-list.json, validated); runs nothing
test/list:
	@$(TEST_STEPS) list

## test/step - lists the steps; runs nothing
test/step:
	@$(TEST_STEPS) steps

## test/step/<step> - run one step, JUnit XML in .cache/junit/<step>/ (FILES=<units> CASES=<file of classname TAB name> JUNIT=<dir>)
##   Generated from test-list.json; FILES, CASES and JUNIT are taken from the command line only.
$(TEST_STEP_TARGETS): test/step/%:
	$(call command_line_only,FILES CASES JUNIT)@$(TEST_STEPS) run $* $(if $(JUNIT),--junit $(JUNIT)) $(if $(FILES),--files $(FILES)) $(if $(CASES),--cases $(CASES))

# The end-to-end suites run the debug build.
test/step/e2e test/step/e2e-brain: build

## test/failed - the test cases that failed in the last run of each step, again (read from .cache/junit/)
test/failed:
	@$(TEST_STEPS) failed

## test/all - every step of test/list, unselected; a step that names a resource not given in WITH=<names>
##   (mingw, java, lean, model-server) is listed as not run
test/all: build
	$(call command_line_only,WITH)@$(TEST_STEPS) all $(if $(WITH),--with $(WITH))

## test/crate - lists the per-package test targets; tests nothing
test/crate:
	@bash scripts/make-help.sh test/crate

## test/crate/<package> - run one workspace package's tests (not part of `make test`)
TEST_CRATE_TARGETS := $(addprefix test/crate/,$(CRATE_PACKAGES))
$(TEST_CRATE_TARGETS): test/crate/%:
	$(CARGO) test -p $* $(CARGO_FLAGS)

# End-to-end suites: tests/e2e/<suite>/<NN_name>.bats becomes
# test/e2e/<suite> (the whole directory) and test/e2e/<suite>/<name>.
E2E_SUITES := $(sort $(patsubst tests/e2e/%/,%,$(dir $(wildcard tests/e2e/*/*.bats))))
E2E_SUITE_TARGETS := $(addprefix test/e2e/,$(E2E_SUITES))
E2E_TEST_TARGETS := $(shell ls tests/e2e/*/*.bats 2>/dev/null | sed -E 's|^tests/e2e/([^/]+)/[0-9]+_(.*)\.bats$$|test/e2e/\1/\2|; s|_|-|g')

## test/e2e - default: every end-to-end suite (requires bats-core)
test/e2e: $(E2E_SUITE_TARGETS)

## test/e2e/<suite> - run one end-to-end suite (requires bats-core), e.g. test/e2e/basic
##   The basic suite uses the mock model; hardware-gated tests in 07 self-skip
##   without SVEN_TEST_JLINK=1.
$(E2E_SUITE_TARGETS): test/e2e/%: build
	bats tests/e2e/$*/

## test/e2e/<suite>/<test> - run one bats file of a suite, e.g. test/e2e/basic/cli
$(E2E_TEST_TARGETS): test/e2e/%: build
	bats tests/e2e/$(dir $*)[0-9]*_$(subst -,_,$(notdir $*)).bats

## test/e2e/capture - a real model server answers an agent run; the ATIF record must equal the server's account
##   Needs BRAIN_BIN (a brain binary) and MODELS_DIR (holding Qwen/Qwen3-0.6B); DEVICE is
##   brain's device name (default cpu, which takes minutes: name a GPU for the short run).
##   Exit 3 means a prerequisite is missing and nothing was tested, never a pass.
test/e2e/capture:
	$(CARGO) build $(CARGO_FLAGS) -p sven-sdk --example capture_run
	scripts/e2e/capture.sh "$(BRAIN_BIN)" "$${CARGO_TARGET_DIR:-target}/debug/examples/capture_run" "$(MODELS_DIR)" "$(or $(DEVICE),cpu)"

## test/e2e/presence - client kinds, presence leases against a scripted server, activity events and status, the server's sub-agent limit (SE-CAP-001)
##   The renewal loop runs on tokio's paused clock; the presence route and event uploads go over loopback HTTP.
test/e2e/presence:
	$(CARGO) test $(LOCKED) -p sven-control --lib -- presence:: activity:: capabilities limits:: remote::tests::an_upload_of_v9
	$(CARGO) test $(LOCKED) -p sven-tool-api --lib -- subagent_slots::
	$(CARGO) test $(LOCKED) -p sven-bootstrap --lib -- task_tool::policy::tests::the_hosts_limit
	$(CARGO) test $(LOCKED) -p sven-remote --lib -- presence:: client::presence:: host::upload:: process_tree:: host::tests::presence_is_said host::router::tests::the_servers_subagent_limit

## test/e2e/recovery - what a host, the full-screen UI and a headless run keep in flight, what a restart finds cut off, and which calls may run again (SE-CAP-001)
##   Includes a real `sven rc` host killed outright in the middle of a shell call against a scripted server, started again and told to open the session.
test/e2e/recovery:
	$(CARGO) build $(CARGO_FLAGS) -p sven
	$(CARGO) test $(LOCKED) -p sven-hsm --lib -- capability::retry_tests
	$(CARGO) test $(LOCKED) -p sven-session-store --lib -- inflight::
	$(CARGO) test $(LOCKED) -p sven-frontend --lib -- inflight::
	$(CARGO) test $(LOCKED) -p sven-tui --lib -- session_lifecycle::tests::a_session_cut_off
	$(CARGO) test $(LOCKED) -p sven-remote --lib -- sessions:: host::upload::tests::an_upload_carries
	$(CARGO) test $(LOCKED) --test local_recovery
	$(CARGO) test $(LOCKED) -p sven-capacity --test host_recovery

## test/capacity - lists the capacity-verification targets; tests nothing
test/capacity:
	@bash scripts/make-help.sh test/capacity

# test/capacity/clients: the bench task or capacity fixture a profile's turns run (the sibling
# bench checkout's), and where the binaries are.
CAPACITY_BENCH ?= ../bench
CAPACITY_TASK_OF_WK-003 = $(CAPACITY_BENCH)/tasks/smoke/hello-world
CAPACITY_TASK_OF_WK-005 = $(CAPACITY_BENCH)/tasks/smoke/hello-world
CAPACITY_TASK_OF_WK-007 = $(CAPACITY_BENCH)/capacity/fixtures/wk-007-web-research
CAPACITY_TASK_OF_WK-008 = $(CAPACITY_BENCH)/capacity/fixtures/wk-008-iris-mcp
CAPACITY_TASK_OF_WK-009 = $(CAPACITY_BENCH)/capacity/fixtures/wk-009-documents
CAPACITY_TASK_OF_WK-010 = $(CAPACITY_BENCH)/capacity/fixtures/wk-010-subagents
CAPACITY_TASK ?= $(CAPACITY_TASK_OF_$(CAPACITY_PROFILE))
CAPACITY_TARGET = $(or $(CARGO_TARGET_DIR),target)/debug
# WK-003 .. WK-005 run against a server; WK-007 .. WK-010 are headless turns and need none.
CAPACITY_SERVER_PROFILES = WK-003 WK-004 WK-005

## test/capacity/clients - launch CAPACITY_INSTANCES sven instances of CAPACITY_PROFILE (WK-003 WK-004 WK-005 WK-007..WK-010) for CAPACITY_SECONDS, write the JSON result to CAPACITY_OUT (SE-CAP-001)
##   make test/capacity/clients CAPACITY_PROFILE=WK-003 CAPACITY_INSTANCES=4 CAPACITY_SECONDS=600 \
##     CAPACITY_SERVER=http://127.0.0.1:3000 CAPACITY_LOGINS=<dir of sign-ins> CAPACITY_OUT=<result.json> [CAPACITY_TASK=<bench task dir>]
##   WK-003, WK-004, WK-005 connect to CAPACITY_SERVER with one sign-in YAML per instance in CAPACITY_LOGINS
##   (docs/reference/telemetry.md, Capacity verification); fewer than CAPACITY_INSTANCES is refused before
##   anything starts. The tool never loads the company's servers.
##   WK-007, WK-008, WK-009, WK-010 run headless mock-model turns only: no CAPACITY_SERVER, no CAPACITY_LOGINS;
##   CAPACITY_TASK is the bench capacity fixture (default: the profile's, in CAPACITY_BENCH=../bench).
##   WK-008 also needs CAPACITY_IRIS_MCP=<the isolated iris' MCP endpoint> and CAPACITY_IRIS_KEY_FILE=<file with an API key
##   of its seeded dataset>; without them it is refused (status 2).
##   Profiles with turns: CAPACITY_RATE=<turns a minute> starts turns on schedule (open loop; closed loop without it);
##   CAPACITY_TURNS=<n> ends the hold once every instance has run n turns (CAPACITY_SECONDS is then the most).
##   WK-005 live: CAPACITY_CONVERSATIONS=<dir> says how each instance's person sends a message (one JSON per sign-in).
##   make test/capacity/clients SELF_TEST=1 [CAPACITY_OUT=<file>] runs the offline self-test of every profile
##   (scripted server, stub web and scripted MCP server on loopback; the bench task and fixtures are the sibling
##   checkout's) and copies its results to CAPACITY_OUT. make reports any failed recipe as status 2; run
##   target/debug/sven-capacity-clients itself for its own statuses (0 written, 1 tool failed, 2 refused).
ifeq ($(SELF_TEST),1)
test/capacity/clients: build
	$(CARGO) build $(CARGO_FLAGS) -p sven-capacity
	rm -f $(CAPACITY_TARGET)/capacity-self-test.json
	$(CARGO) test $(CARGO_FLAGS) -p sven-capacity --test self_test
	$(if $(CAPACITY_OUT),mkdir -p $(dir $(CAPACITY_OUT)) && cp $(CAPACITY_TARGET)/capacity-self-test.json $(CAPACITY_OUT))
else
CAPACITY_SERVER_REQUIRED = $(if $(filter $(CAPACITY_PROFILE),$(CAPACITY_SERVER_PROFILES)),CAPACITY_SERVER CAPACITY_LOGINS)
CAPACITY_IRIS_REQUIRED = $(if $(filter WK-008,$(CAPACITY_PROFILE)),CAPACITY_IRIS_MCP CAPACITY_IRIS_KEY_FILE)
CAPACITY_REQUIRED = CAPACITY_PROFILE CAPACITY_INSTANCES CAPACITY_SECONDS CAPACITY_OUT $(CAPACITY_SERVER_REQUIRED) $(CAPACITY_IRIS_REQUIRED)
test/capacity/clients: build
	@$(foreach v,$(CAPACITY_REQUIRED),$(if $($(v)),,echo "test/capacity/clients: $(v) is required (or SELF_TEST=1)" >&2; exit 2;))
	$(CARGO) build $(CARGO_FLAGS) -p sven-capacity
	$(CAPACITY_TARGET)/sven-capacity-clients --profile "$(CAPACITY_PROFILE)" --instances "$(CAPACITY_INSTANCES)" \
		--seconds "$(CAPACITY_SECONDS)" --out "$(CAPACITY_OUT)" --sven "$(CAPACITY_TARGET)/sven" \
		$(if $(CAPACITY_SERVER),--server "$(CAPACITY_SERVER)") $(if $(CAPACITY_LOGINS),--logins "$(CAPACITY_LOGINS)") \
		$(if $(CAPACITY_TASK),--task "$(CAPACITY_TASK)") \
		$(if $(CAPACITY_IRIS_MCP),--iris-mcp "$(CAPACITY_IRIS_MCP)") $(if $(CAPACITY_IRIS_KEY_FILE),--iris-key-file "$(CAPACITY_IRIS_KEY_FILE)") \
		$(if $(CAPACITY_CONVERSATIONS),--conversations "$(CAPACITY_CONVERSATIONS)") \
		$(if $(CAPACITY_RATE),--rate-per-minute "$(CAPACITY_RATE)") $(if $(CAPACITY_TURNS),--turns "$(CAPACITY_TURNS)")
endif

## test/e2e/basic/deferred - the basic suite with every invocation run under --tool-disclosure deferred (requires bats-core)
test/e2e/basic/deferred: build
	SVEN_E2E_TOOL_DISCLOSURE=deferred bats tests/e2e/basic/

## test/e2e/basic/instructions-deferred - the basic suite with every invocation run under --skill-disclosure, --subagent-disclosure and --knowledge-disclosure deferred (requires bats-core)
test/e2e/basic/instructions-deferred: build
	SVEN_E2E_INSTRUCTION_DISCLOSURE=deferred bats tests/e2e/basic/

## test/e2e/basic/demote - the basic suite with every invocation run under --context-assembly demote (requires bats-core)
test/e2e/basic/demote: build
	SVEN_E2E_CONTEXT_ASSEMBLY=demote bats tests/e2e/basic/

# Harness suites run capped (HARNESS_JOBS build jobs, 4 test threads) so they
# stay light on a shared machine. Each suite's cargo invocation differs, so
# they are written out rather than generated.
HARNESS_JOBS ?= 4
HARNESS_TEST = $(CARGO) test $(LOCKED) --jobs $(HARNESS_JOBS)
HARNESS_TARGETS := test/harness/spec test/harness/runtime \
                   test/harness/sdk test/harness/cli

## test/harness - default: every harness suite below, on mock models only (opt-in: not part of `make test`)
test/harness: $(HARNESS_TARGETS)

## test/harness/spec - the harness workflow language: sven-harness-spec
test/harness/spec:
	$(HARNESS_TEST) -p sven-harness-spec -- --test-threads=4

## test/harness/runtime - harness runtime: sven-harness-runtime
test/harness/runtime:
	$(HARNESS_TEST) -p sven-harness-runtime -- --test-threads=4

## test/harness/sdk - harness through the SDK: run, replay, authz, children and the 1000-run stress test
test/harness/sdk:
	$(HARNESS_TEST) -p sven-sdk --test it -- --test-threads=4 harness_run:: harness_replay:: harness_authz:: harness_host_policy:: harness_item_checkpoints:: harness_children:: harness_stress::

## test/harness/cli - the `sven harness` command line, against a loopback scripted model server
test/harness/cli:
	$(HARNESS_TEST) -p sven --test harness_cli --test harness_production --test harness_suspension --test harness_views --test harness_cli_outputs --test harness_isolation --test harness_model_roles -- --test-threads=4

## test/e2e/delegation - lists the delegation checks; runs nothing
test/e2e/delegation:
	@bash scripts/make-help.sh test/e2e/delegation

## test/e2e/delegation/local-model - OPT-IN: a real delegated coding task on a model server you already run
##   A scripted parent delegates the repair of a failing test, through the task tool, to a sub-agent on a
##   DeepSeek-compatible or brain endpoint; the repository's own tests judge the result. Needs
##   ENDPOINT=<url> and MODEL=<name> (and optionally KEY_FILE=<file>, DRIVER=<id>, default deepseek, and
##   NO_THINKING=1 for a Qwen3 behind brain); refuses
##   with exit 2 without them. Nothing is pulled or started. Not part of any default target.
DRIVER ?= deepseek
KEY_FILE ?=
test/e2e/delegation/local-model: build
	@test -n "$(ENDPOINT)" || { echo "test/e2e/delegation/local-model: pass ENDPOINT=<url> MODEL=<name> of a model server you are already running"; exit 2; }
	bash tests/e2e/delegation/local-model.sh --endpoint $(ENDPOINT) --model $(MODEL) --driver $(DRIVER) $(if $(KEY_FILE),--key-file $(KEY_FILE)) $(if $(NO_THINKING),--no-thinking)

## test/formal - default: test/formal/tla and test/formal/lean (not part of `make test`)
# Not part of `make check`: the models need a JRE and a pinned 2 MB download,
# the proofs a pinned Lean toolchain, and `check` is the inner loop. See
# formal/README.md.
test/formal: test/formal/tla test/formal/lean

## test/formal/tla - machine-check the TLA+ models of the kernel and the goal protocol (needs a JRE)
# Several of them are EXPECTED to fail -- they pin down designs the engine
# rejected -- so the runner compares each model against the outcome the suite
# declares for it rather than against TLC's exit code.
test/formal/tla:
	bash formal/run-tla.sh

## test/formal/lean - build the Lean proofs of the goal policy and audit their axioms (needs lake)
test/formal/lean:
	bash formal/run-lean.sh

## check - default: check/fmt, check/gates, check/arch, check/features, check/clippy, check/doc
# In that order on purpose: a rustfmt drift, a baked-in machine path or an
# illegal crate edge should fail in seconds, not after a full workspace lint.
# Every gate below is reachable from HERE, not only from an installed git
# hook -- a check that lives only in `make hooks/install` enforces nothing on a
# fresh clone that never ran it.
check: check/fmt check/gates check/arch check/features check/wasm check/windows check/clippy check/doc

## check/fmt - rustfmt shape, checked not applied (`make fmt` fixes it)
# First, because it is the cheapest thing that can fail and the least
# interesting to argue about. Briefly a script with an exception list, while
# a concurrent change held the last few unformatted files; that list reached
# zero and the script went with it.
check/fmt:
	$(CARGO) fmt --all -- --check

# cargo_no_warnings(<cargo command and args>, <args after them>): run cargo,
# then fail if the log holds any warning at all. Manifest lints are warnings
# that -D warnings does not promote, so the log is the only place they show;
# scripts/gates/cargo-warnings.sh counts both shapes.
# clippy_no_warnings(<cargo selection args>): clippy over all targets with
# -D warnings, through cargo_no_warnings.
CLIPPY_LOG = $(or $(CARGO_TARGET_DIR),target)/clippy-warnings.log
define cargo_no_warnings
mkdir -p $(dir $(CLIPPY_LOG)); \
$(RUSTUP_RUN) $(CARGO) $(1) $(CARGO_FLAGS) --message-format=short $(2) >$(CLIPPY_LOG) 2>&1; st=$$?; \
cat $(CLIPPY_LOG); [ $$st -eq 0 ] || exit $$st; \
w=$$(scripts/gates/cargo-warnings.sh $(CLIPPY_LOG)); \
if [ -n "$$w" ]; then echo "cargo warnings:" >&2; echo "$$w" >&2; exit 1; fi
endef
clippy_no_warnings = $(call cargo_no_warnings,clippy $(1) --all-targets,-- -D warnings)

## check/features - the feature-off configurations build and lint clean: the
##   minimal assemblies (sven-bootstrap and sven-sdk without default features)
##   and the crates with feature-gated transports and media. The workspace
##   build unifies every feature on, so nothing else would ever compile them.
##   Then the `sven` binary's `minimal` profile (the portable headless build
##   CI cross-compiles). One package per run: features unify across the
##   packages of a run.
FEATURE_OFF_PACKAGES = sven-model-drivers sven-tools-fs sven-tools-gdb sven-bootstrap sven-sdk sven-tui
check/features:
	@for p in $(FEATURE_OFF_PACKAGES); do \
		echo "clippy -p $$p --no-default-features"; \
		$(call clippy_no_warnings,-p $$p --no-default-features) || exit 1; \
	done
	@echo "clippy -p sven --no-default-features --features minimal"
	@$(call clippy_no_warnings,-p sven --no-default-features --features minimal)

## check/wasm - the browser-portable core builds for wasm32-unknown-unknown: the
##   event vocabulary, the HSM kernel and its runtime, the machines, the
##   control protocol, the model interface and its HTTP drivers, the turn
##   that streams a model call, and the executors that run a session.
##   A browser session runs this same code, so a dependency that cannot reach
##   a browser (an OS thread, a socket, OS randomness) fails here, not later,
##   and so does any warning. Needs `rustup target add wasm32-unknown-unknown`.
##   Its own target dir: the wasm build must not invalidate the native one.
WASM_PACKAGES = sven-rt sven-plan-model sven-loop-wasm sven-vocab sven-hsm sven-machines sven-control sven-kernel sven-model sven-model-drivers sven-turn sven-decision sven-executors sven-wasm
WASM_PACKAGE_ARGS = $(foreach p,$(WASM_PACKAGES),-p $(p))
check/wasm:
	@if ! $(RUSTUP_RUN) rustc --print sysroot | xargs -I{} test -d {}/lib/rustlib/wasm32-unknown-unknown; then \
		echo "check/wasm: the wasm32-unknown-unknown target is not installed; run: rustup target add wasm32-unknown-unknown" >&2; exit 1; \
	fi
	@$(call cargo_no_warnings,check $(WASM_PACKAGE_ARGS) --target wasm32-unknown-unknown --target-dir $(or $(CARGO_TARGET_DIR),target)/wasm,)

## check/windows - the workspace compiles for Windows with no warning at all:
##   clippy over every target as check/clippy, then the libraries and binaries
##   alone, as a Windows `cargo check` builds them. Code, imports and
##   dependencies that only Unix or Linux uses fail here rather than on a
##   Windows runner: cargo's `unused dependency` lint, like the compiler,
##   judges one target platform, and check/gates/unused-deps sees no cfg.
##   Cross-checked for x86_64-pc-windows-gnu; needs `rustup target add
##   x86_64-pc-windows-gnu` and the MinGW-w64 C compiler
##   (x86_64-w64-mingw32-gcc; Debian/Ubuntu: gcc-mingw-w64-x86-64) for the C
##   that ring, SQLite and Opus build. Its own target dir.
WINDOWS_TARGET = x86_64-pc-windows-gnu
WINDOWS_TARGET_ARGS = --target $(WINDOWS_TARGET) --target-dir $(or $(CARGO_TARGET_DIR),target)/windows
check/windows:
	@if ! $(RUSTUP_RUN) rustc --print sysroot | xargs -I{} test -d {}/lib/rustlib/$(WINDOWS_TARGET); then \
		echo "check/windows: the $(WINDOWS_TARGET) target is not installed; run: rustup target add $(WINDOWS_TARGET)" >&2; exit 1; \
	fi
	@if ! command -v x86_64-w64-mingw32-gcc >/dev/null; then \
		echo "check/windows: x86_64-w64-mingw32-gcc is not installed; install MinGW-w64 (Debian/Ubuntu: apt install gcc-mingw-w64-x86-64)" >&2; exit 1; \
	fi
	@echo "clippy --workspace --target $(WINDOWS_TARGET)"
	@$(call clippy_no_warnings,--workspace $(WINDOWS_TARGET_ARGS))
	@echo "check --workspace --target $(WINDOWS_TARGET)"
	@$(call cargo_no_warnings,check --workspace $(WINDOWS_TARGET_ARGS),)

## check/clippy - lint the workspace, warnings are errors (compiler, clippy and
##   cargo's manifest lints such as `unused dependency`, which -D warnings does not
##   turn into errors and which carry no file:line prefix)
check/clippy:
	@$(call clippy_no_warnings,--workspace)

## check/doc - rustdoc builds for the workspace with every intra-doc link
##   resolving (rustdoc stops documenting a crate at its first broken link, so
##   an unchecked one hides every later one)
check/doc:
	RUSTDOCFLAGS="-D rustdoc::broken_intra_doc_links" $(CARGO) doc --no-deps --workspace $(CARGO_FLAGS)

## check/arch - enforce architecture.toml (crate tiers, dead deps, module cycles and
##   tiers inside crates, file-size ratchet, and the `minimal` profile's forbidden crates)
check/arch:
	$(CARGO) run $(CARGO_FLAGS) -q -p xtask -- arch
	$(CARGO) run $(CARGO_FLAGS) -q -p xtask -- arch --profile minimal

# Text gates: scripts/gates/check-<gate>.sh is the target check/gates/<gate>.
# A gate that needs flags would be an explicit override of its generated rule.
GATE_NAMES := $(patsubst scripts/gates/check-%.sh,%,$(wildcard scripts/gates/check-*.sh))
GATE_TARGETS := $(addprefix check/gates/,$(GATE_NAMES))

## check/gates - default: every text gate below. Together they cost well under a second.
check/gates: $(GATE_TARGETS)

## check/gates/<gate> - run scripts/gates/check-<gate>.sh alone (one target per script)
##   Each script's header says what it enforces.
$(GATE_TARGETS): check/gates/%: scripts/gates/check-%.sh
	bash $<

# ── Benchmark targets ─────────────────────────────────────────────────────────
# Run sven against Terminal-Bench 2.0 via Harbor and generate a Markdown report.
#
# Prerequisites:
#   pip install -r benchmarks/requirements.txt   (installs harbor + jinja2)
#   OPENROUTER_API_KEY                           (required for the default free model)
#   ANTHROPIC_API_KEY / OPENAI_API_KEY / ...       (whichever key the model needs)
#
# Override options:
#   MODEL                - model string (default: openrouter/openrouter/free)
#                          e.g.: make benchmark MODEL=anthropic/claude-sonnet-4-6
#   HARBOR_CONCURRENCY   - parallel Harbor workers (default: 4)
#   SVEN_BENCH_TIMEOUT   - per-task timeout in seconds (default: 1800)
#   HARBOR_FLAGS         - any extra flags passed verbatim to 'harbor run'

HARBOR_CONCURRENCY  ?= 4
SVEN_BENCH_TIMEOUT  ?= 1800
HARBOR_FLAGS        ?=
MUSL_TARGET         := x86_64-unknown-linux-musl
SVEN_BIN_PATH       := $(CURDIR)/target/$(MUSL_TARGET)/release/sven
MODEL               ?= openrouter/openrouter/free

## benchmark/build - build a static musl binary for use inside benchmark containers
benchmark/build:
	@if ! rustup target list --installed | grep -q "$(MUSL_TARGET)"; then \
	    echo "Adding Rust target $(MUSL_TARGET)..."; \
	    rustup target add $(MUSL_TARGET); \
	fi
	@if ! command -v musl-gcc >/dev/null 2>&1; then \
	    echo "musl-gcc not found. Installing musl-tools..."; \
	    sudo apt-get install -y musl-tools; \
	fi
	$(CARGO) build --release --target $(MUSL_TARGET) $(CARGO_FLAGS)
	@echo "Static binary: $(SVEN_BIN_PATH)"
	@file $(SVEN_BIN_PATH)

## benchmark - default: benchmark/build, benchmark/terminal-bench, then a report
benchmark: benchmark/build benchmark/terminal-bench
	@python3 benchmarks/report.py target/benchmark > target/benchmark/report.md
	@echo ""
	@echo "Report written to target/benchmark/report.md"
	@echo "Preview:"; echo ""; head -40 target/benchmark/report.md

## benchmark/terminal-bench - run Terminal-Bench 2.0 via Harbor (requires harbor)
benchmark/terminal-bench: benchmark/build
	@command -v harbor >/dev/null 2>&1 || { \
	    echo "harbor not found."; \
	    echo "Install it with: pip install -r benchmarks/requirements.txt"; \
	    exit 1; }
	@mkdir -p target/benchmark
	@# Create a 'docker' shim that calls 'sudo docker', placed first on PATH
	@# so Harbor's hardcoded "docker compose ..." invocations go through sudo.
	@mkdir -p target/benchmark/.bin
	@printf '#!/bin/sh\nexec sudo -E docker "$$@"\n' > target/benchmark/.bin/docker
	@chmod +x target/benchmark/.bin/docker
	PATH=$(CURDIR)/target/benchmark/.bin:$$PATH \
	SVEN_BIN_PATH=$(SVEN_BIN_PATH) \
	SVEN_BENCH_TIMEOUT=$(SVEN_BENCH_TIMEOUT) \
	SVEN_MODEL=$(MODEL) \
	harbor run \
	    -d terminal-bench@2.0 \
	    --agent-import-path benchmarks.sven_agent:SvenInstalledAgent \
	    -o target/benchmark/terminal-bench \
	    -n $(HARBOR_CONCURRENCY) \
	    -k 1 \
	    $(HARBOR_FLAGS)

## test/benchmarks - the Harbor adapter's pure helpers (python3 unittest; imports no harbor)
test/benchmarks:
	python3 -I -m unittest discover -s benchmarks -p 'test_*.py'

## benchmark/report - regenerate report from existing result files
benchmark/report:
	@[ -d target/benchmark ] || { \
	    echo "No benchmark results found. Run 'make benchmark' first."; \
	    exit 1; }
	@python3 benchmarks/report.py target/benchmark > target/benchmark/report.md
	@cat target/benchmark/report.md

## benchmark/ledger - token-ledger baseline: replay fixed scenarios against the mock provider and write per-scenario ledger summaries plus a report naming the sven commit; OUT=DIR chooses where (default: outside the repository), DISCLOSURE=full|deferred picks the tool disclosure mode measured, INSTRUCTIONS=full|deferred the skill, subagent and knowledge listings, ASSEMBLY=off|demote the context assembly
benchmark/ledger: build
	@bash benchmarks/ledger/run.sh $(if $(OUT),--out $(OUT),) $(if $(DISCLOSURE),--tool-disclosure $(DISCLOSURE),) $(if $(INSTRUCTIONS),--instruction-disclosure $(INSTRUCTIONS),) $(if $(ASSEMBLY),--context-assembly $(ASSEMBLY),)

## benchmark/ablation - ablation benchmark: every suite under every variant of benchmarks/ablation/matrix.yaml for several seeds with a scripted model, also with a model that fetches what shortened results left out; raw records and a JSON + Markdown report go to OUT (default: outside the repository); SEEDS=N, SUITES=a,b, VARIANTS=A,B, BRAIN_URL=URL and TRAINED_MODEL=ID narrow or extend a run
benchmark/ablation: build
	@cargo build $(CARGO_FLAGS) -p sven-ablation
	@bash benchmarks/ablation/run --out $(or $(OUT),$(or $(TMPDIR),/tmp)/sven-ablation) --fallback-probe --recovery \
	    $(if $(SEEDS),--seeds $(SEEDS),) $(if $(SUITES),--suites $(SUITES),) \
	    $(if $(VARIANTS),--variants $(VARIANTS),) $(if $(BRAIN_URL),--brain-url $(BRAIN_URL),) \
	    $(if $(TRAINED_MODEL),--trained-model $(TRAINED_MODEL),)

# ---------------------------------------------------------------------------
##@ Documentation
## The documentation publication, the user manual and the papers.

NODE ?= node
DOCS_PUBLISHER ?= tools/docs-publisher/docs-publisher.mjs

## docs/shots - render the terminal's gallery of demo screenshots (SL-SPEC-012 VQ-7; invented sessions, no model called) into target/shots/*.webp; SHOT=name: only shots whose name contains it
docs/shots:
	$(CARGO) test $(CARGO_FLAGS) -p sven-tui --lib demo_shots -- --ignored --exact app::demo_shots::demo_shots
	scripts/shots.sh target/shots $(SHOT)

## docs/shots/readme - render the gallery and copy the shots the README and the guides show into docs/images/*.webp
docs/shots/readme: docs/shots
	cp target/shots/08-release-review-160x45.webp docs/images/sven-review.webp
	cp target/shots/01-release-work-120x30.webp docs/images/sven-release-gate.webp
	cp target/shots/03-release-changes-120x30.webp docs/images/sven-changes.webp
	cp target/shots/04-hardening-work-120x30.webp docs/images/sven-hardening.webp
	cp target/shots/06-attention-120x30.webp docs/images/sven-attention.webp
	cp target/shots/07-library-120x30.webp docs/images/sven-library.webp
	cp target/shots/11-two-chats-160x45.webp docs/images/sven-two-chats.webp
	cp target/shots/10-turn-menu-120x30.webp docs/images/sven-menu.webp
	cp target/shots/09-test-log-box-160x45.webp docs/images/sven-result-box.webp

# The publication in build/docs is what the website imports. The manual and the
# PDF are cut from it, in the navigation order of docs/manifest.yaml.
DOCS_OUT := build/docs
MANUAL_SECTIONS ?= Getting started,Guides,Concepts,Reference,Examples
# Generated manuals go where the build output goes: CARGO_TARGET_DIR when it is set
# (a shared build tree), else target/.
DOCS_TARGET := $(or $(CARGO_TARGET_DIR),target)/docs
MANUAL_MD := $(DOCS_TARGET)/sven-user-guide.md

# The vendored publisher is pinned by its checksum unless DOCS_PUBLISHER is
# overridden on the command line (to try a newer build of it).
_docs-publisher-pin:
	@$(if $(filter command line,$(origin DOCS_PUBLISHER)),true,\
	  cd tools/docs-publisher && sha256sum -c docs-publisher.mjs.sha256 >/dev/null)

## docs - default: build the single-file user manual (docs/sven-user-guide.md under CARGO_TARGET_DIR, else target/); MANUAL_SECTIONS selects the navigation sections it contains
docs: docs/build
	@mkdir -p $(DOCS_TARGET)
	@$(NODE) scripts/docs-manual.mjs --dir $(DOCS_OUT) --out $(MANUAL_MD) --sections "$(MANUAL_SECTIONS)"

## docs/build - build the documentation publication in build/docs (offline; no Rust build, no downloads)
docs/build: _docs-publisher-pin
	@$(NODE) $(DOCS_PUBLISHER) build --root . --manifest docs/manifest.yaml --out $(DOCS_OUT)
	@$(NODE) $(DOCS_PUBLISHER) verify --dir $(DOCS_OUT)

## docs/check - build twice and compare, check coverage, links and anchors, then cut the manual from the result
docs/check: _docs-publisher-pin
	@$(NODE) $(DOCS_PUBLISHER) check --root . --manifest docs/manifest.yaml
	@$(MAKE) --no-print-directory docs

## docs/clean - remove the generated documentation output
docs/clean:
	rm -rf $(DOCS_OUT) $(DOCS_TARGET)/sven-user-guide.md $(DOCS_TARGET)/sven-user-guide.pdf

## docs/pdf - build the PDF user manual (requires pandoc + a LaTeX distribution)
docs/pdf: docs
	@command -v pandoc >/dev/null 2>&1 || { \
		echo "Error: pandoc is not installed."; \
		echo "Install it with: sudo apt install pandoc texlive-xetex texlive-fonts-recommended"; \
		exit 1; \
	}
	pandoc $(MANUAL_MD) \
		--metadata-file=docs/metadata.yaml \
		--resource-path=$(DOCS_OUT) \
		--pdf-engine=xelatex \
		--toc \
		--toc-depth=2 \
		--number-sections \
		--highlight-style=tango \
		-o $(DOCS_TARGET)/sven-user-guide.pdf
	@echo "PDF guide written to $(DOCS_TARGET)/sven-user-guide.pdf"

PAPER_DIRS := $(patsubst %/Makefile,%,$(wildcard papers/*/Makefile))
PAPER_TARGETS := $(addsuffix /pdf,$(PAPER_DIRS))

## papers - default: papers/pdf (every paper's PDF; see papers/paper.mk)
papers: papers/pdf

## papers/pdf - build every paper's PDF
papers/pdf: $(PAPER_TARGETS)

## papers/<name> - build that paper's PDF (same as papers/<name>/pdf)
$(PAPER_DIRS): %: %/pdf

## papers/<name>/pdf - build one paper's PDF
$(PAPER_TARGETS): papers/%/pdf:
	$(MAKE) -C papers/$*

# ---------------------------------------------------------------------------
##@ Release and site
## Everything here changes something outside the working tree (tags, GitHub,
## the production site). The `release` and `site` areas only list their targets.

## release - lists the release targets; does nothing (package/dist builds the artifacts, build/release the binary)
release:
	@bash scripts/make-help.sh release

## release/publish - push HEAD and the tag v<version> to RELEASE_REMOTE, then package/deb/publish
##   The pushed tag starts the GitHub Actions release workflow, which attaches
##   the dist/ artifacts to the same release.
release/publish:
	@[ -z "$(SUBDIRECTORY)" ] || { echo "error: publish from sven's own repository, not from one that contains it" >&2; exit 1; }
	@test -n "$(RELEASE_REMOTE)" || { echo "release/publish: no git remote points at github.com/$(RELEASE_REPO); add one, or name it with RELEASE_REMOTE=<remote>" >&2; exit 2; }
	git push $(RELEASE_REMOTE) HEAD "$(TAG)"
	$(MAKE) package/deb/publish

# A project kept in a directory of a larger repository has its release tags
# named after that directory (sven/v1.2.3); in its own repository they are v1.2.3.
SUBDIRECTORY := $(notdir $(patsubst %/,%,$(shell git rev-parse --show-prefix 2>/dev/null)))
RELEASE_TAG = $(if $(SUBDIRECTORY),$(SUBDIRECTORY)/)v$(VERSION)

# Everything a bump needs, checked before any file is touched.
_release/preflight:
	@command -v bump2version >/dev/null 2>&1 || \
		{ echo "error: bump2version not found - install it with 'pip install bump2version'"; exit 1; }
	@[ -z "$$(git status --porcelain --untracked-files=no)" ] || \
		{ echo "error: uncommitted changes (see git status); a release commit holds only the bump"; exit 1; }
	@grep -q '^## \[Unreleased\]$$' CHANGELOG.md || \
		{ echo "error: CHANGELOG.md has no '## [Unreleased]' section to release"; exit 1; }
	@awk '/^## \[Unreleased\]$$/ { on = 1; next } /^## \[/ { on = 0 } on && /^- / { found = 1 } END { exit !found }' CHANGELOG.md || \
		{ echo "error: CHANGELOG.md's '## [Unreleased]' section has no entries; there is nothing to release"; exit 1; }

## release/patch - bump the patch version, date the CHANGELOG section, commit and tag v<version> (local only; release/publish pushes)
release/patch: _release/preflight $(RELEASE_CHECKS) $(RELEASE_TESTS)
	bump2version --no-commit --no-tag patch
	$(MAKE) _release/finalize

## release/minor - bump the minor version, date the CHANGELOG section, commit and tag v<version> (local only)
release/minor: _release/preflight $(RELEASE_CHECKS) $(RELEASE_TESTS)
	bump2version --no-commit --no-tag minor
	$(MAKE) _release/finalize

## release/major - bump the major version, date the CHANGELOG section, commit and tag v<version> (local only)
release/major: _release/preflight $(RELEASE_CHECKS) $(RELEASE_TESTS)
	bump2version --no-commit --no-tag major
	$(MAKE) _release/finalize

# A sub-make, so VERSION and TAG are the bumped ones. The Unreleased entries
# become the version's section under a fresh, empty Unreleased heading; the tag
# is made last, on the commit that holds all of it. Cargo.lock takes the
# workspace's new version and nothing else.
_release/finalize:
	sed -i 's/^## \[Unreleased\]$$/## [Unreleased]\n\n## [$(VERSION)] - '"$$(date -u +%F)"'/' CHANGELOG.md
	$(CARGO) update --workspace --offline
	git commit -m "chore: release $(TAG)" -- .bumpversion.cfg Cargo.toml Cargo.lock site/package.json CHANGELOG.md
	git tag -a "$(RELEASE_TAG)" -m "Release $(TAG)"

## site - lists the site targets; does nothing (released with sven, at sven's version; the infrastructure repository deploys it)
site:
	@bash scripts/make-help.sh site

## site/build - build the sven-site Docker image, labelled with its version and commit
site/build:
	$(MAKE) -C site build


## site/serve - serve the site locally on http://localhost:3000
site/serve:
	$(MAKE) -C site serve

# ---------------------------------------------------------------------------
##@ Samples and tooling
## Standalone sample applications, git hooks, formatting and housekeeping.

# A sample is a standalone APPLICATION built on the public `sven-sdk` facade,
# living in samples/<category>/<name>/. Unlike sibling repos, samples here ARE
# built and tested with the workspace: one depends only on the SDK, so it costs
# almost nothing, and excluding it is how a sample rots into something that no
# longer compiles against the framework it demonstrates.
#
#   make samples
#   make samples/study/svf/build
#   make samples/study/svf/run ARGS="--errata real"
#
# `build` and `run` are separate and `run` does NOT invoke cargo: a built sample
# is an ordinary binary, and a `run` that shelled out to cargo would make the
# toolchain a runtime dependency of every demonstration. The cost is that `run`
# cannot notice a stale binary, so it prints what it executes and when that file
# was built.
SAMPLE_PROFILE ?= release
SAMPLE_CARGO_FLAGS = $(if $(filter release,$(SAMPLE_PROFILE)),--release,)
ARGS ?=

# samples/<a>/<b> -> package `sample-<a>-<b>`. check/gates/samples enforces it.
sample_pkg = sample-$(subst /,-,$(1))

## samples - lists the samples and how to build and run them; builds nothing
samples:
	@echo "Samples (make samples/<path>/{build,run}):"
	@find samples -mindepth 3 -maxdepth 3 -name Cargo.toml 2>/dev/null \
		| sed -E 's|^samples/(.*)/Cargo\.toml$$|\1|' | sort | while read -r s; do \
			printf '  %-28s %s\n' "$$s" \
				"$$(sed -n 's/^description = "\(.*\)"/\1/p' "samples/$$s/Cargo.toml" | head -1)"; \
		done

SAMPLE_PATHS := $(patsubst samples/%/Cargo.toml,%,$(wildcard samples/*/*/Cargo.toml))
SAMPLE_CATEGORIES := $(sort $(patsubst %/,%,$(dir $(SAMPLE_PATHS))))
SAMPLE_CATEGORY_TARGETS := $(addprefix samples/,$(SAMPLE_CATEGORIES))
SAMPLE_NAME_TARGETS := $(addprefix samples/,$(SAMPLE_PATHS))
SAMPLE_BUILD_TARGETS := $(addsuffix /build,$(SAMPLE_NAME_TARGETS))
SAMPLE_RUN_TARGETS := $(addsuffix /run,$(SAMPLE_NAME_TARGETS))

## samples/<category> - lists the samples of a category; builds nothing
$(SAMPLE_CATEGORY_TARGETS):
	@bash scripts/make-help.sh $@

## samples/<category>/<name> - lists a sample's actions (build, run); does nothing
$(SAMPLE_NAME_TARGETS):
	@bash scripts/make-help.sh $@

## samples/<category>/<name>/build - build one sample, e.g. samples/study/svf/build
$(SAMPLE_BUILD_TARGETS): samples/%/build:
	$(CARGO) build $(CARGO_FLAGS) $(SAMPLE_CARGO_FLAGS) -p $(call sample_pkg,$*)

## samples/<category>/<name>/run - run a built sample; ARGS="..." is passed through
$(SAMPLE_RUN_TARGETS): samples/%/run:
	@bin="target/$(SAMPLE_PROFILE)/$(call sample_pkg,$*)"; \
	if [ ! -x "$$bin" ]; then \
		echo "error: $$bin does not exist - run 'make samples/$*/build' first"; exit 1; \
	fi; \
	echo "running $$bin (built $$(date -r "$$bin" '+%Y-%m-%d %H:%M:%S'))"; \
	exec "$$bin" $(ARGS)

## hooks - lists the hook targets; installs nothing
hooks:
	@bash scripts/make-help.sh hooks

## hooks/install - install this repo's git pre-commit hooks (one-time per clone;
##   writes outside version control, so it is never automatic).
##   Prefers the `pre-commit` framework, since .pre-commit-config.yaml
##   carries the same gates plus rustfmt/clippy/ASCII hygiene; falls
##   back to scripts/hooks/pre-commit, which needs only bash and git.
##   Refuses to clobber a hook it did not write.
hooks/install:
	@if [ -e .git/hooks/pre-commit ] && ! grep -q 'scripts/gates/check-no-machine-paths.sh' .git/hooks/pre-commit \
	   && ! grep -q 'pre-commit' .git/hooks/pre-commit; then \
	    echo "error: .git/hooks/pre-commit exists and was not installed by this repo."; \
	    echo "       Inspect it, then remove it and re-run 'make hooks/install'."; \
	    exit 1; \
	fi
	@if command -v pre-commit >/dev/null 2>&1; then \
	    pre-commit install; \
	    echo "installed: .git/hooks/pre-commit (pre-commit framework, .pre-commit-config.yaml)"; \
	else \
	    install -m 755 scripts/hooks/pre-commit .git/hooks/pre-commit; \
	    echo "installed: .git/hooks/pre-commit (standalone; 'pip install pre-commit' for the full set)"; \
	fi

## fmt - format all code (the bare leaf: one action; `check/fmt` is its checking twin)
fmt:
	$(CARGO) fmt --all

## clean - remove build artefacts
clean:
	$(CARGO) clean
	rm -rf target/debian target/debian-staging target/completions $(DOCS_TARGET) target/benchmark $(DIST)
	rm -rf packages/loop/dist packages/loop/wasm packages/loop/LICENSE

## help - show every target as a tree, grouped by section
help:
	@bash scripts/make-help.sh

# ---------------------------------------------------------------------------
##@ Generated files
## Committed files that are derived from other sources; each rewrites them in place.

## generate - lists the generators; rewrites nothing
generate:
	@bash scripts/make-help.sh generate

## generate/config - lists the configuration generators; rewrites nothing
generate/config:
	@bash scripts/make-help.sh generate/config

## generate/config/golden - rewrite the golden records of the configuration fixtures (review the diff)
##   The frontend's config_golden test (test/crate/sven-frontend) only checks them.
generate/config/golden:
	$(CARGO) test $(LOCKED) --jobs $(HARNESS_JOBS) -p sven-frontend --test config_golden -- --ignored --exact write_the_golden_records

## generate/docs - lists the documentation generators; rewrites nothing
generate/docs:
	@bash scripts/make-help.sh generate/docs

## generate/docs/keys - rewrite docs/reference/keys.md from the terminal's key map (crates/tui/src/keymap/table.rs)
##   The key_reference test (test/crate/sven-tui) only checks it.
generate/docs/keys:
	$(CARGO) test $(LOCKED) -p sven-tui --test key_reference -- --ignored --exact write_the_key_reference

## generate/harness - lists the harness language generators; rewrites nothing
generate/harness:
	@bash scripts/make-help.sh generate/harness

## generate/harness/plan-view-schema - rewrite crates/harness-spec/schema/plan-view.schema.json from the plan-view types
##   The harness-spec plan_view_schema test (test/crate/sven-harness-spec) only checks it.
generate/harness/plan-view-schema:
	$(CARGO) test $(LOCKED) -p sven-harness-spec --test plan_view_schema -- --ignored --exact write_the_plan_view_schema

## generate/roadmap - lists the roadmap generators; rewrites nothing
generate/roadmap:
	@bash scripts/make-help.sh generate/roadmap

## generate/roadmap/index - rewrite .agents/roadmap/index.md from the ledgers beside it
##   check/gates/roadmap-index only checks it.
generate/roadmap/index:
	python3 scripts/gen-roadmap-index.py

# Declared last so every generated list above is already defined.
.PHONY: all install build build/debug build/release build/profiling $(BUILD_CRATE_TARGETS) build/crate \
        test test/features test/gates test/package test/list test/step $(TEST_STEP_TARGETS) test/failed test/all test/e2e test/e2e/basic/deferred test/e2e/basic/instructions-deferred test/e2e/basic/demote $(E2E_SUITE_TARGETS) $(E2E_TEST_TARGETS) \
        test/benchmarks test/e2e/delegation test/e2e/delegation/local-model test/e2e/presence test/e2e/recovery test/capacity test/capacity/clients test/harness $(HARNESS_TARGETS) \
        generate \
        generate/config generate/config/golden generate/harness generate/harness/plan-view-schema generate/roadmap generate/roadmap/index \
        test/crate $(TEST_CRATE_TARGETS) test/formal test/formal/tla test/formal/lean test/wasm test/wasm/browser build/wasm build/loop test/loop \
        check check/fmt check/features check/wasm check/windows check/clippy check/doc check/arch \
        check/gates $(GATE_TARGETS) \
        fmt clean help \
        package package/dist package/loop package/deb package/deb/debug package/deb/release package/deb/publish \
        docs docs/build docs/check docs/clean docs/pdf _docs-publisher-pin docs/shots docs/shots/readme papers papers/pdf $(PAPER_DIRS) $(PAPER_TARGETS) \
        samples hooks hooks/install $(SAMPLE_CATEGORY_TARGETS) $(SAMPLE_NAME_TARGETS) \
        $(SAMPLE_BUILD_TARGETS) $(SAMPLE_RUN_TARGETS) \
        release release/publish release/patch release/minor release/major \
        _release/preflight _release/finalize \
        site site/build site/serve \
        benchmark benchmark/build benchmark/terminal-bench benchmark/report benchmark/ledger benchmark/ablation
