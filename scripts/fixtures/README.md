# Fixtures

Devnet stand-ins for the three Piggy collections, plus prize assets and test wallets. The collections exist only on mainnet. The program tests, the devnet indexer, the crank and the E2E run need copies with the same on-chain structure ([holder-proof design](https://github.com/piggygang/raffles/blob/main/docs/piggygang-raffles-holder-proof.md) §3 and §7).

`fixtures` is a Rust CLI with its own workspace: `cargo build-sbf` builds every member of the program workspace for SBF, and an RPC client doesn't compile there.

## The fixture set

Every key derives from one seed. A rerun therefore finds the accounts it made before, and `plan` can write the manifest without a network.

### Collections

The pigs are made the way mainnet's were:

- **Token Metadata pigs:** `CreateV1` and `MintV1`, then `Verify` signed by the verified creator.
- **Core pigs:** `CreateCollectionV2` with Piggy Gang's one plugin (Royalties without a rule set), then `CreateV2`.

A Token Metadata stand-in comes out byte-compatible with mainnet's 607-byte pigs: padded strings, and `creators[0]` at offset 326.

| Collection | Standard | Count | Structure |
| --- | --- | ---: | --- |
| Test SOL Gang | Token Metadata | 60 | `collection: None`; symbol `PSG`; creators `[creator verified 0, update authority 100]`; update authority = the update authority |
| Test Girl Gang | Token Metadata | 40 | The same, symbol `PGG` |
| Test Piggy Gang | Core | 60 | `update_authority = Collection(…)`, under the update authority |
| Test Pig Mud | Token Metadata | 10 | Not eligible, as on mainnet: the same update authority with its own verified creator, symbol `PMUD` |

### Authorities

These keys sign but hold nothing. `apply`'s payer pays every rent, so they need no SOL.

| Key | Stands in for |
| --- | --- |
| `creator` | `Pigv3g…`, the verified creator of both legacy collections |
| `update-authority` | `7Nsng…`, the update authority of the legacy pigs, of Pig Mud and of the Core collection |
| `pig-mud-creator` | `5uJo…`, Pig Mud's verified creator |
| `stranger` | Nobody the rules name: the wrong update authority, and another Core collection's authority |
| `prize-authority` | The prize collections' update authority and the prize token's mint authority |

### Wallets

| Wallet | SOL Gang · Girl Gang · Piggy Gang · Pig Mud | SOL | For |
| --- | --- | ---: | --- |
| `single-holder` | 1 · 0 · 0 · 0 | 0.1 | The plainest claim |
| `full-gang-holder` | 2 · 1 · 1 · 0 | 0.1 | The Full Gang bonus (E-E7) |
| `whale` | 12 · 8 · 10 · 2 | 0.25 | 30 eligible pigs, three times the cap (E-E1, E-E14, E-E16) |
| `seller` | 2 · 2 · 2 · 0 | 0.1 | Transfer-and-reclaim with the buyer (E-E9) |
| `buyer` | 1 · 0 · 0 · 0 | 0.1 | Buys an entered pig from the seller |
| `creator` | 1 · 0 · 0 · 0 | 1 | An approved partner with prizes, and a pig it can't enter in its own raffle (E-E12) |
| `gm-bot` | — | 1 | GM prizes and prize tokens |
| `crank` | — | 0.5 | The draw and the closes |
| `admin` | — | 1 | The devnet config authority and DAO admin: Core prizes, DressMe vouchers, prize tokens |
| `impostor` | 1 · 0 · 0 · 1 | 0.1 | Every look-alike, next to one real pig |
| `reserve` | the rest | 0.05 | Ad-hoc tests |

`apply` tops a wallet up to its amount once it falls below half of it.

### Look-alikes

They are held by `impostor`, and the rule must reject each one. Each is claimed under the rule of the collection it imitates (SOL Gang, or Piggy Gang for the Core ones).

| Look-alike | Why the rule rejects it |
| --- | --- |
| `unverified-creator` | The creator is present but unverified, like mainnet's #293 |
| `wrong-symbol` | The right creator and update authority, but symbol `PSGX` |
| `wrong-update-authority` | The creator verified and symbol `PSG`, but another update authority |
| `honorary` | The creator verified, but as its own update authority and with symbol `HPSG`, like Honorary Piggy 1 |
| `pig-mud` | The impostor's Test Pig Mud pig: the same update authority, another verified creator |
| `other-collection` | A Core asset in another collection |
| `address-update-authority` | A Core asset whose update authority is an address |

Holder-proof §7 lists two more rejections: metadata for one mint presented with another mint's token account, and a copy of a metadata account that Token Metadata doesn't own. Neither can be minted. The raffles program's `claim` tests build both in LiteSVM (`the_metadata_is_the_nfts_own`), and also make each look-alike of the table themselves, with the Token Metadata and mpl-core programs.

### Prizes

| Prize | Allowlist kind | Holders |
| --- | --- | --- |
| Test GM Prizes: a certified collection of 10 NFTs | `Collection` (0); `Mint` (1) for one of them | `gm-bot` 6, `creator` 4 |
| Test DressMe Vouchers: a certified collection of 3 voucher NFTs (spec D8) | `Collection` or `Mint` | `admin` 3 |
| Test Core Prizes: a Core collection of 4 assets (spec D22) | `CoreCollection` (2) | `admin` 2, `creator` 2 |
| Test Prize Token `TPRZ`: 6 decimals, with Token Metadata (spec D11) | `Mint` (1) | 1,000 each to `creator`, `gm-bot`, `admin` |

SOL prizes are wSOL, whose mint exists on every cluster, so there is nothing to create.

## Commands

```sh
cd scripts/fixtures
cargo run -- --cluster <devnet|localnet> <command>
```

| Command | Does | Network |
| --- | --- | --- |
| `plan` | Writes the outputs below | none |
| `apply` | Creates what's missing, verifies what's unverified, and returns items that moved to another fixture key. Then checks the result and writes the outputs. | **sends transactions** |
| `check` | Compares the cluster with the spec | reads |
| `dump --out <dir>` | Copies the first pig of each eligible collection and every look-alike, with `cases.json` | reads |
| `keys --out <dir>` | Writes the wallets' and authorities' keypair files for the Solana CLI and the E2E run. Refuses a path inside the repo. | none |
| `config` | Brings the raffles program's `Config` to the fixture set's, with its creators and prizes ([below](#config)) | **sends transactions** |
| `raffle` | Takes a fixture raffle from its create to its close ([below](#raffle)) | **sends transactions** |
| `orao --out <dir>` | Writes ORAO VRF's accounts for a local validator, with keys of the localnet seed as its fulfillment authorities. Localnet only. | none |

- **`--cluster`:** defaults to `localnet`.
- **`--url`:** defaults to `$RAFFLES_DEVNET_RPC_URL` or the public endpoint on devnet, and to `http://127.0.0.1:8899` on localnet.
- **`--keypair`:** the payer, `~/.config/solana/id.json` by default.
- **`--seed-file`:** the devnet seed, `~/.config/solana/piggygang/devnet-fixtures-seed.json` by default.
- **The genesis check:** every command that talks to a cluster first checks its genesis hash. `--cluster localnet` therefore refuses devnet, testnet and mainnet.
- **`config` and `raffle` take no payer:** each fixture wallet pays for its own transactions, with the SOL that `apply` gives it.

## The raffles program

Once the raffles program is on a cluster, two commands set it up for the fixture set and take a raffle through it: the first devnet deploy's acceptance asks for a fixture raffle from its create to its close. Both build every instruction with the released Rust client, `clients/rust`, and read the program's events back from each transaction that lands. Both refuse a seed other than the one that the cluster's `manifest.json` was written with: `Config` goes to that seed's `admin`, and from then on only `admin` can hand it on.

### `config`

`config` brings the program to the fixture set's, and sends nothing once it is so:

- **`Config`,** which only the program's upgrade authority creates. Its membership rules are the three stand-ins', as the manifest's `membership_rules` lists them. The cap is 10 entries and the Full Gang bonus 3, as the spec has them, and a raffle lasts from 60 seconds to 30 days: a run waits for its raffle's end, so a raffle on a test cluster lasts minutes.
- **Its authority,** which the upgrade authority hands to `admin`, with `set_authority` and `accept_authority`.
- **The settings,** which `admin` puts back with `update_config` wherever they differ. A rerun undoes a change made by hand, a pause included.
- **The registries.** `creator` and `gm-bot` are in the Creator Registry. The Prize Allowlist has the prize token by its mint, Test GM Prizes and Test DressMe Vouchers as collections, and Test Core Prizes as a Core collection.

`--upgrade-authority` takes the upgrade authority's keypair file, which only the first run needs. It defaults to `$RAFFLES_DEVNET_AUTHORITY`, and on devnet then to the deploy's, `~/.config/solana/piggygang/raffles-devnet-authority.json` (the repository's README, "Keys"). The upgrade authority pays for `Config`.

### `raffle`

`raffle` takes a fixture raffle from its create to its close, the loop that the program's `lifecycle::a_raffle_lives_from_its_create_to_its_close` runs on LiteSVM:

1. **The create.** `creator` creates the raffle with one Test Prize Token in escrow, open for two minutes (`--duration`, in seconds). The draw fee goes into its vault.
2. **The claims.** `single-holder` enters a SOL Gang pig. `full-gang-holder` enters two SOL Gang pigs, a Girl Gang pig and a Piggy Gang pig, a Core asset, and earns the Full Gang bonus. `whale` enters two Girl Gang pigs and two Piggy Gang pigs. That makes 12 entries.
3. **The draw.** Once the raffle has ended, `crank` requests its draw, and ORAO's authorities answer. Without an answer for 750 slots, the crank asks again, as often as the draw fee pays for.
4. **The winner.** `crank` records the winner, and the winning wallet claims the prize into its token account.
5. **The prize goes back.** The winner hands the token back to `creator`, and closes the token account that the claim opened for it. So the fixture set is as `apply` left it, but for the fees, and `check` still finds `creator` with its 1,000 TPRZ.
6. **The closes.** `crank` closes the positions and the receipts, whose rent goes back to their wallets. Then it closes the raffle with its escrow and its vault, whose lamports go back to `creator`.

Each step checks its event against what it sent, and the lamports it moved. The vault pays ORAO's fee and the request's rent, the crank pays its fees and nothing else, each wallet has back every lamport of its entry accounts, and the creator has back every lamport of the raffle's. The run prints each transaction's signature.

- **A run picks up where a raffle is.** One that stops, while it waits for ORAO, say, leaves the raffle as it is, and `raffle --nonce <nonce>` takes it on from there. The run prints the nonce first. A run checks the steps that it sends, and one that took a raffle on says from where: the steps before are in the output of the run that stopped. The close of the raffle is the last step, so a raffle that isn't done is there to pick up. Somebody else can close it first, as anyone may once its prize is out. If the winner hadn't handed the prize back by then, it keeps it, and `apply` mints `creator` another.
- **A run fails unless all three wallets entered,** whoever else did: a raffle can end too soon for that. It goes to its close all the same, so that it leaves nothing behind. One without any entry has no draw: `crank` sends its prize back to `creator` instead. The run knows the three wallets' entries by their pigs' receipts, so one that takes a raffle on once its receipts are closing fails too. Run `raffle` again.
- **Whoever holds a stand-in can enter too,** as in any raffle. The run takes their entries as they come, and claims and returns the prize for any fixture wallet that wins. A winner from outside the fixture set claims for itself: the run stops at the claim, and `raffle --nonce` closes the raffle once it is made. That prize is the winner's to keep, and `apply` mints `creator` another.
- **A pause** stops the create, the claims and the draw requests, as it does in the program. A raffle whose draw is requested still goes to its close, if ORAO answers that request. A run that has to ask again stops, and `raffle --nonce` takes it on once the pause is over.
- **The pigs have to be where the fixture set puts them.** A pig that isn't with its wallet stops the claims, and `apply` returns it.
- **The rules document** is [`raffle-rules.md`](raffle-rules.md). The raffle's `rules_hash` is that file's sha256, and its `rules_uri` is the file on `main`.

## Devnet

1. **The seed.** Create it once, and keep it safe. Every key derives from it, so everyone who runs the same fixtures uses the same file.

   ```sh
   solana-keygen new --no-bip39-passphrase -o ~/.config/solana/piggygang/devnet-fixtures-seed.json
   ```

   The manifest records the seed's root address. `plan` and `apply` refuse to overwrite a manifest that another seed wrote, unless you pass `--new-seed`.

2. **The payer.** It needs about 6.7 SOL for a fresh run, measured on a local validator at devnet's rent:
   - 4.3 SOL for the wallets
   - 2.2 SOL for 130 Token Metadata creates, the 129 NFTs and the prize token: Token Metadata's protocol fee of 0.01 SOL each, plus rent
   - 0.2 SOL for the 66 Core assets and their 3 collections: mpl-core's fee of 0.0015 SOL per asset, plus rent

   A rerun costs only what it fixes. Set `RAFFLES_DEVNET_RPC_URL` to a Helius devnet URL, because the public endpoint rate-limits.

3. **Run it, then commit `scripts/fixtures/devnet/`:**

   ```sh
   cargo run -- --cluster devnet apply
   ```

   `apply` prints each transaction. If anything differs from the spec it ends with an error, after writing the outputs. Items it can't bring back are reported as `lost`: an escrowed prize, or a pig sold outside the fixture keys. A winning fixture wallet's prize comes back to its holder on the next run.

   A transaction that expires unconfirmed is signed again only once the finalized chain rules it out: the payer's signatures don't list it, and the payer's balance is untouched. That takes an RPC with transaction history. Otherwise `apply` stops, and a rerun continues from what landed.

4. **The raffles program,** once it is deployed (the repository's README, "Deploy to devnet"):

   ```sh
   cargo run -- --cluster devnet config
   cargo run -- --cluster devnet raffle
   ```

   The first sets the program up, and the second is the first devnet deploy's acceptance: a fixture raffle from its create to its close. It takes a few minutes: the raffle's two, then ORAO's answer.

## Localnet

```sh
scripts/fixtures/localnet.sh            # build on a fresh validator, dump, stop
scripts/fixtures/localnet.sh --raffle   # the same, then config and a fixture raffle
scripts/fixtures/localnet.sh --keep     # either, leaving the validator on :8899
```

- **The validator:** Token Metadata and mpl-core load from `programs/raffles/tests/fixtures`, the bytes the LiteSVM tests run. The repository doesn't commit them: the script runs `scripts/fetch-programs.sh` first, which needs the network only while they aren't there yet. The localnet seed is public, and a throwaway payer is airdropped 50 SOL, since `solana-test-validator`'s rent is higher than devnet's. The script refuses to start while another validator answers on :8899, such as one left by `--keep`.
- **What the script writes:**
  - `scripts/fixtures/localnet/`
  - `programs/raffles/tests/fixtures/stand-ins/`, which `cargo test` runs through the raffles program's `claim_entries` (`the_fixture_sets_stand_ins_pass_and_its_look_alikes_fail`). Each stand-in must pass, and each look-alike must fail with `MembershipRuleNotMet`. A Core stand-in as dumped is its fixture wallet's: another wallet's claim with it fails with `NftNotHeld`.
- **`--raffle`** runs the devnet acceptance on the local validator. The validator also runs `target/deploy/raffles.so`, the last `anchor build --ignore-keys`, with the throwaway payer as its upgrade authority. It runs ORAO VRF as the program's tests do: devnet's program and network state, with keys of the localnet seed as its fulfillment authorities, which `orao --out` writes. Once the stand-ins are dumped, `config` and `raffle` run, and the run answers its own draw request as those authorities.
- **`anchor test` stays on LiteSVM;** this validator is for runs that need a real RPC.

## Outputs

`scripts/fixtures/<cluster>/`:

- **`manifest.json`**, for the tests and the E2E run:
  - the seed's root and the membership rules (the `Config` values for that cluster)
  - every authority and wallet
  - every pig, with its mint, metadata, token account and holder (or its asset)
  - the look-alikes and the prizes
- **`collections.toml` and `seeds/*.mints.json`:** a seed for an indexer's registry of the cluster's collections. They list the four collections. The look-alikes aren't in any list, as on mainnet.
