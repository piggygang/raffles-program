#!/usr/bin/env bash
# Fetches the programs of other projects that the LiteSVM tests load:
# Token Metadata, mpl-core and Squads v4 from mainnet, and ORAO VRF from
# devnet. The repository doesn't commit them, since they aren't ours to hand
# on (programs/raffles/tests/fixtures/README.md has their licenses). Each is
# dumped from the cluster that runs it, and kept only if it is, byte for
# byte, the build that programs/raffles/tests/fixtures/programs.json pins.
# One that is already there and pinned isn't fetched again, so a run after
# the first reads no cluster.
#
#   scripts/fetch-programs.sh
#
#   MAINNET_RPC_URL  mainnet RPC (https://api.mainnet-beta.solana.com)
#   DEVNET_RPC_URL   devnet RPC (https://api.devnet.solana.com)
#
# A cluster that has upgraded a program since it was pinned no longer serves
# the pinned build, and the run fails. Refresh the fixtures then, which pins
# the build the cluster runs now (README, "Fixtures"), and run the tests.
set -euo pipefail

cd "$(dirname "$0")/.."

dir=programs/raffles/tests/fixtures
pins=$dir/programs.json

die() {
  echo "error: $*" >&2
  exit 1
}

for tool in jq solana sha256sum; do
  command -v "$tool" >/dev/null || die "$tool is not on PATH"
done

sha256() {
  sha256sum <"$1" | cut -d' ' -f1
}

# One line per program: its file in $dir, its cluster, its address, and the
# SHA-256 of the build that the tests were written against.
entries=$(jq -r '
  to_entries[] | [.key, .value.cluster, .value.program, .value.sha256] | @tsv
' "$pins") || die "could not read $pins"
[[ -n $entries ]] || die "$pins pins no program"

staging=$(mktemp -d)
trap 'rm -rf "$staging"' EXIT
upgraded=0
while IFS=$'\t' read -r file cluster program pinned; do
  path=$dir/$file
  if [[ -f $path && $(sha256 "$path") == "$pinned" ]]; then
    continue
  fi
  case $cluster in
    mainnet-beta)
      url=${MAINNET_RPC_URL:-https://api.mainnet-beta.solana.com}
      refresh=scripts/dump-fixtures.sh
      ;;
    devnet)
      url=${DEVNET_RPC_URL:-https://api.devnet.solana.com}
      refresh=scripts/dump-orao-fixtures.sh
      ;;
    *) die "$pins: $file is on $cluster, which is neither mainnet-beta nor devnet" ;;
  esac

  fetched=$staging/${file//\//_}
  # A public RPC turns a burst away now and then: try again a little later.
  for attempt in 1 2 3; do
    solana program dump --url "$url" "$program" "$fetched" >/dev/null && break
    ((attempt < 3)) || die "could not dump $program from $cluster"
    sleep $((attempt * 5))
  done
  hash=$(sha256 "$fetched")
  if [[ $hash != "$pinned" ]]; then
    echo "error: $cluster no longer runs the $file that $pins pins:" >&2
    echo "  $program hashes to $hash, not $pinned." >&2
    echo "  Refresh the fixtures with $refresh, which pins the build the cluster runs now, and run the tests." >&2
    upgraded=1
    continue
  fi
  mkdir -p "$(dirname "$path")"
  mv "$fetched" "$path"
  echo "Fetched $path from $cluster"
done <<<"$entries"

((upgraded == 0)) || exit 1
echo "Every program that $pins pins is in $dir."
