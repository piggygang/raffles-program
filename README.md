# PiggyGang Raffles program

The Anchor program behind PiggyGang Raffles: escrowed prizes, free per-NFT entries for Piggy holders, an ORAO VRF draw, and settlement with rent refunds. It is the only source of truth for raffle state; the indexer, the crank and the frontend all read from it. The product spec and the system architecture live in `docs/` of [piggygang/raffles](https://github.com/piggygang/raffles).

So far the program has its account model, its events, and twenty-one instructions. Eight are the authority's, for the config, its authority and the two registries: `init_config`, `update_config`, `set_authority` and `accept_authority`, then `creator_add`, `creator_remove`, `allowlist_add` and `allowlist_remove`. The ninth is `create_raffle` (PIG-85, PIG-141): it checks the creator and the prize against the registries, holds the raffle's terms to the config, escrows the prize, copies the config's rules onto the raffle and puts the draw fee into the raffle's vault. The tenth is `create_core_raffle` (PIG-142), which does the same for a Metaplex Core asset: the Raffle itself comes to own it, and an asset that someone else could still move, burn or freeze there is refused. The eleventh is `claim_entries` (PIG-84, PIG-143, PIG-144, PIG-145): it proves that each NFT of a claim is a Piggy by the raffle's own membership rule, a Token Metadata NFT or a Metaplex Core asset, and that the wallet holds it and controls it alone. For a Core asset that is what the asset's own plugins say: a claim doesn't read its collection, whose own plugins the authority vouches for with the rule. Each NFT it proves is an entry. It gets a receipt, so it enters a raffle once, whoever holds it afterwards, and the wallet's position holds the entries' indexes and counts them against the raffle's cap. A wallet that has entered an NFT of each of the three collections has the Full Gang set, and the raffle's bonus on top of the cap, once: a wallet at its cap still completes the set, with NFTs that are no entries of their own. A raffle's creator can't enter it. The twelfth is `request_draw` (PIG-83): anyone sends it once a raffle has ended with an entry. It asks ORAO VRF for the randomness that the winner is drawn from, with a seed of the raffle's own that nobody could know ahead, has the raffle's vault pay for it, and moves the raffle to Drawing. Where ORAO hasn't answered by the retry timeout, anyone sends it again, with a new seed (PIG-152). The thirteenth is `fulfill_draw` (PIG-146): once ORAO has answered, anyone sends it with the entry position that holds the winning entry, and the raffle is Drawn with its winner. The fourteenth is `cancel_raffle` (PIG-152): the authority cancels a raffle before its draw is requested, with a reason that the raffle keeps, and seven days after the request it cancels a raffle whose draw is stuck, while ORAO hasn't answered. The next four take a prize out of escrow (PIG-82). `claim_prize` pays a token to the raffle's winner, within 30 days of the draw. `reclaim_prize` returns it to the raffle's creator, and to nobody else, once the raffle has ended without an entry, its winner's claim window has closed, or it is cancelled: anyone can ask for that, the crank among them. `claim_core_prize` and `reclaim_core_prize` do the same for a Metaplex Core asset. Then comes `close_entry_accounts` (PIG-147): anyone sends it once a raffle is settled or cancelled, or once a raffle whose prize can't move has reached its backstop, 60 days after its draw. It closes the raffle's positions and receipts, and returns each one's rent to the wallet that paid it, and to no other. The last two are `close_raffle` and `close_core_raffle` (PIG-153), for a raffle of a token and one of a Core asset: anyone sends one once a raffle is settled or cancelled, its prize is out and its entry accounts are closed. It closes the raffle, with its escrow and its vault, and returns every lamport they hold to the raffle's creator, and to no other: their rent and what the draw left of the fee. Tokens that somebody sent the escrow after the prize left are burned. So a raffle takes entries, has its winner drawn and its prize claimed or returned, or is cancelled, its entrants have their rent back, and its creator has back everything it fronted but what the draw cost. The repo is Rust: the program, its tests and their harness. The one exception is the TypeScript client in `clients/ts`, which CI generates from the IDL.

[docs/account-model.md](docs/account-model.md) has every account's layout, size and rent, the addresses they live at, and the raffle state machine (PIG-86).

[docs/events.md](docs/events.md) has every event's layout, and how the program emits them: as inner instructions, not log lines (PIG-117).

[docs/instructions.md](docs/instructions.md) has every instruction: its accounts and arguments, what it checks, the errors, the pause, how the authority moves from the deployer's key to a Squads vault (PIG-81), how the Creator Registry and the Prize Allowlist are kept (PIG-140), how a raffle is created on them, on what terms and at what cost (PIG-85, PIG-141), how a Core asset becomes a prize (PIG-142), how a claim proves its NFTs and enters them (PIG-84, PIG-143, PIG-144), how a draw is requested and paid for (PIG-83) and asked for again (PIG-152), how its winner is recorded (PIG-146), how the authority cancels a raffle (PIG-152), how a prize leaves escrow, to its winner or back to its creator (PIG-82), and how a raffle's entry accounts close, with their rent back to the wallets that paid it (PIG-147).

[docs/releases.md](docs/releases.md) has how the program's interface is released and consumed (PIG-117): the IDL, a TypeScript client and a Rust client per tag, `deployments.json`, which says what each cluster runs, and the one line with which the indexer, raffles-services and the app pin a release.

The PIG-114 spike, `programs/vrf-spike` with its devnet driver `spikes/vrf-driver`, tried ORAO VRF on devnet. It went with PIG-146, once `request_draw` and `fulfill_draw` were whole in the raffles program, and before its end-to-end devnet run: a draw of the raffles program on devnet takes its place. Its findings are in [docs/spikes/pig-114-vrf-on-devnet.md](docs/spikes/pig-114-vrf-on-devnet.md), and the `draw` tests measure the real instructions.

`scripts/fixtures` builds devnet stand-ins for the Piggy collections, prize assets and test wallets, with mainnet's on-chain structure (PIG-115). See [scripts/fixtures/README.md](scripts/fixtures/README.md).

The PIG-133 spike, `programs/claim-spike`, measured `claim_entries`' holder proofs and receipts on LiteSVM for transaction size and compute units. It went with PIG-145, once the real claim was whole. Its findings are in [docs/spikes/pig-133-claim-entries-budget.md](docs/spikes/pig-133-claim-entries-budget.md), and the `claim` tests measure the real claim.

| Cluster | Program ID |
| --- | --- |
| devnet | `RAFA9shRkA8Q9h2bSzCHGtaXNTE39yHV8DtxdguSsYM` |
| mainnet | gets its own program ID at launch |

## Fairness

A raffle's winner is drawn from randomness that [ORAO VRF](https://github.com/orao-network/solana-vrf) gives, and from nothing else: never from a slot's hash or a blockhash.

- **The request.** `request_draw` asks ORAO for the randomness of a 32-byte seed: the sha256 of `b"raffle-draw"`, the raffle's address, the request's number and the hash of a recent slot. The hash only keeps the seed from being known ahead of its time. The entries are final from that instruction on.
- **The proof account.** ORAO keeps the request in an account of its own, at the address of the seed. The `DrawRequested` event names it as `vrf_request`, and the Raffle holds the seed as `vrf_seed`. ORAO's authorities answer there: each signs the seed, and the randomness is the XOR of a quorum's signatures. The account, and the transactions that wrote it, are public.
- **Nobody sees an answer first.** The program creates the request account itself, and refuses one that exists. So a raffle is bound to its seed before ORAO has a request for it, and nobody can pick between answers.
- **What is trusted.** ORAO's authorities. One that wanted a particular result could sign to get it, and the program can't tell ([the spike's findings](docs/spikes/pig-114-vrf-on-devnet.md), section 2.5).
- **The winner.** `fulfill_draw` reads the answer once a quorum has given it. The winning entry is the first 8 bytes of the randomness as a little-endian number, modulo the raffle's entries, and the winner is the wallet whose entries hold it: the caller passes that wallet's position, and any other fails. Anyone can work the entry out again from the randomness in the request account and the raffle's `total_entries`.
- **The bias.** The modulo favours some entries over others by one part in 737,869,762,948,382 for 25,000 entries, which the spec accepts.
- **Asking again.** A request that ORAO hasn't answered within 750 slots, about five minutes, can be replaced by a new one with a seed of its own, and only while it is unanswered: nobody drops a winner by asking again. The draw takes the latest request's answer and no earlier one.
- **The break-glass cancel.** Seven days after the first request, the authority can cancel a raffle whose draw is stuck, and only while ORAO hasn't answered its latest request: an answer that is out stands, and anyone records its winner.

[docs/instructions.md](docs/instructions.md), section 3, has all of it under `request_draw`, `fulfill_draw` and `cancel_raffle`.

## Toolchain

| Tool | Version | Pinned in |
| --- | --- | --- |
| Anchor CLI and crates | 1.2.2 | `Anchor.toml`, `programs/raffles/Cargo.toml` |
| Agave (Solana CLI) | 4.1.2 | `Anchor.toml`, `Cargo.toml` (for solana-verify) |
| platform-tools | v1.57 (Rust 1.95.0) | `Cargo.toml` |
| Rust (host) | 1.95.0 | `rust-toolchain.toml` |
| solana-verify (deploys only; needs Docker) | 0.5.2 | `.github/workflows/ci.yml` |
| Node (the TypeScript client only) | 24.19.0 | `.github/workflows/ci.yml` |

The scripts for versions, deployments and the drift check also need `jq`, and `scripts/dump-orao-fixtures.sh` needs `jq` and `bc`.

CI checks that the Anchor and Solana pins agree. To install:

```sh
# AVM must be v1-capable to install Anchor 1.x (avm self-update, once it is).
cargo install avm --git https://github.com/otter-sec/anchor --tag v1.2.2 --locked --force
avm install 1.2.2 && avm use 1.2.2

sh -c "$(curl -sSfL https://release.anza.xyz/v4.1.2/install)"

# Only needed to deploy.
cargo install solana-verify --version 0.5.2 --locked
```

If the active Solana CLI isn't 4.1.2, Anchor switches to it for each command and back afterwards, so make 4.1.2 the active release. Rustup installs Rust 1.95.0 on the first `cargo` command, and `cargo build-sbf` downloads platform-tools v1.57 on the first build.

## Build

```sh
anchor build --ignore-keys
```

This builds `target/deploy/raffles.so` and the IDL at `target/idl/raffles.json`.

The IDL is also committed, as `idls/raffles.json`: the IDL of record, which a release publishes and both clients are generated from. A change to the program's interface changes the built IDL, and the tests then fail until the committed one is the same:

```sh
cp target/idl/raffles.json idls/raffles.json
```

Without the Anchor CLI, take the file from the `idl` artifact of the pull request's CI run.

`--ignore-keys` is deliberate. Anchor compares `declare_id!` against `target/deploy/raffles-keypair.json`, a random key that the build generates when none exists. The real program keypair never enters the repo, so that check can only ever fail. **Never run `anchor keys sync` or `anchor deploy`**: the first rewrites the program ID to the throwaway key, and the second deploys to it.

## Test

```sh
anchor test    # build, then cargo test
cargo test     # rerun after a build
```

The tests run in-process on [LiteSVM](https://github.com/LiteSVM/litesvm): no validator, no network, a few seconds for the suite. Each test gets a fresh VM with `raffles` from `target/deploy` at its declared address, so build before running `cargo test` alone. The VM's deployer holds the program's upgrade authority, as after a deploy.

The VM also runs Token Metadata and mpl-core, and for the authority's tests Squads v4: their mainnet bytecode, dumped into `programs/raffles/tests/fixtures` along with the deploy each came from, Squads' program config account, Piggy Gang's Core collection with one of its pigs, and the Token Metadata accounts of a SOL Gang and a Girl Gang pig. Token Metadata and Squads are immutable on mainnet; when mpl-core ships an upgrade, refresh the dump with `scripts/dump-fixtures.sh` and commit it. The script reads only, and the `solana` CLI still wants a default signer for it. For the draw's tests the VM also runs ORAO VRF, as devnet has it: its bytecode, its network state and its treasury are in `programs/raffles/tests/fixtures/orao`, and `scripts/dump-orao-fixtures.sh` refreshes them. Keys of the tests' stand in for ORAO's fulfillment authorities, so ORAO's own request and fulfillment run. Smoke tests in `metaplex.rs` create an NFT, a token, a Core collection and a Core asset through them. The registry tests and the tests of the two creates make their prizes with the same builders, and the claim's tests mint their Piggies that way: an NFT that its creator verifies, as the fixture set makes its stand-ins.

The tests are one binary, `programs/raffles/tests/integration`, with a module per area and a shared `harness`. Add new areas as modules there, not as new files in `tests/`, so LiteSVM links once.

The account model has unit tests next to its types, in `programs/raffles/src/state`. They check every layout, size, rent figure, enum value and state transition against [docs/account-model.md](docs/account-model.md), so a change to an account fails until the document says the same. The events have the same in `programs/raffles/src/events.rs`, against [docs/events.md](docs/events.md). The list of instructions, their arguments and the errors have it in `instructions.rs`, `state/config.rs` and `error.rs`, against [docs/instructions.md](docs/instructions.md).

The `config`, `authority`, `registry`, `create`, `create_core`, `claim`, `draw`, `cancel`, `prize`, `close` and `close_raffle` modules of the integration tests run each instruction: who can call it, what `Config`, a registry entry or a raffle holds afterwards, each way it fails, and the event it emits, read from the transaction's inner instructions. The `registry` module also holds what `create_raffle` reads: an entry exists from its add to its remove, and at no other time. The `create` module holds a raffle, its escrow and its vault to their bytes, a raffle's copy of the config to surviving every later change of it, and a failed create to leaving nothing behind. The `create_core` module does the same for a Core prize, and runs what the design assumes of mpl-core against mainnet's own bytecode: which plugins are refused, and who can still reach an asset that a Raffle owns. The `claim` module holds a claim to what makes an NFT a Piggy that its wallet holds: each look-alike that Token Metadata can make, a Piggy that was sold, listed or frozen, and mainnet's own rules against two of mainnet's pigs. It holds an entry to what a claim writes: a receipt that keeps its NFT out of a second claim whoever holds it, a position's ranges between other wallets', the cap across a wallet's transactions, and the rent a wallet fronts. It holds the Full Gang bonus to once for a wallet, across claims and at the cap, and runs each of the spec's worked examples. It measures a claim's size and its compute. The `draw` module holds a request to who may send it and when, to the seed it asks ORAO for and the slot it names, to a request account that nobody asked ORAO for first, and to the vault paying: a vault that can't fails the request whole. It runs ORAO's answer too, the rent that comes back with it, and `fulfill_draw` on it: the first entry and the last, a wallet's later ranges, each position that isn't the winner's, and a second answer. It asks again after the retry timeout, and never once ORAO has answered. The `cancel` module holds a cancel to the authority, to the time before the request, and to the break-glass delay, and holds an answer that is out to standing. The `prize` module holds a prize's way out of escrow to the winner within the claim window and to the creator after it, for a token and for a Core asset. The `close` module holds the entry accounts' rent to the wallets that paid it, and to the raffle's end or its backstop. The `close_raffle` module holds a raffle's close to everything the Raffle, its escrow and its vault held going to its creator, once its prize is out and its entry accounts are closed: tokens sent to the escrow after the payout are burned, and a pause holds nothing back. The `vault` module runs the authority's instructions, a cancel among them, and the two creates as Squads vault transactions: a multisig of two out of three, a transaction for its vault, the approvals and the execution, all by the Squads program that mainnet runs. `squads.rs` builds those instructions by hand, because Squads' own crate is on an older Solana SDK.

LiteSVM takes a transaction of any size. The harness refuses one over 1,232 bytes, the most a cluster takes.

The `interface` module of the integration tests holds the released interface to the program: the committed IDL is the one the build wrote, the events and instructions documents list the IDL's events, instructions and errors, with each instruction's accounts as the IDL orders them, and the Rust client in `clients/rust` has the program's ID, version and addresses and reads the events it emits and the accounts it stores.

The `claim` module prints what a claim's compute came to:

```sh
cargo test -p raffles --test integration claim::a_claims_compute -- --nocapture
```

One of its tests runs the fixture set (PIG-115) through `claim_entries`: each stand-in passes and each look-alike fails. The accounts are in `programs/raffles/tests/fixtures/stand-ins`, and come from `scripts/fixtures/localnet.sh`, which builds the set on a local validator.

CI runs the blocks below, each from the repository root:

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
anchor build --ignore-keys
cargo test --workspace
```

Clippy flags `unwrap`, `expect`, `panic`, lossy `as` casts and float arithmetic in program code; test code may unwrap. The lint set lives in `[workspace.lints]` in `Cargo.toml`.

`scripts/fixtures` is a workspace of its own, because `cargo build-sbf` builds every workspace member for SBF and an RPC client doesn't compile there. CI checks it in a separate job:

```sh
cd scripts/fixtures
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

The two clients have a job each. The Rust client is its own workspace, and its consumers build on Rust 1.90:

```sh
cd clients/rust
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo +1.90 build --locked
```

Nothing the TypeScript client generates is committed:

```sh
cd clients/ts
npm ci --ignore-scripts
npm run build
npm test
```

CI also checks that the program, the IDL and both clients are at one version (`scripts/version.sh check`), that `deployments.json` is well-formed (`scripts/deployments.sh check`), and that the drift check fails on a deliberate mismatch.

## Deploy to devnet

```sh
scripts/deploy-devnet.sh --dry-run    # build and every check, no SOL spent
scripts/deploy-devnet.sh
```

The script builds with `solana-verify build` in Docker, which pins the whole build environment. Everyone who deploys the same commit ships the same bytes, and the CI `verifiable` job's `raffles-verifiable` artifact carries that commit's hash. To check what devnet runs:

```sh
solana-verify -u devnet get-program-hash RAFA9shRkA8Q9h2bSzCHGtaXNTE39yHV8DtxdguSsYM
```

The script refuses to deploy when:

- the RPC isn't devnet (it compares the genesis hash)
- the Solana CLI isn't the pinned version
- `programs/` or `Cargo.*` has uncommitted changes (override with `--allow-dirty`)
- `HEAD` isn't a release: the tag `v<version>` of the program's version (override with `--untagged`)
- `deployments.json` doesn't pass its check, or lacks a deployment that `main` has recorded, as a checkout of an older tag does
- the authority keypair doesn't match the program's upgrade authority on devnet
- `HEAD` moves while it builds

It upgrades when the program exists and does the first deploy otherwise. After deploying, it checks that the on-chain hash matches the build. Then it records the deployment in `deployments.json`: the release, the commit, the slot and the hashes. Commit that file. It is what tells the indexer, raffles-services and the app which interface devnet speaks, and an `--untagged` deployment is recorded without a version, so they can tell that no release describes it ([docs/releases.md](docs/releases.md), section 3).

The public devnet RPC rate-limits the write transactions of a deploy, so set `RAFFLES_DEVNET_RPC_URL` to a Helius devnet URL. The build image is `linux/amd64`, so it runs under emulation and slower on Apple Silicon. An interrupted deploy leaves a buffer account holding the SOL; reclaim it with `solana program close --buffers -k <authority keypair> -u devnet`.

## Keys

No key ever enters the repo. `*-keypair.json` is gitignored as a backstop.

| Key | Default path | Needed for |
| --- | --- | --- |
| Program keypair (`RAFA…`) | `~/.config/solana/piggygang/raffles-program-devnet.json` | The first devnet deploy only |
| Devnet upgrade authority | `~/.config/solana/piggygang/raffles-devnet-authority.json` | Every devnet deploy; it also pays, so keep a few SOL on it |
| Devnet fixtures seed | `~/.config/solana/piggygang/devnet-fixtures-seed.json` | `scripts/fixtures` on devnet: every fixture key derives from it (PIG-115) |

The raffles keys and the fixtures seed are team secrets. Their canonical copies live in the team password manager: copy them to the paths above. You can also point `RAFFLES_PROGRAM_KEYPAIR` and `RAFFLES_DEVNET_AUTHORITY` at the raffles keys, and `--seed-file` at the seed. After the first deploy, the program keypair has no further use, because the address is permanent and only the upgrade authority can change the program. If the authority doesn't exist yet, create it once and store it in the password manager:

```sh
solana-keygen new -o ~/.config/solana/piggygang/raffles-devnet-authority.json
solana airdrop 2 -u devnet -k ~/.config/solana/piggygang/raffles-devnet-authority.json
```

The program ID changes only through a reviewed edit of `declare_id!` and of both `[programs.*]` entries in `Anchor.toml`. On mainnet the upgrade authority will be the Squads v4 vault, as the architecture lays out; the mainnet program and its verified-build submission are out of scope here.

## Dependencies

Anchor 1.2.2 is built on the Solana 3 crates, and every dependency is aligned to that one SDK. `anchor-lang` has its `event-cpi` feature on, because the program emits events as inner instructions ([docs/events.md](docs/events.md)), and `init-if-needed`, because `create_raffle` takes an escrow that someone created before the raffle, and `claim_entries` the position that a wallet's earlier claim opened ([docs/instructions.md](docs/instructions.md)).

- **Token Metadata** comes through `anchor-spl`'s `metadata` feature (`anchor_spl::metadata::mpl_token_metadata`). It pins the `mpl-token-metadata` release built on Solana 3; the latest stable, 5.1.1, is still Solana 2.
- **mpl-core** is used without its `anchor` features, which target Anchor 0.31/0.32.
- **ORAO VRF** is `orao-solana-vrf` with its `cpi` feature alone. Its client half needs a newer Rust, and without one of its `solana-v*` features the crate follows the Solana crates that `anchor-lang` is on. `src/vrf.rs` is the one module that names it.
- **sha256** comes from `solana-sha256-hasher`, for a draw's seed: Anchor's own `solana_program` has no hash. Off-chain it needs the crate's `sha2` feature, which the manifest turns on for every target but Solana's.
- **One Solana SDK.** The Metaplex crates ask for `solana-program` 3, and `Cargo.lock` has it once. CI fails if a second `solana-program` appears: a dependency that brought another major would bring a second SDK.
- **LiteSVM** is 0.16, which runs the Agave 4.2 runtime. That's the newest that builds on Rust 1.95: 0.15 breaks against the 4.2 crates, and 0.17 and later need the 4.3 runtime, which needs Rust 1.97. The workspace uses resolver 3, so `cargo update` stays on versions that build with `rust-version`.

## Layout

```text
programs/raffles/src/                 the program
programs/raffles/tests/integration/   LiteSVM tests: harness and one module per area
programs/raffles/tests/fixtures/      Token Metadata, mpl-core and Squads v4 dumped from mainnet,
                                      mainnet pigs, the fixture set's stand-ins, and ORAO VRF
                                      dumped from devnet
scripts/fixtures/                     PIG-115 devnet fixtures (its own workspace) and their outputs
idls/raffles.json                     the IDL of record: what a release publishes
clients/rust/                         the Rust client, from the IDL (its own workspace)
clients/ts/                           the TypeScript client, generated from the IDL by Codama
deployments.json                      which release each cluster runs, and since which slot
docs/account-model.md                 accounts, sizes, rent and the state machine
docs/events.md                        events, their layouts and how they are emitted
docs/instructions.md                  instructions, their accounts, arguments and errors
docs/releases.md                      releases, pinning one, deployments.json and the drift check
docs/spikes/                          spike write-ups
scripts/                              deploy-devnet.sh, the fixture dumps (dump-*.sh), and
                                      version.sh, deployments.sh and idl-drift.sh for releases
.github/actions/idl-drift/            the drift check, as an action for the consumers
```
