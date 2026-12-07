#!/usr/bin/env bash
# Publish a new version: scripts/release.sh 0.3.0
# Commit your changes first. GitHub builds Windows and macOS and publishes the
# release; installed copies then offer the update.
set -euo pipefail
cd "$(dirname "$0")/.."

version=${1:?usage: scripts/release.sh X.Y.Z}
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo "Not a version: $version" >&2; exit 1; }
[[ -z $(git status --porcelain) ]] || { echo "Commit your changes first." >&2; exit 1; }
[[ $(git branch --show-current) == main ]] || { echo "Switch to main first." >&2; exit 1; }

sed -i.bak "s/^version = \".*\"/version = \"$version\"/" Cargo.toml && rm Cargo.toml.bak
cargo update --workspace
cargo test --workspace
git add Cargo.toml Cargo.lock
git diff --cached --quiet || git commit -m "Release v$version"
git tag "v$version"
git push --atomic origin main "v$version"
