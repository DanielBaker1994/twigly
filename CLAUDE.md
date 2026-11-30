# Twigly

## Release rule (owner, 2026-11-30)

After every change that lands on `main`: commit, then **`make release`**. It pushes, builds and
signs the app on this Mac with the stable `kitchen-sink codesign` cert, and REPLACES the one
GitHub release (new tag `r<commits>-<sha>` published first, then every older release deleted),
so `releases/latest/download/<zip>` is always the newest build. Other Macs never clone or
build: `apps-update` (`~/.dotfiles/apps/apps-update.sh`) installs from that release. `make
install` here builds the same zip and hands it to `apps-update` — ONE install path for every
Mac; never add another install script. No versioned (`vX.Y.Z`) releases. Same rule in bansho,
twigly and murmur-youtube.

Everything else: @HANDOFF.md
