#!/usr/bin/env bash
# Dumps the devnet ORAO VRF program, and the accounts the LiteSVM tests run it
# against, into programs/raffles/tests/fixtures/orao: the `draw` tests of the
# raffles program, and the PIG-114 spike's while it exists. The program isn't
# committed: programs/raffles/tests/fixtures/programs.json pins its build by
# its SHA-256, and scripts/fetch-programs.sh fetches by it. ORAO is
# upgradeable, so rerun this when it ships an upgrade.
#
#   scripts/dump-orao-fixtures.sh
#
#   DEVNET_RPC_URL  devnet RPC (https://api.devnet.solana.com)
set -euo pipefail

cd "$(dirname "$0")/.."

rpc_url=${DEVNET_RPC_URL:-https://api.devnet.solana.com}

# The address in the 32 bytes at `offset` of the account in `file`, which is
# in the `solana account --output json` form: base58, as the CLI writes one.
address_in() {
  local file=$1 offset=$2 hex digits digit address=""
  local alphabet=123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz
  hex=$(jq -r '.account.data[0]' "$file" | base64 --decode |
    od -An -v -tx1 -j "$offset" -N 32 | tr -d ' \n' | tr a-f A-F)
  [[ ${#hex} == 64 ]] || return 1
  # bc writes the number's base-58 digits, the least significant first.
  digits=$(printf 'ibase=16\nn=%s\nibase=A\nwhile (n > 0) { n %% 58; n /= 58 }\n' "$hex" | bc)
  for digit in $digits; do
    address=${alphabet:digit:1}$address
  done
  # Each leading zero byte is a leading 1.
  while [[ $hex == 00* ]]; do
    address=1$address
    hex=${hex:2}
  done
  echo "$address"
}

dir=programs/raffles/tests/fixtures/orao
pins=programs/raffles/tests/fixtures/programs.json
vrf=VRFzZoJdhFWL8rkvu87LpKM3RbcVezpMEc6X5GVDr7y
network_state=$(solana find-program-derived-address "$vrf" string:orao-vrf-network-configuration |
  awk '{ print $1 }')
[[ -n $network_state ]] || { echo "could not derive the network state address for $vrf" >&2; exit 1; }

mkdir -p "$dir"
slot=$(solana slot --url "$rpc_url")
solana program dump --url "$rpc_url" "$vrf" "$dir/orao_vrf.so" >/dev/null
deployed=$(solana program show --url "$rpc_url" "$vrf" | awk '/^Last Deployed In Slot:/ { print $5 }')
[[ -n $deployed ]] || { echo "could not parse program show output for $vrf" >&2; exit 1; }
solana account --url "$rpc_url" "$network_state" --output json \
  --output-file "$dir/network_state.json" >/dev/null
# The fee goes to the treasury that the network state names: the 32 bytes
# after its discriminator and ORAO's authority. A transfer smaller than the
# rent-exempt minimum fails on an account that doesn't exist, so the tests
# need the account, and check that the two files agree.
treasury=$(address_in "$dir/network_state.json" 40) ||
  { echo "could not read the treasury from $dir/network_state.json" >&2; exit 1; }
solana account --url "$rpc_url" "$treasury" --output json --output-file "$dir/treasury.json" >/dev/null
# The build the tests run, by its hash, beside the mainnet programs' pins.
sha256=$(sha256sum <"$dir/orao_vrf.so" | cut -d' ' -f1)
jq --arg program "$vrf" --arg sha256 "$sha256" \
  '.["orao/orao_vrf.so"] = { cluster: "devnet", program: $program, sha256: $sha256 }' \
  "$pins" >"$pins.new"
mv "$pins.new" "$pins"

cat >"$dir/README.md" <<EOF
# ORAO fixtures

Devnet state the LiteSVM tests load, written by \`scripts/dump-orao-fixtures.sh\` at slot $slot. Don't edit by hand.

- \`orao_vrf.so\`: the ORAO VRF program \`$vrf\`, last deployed in slot $deployed. ORAO publishes no source or license for the program, only for its SDK ([orao-network/solana-vrf](https://github.com/orao-network/solana-vrf), Apache-2.0), so the repository doesn't commit it: \`scripts/fetch-programs.sh\` dumps it from devnet, and keeps it only if it is the build that \`../programs.json\` pins by its SHA-256.
- \`network_state.json\`: its configuration PDA \`$network_state\`, in the \`solana account --output json\` format. The tests replace its fulfillment authorities with their own keys.
- \`treasury.json\`: the treasury \`$treasury\` the request fee goes to.

The \`draw\` tests of the raffles program run \`request_draw\` and \`fulfill_draw\` against them.
EOF
echo "Wrote $dir and the program's pin in $pins:"
ls -l "$dir"
echo "Commit the accounts, README.md and programs.json. The program stays out of the repository (.gitignore)."
