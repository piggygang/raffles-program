# ORAO fixtures

Devnet state the LiteSVM tests load, written by `scripts/dump-vrf-spike-fixtures.sh` at slot 520109371, and moved here from the VRF spike's fixtures with `request_draw`. `scripts/dump-orao-fixtures.sh` is that script by its new name, and writes here. Don't edit by hand.

- `orao_vrf.so`: the ORAO VRF program `VRFzZoJdhFWL8rkvu87LpKM3RbcVezpMEc6X5GVDr7y`, last deployed in slot 517655076. ORAO publishes no source or license for the program, only for its SDK ([orao-network/solana-vrf](https://github.com/orao-network/solana-vrf), Apache-2.0), so the repository doesn't commit it: `scripts/fetch-programs.sh` dumps it from devnet, and keeps it only if it is the build that `../programs.json` pins by its SHA-256.
- `network_state.json`: its configuration PDA `5ER1oENnV4srxYdAynUfRzWeQCPQaqMiAp4VqyMbSqnK`, in the `solana account --output json` format. The tests replace its fulfillment authorities with their own keys.
- `treasury.json`: the treasury `9ZTHWWZDpB36UFe1vszf2KEpt83vwi27jDqtHQ7NSXyR` the request fee goes to.

The `draw` tests of the raffles program run `request_draw` and `fulfill_draw` against them.
