#!/usr/bin/env bash
# Dumps the mainnet programs the LiteSVM tests load, and the accounts of
# theirs that the tests need, into programs/raffles/tests/fixtures, and
# records which deploy each program came from. Token Metadata and Squads are
# immutable; rerun this when mpl-core ships an upgrade.
#
#   scripts/dump-fixtures.sh
#
#   MAINNET_RPC_URL  mainnet RPC (https://api.mainnet-beta.solana.com)
set -euo pipefail

cd "$(dirname "$0")/.."

rpc_url=${MAINNET_RPC_URL:-https://api.mainnet-beta.solana.com}
dir=programs/raffles/tests/fixtures
squads=SQDS4ep65T869zMMBKyuUq6aD6EgTu8psMjkvj52pCf
programs=(
  "mpl_token_metadata metaqbxxUerdq28cj1RbAWkYQm3ybzjb6a8bt518x1s"
  "mpl_core CoREENxT6tW1HoK8ypY1SxRMZTcVPm7R94rH4PZNhX7d"
  "squads_multisig $squads"
)
# Squads' one global account. `multisig_create_v2` reads the creation fee and
# the treasury it goes to from it, so a test can't create a multisig without.
squads_program_config=$(solana find-program-derived-address "$squads" string:multisig string:program_config |
  awk '{ print $1 }')
[[ -n $squads_program_config ]] || { echo "could not derive the program config address of $squads" >&2; exit 1; }
# Piggy Gang as mainnet has it: the Core collection, and one pig of it. The
# `create_core` tests raffle a clone of the pig under a clone of the
# collection (prize escrow §3). #2369 is 166 bytes, the largest of the 745.
piggy_gang_collection=J3nHgSDJj6CPj2ypuDWNuvuiYii965RcSmFAPQVDWA18
piggy_gang_asset=12ruPvhouMCmAQRTMXhxmeu4NsTd3BXv6ZjCqgXvXvvA
# One pig of each legacy collection, as Token Metadata holds it: the `claim`
# tests clone both, each for a mint of its own (holder-proof §7). The mints
# are from the indexer's closed mint lists. SOL Gang #6545 has a token
# standard; Girl Gang #1310, like every Girl Gang pig, has none.
token_metadata=metaqbxxUerdq28cj1RbAWkYQm3ybzjb6a8bt518x1s
sol_gang_mint=CVqmUYDPX4FgVjoTCLASdt4Nz3TUgKEV8KCYoxrwcUuv
girl_gang_mint=Dk1cJAAYPMa6Y39Qs31Jo8EofTJqJFFE62FXDdtyRQmN
metadata_of() {
  local address
  address=$(solana find-program-derived-address "$token_metadata" string:metadata \
    "pubkey:$token_metadata" "pubkey:$1" | awk '{ print $1 }')
  [[ -n $address ]] || { echo "could not derive the metadata address of $1" >&2; exit 1; }
  echo "$address"
}
sol_gang_metadata=$(metadata_of "$sol_gang_mint")
girl_gang_metadata=$(metadata_of "$girl_gang_mint")
# Each account: its file, its address, and what it is.
accounts=(
  "squads_program_config $squads_program_config Squads' program config: the multisig creation fee, and the treasury it goes to"
  "piggy_gang_collection $piggy_gang_collection Piggy Gang's Core collection, as mpl-core holds it"
  "piggy_gang_asset $piggy_gang_asset Piggy Gang #2369, a Core asset of that collection"
  "sol_gang_metadata $sol_gang_metadata Token Metadata's account for SOL Gang #6545, the mint \`$sol_gang_mint\`"
  "girl_gang_metadata $girl_gang_metadata Token Metadata's account for Girl Gang #1310, the mint \`$girl_gang_mint\`"
)

mkdir -p "$dir"
# Everything is dumped into a directory of its own, and replaces the fixtures
# only once all of it is there. A dump or a parse that fails halfway leaves
# the old set whole: the tests would otherwise run one dump's collection next
# to another's pig.
staging=$(mktemp -d)
trap 'rm -rf "$staging"' EXIT
{
  echo "# Program fixtures"
  echo
  echo "Mainnet programs the LiteSVM tests load, written by \`scripts/dump-fixtures.sh\`. Don't edit by hand."
  echo
  echo "| File | Program | Last deployed slot | Upgradeable |"
  echo "| --- | --- | --- | --- |"
  for entry in "${programs[@]}"; do
    read -r name id <<<"$entry"
    solana program dump --url "$rpc_url" "$id" "$staging/$name.so" >/dev/null
    show=$(solana program show --url "$rpc_url" "$id")
    slot=$(awk '/^Last Deployed In Slot:/ { print $5 }' <<<"$show")
    authority=$(awk '/^Authority:/ { print $2 }' <<<"$show")
    [[ -n $slot && -n $authority ]] || { echo "could not parse program show output for $id" >&2; exit 1; }
    upgradeable=yes
    [[ $authority == none ]] && upgradeable=no
    echo "| \`$name.so\` | \`$id\` | $slot | $upgradeable |"
  done

  slot=$(solana slot --url "$rpc_url")
  echo
  echo "Accounts of those programs, in the \`solana account --output json\` format, read at slot $slot:"
  echo
  echo "| File | Account | Is |"
  echo "| --- | --- | --- |"
  for entry in "${accounts[@]}"; do
    read -r name address is <<<"$entry"
    solana account --url "$rpc_url" "$address" --output json \
      --output-file "$staging/$name.json" >/dev/null
    echo "| \`$name.json\` | \`$address\` | $is |"
  done
  echo
  echo "\`stand-ins/\` isn't written here: \`scripts/fixtures/localnet.sh\` dumps the fixture set's stand-ins and look-alikes into it, with a README of its own."
  echo
  echo "Nor is \`orao/\`: \`scripts/dump-orao-fixtures.sh\` dumps devnet's ORAO VRF program and its accounts into it, with a README of its own."
} >"$staging/README.md"
mv "$staging"/* "$dir"/
echo "Wrote $dir:"
ls -l "$dir"
