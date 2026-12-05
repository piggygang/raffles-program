# Releases

|  |  |
| --- | --- |
| Issue | PIG-117 |
| Date | 2026-11-15 |
| Code | `idls/raffles.json`, `clients/`, `deployments.json`, `.github/workflows/release.yml`, `.github/actions/idl-drift`, `scripts/version.sh`, `scripts/deployments.sh`, `scripts/idl-drift.sh` |
| Status | The pipeline, with no release yet. `v0.1.0` belongs to PIG-155, once the instructions exist. |
| Built on | Architecture 1.2 §1, the [account model](account-model.md), the [events](events.md) and the [instructions](instructions.md) |

## Summary

- **A release is a tag, `vX.Y.Z`.** The program, its IDL and both clients carry that one version.
- **It publishes the program's interface:** the IDL, the verifiable build, a TypeScript client and a Rust client (section 1).
- **A consumer pins a release in one line,** and moves to another by changing that line (section 2).
- **`deployments.json` says which release each cluster runs,** and since which slot (section 3).
- **The drift check** fails a consumer's CI when its copy of the IDL isn't the pinned release's (section 2).
- **An interface can't change quietly.** CI fails when the committed IDL isn't the one the program builds, and when a released version's IDL changes without a new version (section 5).

## 1. What a release is

| Artifact | What it is | Where |
| --- | --- | --- |
| `raffles.json` | The Anchor IDL: `idls/raffles.json` at the tag, byte for byte | The GitHub release, and the tag's tree |
| `raffles.so` | The verifiable build, the one `scripts/deploy-devnet.sh` deploys | The GitHub release |
| `raffles-client.tgz` | The TypeScript client, `@piggygang/raffles-client`: Codama's reading of the IDL, for `@solana/kit` | The GitHub release, and npm once it is switched on (section 6) |
| `raffles-client`, the crate | The Rust client: the IDL, and what Anchor's `declare_program!` generates from it | The tag itself: a git dependency |
| `SHA256SUMS` | sha256 of the three files | The GitHub release |

- **The IDL of record is `idls/raffles.json`.** It is committed, so a pull request that changes the interface shows it. Everything else derives from that file: both clients are generated from it and neither is written by hand, apart from the program's addresses in the Rust client, and a draw's seed and its winning entry in both.
- **The IDL hash** is the sha256 of `raffles.json`'s bytes. `deployments.json` records it for every deployment.
- **The executable hash** is what `solana-verify get-executable-hash` prints for `raffles.so`. A cluster that runs the release reports the same from `solana-verify get-program-hash`.
- **A release never changes.** A fix is the next version.
- **Versions, while they start with 0:**

  | Change | Next version |
  | --- | --- |
  | The interface changes: an instruction, an account, an event, a type, an error or a constant | `0.Y+1.0` |
  | Anything else: the program's code, or only a doc comment the IDL carries | `0.Y.Z+1` |

  The IDL carries the version and the doc comments, so every release has its own IDL hash, and a consumer bumps for each. Once a version is released, any change to the IDL needs the next one, a doc comment included: `scripts/version.sh check` enforces that much, and the table is how to choose it.

## 2. Pinning a release

| Consumer | Pins | To move to another release | What fails on drift |
| --- | --- | --- | --- |
| The indexer, `crates/raffles` | The Rust client's tag | Change the tag in `Cargo.toml` | `cargo build --locked`: `Cargo.lock` names the tag's commit |
| raffles-services, `program` | The Rust client's tag | Change the tag in `Cargo.toml` | The same |
| The app | The TypeScript client's version | Change it in `package.json` | `pnpm install --frozen-lockfile`: the lockfile pins the tarball |
| Anything that vendors `raffles.json` | The drift check's tag | Change the tag, and take that release's file | The drift check |

### The Rust client

```toml
# The typed client.
raffles-client = { git = "https://github.com/piggygang/raffles-program", tag = "v0.1.0" }

# Or the IDL alone, without a single dependency.
raffles-client = { git = "https://github.com/piggygang/raffles-program", tag = "v0.1.0", default-features = false }
```

