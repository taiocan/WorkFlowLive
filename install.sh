#!/bin/sh
# Build WorkFlow Live and install its binaries (default: ~/.local/bin), then point the hooks of
# every registered project at the installed wfl-hook. Re-run after pulling changes.
set -eu
BIN="${WFL_BIN_DIR:-$HOME/.local/bin}"
cd "$(dirname "$0")"
cargo build --release
mkdir -p "$BIN"
for b in workflowlive wfl-hook wfl; do
    # Copy then rename: a running collector keeps its old binary until it restarts.
    install -m 0755 "target/release/$b" "$BIN/.$b.new"
    mv -f "$BIN/.$b.new" "$BIN/$b"
done
echo "installed workflowlive, wfl-hook, wfl in $BIN"
"$BIN/wfl-hook" relink
case ":$PATH:" in
    *":$BIN:"*) ;;
    *) echo "note: $BIN is not on your PATH" ;;
esac
echo "In an enabled project, run:  workflowlive open"
