# Twigly — after a pull, `make install` is all you need.
#
#   make             build + sign target/bundle/Twigly.app (touches nothing installed)
#   make install     password once → build → stop Twigly → replace /Applications/Twigly.app
#                    → link ~/.local/bin/twigly → launch
#   make uninstall   stop, remove the app, the CLI link and its privacy grants
#   make clean       wipe target/ (cargo + bundle) and workspace junk
#   make test        Bash CLI integration tests + Rust unit tests
#   make release     push, build, and replace THE GitHub release (tag latest) — after every push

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

# Publish THE release: one per app, tag `latest`, every older release deleted.
# Rule: run after every change pushed to main (AGENTS.md). Built + signed HERE with the
# stable cert, so other Macs keep their privacy grants across updates
# (~/.dotfiles apps/apps-update.sh installs it).
release:
	@git diff --quiet HEAD || { echo "release: commit your changes first"; exit 1; }
	@git push -q origin HEAD
	@./scripts/bundle_macos.sh
	@rm -f "target/bundle/Twigly.zip" && ditto -c -k --norsrc --keepParent "$(APP_BUNDLE)" "target/bundle/Twigly.zip"
	@for t in $$(gh release list --limit 100 --json tagName -q '.[].tagName'); do gh release delete "$$t" -y --cleanup-tag; done
	@gh release create latest "target/bundle/Twigly.zip" --target "$$(git rev-parse HEAD)" --latest \
	  --title "Twigly $$(git rev-parse --short HEAD)" \
	  --notes "Built $$(date '+%Y-%m-%d %H:%M %Z') from $$(git rev-parse HEAD). Install/update: apps-update (~/.dotfiles)."
	@echo "released Twigly $$(git rev-parse --short HEAD)"

help:
	@sed -n '1,9p' Makefile | sed 's/^# \{0,1\}//'