- **Without a feature:** `raffles_client::IDL`, the release's `raffles.json` as a string, `VERSION`, and `winner_index`. A decoder that reads the IDL itself needs nothing more, and has no copy to drift.
- **With `anchor`, the default:**
  - `accounts`, `events` and `types`, with their Borsh layouts
  - `constants` and `error`
  - `client::args` and `client::accounts`, which build every instruction
  - `parsers::Account`, `parsers::Event` and `parsers::Instruction`, which read one from bytes
  - `pda`: every address of [account model](account-model.md) section 2, the event authority, and the accounts of other programs that an instruction takes at a derived address: the ProgramData account for `init_config`, a mint's Token Metadata account, which `create_raffle` takes for its prize and `claim_entries` for each Token Metadata NFT, a wallet's associated token account, which a token prize goes to from `claim_prize` and `reclaim_prize` (`pda::token_account`), and ORAO's network state and its request account for a seed, which `request_draw` takes, and `fulfill_draw`, a later request and the break-glass cancel take for the raffle's `vrf_seed`
  - `draw_seed`: the seed of a raffle's randomness request, which the request account's address derives from ([instructions](instructions.md), section 3)
  - `winner_index`: the entry that a draw's randomness picks among a raffle's entries, whose position `fulfill_draw` takes as the winner's. It needs no feature.
  - `read_event`: the event in an inner instruction's data ([events](events.md), section 1)
  - `anchor_lang`: the Anchor these types are built with, for `Pubkey` and its traits, so a consumer needs none of its own
- **It builds on Rust 1.90,** which CI checks. The indexer and raffles-services are there.
- **The typed client costs 131 crates:** `anchor-lang` 1.2.2 and the Solana 3 crates under it. The indexer has none of them today. The IDL alone costs none.

### The TypeScript client

```json
"@piggygang/raffles-client": "https://github.com/piggygang/raffles-program/releases/download/v0.1.0/raffles-client.tgz"
```

Once the package is on npm (section 6), the version alone does: `"@piggygang/raffles-client": "0.1.0"`.

