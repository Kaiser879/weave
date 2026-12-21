#!/bin/sh
# Build and install for the current user. Does not enable services or change login policy.
set -eu
cd "$(dirname "$0")/.."
weave_prefix="${PREFIX:-$HOME/.local}"
cargo build --release --locked
install -Dm755 target/release/weave "$weave_prefix/bin/weave"
for weave_doc in README.md docs/limits.md docs/development.md docs/releases.md; do
    install -Dm644 "$weave_doc" "$weave_prefix/share/doc/weave/$weave_doc"
done
install -Dm644 packaging/weave.service "$weave_prefix/share/weave/weave.service"
printf 'Installed %s/bin/weave\nAdd %s/bin to PATH. See %s/share/doc/weave/README.md for optional service setup.\n' "$weave_prefix" "$weave_prefix" "$weave_prefix"
