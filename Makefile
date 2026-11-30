# Twigly — after a pull, `make install` is all you need.
#
#   make             build + sign target/bundle/Twigly.app (touches nothing installed)
#   make install     password once → build → stop Twigly → replace /Applications/Twigly.app
#                    → link ~/.local/bin/twigly → launch
#   make uninstall   stop, remove the app, the CLI link and its privacy grants
#   make clean       wipe target/ (cargo + bundle) and workspace junk
#   make test        Bash CLI integration tests + Rust unit tests
#   make release TAG=vX.Y.Z   zip the app and publish a GitHub release

APP_NAME    := Twigly
APP_BUNDLE  := target/bundle/$(APP_NAME).app

.PHONY: all build bundle install uninstall clean test test-bash test-rust release help

all: bundle

build:
	cargo build --release

bundle:
	./scripts/bundle_macos.sh

install:
	@scripts/install.sh install

uninstall:
	@scripts/install.sh uninstall

clean:
	@cargo clean
	@find . -path ./.git -prune -o -name .DS_Store -delete
	@echo "[ok] target/ and workspace junk removed (installed app untouched)"

test: test-bash test-rust

test-bash:
	./tests/test_twigly_wt.sh

test-rust:
	cargo test

release: bundle
	@test -n "$(TAG)" || { echo "usage: make release TAG=vX.Y.Z"; exit 1; }
	@ditto -c -k --norsrc --keepParent "$(APP_BUNDLE)" target/bundle/Twigly.zip
	gh release create "$(TAG)" target/bundle/Twigly.zip --title "$(TAG)" --notes "macOS build"

help:
	@sed -n '1,9p' Makefile | sed 's/^# \{0,1\}//'