- **What it has:** an instruction builder and parser for each instruction, a codec for each account, event and type, the errors with their messages, the constants, `RAFFLES_PROGRAM_ADDRESS`, `VERSION`, `EVENT_TAG` with `getEventData` for event instructions, `getDrawSeed` with `findVrfRequestPda` for a draw's request, and `getWinnerIndex` for its winning entry. The IDL itself is `@piggygang/raffles-client/idl.json`.
- **An instruction's arguments are the IDL's.** `init_config` takes `settings`, a `ConfigSettings`, and `create_raffle` its `terms`, a `RaffleTerms`, as in the Rust client and in the [instructions](instructions.md). Codama's default would spread a struct argument over the instruction and drop its type, so the generator leaves that step out.
- **A builder places the accounts the IDL places,** and the two that every emitting instruction ends with: the event authority and the program. The `…Async` builders derive `Config`'s address and the event authority's; the plain ones take them. Every builder also places an account that the program takes at the address of an argument, which the IDL doesn't say: `allowlist_add`'s `prize` (below, "What the clients don't have yet").
- **`create_raffle` takes four accounts from its caller:** the creator, the prize's mint, the prize's entry and the token account the prize comes from. The `…Async` builder derives the raffle, its vault, the creator's entry, the prize's metadata and the escrow, the last two under other programs.
- **`create_core_raffle` takes four as well:** the creator, the asset, its collection and the collection's entry. The `…Async` builder derives the raffle, its vault and the creator's entry, and places mpl-core at the address the IDL gives.
- **`claim_entries` takes the wallet and the raffle,** and its `ruleIndexes` as bytes. The `…Async` builder derives the wallet's position from the two, and returns the instruction with its own seven accounts. The caller appends the accounts of each NFT, in the order of the rule indexes: the NFT's own read-only, then its receipt, writable, which `findEntryReceiptPda` derives. The IDL lists none of them (below, "What the clients don't have yet").
- **`request_draw` takes three accounts from its caller,** and `slot`: the raffle, ORAO's treasury and the request account. The `…Async` builder derives the raffle's vault, and places the SlotHashes sysvar, ORAO's network state and ORAO's program at the addresses the IDL gives. No account signs, so the builder takes no signer. `getDrawSeed` makes the seed that the request account's address derives from, and `findVrfRequestPda` that address (below). A later request takes a fourth: `vrfPreviousRequest`, ORAO's request account for the raffle's `vrfSeed`, which `findVrfRequestPda` derives too. A first request passes none.
- **`fulfill_draw` takes three accounts from its caller:** the raffle, the request account and the winner's position. The builder places the event authority and the program. The IDL derives the raffle and the position from their own fields, which a builder can't read, so the caller passes both. The request account is `findVrfRequestPda` of the raffle's `vrfSeed`, and the winner's position the one whose ranges hold `getWinnerIndex` of ORAO's randomness and the raffle's `totalEntries` (below).
- **`cancel_raffle` takes two accounts from its caller,** and `reason`, a `CancelReason`'s byte: the authority, which signs, and the raffle. The `…Async` builder derives `Config`, and places the event authority and the program. The break-glass cancel takes ORAO's request account for the raffle's `vrfSeed` too, as `vrfRequest`.
- **`claim_prize` takes three accounts from its caller:** the winner, which signs, the raffle and its `prizeMint`, which the caller reads off the raffle. The `…Async` builder derives the escrow and the winner's token account, both under the Associated Token program, and places the three programs. **`reclaim_prize` takes four:** the caller, which signs, the raffle, its `creator` and its `prizeMint`, and the builder derives the escrow and the creator's token account the same way.
- **`claim_core_prize` and `reclaim_core_prize` take the asset and its collection,** with the signer and the raffle, and the reclaim the raffle's `creator` too: the asset is the raffle's `prizeMint`, and the collection the one that the asset names, or none. The builder places mpl-core, the system program, the event authority and the program. The caller appends the account of each oracle on the asset or its collection to the instruction's `accounts` (below, "What the clients don't have yet").
- **`close_entry_accounts` takes one account from its caller:** the raffle. Nothing signs, and the builder places the event authority and the program. The caller appends each entry account to the instruction's `accounts`, writable, with the wallet that the account names right after it, writable too: `findEntryPositionPda` or `findEntryReceiptPda` gives its address (below, "What the clients don't have yet").
- **`close_raffle` takes three accounts from its caller:** the raffle, its `creator` and its `prizeMint`, which the caller reads off the raffle. Nothing signs. The `…Async` builder derives the vault and the escrow, the escrow under the Associated Token program, and places the two programs, the event authority and the program. **`close_core_raffle` takes two:** the raffle and its `creator`, and the builder derives the vault. Every lamport goes to that creator.
- **An optional account** that a plain builder isn't given is the program's own address, which Anchor reads as none. An `…Async` builder derives it where the IDL says how, as it does for `create_raffle`'s two and for `create_core_raffle`'s one: the program reads each only when the create depends on it ([instructions](instructions.md), section 3). `request_draw`'s `vrfPreviousRequest` and `cancel_raffle`'s `vrfRequest` have no derivation in the IDL, so a builder that isn't given one places the program's address. The program reads each only for a raffle that is Drawing. The Core claim's and reclaim's `prizeCollection` has none either: the program's address there is an asset of no collection, which mpl-core takes.
- **It is built on `@solana/kit`,** a peer dependency, version 8.5 or later. It needs neither `@solana/web3.js` nor a `Buffer` polyfill.
- **ES modules only.**

### A vendored IDL, and the drift check

A repository that keeps its own copy of `raffles.json` checks it in CI:

```yaml
- uses: piggygang/raffles-program/.github/actions/idl-drift@v0.1.0
  with:
    idl: idls/raffles.json
```

- **The tag is the pin.** The action is this repository at that tag, so it compares the copy with the tag's `idls/raffles.json`. It fetches nothing.
- **It compares bytes.** A copy that a formatter rewrote fails, and the check says that this is all that differs: the IDL hash is of the bytes.
- **`cluster: devnet`** also reads `deployments.json` on `main`, and warns when devnet's last deployment has another IDL than the pinned release. `strict: true` makes that a failure. This is the other direction of drift: the copy is right, and the cluster has moved on.
- **Outside GitHub Actions:** `scripts/idl-drift.sh <copy> --release 0.1.0` fetches the release's `raffles.json` and compares.

### What the clients don't have yet

