# Twigly — after a pull, `make install` is all you need.
#
#   make             build + sign target/bundle/Twigly.app (touches nothing installed)
#   make install     build + zip, then install it the way every Mac does: apps-update (~/.dotfiles)
#   make clean       wipe target/ (cargo + bundle) and workspace junk
#   make test        Bash CLI integration tests + Rust unit tests
#   make release     push, build, and replace THE GitHub release (the only one) — after every push

APP_NAME    := Twigly
APP_BUNDLE  := target/bundle/$(APP_NAME).app
ZIP         := target/bundle/$(APP_NAME).zip

.PHONY: all build bundle zip install clean test test-bash test-rust release help

all: bundle

build:
	cargo build --release

bundle:
	./scripts/bundle_macos.sh

zip: bundle
	@rm -f "$(ZIP)" && ditto -c -k --norsrc --keepParent "$(APP_BUNDLE)" "$(ZIP)"

install: zip
	@$(HOME)/.dotfiles/apps/apps-update.sh "$(ZIP)"

clean:
	@cargo clean
	@find . -path ./.git -prune -o -name .DS_Store -delete
	@echo "[ok] target/ and workspace junk removed (installed app untouched)"

test: test-bash test-rust

test-bash:
	./tests/test_twigly_wt.sh

test-rust:
	cargo test

# Publish THE release: one per app (tag r<commits>-<sha>), created FIRST and then every
# older release deleted, so .../releases/latest/download/<zip> never 404s mid-release.
# Rule: run after every change pushed to main (AGENTS.md). Built + signed HERE with the
# stable cert, so other Macs keep their privacy grants across updates
# (~/.dotfiles apps/apps-update.sh installs it).
release:
	@git diff --quiet HEAD || { echo "release: commit your changes first"; exit 1; }
	@git push -q origin HEAD
	@$(MAKE) --no-print-directory zip
	@tag="r$$(git rev-list --count HEAD)-$$(git rev-parse --short HEAD)"; \
	  if gh release view "$$tag" >/dev/null 2>&1; then gh release upload "$$tag" "$(ZIP)" --clobber; else \
	  gh release create "$$tag" "$(ZIP)" --target "$$(git rev-parse HEAD)" --latest \
	    --title "Twigly $$(git rev-parse --short HEAD)" \
	    --notes "Built $$(date '+%Y-%m-%d %H:%M %Z') from $$(git rev-parse HEAD). Install/update: apps-update (~/.dotfiles)."; fi && \
	  for t in $$(gh release list --limit 100 --json tagName -q '.[].tagName'); do [ "$$t" = "$$tag" ] || gh release delete "$$t" -y --cleanup-tag; done
	@echo "released Twigly $$(git rev-parse --short HEAD)"

help:
	@sed -n '1,7p' Makefile | sed 's/^# \{0,1\}//'
