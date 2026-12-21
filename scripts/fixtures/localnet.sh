#!/usr/bin/env bash
# The fixture set on a fresh local validator. Token Metadata and mpl-core load
# from the program fixtures, the bytes the LiteSVM tests run, which
# scripts/fetch-programs.sh fetches first: the network is needed only while
# they aren't there yet. Writes scripts/fixtures/localnet/ and the stand-in
# dumps that the raffles program's claim tests read, then stops the validator.
#
# With --raffle the validator also runs the raffles program of the last build,
# target/deploy/raffles.so, and ORAO VRF as devnet runs it, with keys of the
# localnet seed as its fulfillment authorities. Once the stand-ins are dumped,
# `fixtures config` sets up the program, and `fixtures raffle` takes a fixture
# raffle from its create to its close: the devnet deploy's acceptance, on a
# local validator.
#
#   scripts/fixtures/localnet.sh           # build, dump, stop
#   scripts/fixtures/localnet.sh --raffle  # build, dump, a raffle, stop
#   scripts/fixtures/localnet.sh --keep    # either, leaving the validator on :8899
set -euo pipefail

cd "$(dirname "$0")/../.."

keep=false
raffle=false
for arg in "$@"; do
  case $arg in
    --keep) keep=true ;;
    --raffle) raffle=true ;;
    *)
      echo "unknown argument: $arg (scripts/fixtures/localnet.sh [--raffle] [--keep])" >&2
      exit 2
      ;;
  esac
done
url=http://127.0.0.1:8899
# The readiness check below can't tell validators apart.
if solana cluster-version --url "$url" >/dev/null 2>&1; then
  echo "A validator already answers on $url (one left by --keep?); stop it first." >&2
  exit 1
fi
programs=programs/raffles/tests/fixtures
binary=target/deploy/raffles.so
if $raffle && [[ ! -f $binary ]]; then
  echo "--raffle runs $binary: build it first with anchor build --ignore-keys." >&2
  exit 1
fi
# They aren't committed: fetched once, and checked against their pins.
scripts/fetch-programs.sh
work=$(mktemp -d)
# A throwaway payer, which also holds the raffles program's upgrade authority:
# localnet SOL is free.
solana-keygen new --no-bip39-passphrase --silent -o "$work/payer.json" >/dev/null
fixtures=(cargo run --quiet --manifest-path scripts/fixtures/Cargo.toml --
  --cluster localnet --url "$url" --keypair "$work/payer.json")

extra=()
if $raffle; then
  program_id=$(sed -n 's/^declare_id!("\(.*\)");$/\1/p' programs/raffles/src/lib.rs)
  "${fixtures[@]}" orao --out "$work/orao"
  extra=(
    --upgradeable-program "$program_id" "$binary" "$work/payer.json"
    --bpf-program VRFzZoJdhFWL8rkvu87LpKM3RbcVezpMEc6X5GVDr7y "$programs/orao/orao_vrf.so"
    --account-dir "$work/orao"
  )
fi
solana-test-validator --reset --quiet --ledger "$work/ledger" \
  --bpf-program metaqbxxUerdq28cj1RbAWkYQm3ybzjb6a8bt518x1s "$programs/mpl_token_metadata.so" \
  --bpf-program CoREENxT6tW1HoK8ypY1SxRMZTcVPm7R94rH4PZNhX7d "$programs/mpl_core.so" \
  ${extra[@]+"${extra[@]}"} \
  >"$work/validator.log" 2>&1 &
validator=$!
cleanup() {
  if $keep && kill -0 "$validator" 2>/dev/null; then
    echo "The validator (pid $validator) keeps running on $url; its ledger is $work/ledger."
  else
    kill "$validator" 2>/dev/null || true
    wait "$validator" 2>/dev/null || true
    rm -rf "$work"
  fi
}
trap cleanup EXIT

for _ in $(seq 60); do
  kill -0 "$validator" 2>/dev/null || break
  solana cluster-version --url "$url" >/dev/null 2>&1 && break
  sleep 1
done
# Ready while this validator still runs, so the RPC is its own.
if ! kill -0 "$validator" 2>/dev/null || ! solana cluster-version --url "$url" >/dev/null 2>&1; then
  cat "$work/validator.log" >&2
  exit 1
fi

solana airdrop 50 "$(solana-keygen pubkey "$work/payer.json")" --url "$url" >/dev/null

"${fixtures[@]}" apply
"${fixtures[@]}" dump --out programs/raffles/tests/fixtures/stand-ins
if $raffle; then
  "${fixtures[@]}" config --upgrade-authority "$work/payer.json"
  "${fixtures[@]}" raffle
fi