- **Accounts.** Anchor puts an account in the IDL once an instruction names it, so the clients gain each account with its instruction. They have `Config`, `CreatorEntry`, `PrizeEntry`, `Raffle` and `EntryPosition` so far. `EntryReceipt` never arrives: receipts are passed as remaining accounts. Its layout is in the [account model](account-model.md), section 4, and its type in the program's own crate.
- **Addresses in TypeScript.** Codama generates an address function for each account that the IDL derives from seeds, under this program: `findConfigPda`, `findCreatorEntryPda`, `findPrizeEntryPda`, `findRafflePda`, `findVaultPda` and `findEntryPositionPda` so far. The registry instructions derive an entry from their arguments, so their `…Async` builders place it for the caller. Codama can't generate one for a receipt, which no instruction names among its own accounts. The generator adds `findEntryReceiptPda` by hand, with Codama's `addPdasVisitor`, as it adds `findEventAuthorityPda`: `clients/ts/scripts/unlisted-addresses.mjs` lists such addresses, each with the IDL constant that is its prefix. The Rust client has them all in `pda`.
- **Addresses under other programs.** `create_raffle`'s escrow is the Raffle's associated token account, and its `prize_metadata` Token Metadata's account for the mint. The IDL derives both, and the `…Async` builder places both, but Codama makes no address function for another program's address. The Rust client has `pda::token_escrow` and `pda::token_metadata`. The claims and the reclaims of a token take the escrow and the winner's or the creator's associated token account the same way: the `…Async` builders place both, and the Rust client has `pda::token_escrow` and `pda::token_account`. So does `close_raffle` the escrow.
- **One address, two derivations.** A `CreatorEntry` is at `[b"creator", wallet]`. The registry instructions take the wallet as an argument, and the two creates as their `creator` account. Codama names a seed after where its value comes from, and takes the two for two addresses: it would make a second address function, and rename `findCreatorEntryPda` to do it. `clients/ts/scripts/seed-names.mjs` gives such a seed its one name, and the generator fails on an address with two functions.
- **An address the IDL can't derive.** The `PrizeEntry` that a create reads has its own `kind` and `address` as its seeds, so the IDL's derivation needs the account it is for. Neither client can follow it: the caller passes the entry, from `findPrizeEntryPda` or `pda::prize_entry`. The `Raffle` that `claim_entries` enters is the same, and so is the one that `request_draw`, `fulfill_draw`, `cancel_raffle`, the claims and the reclaims of a prize, `close_entry_accounts` and the closes of a raffle take: its seeds are its own creator and nonce, and the caller passes the raffle.
- **A claim's NFTs.** `claim_entries` takes each NFT's accounts after its own: for a Token Metadata NFT, the wallet's token account and the mint's metadata account, and for a Core asset the asset itself. After them comes the NFT's receipt, writable ([instructions](instructions.md), section 3). An IDL lists an instruction's own accounts and nothing after them, so neither client has these. A caller of the Rust client pushes them onto `client::accounts::ClaimEntries`' account metas, and one of the TypeScript client appends them to the instruction's `accounts`. `pda::token_metadata` derives the metadata's address, and `pda::entry_receipt` or `findEntryReceiptPda` the receipt's, from the raffle and the NFT: a Token Metadata NFT's mint, or the asset. A Core asset has no address to derive: the caller has the asset's own.
- **A close's entry accounts.** `close_entry_accounts` takes each position and receipt that it closes after its own accounts, writable, with the wallet that the account names after it, writable too ([instructions](instructions.md), section 3). The IDL lists neither, as it lists no NFT of a claim. A caller of the Rust client pushes them onto `client::accounts::CloseEntryAccounts`' account metas, and one of the TypeScript client appends them to the instruction's `accounts`. `pda::entry_position` or `findEntryPositionPda` derives a position's address from the raffle and the wallet, and `pda::entry_receipt` or `findEntryReceiptPda` a receipt's from the raffle and the NFT. Neither client finds a raffle's entry accounts: a caller reads the program's accounts of the two types with the raffle at offset 9, or takes them from the indexer.
- **An address that an account's data gives.** `create_core_raffle` takes `prize_collection` at its entry's `address`, which the IDL doesn't say. The caller passes the collection, which it needed for the entry's address anyway. `request_draw` takes `vrf_treasury` the same way: ORAO's network state names it, in the 32 bytes from offset 40 of its data, and ORAO checks it. The caller reads it there. The claims and the reclaims of a prize take the prize at the raffle's `prize_mint`, and a reclaim the creator at its `creator`: the caller reads the raffle for both. A Core prize's collection is the one that the asset's update authority names, `Collection(address)`: the caller reads the asset for it.
- **An oracle's account.** `claim_core_prize` and `reclaim_core_prize` pass the accounts after their own on to mpl-core: the account of each oracle that the update authority of the asset's collection put on the asset or on the collection ([instructions](instructions.md), section 3). An IDL lists nothing after an instruction's own accounts, so a caller appends them, as it appends a claim's NFTs.
- **A draw's request.** `request_draw` takes ORAO's request account at the address of the request's seed. The seed is a sha256 over the hash of a recent slot, which the caller reads from the SlotHashes sysvar and names in `slot` ([instructions](instructions.md), section 3). An IDL has no way to say any of that, so the caller makes the seed and passes the account.
  - The seed is written by hand in both clients, from the IDL's `VRF_SEED_PREFIX`: `draw_seed` in Rust, and `getDrawSeed` in TypeScript, which is asynchronous because a browser's sha256 is. Each takes the raffle, the request's number, which is 1 for a raffle's first request and the raffle's `vrf_requests` plus 1 for a later one, and the slot's hash.
  - The request account is `pda::vrf_request` or `findVrfRequestPda` of the seed, under ORAO's program. The Rust client also has `pda::vrf_network_state`, which the IDL gives as a fixed address.
  - A later request and the break-glass cancel also take ORAO's request account for the raffle's `vrf_seed`, which the caller reads from the raffle: `pda::vrf_request` or `findVrfRequestPda` of it.
  - Neither client reads the sysvar. Its data is the number of its entries as a `u64`, then the entries from the newest slot down, each a slot as a little-endian `u64` and its 32-byte hash. A caller names the first one.
  - Both clients' tests hold the seed to the same values as the program's own test.
