# Twigly

## Release rule (owner, 2026-11-30)

After every change that lands on `main`: commit, then **`make release`**. It pushes, builds and
signs the app on this Mac with the stable `kitchen-sink codesign` cert, and REPLACES the one
GitHub release (new tag `r<commits>-<sha>` published first, then every older release deleted). Other Macs never build: they
install and update only from that release with `apps-update` (`~/.dotfiles/apps/apps-update.sh`:
sudo once, stop, swap /Applications, login items, permission panes). No versioned
(`vX.Y.Z`) releases. Same rule in bansho, twigly and murmur-youtube.

Everything else: @HANDOFF.md
