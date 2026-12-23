# Shortcuts for the usual commands. `make` lists them.
#
# TOOLCHAIN: rust-toolchain.toml names the Windows one, so elsewhere this uses
# the system's stable (`rustup update stable` if it's too old). Settings of
# your own, like TOOLCHAIN = nightly, can go in local.mk, which git ignores.
# ARGS: extra options, e.g. make demo ARGS="--lang=es".

-include local.mk

.DEFAULT_GOAL := help
.PHONY: help build release run demo demo-classic test check layout package clean

ifneq ($(OS),Windows_NT)
TOOLCHAIN ?= $(or $(RUSTUP_TOOLCHAIN),stable)
export RUSTUP_TOOLCHAIN := $(TOOLCHAIN)
endif

CARGO ?= cargo
ARGS ?=
DEMO := --demo --separate --no-local

help: ## List the targets
	@grep -hE '^[a-z-]+:.*##' $(MAKEFILE_LIST) | sed 's/:.*##/\t/' | expand -t 16

build: ## Build everything (debug)
	$(CARGO) build --locked --workspace

release: ## Build the app, optimized
	$(CARGO) build --locked --release -p steam-rs

run: ## Run the app with your account
	$(CARGO) run --locked -p steam-rs -- $(ARGS)

demo: ## Run it with sample data, without signing in
	$(CARGO) run --locked -p steam-rs -- $(DEMO) $(ARGS)

demo-classic: ## The demo in the Classic theme
	$(CARGO) run --locked -p steam-rs -- $(DEMO) --theme=classic $(ARGS)

test: ## Run every test
	$(CARGO) test --locked --workspace --no-fail-fast $(ARGS)

check: ## Look for compile errors, without building
	$(CARGO) check --locked --workspace --all-targets

layout: ## Look for overlapping text on every page (opens a window for a minute)
	$(CARGO) run --locked -p steam-rs -- $(DEMO) --check-layout $(ARGS)

package: ## Make the release packages (Windows and macOS)
	$(CARGO) xtask package

clean: ## Delete what was built
	$(CARGO) clean