- **A draw's answer.** `fulfill_draw` takes the winner's position, which the caller finds: the one whose ranges hold the winning entry ([instructions](instructions.md), section 3).
  - The winning entry is written by hand in both clients: `winner_index` in Rust, and `getWinnerIndex` in TypeScript. Each takes ORAO's 64 bytes of randomness and the raffle's `total_entries`, and both clients' tests hold it to the same values as the program's own test.
  - Neither client reads ORAO's request account. In a fulfilled request's data, byte 8 is 1, and the randomness is the 64 bytes from offset 73.
  - Neither finds the position. A caller reads the raffle's positions, the program's `EntryPosition` accounts with the raffle at offset 9, or the indexer's entries, and takes the one whose ranges hold the entry.
- **One address given twice.** `allowlist_add` takes the allowlisted address as its `address` argument and as its `prize` account, which the program reads. The IDL doesn't say that the two are one, so a caller of the Rust client passes both. The TypeScript builders place `prize` at `address`: `clients/ts/scripts/argument-accounts.mjs` lists such accounts for the generator and for the tests.

## 3. deployments.json

Which release each cluster runs, and every deployment before it.

```json
{
  "schema": 1,
  "clusters": {
    "devnet": {
      "program_id": "RAFA9shRkA8Q9h2bSzCHGtaXNTE39yHV8DtxdguSsYM",
      "deployments": [
        {
          "version": "0.1.0",
          "commit": "8d547cb2a1f0c3e4d5b6a798897a6b5c4d3e2f10",
          "slot": 412345678,
          "executable_hash": "5f0c…",
          "idl_sha256": "e423…"
        }
      ]
    },
    "mainnet-beta": { "program_id": null, "deployments": [] }
  }
}
```

| Field | Is |
| --- | --- |
| `program_id` | The program's address on the cluster, or `null` before it has one. It stays once the cluster has a deployment. |
| `deployments` | Every deployment, oldest first. The last one is what the cluster runs. |
| `version` | The release, without the `v`. `null` for a build that isn't a release. |
| `commit` | The commit that was built. `null` when the tree had uncommitted changes. |
| `slot` | The slot the deployment landed in |
| `executable_hash` | What `solana-verify get-program-hash` printed after the deployment |
| `idl_sha256` | The IDL hash of what was deployed |

