#!/usr/bin/env bash
# Publish a new version from the Mac: scripts/release.sh 0.4.0
# Commit your changes first. macOS is built here and the Windows installer on
# GitHub; installed copies then offer the update.
set -euo pipefail
cd "$(dirname "$0")/.."

version=${1:?usage: scripts/release.sh X.Y.Z}
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo "Not a version: $version" >&2; exit 1; }
[[ -z $(git status --porcelain) ]] || { echo "Commit your changes first." >&2; exit 1; }
[[ $(git branch --show-current) == main ]] || { echo "Switch to main first." >&2; exit 1; }

sed -i.bak "s/^version = \".*\"/version = \"$version\"/" Cargo.toml && rm Cargo.toml.bak
cargo update --workspace
cargo test --workspace
bash packaging/macos/bundle.sh
git add Cargo.toml Cargo.lock
git diff --cached --quiet || git commit -m "Release v$version"
git tag "v$version"
git push --atomic origin main "v$version"

echo "Waiting for the Windows installer..."
run=
until [[ -n $run ]]; do
  sleep 5
  run=$(gh run list --branch "v$version" --limit 1 --json databaseId --jq '.[0].databaseId')
done
gh run watch "$run" --exit-status --interval 30 > /dev/null
rm -f dist/Relay-Setup-x64.exe
gh run download "$run" --name windows --dir dist
# Both files in one step, so "latest" never lacks a platform.
gh release create "v$version" dist/Relay-Setup-x64.exe dist/Relay-macos-arm64.zip \
  --verify-tag --title "v$version" --generate-notes
