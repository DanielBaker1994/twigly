APP_NAME      := Twigly
APP_BUNDLE    := target/bundle/$(APP_NAME).app
INSTALL_APP   := /Applications/$(APP_NAME).app
CLI_LINK      := $(HOME)/.local/bin/twigly
SIGN_IDENTITY ?= Twigly Local Dev

.PHONY: all build bundle test test-bash test-rust install uninstall clean help

all: bundle ## Build release binary and assemble signed Twigly.app (default)

build: ## Build Rust release binary only
	cargo build --release

bundle: ## Build release binary, assemble Twigly.app, and code-sign
	./scripts/bundle_macos.sh --identity "$(SIGN_IDENTITY)"

test: test-bash test-rust ## Run both Bash CLI and Rust test suites

test-bash: ## Run standalone Bash CLI integration tests
	./tests/test_twigly_wt.sh

test-rust: ## Run Rust unit tests
	cargo test

install: ## Build, sign, install /Applications/Twigly.app, and symlink ~/.local/bin/twigly
	./scripts/bundle_macos.sh --install --identity "$(SIGN_IDENTITY)"

uninstall: ## Remove /Applications/Twigly.app and ~/.local/bin/twigly
	rm -rf "$(INSTALL_APP)" "$(CLI_LINK)"
	@printf '[ok] Removed %s and %s\n' "$(INSTALL_APP)" "$(CLI_LINK)"

clean: ## Remove build artifacts and target directory
	cargo clean
	rm -rf target/bundle

help: ## Show available make targets
	@grep -E '^[a-zA-Z_-]+:.*?## .*$$' $(MAKEFILE_LIST) | awk 'BEGIN {FS = ":.*?## "}; {printf "  make %-12s %s\n", $$1, $$2}'