- **The first deployment's `slot` is where the program's history starts:** the `deploy_slot` of the indexer's `raffles.toml`, and the floor of its backfill. A later deployment's slot is where the interface may have changed, so a replay decodes each transaction with the release that was live at its slot.
- **`scripts/deploy-devnet.sh` writes it,** after it has checked the hash on-chain. It refuses to deploy what it couldn't record: without `--untagged`, `HEAD` has to be the release's tag, and the file has to pass its check as it is.
- **A `null` version says the cluster runs an interface no release describes.** A consumer can still compare `idl_sha256` with its pinned release's.
- **The file is committed to `main` after the deployment,** in a pull request. So the tag of a release never contains its own deployment: read the file from `main`.
- **The file only grows.** A deployment, once recorded, keeps its place and its cluster's `program_id`: under another address it would be another program's deployment. A checkout of an older tag has the file as it was at the tag, and appending to that would drop every deployment since, the first one's slot with them. So before it builds, the deploy script compares the file with `main`'s, stops when `main` has recorded more, and says how to take `main`'s file first.
- **CI checks it.** The file has the format above, devnet's `program_id` is `declare_id!`, slots only grow, each release it names is that tag's commit and IDL, and a pull request keeps every deployment its base has, under the same `program_id`.

## 4. Cutting a release

1. **Set the version,** in the pull request that completes the release:

   ```sh
   scripts/version.sh set 0.2.0
   anchor build --ignore-keys
   cp target/idl/raffles.json idls/raffles.json
   ```

   The first command writes the version into the program's and both clients' manifests and lockfiles. The IDL takes it from the build.
2. **Tag the merged commit** on `main`, and push the tag: `v0.2.0`. A person does this.
3. **The release workflow** runs the whole gate on the tag, then publishes the artifacts of section 1 from what the gate built. A tag that doesn't match the version, or a commit that fails the gate, publishes nothing. A run that stopped halfway can be run again: it publishes the release, or finds it published and checks that its files are the same.
4. **Deploy it,** from the tag: `scripts/deploy-devnet.sh`. Commit the `deployments.json` it wrote, in a pull request to `main`.
5. **Each consumer bumps its pin.**

A release that is only deployed later, or never, is still a release: the tag and the deployment are separate steps.

## 5. What keeps it true

- **The committed IDL is the one the program builds.** `cargo test` compares `idls/raffles.json` with `target/idl/raffles.json`, which the build wrote. CI uploads the built IDL as the `idl` artifact before it runs the tests, so a failed run hands over the file to commit.
- **A released version's IDL is frozen.** `scripts/version.sh check` fails when the version's tag exists and `idls/raffles.json` no longer matches it.
- **One version.** The same script fails when the program, the IDL and the two clients disagree, and the release workflow when the tag isn't that version.
- **The Rust client is the program.** The program's `interface` tests check its program ID, its version, every address in `pda` against the program's own, and that it reads the events the program emits and the accounts it stores. The tests that run the instructions derive every account with `pda`, and check `draw_seed`, `winner_index` and the two addresses of ORAO's against the program's own. The client's own tests hold `pda` to the seeds the IDL gives the registry entries, the accounts of the two creates, those of a claim, those of a request, those of an answer, those of a prize's claim and reclaim, those of a close of entry accounts, and those of the two closes of a raffle, and the seed and the winning entry to fixed values.
- **The instructions document lists the IDL's instructions and errors,** and no others ([instructions](instructions.md), section 10).
- **The TypeScript client reads the IDL as Borsh does.** Its tests make a value of every type in the IDL, encode it with a second implementation of Borsh, and require every generated codec to agree in both directions. They also build every instruction, and require each account to be where the IDL places it, with who signs and what is written. An address that the IDL derives from the instruction's arguments and accounts, under this program or another, has to be the one the builder derives. An account the generator places at an argument has to be there, and an optional account that isn't passed has to be the program's address. An address that the generator adds by hand has to be the one its listed seeds derive. They name nothing from the interface, so they hold as it grows. The ones that do are the draw's, which is written by hand: they hold `getDrawSeed` and `getWinnerIndex` to the program's values, and `findVrfRequestPda` to ORAO's address in the IDL.
- **The events document lists the IDL's events** ([events](events.md), section 8).
- **The drift check works.** CI runs the action on a copy of the IDL, which passes, and the script on a copy from another release, which has to fail with the status for drift.

```sh
cargo test -p raffles --test integration interface      # after anchor build
(cd clients/rust && cargo test --locked)
(cd clients/ts && npm ci --ignore-scripts && npm run build && npm test)
scripts/version.sh check && scripts/deployments.sh check
```

