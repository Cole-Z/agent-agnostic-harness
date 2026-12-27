#!/bin/sh
# Build a local, native bundle. Include only the executable and public examples.
set -eu
cd -- "$(dirname -- "$0")/.."
cargo build --locked --release --target-dir target
binary=target/release/agent-agnostic-harness
version=$("$binary" --version | awk '{print $NF}')
platform=$(uname -s | tr '[:upper:]' '[:lower:]')
if [ "$platform" = darwin ]; then platform=macos; fi
name=harness-v$version-$platform-$(uname -m)
mkdir -p target/dist
stage=$(mktemp -d "target/dist/stage.XXXXXX")
bundle=$stage/$name
mkdir -p "$bundle/docs" "$bundle/examples"
cp "$binary" "$bundle/harness"
cp scripts/bundle.md.in "$bundle/README.md"
cp docs/guide.md docs/demo.mp4 docs/terminal.png "$bundle/docs/"
cp examples/team.toml examples/remote.toml examples/local.toml examples/tools.toml "$bundle/examples/"
(cd "$stage" && zip -q -X -r "$name.zip" "$name")
mv "$stage/$name.zip" "target/dist/$name.zip"
printf 'Built %s\n' "target/dist/$name.zip"
