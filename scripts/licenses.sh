#!/usr/bin/env bash
# Holds every dependency's license to the repository's list, as CI's
# `licenses` job runs it: cargo-deny with deny.toml on the three Rust
# workspaces, the program's, clients/rust's and scripts/fixtures', and every
# package in the TypeScript client's lockfile to deny.toml's `allow` list.
# The tests' and the build's dependencies count too.
#
#   scripts/licenses.sh
#
# A dependency under a license that isn't on the list fails the check, and so
# does one that names none. Replace it, or allow its license with the reason:
# for a crate in deny.toml, as an exception for that crate unless the license
# is permissive, and for an npm package in `npm_exceptions` below. Needs
# cargo-deny (README, "Toolchain") and jq, and network access the first time
# cargo-deny fetches the crates.
set -euo pipefail

cd "$(dirname "$0")/.."

die() {
  echo "error: $*" >&2
  exit 1
}

for tool in cargo-deny jq; do
  command -v "$tool" >/dev/null || die "$tool is not on PATH"
done

for manifest in Cargo.toml clients/rust/Cargo.toml scripts/fixtures/Cargo.toml; do
  echo "$manifest"
  cargo deny --locked --manifest-path "$manifest" check licenses
done

# deny.toml's `allow` list: each quoted name from `allow = [` to its `]`, with
# the comments left out.
allowed=$(
  sed -n '/^allow = \[$/,/^\]$/p' deny.toml | sed 's/#.*//' | grep -o '"[^"]*"' | jq -sc .
) || die "deny.toml has no allow list"

# A license allowed for one npm package alone, as deny.toml's exceptions are
# for one crate. jsonify, Douglas Crockford's JSON parser, is in the public
# domain: Codama's JSON writer brings it when the client is generated, and
# the published client neither includes nor imports it.
npm_exceptions='{"jsonify": "Public Domain"}'

# Each package that the lockfile installs, the client itself left out, whose
# license is neither on the list nor its exception.
lock=clients/ts/package-lock.json
echo "$lock"
refused=$(jq -r --argjson allowed "$allowed" --argjson exceptions "$npm_exceptions" '
  .packages | to_entries[] | select(.key != "")
  | (.key | sub("^.*node_modules/"; "")) as $name
  | (.value.license // "none") as $license
  | select((($license | IN($allowed[])) or $exceptions[$name] == $license) | not)
  | "  \($name)@\(.value.version): \($license)"
' "$lock") || die "could not read $lock"
[[ -z $refused ]] || die "$lock has packages under a license that isn't on the list:
$refused"
echo "licenses ok"