## 6. Switching npm on

The release workflow always attaches `raffles-client.tgz`, which installs by its URL. Publishing to the npm registry is off until someone with the accounts does this once:

1. Create the `piggygang` organization on npmjs.com: it owns the `@piggygang` scope. No package exists under it today.
2. Publish the first version by hand, from the release's tarball: `npm publish raffles-client.tgz --access public`. A trusted publisher can only be added to a package that exists.
3. In the package's settings, add a trusted publisher: GitHub Actions, organization `piggygang`, repository `raffles-program`, workflow `release.yml`, with `npm publish` among the allowed actions.
4. Set the repository variable `NPM_PUBLISH` to `true`.

From then on a tag publishes with a short-lived token from GitHub, and no npm token is stored anywhere.

Two settings on GitHub are worth making at the same time:

- A tag ruleset for `v*`, so that only maintainers create release tags and nobody moves one.
- `client-rust`, `client-ts` and `idl-drift` as required checks, next to `check` and `verifiable`.

## 7. What the later issues have to keep true

- **Every issue that changes the interface.** Copy the built IDL over `idls/raffles.json` in the same pull request. The clients need nothing: they follow the IDL.
- **The program's tests name nothing the Rust client generates from the IDL's contents,** such as an event's type or a variant of `parsers::Account`. `anchor build` compiles the tests in order to write the IDL, so a test that needed the new IDL to compile could never get it. `interface.rs` uses what the client writes by hand, and what any IDL gives it, such as the `parsers::Account` enum itself.
- **`claim_entries` (PIG-84, PIG-143, PIG-144, PIG-145).** Landed, and section 2 has what the clients make of it. PIG-143 gave the interface two errors, and no account: a Core asset is one more for the caller to append. PIG-144 named the wallet's `EntryPosition`, which the IDL derives from the raffle and the wallet: both clients place it, and gained the account. It gave the interface four errors too, and the TypeScript generator the receipt's address (section 2). The NFTs' accounts stay the caller's to append, a receipt and a Core asset among them. PIG-145 landed the Full Gang bonus, and changed no account, no argument, no event and no error of the claim's: the IDL differs in its texts alone.
- **An address that no instruction names among its own accounts,** as a claim takes each NFT's `EntryReceipt` after them. Add it to `clients/ts/scripts/unlisted-addresses.mjs`, with the IDL constant that is its prefix and the addresses it derives from, and to the Rust client's `pda`. The generator stops when an instruction comes to name the account: the IDL then derives the address, and the line goes.
- **A seed that an accounts struct takes from an argument or an account.** Spell it as a method call or a plain name, such as `kind.to_le_bytes()`. Anchor leaves an address out of the IDL when it can't read one of its seeds, `&[kind]` for one, and the build doesn't say so. The TypeScript tests derive every address the IDL makes of constants, arguments and other accounts' addresses, and fail on any other seed until they cover it. They can't see an address the IDL lacks: the Rust client's tests name each registry entry and each derived account of the two creates, and fail when the IDL gives one no seeds, so a new address gets its line there. A claim's has its own test, and so has a request's.
- **An address that a second instruction derives from another value,** as each create derives a `CreatorEntry` from its `creator` account. Add the seed to `clients/ts/scripts/seed-names.mjs`, with the name it has in the first derivation. The generator stops with the address it found two functions for.
- **An optional account.** The `…Async` builder derives it whenever the IDL says how: not passing it doesn't leave it out, and only the program's address in its place does. So either the program reads it only when it needs it, as `create_raffle` does, or the generator has to drop the derivation.
- **An account that an accounts struct takes at an argument's address,** as `allowlist_add` takes `prize` with `address = address`. Add it to `clients/ts/scripts/argument-accounts.mjs`. The IDL doesn't say where such an account is, so no test notices a missing line: the builders would make the caller give the address twice.
- **`create_raffle` and `create_core_raffle`.** Landed, and section 2 has what the clients make of their accounts. Their `terms` are one argument in both clients, a `RaffleTerms`. The draw-fee vault is at `[b"vault", raffle]`, an address the IDL derives, so the builders place it. `request_draw` derives it from its `raffle` account too. When a later instruction derives the vault from an account of another name than `raffle`, that seed gets its line in `seed-names.mjs`, as below.
- **A new kind of type in the IDL,** such as a struct with unnamed fields, fails the TypeScript tests until `clients/ts/tests/reference.mjs` covers it. Enums and aliases are covered. `request_draw` brought no type: it takes ORAO's accounts untyped. Nor did `fulfill_draw`: it takes ORAO's request account untyped too, and reads it with ORAO's type in the program. An instruction that named ORAO's account by its type would bring ORAO's types into the IDL. `cancel_raffle` brought none either: its reason is a `u8`, and it takes ORAO's account untyped.
- **`request_draw` (PIG-83).** Landed, and section 2 has what the clients make of it. It gave the interface an instruction, four errors and two constants, `VRF_SEED_PREFIX` and `VRF_SEED_SLOT_WINDOW`, and no account or type. A later request (PIG-152) takes the same seed with the next number.
- **Asking again and `cancel_raffle` (PIG-152).** Landed, and section 2 has what the clients make of them. `request_draw` gained an optional account, `vrf_previous_request`, before its `vrf_request`, so the accounts after it moved one place. `cancel_raffle` is an instruction of its own, with an optional `vrf_request`. They gave the interface four errors and a constant, `VRF_RETRY_TIMEOUT_SLOTS`, and no account or type: `RaffleCancelled` was in the IDL already.
- **`fulfill_draw` (PIG-146).** Landed, and section 2 has what the clients make of it. It gave the interface an instruction and two errors, and no account, type or constant: `WinnerDrawn` was in the IDL already. Its position's seeds are the raffle and the position's own `wallet`, which Codama names `wallet` as a claim's: one `findEntryPositionPda`.
- **The claims and the reclaims of a prize (PIG-82).** Landed, and section 2 has what the clients make of them. They gave the interface four instructions and six errors, and no account, type or constant: `PrizeClaimed` and `PrizeReclaimed` were in the IDL already, and only their texts changed. The Rust client gained `pda::token_account`. The TypeScript generator needed no line: the IDL derives the token accounts under the Associated Token program, which Codama makes no address function for, and the Core ones take their collection from the caller.
- **`close_entry_accounts` (PIG-147).** Landed, and section 2 has what the clients make of it. It gave the interface an instruction and two errors, `CloseTooEarly` and `EmptyClose`, and no account, type or constant: `EntryAccountsClosed` and `CLOSE_GRACE_SECS` were in the IDL already. The TypeScript generator needed no line: the IDL derives the raffle from its own fields, and lists no entry account.
- **`close_raffle` and `close_core_raffle` (PIG-153).** Landed, and section 2 has what the clients make of them. They gave the interface two instructions and three errors, `RaffleNotOver`, `PrizeInEscrow` and `EntryAccountsOpen`, and no account, type or constant: `RaffleClosed` was in the IDL already, and only its text changed. The TypeScript generator needed no line: the IDL derives the vault from the `raffle` account, as the creates and `request_draw` do, which keeps one `findVaultPda`, and the escrow under the Associated Token program.
- **A constant that a client's own code names,** as `draw_seed` names `VRF_SEED_PREFIX`. The program's tests build the Rust client from the IDL of record, and `anchor build` compiles those tests to write the IDL. So the constant has to be in `idls/raffles.json` before the client names it: build and copy the IDL first, then write the client's code.
- **A value that a caller derives and no IDL can say,** as a draw's seed. Write it once in each client, hold both to fixed values that the program's own test has, and say in section 2 what the caller still does itself.
- **The first release and deployment (PIG-155).** Tag `v0.1.0`, deploy it, and commit `deployments.json`. The indexer's `config/devnet/raffles.toml` takes its `deploy_slot` from the first deployment.
- **The indexer (PIG-119), raffles-services (PIG-157) and the app (PIG-162).** Section 2. The indexer chooses between the typed client and reading `IDL` itself: the first costs 131 crates, the second a decoder.
- **Mainnet (PIG-67).** The README gives mainnet its own program ID. A release has one IDL, and its `address` is `declare_id!`, devnet's. The clients take another program address per call, but the Rust client's `pda` derives under `ID`. So PIG-67 decides between one ID for both clusters and a second build of each release. `deployments.json` already keeps a `program_id` per cluster, and `scripts/deployments.sh record --cluster mainnet-beta` records a mainnet deployment once it has one.
