# PiggyGang Raffles program

Free raffles for Piggy holders, on Solana. A creator escrows a prize, holders enter with the Piggies in their wallets, [ORAO VRF](https://github.com/orao-network/solana-vrf) draws the winner, and every lamport of rent goes back to whoever paid it.

This repository is the Anchor program behind PiggyGang Raffles. It is the only source of truth for raffle state: the indexer, the crank and the app all read from it. The product spec and the system architecture live in `docs/` of [piggygang/raffles](https://github.com/piggygang/raffles).

|  |  |
| --- | --- |
| Program ID | `RAFA9shRkA8Q9h2bSzCHGtaXNTE39yHV8DtxdguSsYM` on devnet. Mainnet gets its own ID at launch. |
| Framework | Anchor 1.2.2 on the Solana 3 crates, tested in-process on LiteSVM |
| Randomness | ORAO VRF, never a slot hash or a blockhash |
| NFTs | Metaplex Token Metadata and Metaplex Core, as entries and as prizes |
| Interface | [`idls/raffles.json`](idls/raffles.json), with a [Rust client](clients/rust) and a [TypeScript client](clients/ts) generated from it |
| Status | All 21 instructions have landed, every edge case of the spec that the program has a part in has its tests ([docs/edge-cases.md](docs/edge-cases.md)), and the security checklist holds ([docs/security.md](docs/security.md)). No release is tagged and `deployments.json` records no deployment yet: `v0.1.0` comes with the first devnet deploy, which a fixture raffle from its create to its close accepts ([Deploy to devnet](#deploy-to-devnet)). |

## Contents

- [Quick start](#quick-start)
- [How a raffle works](#how-a-raffle-works)
- [Instructions](#instructions)
- [Accounts and addresses](#accounts-and-addresses)
- [Using the program from a client](#using-the-program-from-a-client): [TypeScript](#typescript) and [Rust](#rust)
- [Events](#events)
- [Errors](#errors)
- [Fairness](#fairness)
- [Security](#security)
- [Toolchain](#toolchain), [Build](#build) and [Test](#test)
- [Changing the program](#changing-the-program)
- [CI](#ci)
- [Releases](#releases)
- [Deploy to devnet](#deploy-to-devnet), and [the first deploy](#the-first-deploy)
- [Keys](#keys)
- [Dependencies](#dependencies)
- [Layout](#layout)
- [Further reading](#further-reading)

## Quick start

You need the [toolchain](#toolchain): Anchor 1.2.2, Agave 4.1.2 and Rust 1.95.0.

```sh
git clone https://github.com/piggygang/raffles-program
cd raffles-program
anchor build --ignore-keys   # target/deploy/raffles.so and target/idl/raffles.json
scripts/fetch-programs.sh    # once: the other projects' programs that the tests run
cargo test                   # the LiteSVM suite: no validator, no network
```

Always pass `--ignore-keys`, and never run `anchor keys sync` or `anchor deploy`. [Build](#build) explains why. The tests run Token Metadata, mpl-core, Squads v4 and ORAO VRF, which aren't the repository's to commit: [Fixtures](#fixtures) says how they are fetched and pinned.

## How a raffle works

| Role | Who | What they do |
| --- | --- | --- |
| Authority | `Config.authority`: the deployer's key at first, a Squads v4 vault on mainnet | Sets the rules, keeps the Creator Registry and the Prize Allowlist, pauses, cancels |
| Creator | The authority, or a wallet in the Creator Registry | Puts up an allowlisted prize, and pays the raffle's rent and its draw fee |
| Entrant | Any wallet that holds Piggies, except the raffle's creator | Enters each Piggy for free, and fronts rent that comes back in full |
| Anyone | Usually the crank | Requests the draw, records the winner, returns prizes and closes accounts |

```mermaid
stateDiagram-v2
    [*] --> Active: create_raffle
    Active --> Active: claim_entries, until end_ts
    Active --> Drawing: request_draw, once ended with entries
    Active --> Settled: reclaim_prize, once ended without entries
    Active --> Cancelled: cancel_raffle, before the draw
    Drawing --> Drawing: request_draw again, after 750 slots unanswered
    Drawing --> Drawn: fulfill_draw
    Drawing --> Cancelled: cancel_raffle, after 7 days stuck
    Drawn --> Settled: claim_prize within 30 days, or reclaim_prize after
    Settled --> [*]: close_entry_accounts, then close_raffle
    Cancelled --> [*]: reclaim_prize, close_entry_accounts, then close_raffle
```

A Metaplex Core prize uses the `core` twins: `create_core_raffle`, `claim_core_prize`, `reclaim_core_prize` and `close_core_raffle`. [docs/account-model.md](docs/account-model.md), section 7, has the full state machine.

1. **Create.** The creator calls `create_raffle` for an SPL token prize, an NFT or an amount of a fungible token, or `create_core_raffle` for a Core asset. An entry of the Prize Allowlist has to admit the prize. The prize goes into escrow: a token into the Raffle PDA's associated token account, and a Core asset to the Raffle PDA as its new owner. The draw fee goes into the raffle's vault. The raffle copies `Config`'s membership rules, bonus and duration bounds, so no later change of `Config` reaches it.
2. **Enter.** Until `end_ts`, a holder calls `claim_entries` with a batch of NFTs. Each one has to be a Piggy by one of the raffle's three membership rules, held by the signer, and neither frozen nor delegated: a listed or staked NFT doesn't count. Each gets an `EntryReceipt`, so it enters the raffle once, whoever holds it later, and adds one entry to the wallet's `EntryPosition`, up to the raffle's cap. A wallet that enters an NFT under each of the three rules gets the Full Gang bonus, once.
3. **Draw.** Once the raffle has ended, anyone calls `request_draw`: the vault pays ORAO for randomness, and the entries are final. When ORAO's authorities have answered, usually within seconds, anyone calls `fulfill_draw` with the position that holds the winning entry. If none of ORAO's authorities has answered a request after 750 slots, anyone asks again. From 7 days after the first request, the authority can cancel the raffle as stuck, unless a quorum has answered the latest request: answers short of a quorum don't stop it.
4. **Settle.** The winner calls `claim_prize` within 30 days of the draw. After that, or when the raffle ended without entries or was cancelled, anyone can call `reclaim_prize`. The prize goes back to the creator, and to nobody else.
5. **Close.** Once the raffle is settled or cancelled, anyone calls `close_entry_accounts`, which refunds each position's and receipt's rent to the wallet that paid it. Then anyone calls `close_raffle`, which burns any non-native tokens the escrow still holds, then pays the lamports of the Raffle, its escrow and its vault to the creator. If a prize can't move, its raffle's entry accounts can still close 60 days after the draw.

### Numbers

The cap, the bonus and the raffle length are `Config` settings, shown at the spec's values. The timers are constants, so they never change under a running raffle. SOL amounts are at today's rent, 5,080 lamports a byte.

| What | Value | Set by |
| --- | --- | --- |
| Entries per wallet | 1 to 10 per raffle, chosen by the creator | `RaffleTerms.entry_cap`, at most `Config.entry_cap`, which is at most 10 |
| Full Gang bonus | 3 more entries, once per wallet: 13 entries at the most | `Config.full_gang_bonus` |
| Raffle length | 1 hour to 30 days | `Config.min_duration` and `Config.max_duration` |
| Claim window | 30 days from the draw | `CLAIM_WINDOW_SECS` |
| Entry-account backstop | 30 days after the claim window closes | `CLOSE_GRACE_SECS` |
| Draw retry | 750 slots, about 5 minutes | `VRF_RETRY_TIMEOUT_SLOTS` |
| Break-glass cancel | 7 days after the first draw request | `BREAK_GLASS_DELAY_SECS` |
| Draw fee | 0.0155 SOL, paid at create: enough for three randomness requests | `Raffle::draw_fee` |
| An entrant's rent | 0.0025 SOL for a first NFT, 0.0012 SOL for each one after it, all refunded | [Account model](docs/account-model.md), section 3 |
| A creator's outlay | 0.0215 SOL with a token prize, 0.0200 SOL with a Core prize, rent and draw fee | The same |
| What a draw costs the creator | 0.0018 SOL on mainnet when ORAO answers the first request: its fee and the rent its request account keeps | The same. The close returns the rest. |

## Instructions

There are 21 instructions. "Nobody" means that no account signs, and whoever pays the transaction fee can send it.

| Step | Instruction | Signer | What it does |
| --- | --- | --- | --- |
| Admin | `init_config` | The program's upgrade authority | Creates `Config`, the settings singleton |
| | `update_config` | Authority | Changes only the settings it names, the pause flag included |
| | `set_authority`, `accept_authority` | Authority, then the new authority | Hands the authority over in two steps |
| | `creator_add`, `creator_remove` | Authority | Adds a wallet to the Creator Registry, or removes it |
| | `allowlist_add`, `allowlist_remove` | Authority | Allows prizes from a certified collection, a mint or a Core collection, or stops allowing them |
| Create | `create_raffle` | Creator | Creates a raffle with an SPL token prize, escrows the prize and funds the draw |
| | `create_core_raffle` | Creator | The same with a Metaplex Core asset |
| Enter | `claim_entries` | Entrant | Enters a batch of the signer's NFTs |
| Draw | `request_draw` | Nobody | Asks ORAO for randomness, and asks again after the retry timeout |
| | `fulfill_draw` | Nobody | Records the winner from ORAO's answer |
| | `cancel_raffle` | Authority | Cancels a raffle before its draw, or after 7 days stuck in it |
| Settle | `claim_prize`, `claim_core_prize` | Winner | Pays the prize to the winner within the claim window |
| | `reclaim_prize`, `reclaim_core_prize` | Anyone | Returns the prize to the creator |
| Close | `close_entry_accounts` | Nobody | Closes positions and receipts, and refunds each one's rent to its wallet |
| | `close_raffle`, `close_core_raffle` | Nobody | Closes the raffle, its escrow and its vault, and pays every lamport to the creator |

- **A pause** blocks the two creates, `claim_entries` and `request_draw`. Everything that pays out or refunds stays open, and so do the authority's instructions and `fulfill_draw`: a pause never holds back a prize, a refund or a winner.
- **Every instruction emits one event** with `emit_cpi!`, so every account list ends with the event authority and the program.
- **An optional account that you leave out** is the program's own address in its place, as Anchor expects. Both clients fill it in.
- **Some instructions take more accounts than the IDL lists.** `claim_entries` takes each NFT's accounts and its receipt. `close_entry_accounts` takes each entry account and its wallet. The claim and reclaim of a Core prize take the account of any oracle that mpl-core's transfer needs. The examples below show how to append them.
- **Only the program's upgrade authority can run `init_config`.** The program reads that authority from its ProgramData account, so nobody can create the config ahead of the team after a deploy.

[docs/instructions.md](docs/instructions.md) has each instruction's accounts, its checks in the order it makes them, and its errors.

## Accounts and addresses

| Account | Seeds | Bytes | Rent, lamports | Paid by, and refunded to |
| --- | --- | ---: | ---: | --- |
| `Config` | `"config"` | 373 | 2,545,080 | The upgrade authority. Never closed. |
| `CreatorEntry` | `"creator"`, wallet | 113 | 1,224,280 | The authority |
| `PrizeEntry` | `"prize"`, kind, address | 82 | 1,066,800 | The authority |
| `Raffle` | `"raffle"`, creator, nonce | 753 | 4,475,480 | The creator |
| Draw-fee vault | `"vault"`, raffle | 0 | 650,240 | The creator |
| Token escrow | The Raffle's associated token account for the prize mint | 165 | 1,488,440 | The creator |
| `EntryPosition` | `"position"`, raffle, wallet | 132 | 1,320,800 | The wallet |
| `EntryReceipt` | `"receipt"`, raffle, NFT | 105 | 1,183,640 | The wallet |

- **`nonce`** is a `u64` that the creator picks, little-endian in the seed. A raffle's address is known before the raffle exists, so its rules document can name it. A nonce is free again once its raffle is closed.
- **`kind`** is one byte, a `PrizeKind`. **The NFT** in a receipt's seeds is a Token Metadata mint, or a Core asset's address.
- **`Config`** is always at `AreDz3k5FfTvLpjN3dV2kjyGqTiWc8EJKf6bjVmpsrqU`, and the event authority at `3f6dc3nyP4ZooeA8GZcwSp1XnCHenMUR6XJjieozXaBC`.
- **The vault** is a system account with no data: through the system program, only such an account can pay ORAO. **The escrow** belongs to the Raffle PDA, which signs every payout. A Core prize has no escrow account, because the Raffle PDA owns the asset.
- **Rent** is at 5,080 lamports a byte, devnet's and mainnet's rate today. The program reads the Rent sysvar, and assumes no figure.

The IDL types these fields as `u8`. Their values never change:

| Field | Values |
| --- | --- |
| `Raffle.state` | 0 `Active`, 1 `Drawing`, 2 `Drawn`, 3 `Settled`, 4 `Cancelled` |
| `Raffle.escrow_kind` | 0 `Token`, 1 `Core` |
| `Raffle.cancel_reason` | 0 `NotCancelled`, 1 `PrizeDefect`, 2 `RulesDefect`, 3 `EntriesCompromised`, 4 `DrawStuck`, 255 `Other` |
| `MembershipRule.kind` | 0 `TmCreator`, 1 `CoreCollection` |
| `PrizeEntry.kind` | 0 `Collection`, 1 `Mint`, 2 `CoreCollection` |

**Finding accounts.** Positions and receipts both start with `bump`, `raffle` and `wallet`. A `memcmp` on the raffle at offset 9 finds a raffle's entry accounts, and one on the wallet at offset 41 finds a wallet's. Add the discriminator at offset 0 to pick one kind: `91b102f4ffdb9c77` for `EntryPosition` and `02cdbff20c47871d` for `EntryReceipt`. `EntryReceipt` isn't in the IDL, because no instruction names it among its own accounts: [docs/account-model.md](docs/account-model.md), section 4, has its layout, and both clients derive its address.

## Using the program from a client

Both clients are generated from the IDL of record, `idls/raffles.json`, at one release, so neither can describe an interface other than its release's.

| | Rust: `raffles-client` | TypeScript: `@piggygang/raffles-client` |
| --- | --- | --- |
| Made by | `declare_program!` over the IDL | [Codama](https://github.com/codama-idl/codama), for [`@solana/kit`](https://github.com/anza-xyz/kit) 8.5 or later |
| Instructions | `client::accounts::*` and `client::args::*` | `get*Instruction`, and `get*InstructionAsync`, which derives every address the IDL can |
| Addresses | `pda::*`, those under other programs included | `find*Pda` and `findVrfRequestPda` |
| Accounts | `accounts::*`, with `AccountDeserialize` | `fetch*`, `fetchMaybe*` and `decode*` |
| Events | `read_event`, into `parsers::Event` | `getEventData`, `identifyRafflesEvent` and `parse*Event` |
| Errors | `error::RafflesError` | `isRafflesError`, `getRafflesErrorMessage` and `RAFFLES_ERROR__*` |
| The draw | `draw_seed` and `winner_index` | `getDrawSeed` and `getWinnerIndex` |

Pin a release, and bump the pin to move to another:

```toml
[dependencies]
# Add `default-features = false` for the IDL alone, with no dependency.
raffles-client = { git = "https://github.com/piggygang/raffles-program", tag = "v0.1.0" }
```

```json
{
  "dependencies": {
    "@piggygang/raffles-client": "https://github.com/piggygang/raffles-program/releases/download/v0.1.0/raffles-client.tgz",
    "@solana/kit": "^8.5.0"
  }
}
```

- **No release is tagged yet.** Until `v0.1.0`, take the Rust client at a commit, with `rev = "<sha>"`. Take the TypeScript client from a CI run's `ts-client` artifact, or pack it yourself: `cd clients/ts && npm ci --ignore-scripts && npm run build && npm pack --ignore-scripts`.
- **The Rust client builds on Rust 1.90,** and re-exports its `anchor_lang`, so you need no Anchor of your own.
- **The TypeScript client is ES modules only.** It needs neither `@solana/web3.js` nor a `Buffer` polyfill.
- **Set a compute-unit limit** on each transaction: what a simulation used, plus 10%. The priority fee is charged on the limit.

[docs/releases.md](docs/releases.md) has the rest, the drift check among it.

### TypeScript

#### Read a raffle

```ts
import { createSolanaRpc } from "@solana/kit";
import {
  fetchMaybeEntryPosition,
  fetchRaffle,
  findEntryPositionPda,
  findRafflePda,
} from "@piggygang/raffles-client";

const rpc = createSolanaRpc("https://api.devnet.solana.com");

// A raffle lives at [b"raffle", creator, nonce]: the creator picks the nonce.
const [raffleAddress] = await findRafflePda({ creator, nonce: 42n });
const raffle = await fetchRaffle(rpc, raffleAddress);
const { state, endTs, totalEntries, entryCap } = raffle.data;

// A wallet's entries: its position exists from its first claim on.
const [positionAddress] = await findEntryPositionPda({ raffle: raffleAddress, wallet: walletAddress });
const position = await fetchMaybeEntryPosition(rpc, positionAddress);
if (position.exists) {
  const { entriesClaimed, bonusAwarded, ranges, rangeCount } = position.data;
  console.log(entriesClaimed, bonusAwarded, ranges.slice(0, rangeCount));
}
```

#### Create a raffle

```ts
import { findPrizeEntryPda, getCreateRaffleInstructionAsync } from "@piggygang/raffles-client";

// The Prize Allowlist entry that admits the prize. Its kind is a PrizeKind:
// 0 a certified collection (by its collection mint), 1 one mint, 2 a Core collection.
const [prizeEntry] = await findPrizeEntryPda({ kind: 0, address: collectionMint });

const createRaffle = await getCreateRaffleInstructionAsync({
  creator, // a TransactionSigner: Config.authority, or a wallet in the Creator Registry
  prizeEntry,
  prizeMint, // the prize: a classic SPL Token mint
  creatorToken, // the creator's token account that holds it
  nonce: 42n, // the creator's own number for the raffle: one raffle per nonce at a time
  prizeAmount: 1n,
  terms: {
    endTs: BigInt(Math.floor(Date.now() / 1000) + 7 * 24 * 60 * 60), // within Config's bounds
    entryCap: 10, // 1 to Config.entry_cap
    fullGangBonus: 3, // has to be Config.full_gang_bonus
    rulesHash, // sha256 of the rules document's bytes, never all zero
    rulesUri: "ar://bNbA3TEQVL60xlgCcqdz4ZPHFZ711cZ3hmkpGttDt_U", // 1 to 96 bytes
    title: "Piggy Gang #4521", // 1 to 64 bytes
    description: "Hold a Piggy, win a Piggy.", // at most 100 bytes, kept in RaffleCreated only
  },
});
// The builder derives the raffle, its vault, the creator's registry entry, the
// prize's metadata, the escrow, Config, the event authority and the programs.
```

The string limits are in bytes of UTF-8, not characters: check them before you build. A creator who has a raffle at that nonce already gets the system program's error 0, "already in use". `create_core_raffle` takes the asset and its collection in place of the mint, its metadata and the token accounts, and no `prizeAmount`.

#### Enter a raffle

```ts
import { AccountRole, address, getAddressEncoder, getProgramDerivedAddress } from "@solana/kit";
import { findEntryReceiptPda, getClaimEntriesInstructionAsync } from "@piggygang/raffles-client";

// Token Metadata's account for a mint: an address under another program,
// which the client has no function for.
const TOKEN_METADATA = address("metaqbxxUerdq28cj1RbAWkYQm3ybzjb6a8bt518x1s");
const [metadata] = await getProgramDerivedAddress({
  programAddress: TOKEN_METADATA,
  seeds: ["metadata", getAddressEncoder().encode(TOKEN_METADATA), getAddressEncoder().encode(mint)],
});

// Two NFTs: a Token Metadata Piggy under the raffle's rule 0, and a Core
// Piggy under its rule 2. One byte per NFT: its index in raffle.membershipRules.
const claim = await getClaimEntriesInstructionAsync({
  wallet, // a TransactionSigner: holds the NFTs, and pays the rent of what the claim creates
  raffle: raffleAddress,
  ruleIndexes: new Uint8Array([0, 2]),
});

// The IDL lists none of the NFTs' accounts: append them, in ruleIndexes order.
// A Token Metadata NFT brings the wallet's token account and the mint's metadata,
// a Core NFT brings the asset, and every NFT ends with its receipt, writable.
const [mintReceipt] = await findEntryReceiptPda({ raffle: raffleAddress, nft: mint });
const [assetReceipt] = await findEntryReceiptPda({ raffle: raffleAddress, nft: asset });
const claimEntries = {
  ...claim,
  accounts: [
    ...claim.accounts,
    { address: tokenAccount, role: AccountRole.READONLY },
    { address: metadata, role: AccountRole.READONLY },
    { address: mintReceipt, role: AccountRole.WRITABLE },
    { address: asset, role: AccountRole.READONLY },
    { address: assetReceipt, role: AccountRole.WRITABLE },
  ],
};
```

One transaction holds 8 Token Metadata NFTs, 12 Core assets, or a mix while `400 + 100 × Token Metadata + 67 × Core` stays within 1,232 bytes. A claim enters whole or not at all: it fails if one NFT fails, or if it has more NFTs than the wallet has left under the cap. The exception is a claim that completes the Full Gang set, which may go past the cap by the NFTs that complete it.

#### Request the draw

```ts
import { address, assertAccountExists, fetchEncodedAccount, getAddressDecoder, getU64Decoder } from "@solana/kit";
import {
  fetchRaffle,
  findVrfRequestPda,
  getDrawSeed,
  getRequestDrawInstructionAsync,
} from "@piggygang/raffles-client";

// 1. A recent slot and its hash: the newest entry of the SlotHashes sysvar, whose
//    data is a u64 count, then (slot: u64, hash: [u8; 32]) entries, newest first.
const slotHashes = await fetchEncodedAccount(rpc, address("SysvarS1otHashes111111111111111111111111111"));
assertAccountExists(slotHashes);
const slot = getU64Decoder().decode(slotHashes.data, 8);
const slotHash = slotHashes.data.slice(16, 48);

// 2. ORAO's treasury: the 32 bytes at offset 40 of ORAO's network state.
const networkState = await fetchEncodedAccount(rpc, address("5ER1oENnV4srxYdAynUfRzWeQCPQaqMiAp4VqyMbSqnK"));
assertAccountExists(networkState);
const vrfTreasury = getAddressDecoder().decode(networkState.data, 40);

// 3. The request's seed, and ORAO's account for it. The first request is
//    number 1. A later one is number vrfRequests + 1, and names the request it replaces.
const raffle = await fetchRaffle(rpc, raffleAddress);
const { vrfRequests, vrfSeed } = raffle.data;
const seed = await getDrawSeed({ raffle: raffleAddress, request: vrfRequests + 1, slotHash });
const [vrfRequest] = await findVrfRequestPda({ seed });
const vrfPreviousRequest = vrfRequests > 0 ? (await findVrfRequestPda({ seed: vrfSeed }))[0] : undefined;

const requestDraw = await getRequestDrawInstructionAsync({
  raffle: raffleAddress,
  vrfTreasury,
  vrfRequest,
  vrfPreviousRequest,
  slot,
});
```

The slot has to be among the 152 newest that SlotHashes has a hash for. Fetch the transaction's blockhash at the same moment: the slot then stays in that window for as long as the blockhash is valid. The slot's hash only keeps the seed from being known ahead of time. The winner comes from ORAO's answer, never from a hash.

#### Record the winner

```ts
import {
  type Base58EncodedBytes,
  assertAccountExists,
  fetchEncodedAccount,
  getBase58Decoder,
  parseBase64RpcAccount,
} from "@solana/kit";
import {
  ENTRY_POSITION_DISCRIMINATOR,
  RAFFLES_PROGRAM_ADDRESS,
  decodeEntryPosition,
  fetchRaffle,
  findVrfRequestPda,
  getFulfillDrawInstructionAsync,
  getWinnerIndex,
} from "@piggygang/raffles-client";

// 1. ORAO's answer to the latest request: byte 8 is 1 once a quorum has
//    answered, and the randomness is the 64 bytes from offset 73.
const raffle = await fetchRaffle(rpc, raffleAddress);
const [vrfRequest] = await findVrfRequestPda({ seed: raffle.data.vrfSeed });
const answer = await fetchEncodedAccount(rpc, vrfRequest);
assertAccountExists(answer);
if (answer.data[8] !== 1) throw new Error("ORAO hasn't answered yet: try again in a few seconds");
const winning = getWinnerIndex({ randomness: answer.data.slice(73, 137), totalEntries: raffle.data.totalEntries });
if (winning === null) throw new Error("a raffle without entries has no draw");

// 2. The position whose ranges hold the winning entry. A raffle's positions are
//    the program's accounts with EntryPosition's discriminator and the raffle at offset 9.
const base58 = getBase58Decoder();
const positions = await rpc
  .getProgramAccounts(RAFFLES_PROGRAM_ADDRESS, {
    encoding: "base64",
    filters: [
      { memcmp: { offset: 0n, encoding: "base58", bytes: base58.decode(ENTRY_POSITION_DISCRIMINATOR) as Base58EncodedBytes } },
      { memcmp: { offset: 9n, encoding: "base58", bytes: raffleAddress as string as Base58EncodedBytes } },
    ],
  })
  .send();
const winner = positions
  .map(({ pubkey, account }) => decodeEntryPosition(parseBase64RpcAccount(pubkey, account)))
  .find(({ data }) =>
    data.ranges.slice(0, data.rangeCount).some(({ start, count }) => winning >= start && winning < start + count),
  );
if (!winner) throw new Error("no position holds the winning entry");

const fulfillDraw = await getFulfillDrawInstructionAsync({
  raffle: raffleAddress,
  vrfRequest,
  entryPosition: winner.address,
});
```

The winning entry is the first 8 bytes of ORAO's randomness, as a little-endian `u64`, modulo `totalEntries`. Any other position of the raffle fails with `NotWinningPosition`, so whoever sends `fulfill_draw` has no say in the winner. An indexer can skip the scan: it knows each position's ranges from the `EntriesClaimed` events.

#### Read events

```ts
import { getBase58Encoder } from "@solana/kit";
import {
  RAFFLES_PROGRAM_ADDRESS,
  RafflesEvent,
  getEventData,
  identifyRafflesEvent,
  parseEntriesClaimedEvent,
  parseWinnerDrawnEvent,
} from "@piggygang/raffles-client";

const transaction = await rpc
  .getTransaction(signature, { encoding: "json", maxSupportedTransactionVersion: 0 })
  .send();
// A failed transaction keeps its inner instructions, and none of them happened.
if (!transaction?.meta || transaction.meta.err) throw new Error("no events in a failed transaction");

const { meta } = transaction;
const keys = [
  ...transaction.transaction.message.accountKeys,
  ...(meta.loadedAddresses?.writable ?? []),
  ...(meta.loadedAddresses?.readonly ?? []),
];
for (const { instructions } of meta.innerInstructions ?? []) {
  for (const instruction of instructions) {
    if (keys[instruction.programIdIndex] !== RAFFLES_PROGRAM_ADDRESS) continue;
    const data = getEventData(getBase58Encoder().encode(instruction.data));
    if (!data) continue; // the program's own instruction under a Squads vault: no event

    switch (identifyRafflesEvent(data)) {
      case RafflesEvent.EntriesClaimed: {
        const { wallet, range, bonusEntries, nfts } = parseEntriesClaimedEvent(data);
        console.log(`${wallet} entered ${nfts.length} NFTs: entries ${range.start}..${range.start + range.count} (bonus ${bonusEntries})`);
        break;
      }
      case RafflesEvent.WinnerDrawn: {
        const { winner, winnerIndex, totalEntries } = parseWinnerDrawnEvent(data);
        console.log(`${winner} won with entry ${winnerIndex} of ${totalEntries}`);
        break;
      }
    }
  }
}
```

`identifyRafflesEvent` throws on an event that a later release added: pin the release that the cluster runs.

#### Handle errors

```ts
import {
  RAFFLES_ERROR__NFT_ALREADY_ENTERED,
  getRafflesErrorMessage,
  isRafflesError,
} from "@piggygang/raffles-client";

try {
  await send(); // whatever sends the transaction you built from transactionMessage
} catch (error) {
  if (isRafflesError(error, transactionMessage, RAFFLES_ERROR__NFT_ALREADY_ENTERED)) {
    // 6048: one of the NFTs is in this raffle already, perhaps entered by its last owner.
  } else if (isRafflesError(error, transactionMessage)) {
    console.error(getRafflesErrorMessage(error.context.code));
  } else {
    throw error;
  }
}
```

### Rust

#### Derive addresses

```rust
use raffles_client::{anchor_lang::prelude::Pubkey, pda};

pub fn addresses(creator: Pubkey, wallet: Pubkey, nft: Pubkey, prize_mint: Pubkey) {
    let (raffle, _bump) = pda::raffle(&creator, 42);
    let (vault, _) = pda::vault(&raffle); // the draw-fee vault
    let (escrow, _) = pda::token_escrow(&raffle, &prize_mint); // the Raffle's ATA
    let (position, _) = pda::entry_position(&raffle, &wallet);
    let (receipt, _) = pda::entry_receipt(&raffle, &nft); // nft: a mint, or a Core asset
}
```

`pda` also has the addresses under other programs that instructions take: `token_metadata`, `token_account`, `program_data`, `vrf_network_state` and `vrf_request`.

#### Decode an account

```rust
use raffles_client::{accounts::Raffle, anchor_lang::AccountDeserialize};

/// `data` is the account's data, as your RPC client returns it.
pub fn read_raffle(data: &[u8]) -> raffles_client::anchor_lang::Result<Raffle> {
    // Checks the discriminator, then reads the fields with Borsh.
    let raffle = Raffle::try_deserialize(&mut &data[..])?;
    println!(
        "state {}, {} entries, ends at {}",
        raffle.state, raffle.total_entries, raffle.end_ts
    );
    Ok(raffle)
}
```

#### Build an instruction

```rust
use raffles_client::{
    anchor_lang::{
        prelude::Pubkey,
        solana_program::{
            instruction::{AccountMeta, Instruction},
            system_program,
        },
        InstructionData, ToAccountMetas,
    },
    client, pda, ID,
};

/// A claim with a Token Metadata Piggy under the raffle's rule 0 and a Core
/// Piggy under its rule 2.
pub fn claim_entries(
    wallet: Pubkey,
    raffle: Pubkey,
    token_account: Pubkey,
    mint: Pubkey,
    asset: Pubkey,
) -> Instruction {
    let mut accounts = client::accounts::ClaimEntries {
        wallet,
        config: pda::config().0,
        raffle,
        entry_position: pda::entry_position(&raffle, &wallet).0,
        system_program: system_program::ID,
        event_authority: pda::event_authority().0,
        program: ID,
    }
    .to_account_metas(None);
    // Each NFT's accounts follow, in the order of `rule_indexes`, its receipt last.
    accounts.extend([
        AccountMeta::new_readonly(token_account, false),
        AccountMeta::new_readonly(pda::token_metadata(&mint).0, false),
        AccountMeta::new(pda::entry_receipt(&raffle, &mint).0, false),
        AccountMeta::new_readonly(asset, false),
        AccountMeta::new(pda::entry_receipt(&raffle, &asset).0, false),
    ]);
    let args = client::args::ClaimEntries {
        rule_indexes: vec![0, 2],
    };
    Instruction::new_with_bytes(ID, &args.data(), accounts)
}
```

An optional account is an `Option<Pubkey>` in `client::accounts`: `None` places the program's address, as Anchor expects.

#### Request the draw and find the winner

```rust
use raffles_client::{
    accounts::{EntryPosition, Raffle},
    anchor_lang::{
        prelude::Pubkey,
        solana_program::{instruction::Instruction, system_program},
        InstructionData, ToAccountMetas,
    },
    client, draw_seed, pda, winner_index, ID,
};

const SLOT_HASHES: Pubkey = Pubkey::from_str_const("SysvarS1otHashes111111111111111111111111111");
const ORAO_VRF: Pubkey = Pubkey::from_str_const("VRFzZoJdhFWL8rkvu87LpKM3RbcVezpMEc6X5GVDr7y");

/// The raffle's next randomness request. `slot` and `slot_hash` are one of the
/// 152 newest entries of the SlotHashes sysvar, and `vrf_treasury` is the 32
/// bytes at offset 40 of ORAO's network state (`pda::vrf_network_state`).
pub fn request_draw(
    address: Pubkey,
    raffle: &Raffle,
    slot: u64,
    slot_hash: &[u8; 32],
    vrf_treasury: Pubkey,
) -> Instruction {
    let seed = draw_seed(&address, raffle.vrf_requests + 1, slot_hash);
    let accounts = client::accounts::RequestDraw {
        config: pda::config().0,
        raffle: address,
        vault: pda::vault(&address).0,
        slot_hashes: SLOT_HASHES,
        vrf_network_state: pda::vrf_network_state().0,
        vrf_treasury,
        // A later request names the one it replaces. A first one names none.
        vrf_previous_request: (raffle.vrf_requests > 0)
            .then(|| pda::vrf_request(&raffle.vrf_seed).0),
        vrf_request: pda::vrf_request(&seed).0,
        vrf_program: ORAO_VRF,
        system_program: system_program::ID,
        event_authority: pda::event_authority().0,
        program: ID,
    };
    let args = client::args::RequestDraw { slot };
    Instruction::new_with_bytes(ID, &args.data(), accounts.to_account_metas(None))
}

/// Whether `position` holds the entry that ORAO's `randomness` draws: the one
/// `fulfill_draw` takes as the winner's.
pub fn is_winner(raffle: &Raffle, randomness: &[u8; 64], position: &EntryPosition) -> bool {
    let Some(index) = winner_index(randomness, raffle.total_entries) else {
        return false;
    };
    position
        .ranges
        .iter()
        .take(usize::from(position.range_count))
        .any(|range| {
            index
                .checked_sub(range.start)
                .is_some_and(|offset| offset < u32::from(range.count))
        })
}
```

ORAO's request account holds the randomness once byte 8 is 1: the 64 bytes from offset 73.

#### Read events

```rust
use raffles_client::{parsers::Event, read_event};

/// `data` is an inner instruction's data, where the instruction is the
/// raffles program's and its transaction succeeded.
pub fn on_inner_instruction(data: &[u8]) {
    match read_event(data) {
        Some(Ok(Event::EntriesClaimed(claimed))) => {
            println!("{} entered {} NFTs", claimed.wallet, claimed.nfts.len());
        }
        Some(Ok(Event::WinnerDrawn(drawn))) => {
            println!("{} won with entry {}", drawn.winner, drawn.winner_index);
        }
        Some(Ok(_)) => {}
        Some(Err(error)) => eprintln!("an event this release doesn't know: {error}"),
        None => {} // not an event
    }
}
```

## Events

Each instruction emits exactly one event, with Anchor's `emit_cpi!`: the program calls itself, and the event is the data of that inner instruction. Nothing is logged, so don't read `logMessages`. An event is an inner instruction of a **successful** transaction where:

- the program is `RAFA9shRkA8Q9h2bSzCHGtaXNTE39yHV8DtxdguSsYM`,
- the one account is the event authority, `3f6dc3nyP4ZooeA8GZcwSp1XnCHenMUR6XJjieozXaBC`, as a signer,
- the data starts with Anchor's event tag, `e445a52e51cb9a1d`, followed by the event's 8-byte discriminator and its fields in Borsh.

Only the program can sign for its event authority, so such an instruction is always the program's own event. Walk the inner instructions at every depth: under a Squads vault, the program's own instruction is an inner instruction too.

| Event | Emitted by | The raffle is then |
| --- | --- | --- |
| `ConfigInitialized`, `ConfigUpdated` | `init_config`, `update_config` | |
| `AuthorityProposed`, `AuthorityAccepted` | `set_authority`, `accept_authority` | |
| `CreatorAdded`, `CreatorRemoved` | `creator_add`, `creator_remove` | |
| `PrizeAllowlisted`, `PrizeDelisted` | `allowlist_add`, `allowlist_remove` | |
| `RaffleCreated` | Both creates | Active |
| `EntriesClaimed` | `claim_entries` | Active |
| `DrawRequested` | `request_draw`, for every request | Drawing |
| `WinnerDrawn` | `fulfill_draw` | Drawn |
| `RaffleCancelled` | `cancel_raffle` | Cancelled |
| `PrizeClaimed` | Both claims of a prize | Settled |
| `PrizeReclaimed` | Both reclaims | Settled, or still Cancelled: its `state` says which |
| `EntryAccountsClosed` | `close_entry_accounts` | As it was |
| `RaffleClosed` | Both closes of a raffle | Gone |

`RaffleCreated` carries everything about a raffle that never changes, the description included, so a raffle's history outlives its account. [docs/events.md](docs/events.md) has every layout and discriminator, and what an indexer rebuilds from them.

## Errors

The program's own errors are `RaffleError`, numbered from 6000. A number never changes, and a new error goes at the end. Anchor's account checks keep Anchor's numbers, such as 2006 `ConstraintSeeds` for an account at the wrong address or 3005 `AccountNotEnoughKeys` for missing accounts. Another program's error keeps that program's number.

The ones a client meets most:

| Code | Error | What to do |
| ---: | --- | --- |
| 6009 | `Paused` | Wait: the authority has paused creates, claims and draw requests. Payouts and refunds still work. |
| 6020 | `CreatorNotApproved` | Create from the authority or from a wallet in the Creator Registry |
| 6021 | `PrizeNotAllowlisted` | Pass the Prize Allowlist entry that admits the prize |
| 6025 | `InvalidDuration` | Set `end_ts` between `Config`'s shortest and longest duration from now |
| 6027 | `FullGangBonusMismatch` | Set `full_gang_bonus` to `Config.full_gang_bonus` |
| 6035 | `RaffleNotLive` | Stop: the raffle has ended, or isn't Active, so it takes no entries |
| 6039 | `NftNotHeld` | Pass the signer's token account, holding the NFT, or a Core asset the signer owns |
| 6040 | `NftDelegatedOrFrozen` | Delist or unstake the NFT first: a frozen or delegated NFT doesn't count |
| 6042 | `MembershipRuleNotMet` | Check the rule index: the NFT isn't a Piggy under the rule it names |
| 6046 | `CreatorCannotEnter` | Enter from another wallet: a creator can't enter their own raffle |
| 6047 | `EntryCapExceeded` | Claim fewer NFTs: the wallet is at or near the raffle's cap |
| 6048 | `NftAlreadyEntered` | Leave that NFT out: it is in this raffle already, perhaps from its last owner |
| 6050 | `RaffleNotEnded` | Wait for `end_ts` |
| 6052 | `SeedSlotNotRecent` | Read SlotHashes again: the slot isn't among the 152 newest |
| 6053 | `VrfRequestExists` | Name another slot: somebody asked ORAO for that seed already |
| 6054 | `VrfRequestNotFulfilled` | Retry in a few seconds: ORAO hasn't answered yet |
| 6055 | `NotWinningPosition` | Pass the position whose ranges hold the winning entry |
| 6056 | `VrfRequestTooRecent` | Wait: a later request comes 750 slots after the latest one |
| 6061 | `NotWinner` | Sign as the winner. Anyone else reclaims, after the claim window. |
| 6062 | `ClaimWindowClosed` | Call `reclaim_prize`: the 30 days are over, and the prize goes back to the creator |
| 6066 | `CloseTooEarly` | Wait until the raffle is settled or cancelled, or 60 days past its draw |
| 6070 | `EntryAccountsOpen` | Close the raffle's entry accounts first |

[docs/instructions.md](docs/instructions.md) has every error, in section 6, and every check of each instruction, in the order it makes them.

## Fairness

A raffle's winner is drawn from randomness that [ORAO VRF](https://github.com/orao-network/solana-vrf) gives, and from nothing else: never from a slot's hash or a blockhash.

- **The request.** `request_draw` asks ORAO for the randomness of a 32-byte seed: the sha256 of `b"raffle-draw"`, the raffle's address, the request's number and the hash of a recent slot. The hash only keeps the seed from being known ahead of its time. The entries are final from that instruction on.
- **The proof account.** ORAO keeps the request in an account of its own, at the address of the seed. The `DrawRequested` event names it as `vrf_request`, and the Raffle holds the seed as `vrf_seed`. ORAO's authorities answer there: each signs the seed, and the randomness is the XOR of a quorum's signatures. The account, and the transactions that wrote it, are public.
- **Nobody sees an answer first.** The program creates the request account itself, and refuses one that exists. So a raffle is bound to its seed before ORAO has a request for it, and nobody can pick between answers.
- **What is trusted.** ORAO's authorities. One that wanted a particular result could sign to get it, and the program can't tell ([the spike's findings](docs/spikes/pig-114-vrf-on-devnet.md), section 2.5).
- **The winner.** `fulfill_draw` reads the answer once a quorum has given it. The winning entry is the first 8 bytes of the randomness as a little-endian number, modulo the raffle's entries, and the winner is the wallet whose entries hold it: the caller passes that wallet's position, and any other fails. Anyone can work the entry out again from the randomness in the request account and the raffle's `total_entries`.
- **The bias.** The modulo favours some entries over others by one part in 737,869,762,948,382 for 25,000 entries, which the spec accepts.
- **Asking again.** After 750 slots, about five minutes, a request can be replaced by a new one with a seed of its own, but only while none of ORAO's authorities has answered it: nobody drops a winner by asking again, or races one on its way. The draw takes the latest request's answer and no earlier one.
- **The break-glass cancel.** Seven days after the first request, the authority can cancel a raffle whose draw is stuck, and only while no quorum of ORAO's authorities has answered its latest request: answers short of a quorum don't stop it, an answer that is out stands, and anyone records its winner.

[docs/instructions.md](docs/instructions.md), section 3, has all of it under `request_draw`, `fulfill_draw` and `cancel_raffle`.

## Security

What is at risk is the escrowed prizes: nobody deposits funds to enter, and no price or pool is involved. [docs/security.md](docs/security.md) is the checklist that the program is held to, signer and owner checks, PDA seeds, closes, arithmetic, CPIs and a claim's remaining accounts, each item with the tests that show it, and what the program trusts and accepts.

- **In CI.** Clippy with the pedantic group and the restriction lints that keep arithmetic, indexing and other crates' enums honest, `unsafe_code` denied, `cargo audit` on all three lockfiles, and fuzz tests of a claim's batch, from the proofs' parsers to whole claims on the program's binary.
- **Not on mainnet yet.** An external audit gates the mainnet deploy: section 13 of the checklist has the decision and the audit's scope.

## Toolchain

| Tool | Version | Pinned in |
| --- | --- | --- |
| Anchor CLI and crates | 1.2.2 | `Anchor.toml`, `programs/raffles/Cargo.toml` |
| Agave (Solana CLI) | 4.1.2 | `Anchor.toml`, `Cargo.toml` (for solana-verify) |
| platform-tools | v1.57 (Rust 1.95.0) | `Cargo.toml` |
| Rust (host) | 1.95.0 | `rust-toolchain.toml` |
| solana-verify (deploys only; needs Docker) | 0.5.2 | `.github/workflows/ci.yml` |
| Node (the TypeScript client only) | 24.19.0 | `.github/workflows/ci.yml` |
| cargo-deny (the license check only) | 0.22.3 | `.github/workflows/ci.yml` |

`scripts/fetch-programs.sh`, `scripts/licenses.sh` and the scripts for versions, deployments and the drift check also need `jq`, and `scripts/dump-orao-fixtures.sh` needs `jq` and `bc`.

```sh
# AVM must be v1-capable to install Anchor 1.x (avm self-update, once it is).
cargo install avm --git https://github.com/otter-sec/anchor --tag v1.2.2 --locked --force
avm install 1.2.2 && avm use 1.2.2

sh -c "$(curl -sSfL https://release.anza.xyz/v4.1.2/install)"

# Only needed to deploy.
cargo install solana-verify --version 0.5.2 --locked

# Only needed for the license check, scripts/licenses.sh.
cargo install cargo-deny --version 0.22.3 --locked
```

If the active Solana CLI isn't 4.1.2, Anchor switches to it for each command and back afterwards, so make 4.1.2 the active release. Rustup installs Rust 1.95.0 on the first `cargo` command, and `cargo build-sbf` downloads platform-tools v1.57 on the first build. CI checks that the Anchor and Solana pins agree.

## Build

```sh
anchor build --ignore-keys
```

This builds `target/deploy/raffles.so` and the IDL at `target/idl/raffles.json`.

**`--ignore-keys` is deliberate.** Anchor compares `declare_id!` with `target/deploy/raffles-keypair.json`, a random key that the build generates when none exists. The real program keypair never enters the repo, so that check can only fail. **Never run `anchor keys sync` or `anchor deploy`**: the first rewrites the program ID to the throwaway key, and the second deploys to it. The tests load the binary at `raffles::ID`, so they never need the program keypair.

**The IDL is committed** as `idls/raffles.json`: the IDL of record, which a release publishes and both clients are generated from. A change to the program's interface changes the built IDL, and the tests fail until the committed one is the same:

```sh
cp target/idl/raffles.json idls/raffles.json
```

Without the Anchor CLI, take the file from the `idl` artifact of the pull request's CI run.

## Test

```sh
anchor test    # anchor build, then cargo test
cargo test     # the tests alone, against the last build
```

The tests run in-process on [LiteSVM](https://github.com/LiteSVM/litesvm): no validator and no network, a few seconds for the whole suite. Each test gets a fresh VM with `target/deploy/raffles.so` at the program's ID, so build before you run `cargo test` on its own.

The VM also runs the programs that the raffles program works with, as the clusters run them: Token Metadata and mpl-core dumped from mainnet in every test, Squads v4 from mainnet for the vault tests, and ORAO VRF from devnet, with its network state and its treasury, for the draw's. Test keys stand in for ORAO's fulfillment authorities, so ORAO's own request and fulfillment run, with no mock. Those programs are other projects', and the repository doesn't commit them: `scripts/fetch-programs.sh` dumps them once, before the first test. A test that finds one missing, or a build other than the pinned one, fails and says to run it.

The unit tests sit next to the code in `programs/raffles/src`: `state/`, `events.rs`, `instructions.rs` and `error.rs`. They hold the docs to the code, so every layout, size, rent figure, enum value, state transition, event, instruction and error in the docs is checked. The integration tests are modules of `programs/raffles/tests/integration`:

| Module | What it covers |
| --- | --- |
| `config`, `authority`, `registry` | The authority's instructions: who may call them, what they write, each way they fail, and their events |
| `create`, `create_core` | Both creates, byte for byte, and what the Core escrow assumes of mpl-core, against mainnet's own bytecode |
| `claim` | Each holder proof against every look-alike, the receipts and positions, the cap, the Full Gang bonus, the spec's worked examples, and a claim's size and compute. `claim::fuzz` fuzzes whole batches against a model of the documents. |
| `draw`, `cancel` | Draw requests and retries, ORAO's answer, the winner, and both kinds of cancel |
| `prize`, `close`, `close_raffle` | Claims and reclaims of both prize kinds, and the refunds of both closes |
| `lifecycle` | A raffle's whole life from its create to its close, every lamport accounted for, and the edge cases that span its instructions: an entrant that sells what it entered, and a pause in the middle of it all |
| `vault` | The authority's instructions and the creates, sent as Squads v4 vault transactions |
| `interface` | The committed IDL, the events document and the Rust client, against the program |
| `edge_cases` | [docs/edge-cases.md](docs/edge-cases.md) against the tests: every row of the spec's §11 names the tests that show it, and each of them cites its row |
| `security` | [docs/security.md](docs/security.md) against the code: every test it names exists, and it has every instruction, untyped account and ignored advisory, and the lints and jobs it rests on |

### Writing a test

The integration tests are one binary, `programs/raffles/tests/integration`, with a module per area. Add a module there, never a new file under `tests/`, so LiteSVM links once. `harness.rs` builds every instruction and gives each test a fresh VM:

```rust
use {
    crate::harness::{settings, update_config, Test},
    raffles::{error::RaffleError, events::ConfigUpdated, state::ConfigUpdate},
    solana_signer::Signer,
};

#[test]
fn only_the_authority_pauses_the_program() {
    // A fresh VM: raffles from target/deploy, Token Metadata and mpl-core from
    // mainnet, a funded payer, and a deployer that holds the upgrade authority.
    let mut test = Test::new();
    test.init_config(settings(0));
    let pause = ConfigUpdate {
        paused: Some(true),
        ..ConfigUpdate::default()
    };

    // A stranger fails with the program's own error, and nothing changes.
    let stranger = test.stranger();
    let error = test.send_err(&[update_config(stranger.pubkey(), pause)], &[&stranger]);
    assert_eq!(error, u32::from(RaffleError::Unauthorized));
    assert!(!test.config().paused);

    // The authority's pause lands, and its event is an inner instruction.
    let authority = test.deployer.insecure_clone();
    let sent = test.send(&[update_config(authority.pubkey(), pause)], &[&authority]);
    assert!(test.config().paused);
    assert!(sent.event::<ConfigUpdated>().paused);
}
```

- **Sending.** `Test::send` panics with the program's logs when a transaction fails. `Test::send_err` returns the program error that a failing one ends with, and `Test::try_send` returns any failure. All three refuse a transaction over 1,232 bytes, as a cluster would.
- **Which account, which program.** An Anchor error can be about any of an instruction's accounts, so a test that expects one also checks which account Anchor names, with `failed_account`. Squads numbers its errors from 6000 too, so a test that expects an error also checks which program failed, with `failed_program`.
- **Time and blocks.** Move time with `test.set_time`, or with `svm.warp_to_slot` and `svm.set_sysvar(&Clock { .. })`. LiteSVM makes no blocks: call `test.make_blocks` before a draw names a slot.
- **Rent.** LiteSVM's Rent sysvar still has the old rate, 6,960 lamports a byte. A test about lamports sets today's: `svm.set_sysvar(&solana_rent::Rent::with_lamports_per_byte(5_080))`.
- **ORAO and Squads** load only where a test calls `Orao::load` or makes a `squads::Vault`. `Orao::steer` makes ORAO's answer draw a given entry.
- **Compute** varies with the bump searches that a run's keys need: 1,500 units for each further try (`harness::UNITS_PER_TRY`). Take the tries out before you compare, and never hold compute to a tight bar.

Some tests print what an instruction costs:

```sh
cargo test -p raffles --test integration claim::a_claims_compute -- --nocapture
cargo test -p raffles --test integration draw::a_request_fits -- --nocapture
cargo test -p raffles --test integration draw::fulfill_draw_fits -- --nocapture
cargo test -p raffles --test integration close_raffle::each_close_fits -- --nocapture
```

### Fixtures

- **Other projects' programs aren't committed.** Token Metadata and mpl-core are under the Metaplex NFT Open Source License 1.0 and Squads v4 under AGPL-3.0, and ORAO publishes no source or license for its program: none of them is the repository's to hand on. `programs/raffles/tests/fixtures/programs.json` pins each one's address and the SHA-256 of the build the tests were written against. `scripts/fetch-programs.sh` dumps each from its cluster and keeps it only if it is that build, `.gitignore` keeps them out of commits, and CI caches them from run to run. The fixtures' [README](programs/raffles/tests/fixtures/README.md) has each one's source.
- **Mainnet programs and accounts.** `programs/raffles/tests/fixtures` holds Squads' program config account, Piggy Gang's Core collection with one of its pigs, and the Token Metadata accounts of a SOL Gang and a Girl Gang pig, and pins Token Metadata, mpl-core and Squads v4 as mainnet runs them. Token Metadata and Squads are immutable on mainnet. Once mpl-core ships an upgrade, mainnet no longer serves the pinned build, and the fetch fails: refresh the dump with `scripts/dump-fixtures.sh`, which pins the new build, run the tests, and commit it. The script only reads, but the `solana` CLI still wants a default signer for it.
- **ORAO VRF** is pinned there too, as devnet runs it, with its network state and its treasury in `programs/raffles/tests/fixtures/orao`. `scripts/dump-orao-fixtures.sh` refreshes them and the pin once ORAO ships an upgrade. The `draw` tests hold ORAO to what a request relies on.
- **The fixture set's stand-ins** are in `programs/raffles/tests/fixtures/stand-ins`. `scripts/fixtures/localnet.sh` builds them on a local validator, and the `claim` tests run each through `claim_entries`: every stand-in passes, and every look-alike fails. [scripts/fixtures/README.md](scripts/fixtures/README.md) has the set.

## Changing the program

`programs/raffles/src/lib.rs` only dispatches. Each instruction lives in `src/instructions/<name>.rs`, with its `#[derive(Accounts)]` struct and a `handle_<name>` function, and each account in `src/state/<account>.rs`. A few rules keep the interface stable and the docs true:

- **Docs are tested.** The unit tests compare `docs/account-model.md`, `docs/events.md` and `docs/instructions.md` with the code and the IDL. Change an account, an event or an instruction together with its document. A new instruction needs a row in section 2 of the instructions document, and a section with its accounts table in section 3.
- **Every edge case of the spec keeps its tests.** `docs/edge-cases.md` names the tests of each row of spec §11, and each of them cites its row in its doc comment ("Spec E-C1: …"). Rename or move such a test, and change its line there: the `edge_cases` tests compare the two.
- **The security checklist keeps up.** A new instruction needs a row in section 3 of `docs/security.md`, and each of its `UncheckedAccount`s one in section 4. A test that the checklist names keeps its name, or changes its line there. The `security` tests compare them with the code and the IDL.
- **Commit the IDL.** After a change to the interface, run `anchor build --ignore-keys` and copy `target/idl/raffles.json` over `idls/raffles.json`.
- **Never renumber anything.** A new error goes at the end of `RaffleError`. A kind, state or reason is a `u8` field with an enum declared through `byte_enum!`, and its values never change. An event's name and fields never change either: a new need gets a new event.
- **Emit once, at the end.** Call `emit_cpi!` after the instruction's last change, with `#[event_cpi]` on its accounts struct. Never `emit!`: readers take events from inner instructions, not from logs.
- **Move a raffle's state through `Raffle::transition`,** which knows the state machine's six edges and refuses anything else.
- **Write seeds that come from arguments as method calls,** such as `kind.to_le_bytes()`, never `&[kind]`. Anchor leaves an address it can't read out of the IDL without a warning, and the clients derive their addresses from the IDL.
- **Keep a `/// CHECK:` comment to one line.** Anchor drops that line from the IDL's docs, and would keep a second one.
- **No `unwrap`, `expect`, `panic`, unchecked arithmetic, indexing that can panic, lossy `as`, float arithmetic or unsafe code** in program code, and no match on an enum that leaves a variant to a wildcard. `[workspace.lints]` warns on them, with Clippy's pedantic group, CI denies warnings, and the answer is a `RaffleError`, `checked_*` or `saturating_*` on purpose, or `get`. Tests may unwrap, index and compute.
- **Lay accounts out with `bump` first** and fixed-size fields before variable-length ones, and keep `_reserved` bytes at zero.

Each of the six documents has a section on what later changes have to keep true.

## CI

The gate, from the repository root:

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
anchor build --ignore-keys
scripts/fetch-programs.sh      # the other projects' programs that the tests run, as pinned
cargo test --workspace
scripts/version.sh check       # one version for the program, the IDL and both clients
scripts/deployments.sh check   # a well-formed deployments.json
cargo audit --file Cargo.lock &&
  cargo audit --file clients/rust/Cargo.lock &&
  cargo audit --file scripts/fixtures/Cargo.lock   # RustSec's advisories; .cargo/audit.toml has what is ignored
scripts/licenses.sh            # every dependency's license, against deny.toml's list
```

CI also checks that `Cargo.lock` has a single `solana-program`. It caches the fetched programs by their pins, so a program that a cluster has upgraded since fails the fetch only once that cache is gone: [Fixtures](#fixtures) has what to do. The `audit` job reads the advisory database of the day, so a new advisory can fail a pull request that changed nothing: update the crate, or ignore the advisory with its reason in `.cargo/audit.toml` and in section 11 of `docs/security.md`. The `licenses` job holds every dependency's license, the tests' included, to `deny.toml`'s list of permissive licenses and its exceptions for single crates: cargo-deny on the three workspaces, and the TypeScript client's lockfile on the same list. A dependency under another license, or under none, fails it: replace it, or allow its license in `deny.toml` with the reason. [Dependencies](#dependencies) has the exceptions. Each workspace beside the program's has a CI job of its own. `scripts/fixtures` is a workspace apart because `cargo build-sbf` builds every member of the program's workspace for SBF, and an RPC client doesn't compile there:

```sh
cd scripts/fixtures
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

The Rust client is its own workspace too, and builds on its consumers' Rust 1.90:

```sh
cd clients/rust
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo +1.90 build --locked
```

Nothing the TypeScript client generates is committed. Its job runs on Node 24:

```sh
cd clients/ts
npm ci --ignore-scripts
npm run build
npm test
```

The `idl-drift` job proves that the drift check fails on a deliberate mismatch, and the `verifiable` job builds the program with `solana-verify` and uploads the result as the `raffles-verifiable` artifact.

### Runners

Every job of `ci.yml` runs on a [RunsOn](https://runs-on.com) runner: an EC2 instance of its own, with 2 vCPUs, a 60 GB disk and Ubuntu 24.04, that starts for the job and ends with it, in the organization's own AWS account. GitHub's `ubuntu-24.04` runs the rest:

- **A pull request from a fork,** whose code nobody has read yet. A fork can also rewrite `runs-on` in its own pull request, so GitHub holds an outside contributor's run until a maintainer approves it. Before approving one, read what the pull request changes under `.github/`.
- **A copy of the repository under another owner,** which has no such runners.
- **A release:** the gate that `release.yml` runs on the tag, and the job that publishes, the one job whose token can write. A tag keeps the `ci.yml` it was made with, so no later change could move its gate off a runner that isn't there. npm's trusted publishing works only from GitHub's own runners, too.

No job holds a key: no workflow names a secret, and CI's token only reads. The program keypair that a build makes is a throwaway, and no artifact has it.

**A new job** takes the same `runs-on` line and a `timeout-minutes`. The `security` tests fail a job that has another runner or no timeout.

**When AWS takes an instance back,** which it may, since they are Spot instances, the job fails with a message that says so. RunsOn runs it again once the rest of the run has finished.

**To go back to GitHub's runners,** when RunsOn has none to give, set each `runs-on` in `ci.yml` to `ubuntu-24.04` in one pull request, and change no job's name: branch protection requires `check` and `verifiable`. The pull request's own checks already run on GitHub's runners then.

## Releases

A tag `vX.Y.Z` is a release. The program, the IDL and both clients share its version (`scripts/version.sh`), and `.github/workflows/release.yml` runs the whole gate on the tag before it publishes:

| Artifact | What it is |
| --- | --- |
| `raffles.json` | The IDL: `idls/raffles.json` at the tag |
| `raffles.so` | The verifiable build, the one `scripts/deploy-devnet.sh` deploys |
| `raffles-client.tgz` | The TypeScript client |
| `SHA256SUMS` | The hashes of the three |

The Rust client is the tag itself, as a git dependency. A release never changes: a fix is the next version. `deployments.json` says which release each cluster runs and since which slot, and it only grows.

A repository that keeps its own copy of the IDL checks it against its pinned release in CI:

```yaml
- uses: piggygang/raffles-program/.github/actions/idl-drift@v0.1.0
  with:
    idl: idls/raffles.json
```

To cut a release, run `scripts/version.sh set <version>`, rebuild, copy the IDL, and merge. A maintainer then tags the merged commit. [docs/releases.md](docs/releases.md) has the whole process, the versioning rules and how each consumer pins a release.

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

It upgrades the program when it exists, and does the first deploy otherwise. After deploying, it checks that the on-chain hash matches the build. Then it records the deployment in `deployments.json`: the release, the commit, the slot and the hashes. Commit that file: it tells the indexer, raffles-services and the app which interface devnet speaks. An `--untagged` deployment is recorded without a version, so they can tell that no release describes it ([docs/releases.md](docs/releases.md), section 3).

The public devnet RPC rate-limits the write transactions of a deploy, so set `RAFFLES_DEVNET_RPC_URL` to a Helius devnet URL. The build image is `linux/amd64`, so it runs under emulation, and slower, on Apple Silicon. An interrupted deploy leaves a buffer account holding the SOL: reclaim it with `solana program close --buffers -k <authority keypair> -u devnet`.

### The first deploy

The first deploy releases `v0.1.0`, and a fixture raffle that goes from its create to its close on devnet accepts it:

1. **The keys:** the upgrade authority and the fixtures seed, at the paths of [Keys](#keys), and the program keypair, which the first deploy reads.
2. **The fixture set,** while devnet doesn't have it: `cargo run -- --cluster devnet apply` in `scripts/fixtures`, then commit `scripts/fixtures/devnet/` ([scripts/fixtures/README.md](scripts/fixtures/README.md), "Devnet").
3. **The release:** tag `v0.1.0` on `main` ([docs/releases.md](docs/releases.md), section 4). The release workflow runs the whole gate, then publishes the IDL and both clients.
4. **The deploy,** from the tag: `scripts/deploy-devnet.sh`. Commit the `deployments.json` it wrote.
5. **The acceptance,** in `scripts/fixtures`:

   ```sh
   cargo run -- --cluster devnet config   # Config, its authority, the creators and the prizes
   cargo run -- --cluster devnet raffle   # a fixture raffle, from its create to its close
   ```

   `config` creates `Config` with the upgrade authority, and hands it to the fixture set's `admin` wallet. `raffle` prints every transaction of the raffle's life, and checks each one's event and the lamports it moved. `scripts/fixtures/localnet.sh --raffle` runs the two on a local validator, with the last build, before any of it touches devnet.

## Keys

No key ever enters the repo. `*-keypair.json` is gitignored as a backstop.

| Key | Default path | Needed for |
| --- | --- | --- |
| Program keypair (`RAFA…`) | `~/.config/solana/piggygang/raffles-program-devnet.json` | The first devnet deploy only |
| Devnet upgrade authority | `~/.config/solana/piggygang/raffles-devnet-authority.json` | Every devnet deploy. It also pays, so keep a few SOL on it. |
| Devnet fixtures seed | `~/.config/solana/piggygang/devnet-fixtures-seed.json` | `scripts/fixtures` on devnet: every fixture key derives from it |

The raffles keys and the fixtures seed are team secrets. Their canonical copies live in the team password manager: copy them to the paths above. You can also point `RAFFLES_PROGRAM_KEYPAIR` and `RAFFLES_DEVNET_AUTHORITY` at the raffles keys, and `--seed-file` at the seed. After the first deploy the program keypair has no further use: the address is permanent, and only the upgrade authority can change the program. If the authority doesn't exist yet, create it once and store it in the password manager:

```sh
solana-keygen new -o ~/.config/solana/piggygang/raffles-devnet-authority.json
solana airdrop 2 -u devnet -k ~/.config/solana/piggygang/raffles-devnet-authority.json
```

The program ID changes only through a reviewed edit of `declare_id!` and of both `[programs.*]` entries in `Anchor.toml`. On mainnet the upgrade authority will be the Squads v4 vault, as the architecture lays out. The mainnet program and its verified-build submission are out of scope here.

## Dependencies

Anchor 1.2.2 is built on the Solana 3 crates, and every dependency is aligned to that one SDK. `anchor-lang` has its `event-cpi` feature on, because the program emits events as inner instructions ([docs/events.md](docs/events.md)). It also has `init-if-needed`, because `create_raffle` takes an escrow that someone may have created before the raffle, and `claim_entries` the position that a wallet's earlier claim opened ([docs/instructions.md](docs/instructions.md)).

- **Token Metadata** comes through `anchor-spl`'s `metadata` feature (`anchor_spl::metadata::mpl_token_metadata`). It pins the `mpl-token-metadata` release built on Solana 3: the latest stable, 5.1.1, is still on Solana 2.
- **mpl-core** is used without its `anchor` features, which target Anchor 0.31 and 0.32.
- **ORAO VRF** is `orao-solana-vrf` with its `cpi` feature alone. Its client half needs a newer Rust, and without one of its `solana-v*` features the crate follows the Solana crates that `anchor-lang` is on. `src/vrf.rs` is the one module that names it.
- **sha256** comes from `solana-sha256-hasher`, for a draw's seed: Anchor's own `solana_program` has no hash. Off-chain it needs the crate's `sha2` feature, which the manifest turns on for every target but Solana's.
- **One Solana SDK.** The Metaplex crates ask for `solana-program` 3, and `Cargo.lock` has it once. CI fails if a second `solana-program` appears: a dependency that brought another major version would bring a second SDK.
- **LiteSVM** is 0.16, which runs the Agave 4.2 runtime. That is the newest that builds on Rust 1.95: 0.15 breaks against the 4.2 crates, and 0.17 and later need the 4.3 runtime, which needs Rust 1.97. The workspace uses resolver 3, so `cargo update` stays on versions that build with `rust-version`.
- **Licenses.** Every dependency, the tests' and the build's included, is under a permissive license on `deny.toml`'s list, but four, each allowed alone with its reason: a crate in `deny.toml`, and an npm package in `scripts/licenses.sh`. `mpl-core` and `mpl-token-metadata` are under the Metaplex NFT Open Source License 1.0: Apache-2.0's terms, and a clause against a Competitive Product made by modifying their code. The program uses both unchanged, and the license asks that a copy of it goes with what is distributed of the program, its source and its binary. `webpki-roots`, in `scripts/fixtures` alone, is data under CDLA-Permissive-2.0, and `jsonify`, which Codama brings when it generates the TypeScript client, is in the public domain. No dependency is under a copyleft license: r-efi's "MIT OR Apache-2.0 OR LGPL-2.1-or-later" is taken as MIT.

## Layout

```text
programs/raffles/src/                 the program: lib.rs dispatches to instructions/, the accounts
                                      are in state/, then events.rs, error.rs, constants.rs and vrf.rs
programs/raffles/tests/integration/   LiteSVM tests: the harness and one module per area
programs/raffles/tests/fixtures/      mainnet pigs, the fixture set's stand-ins, ORAO's devnet
                                      accounts, and the pins of the other projects' programs,
                                      which scripts/fetch-programs.sh fetches
idls/raffles.json                     the IDL of record: what a release publishes
clients/rust/                         the Rust client, from the IDL (its own workspace)
clients/ts/                           the TypeScript client, generated from the IDL by Codama
deployments.json                      which release each cluster runs, and since which slot
docs/                                 the account model, the instructions, the events, the
                                      edge cases, the security checklist, the releases, and
                                      the spikes' write-ups
scripts/                              deploy-devnet.sh, fetch-programs.sh, the fixture dumps
                                      (dump-*.sh), licenses.sh, and version.sh, deployments.sh
                                      and idl-drift.sh for releases
scripts/fixtures/                     the devnet fixtures and the fixture raffle, its own workspace
.github/actions/idl-drift/            the drift check, as an action for the consumers
```

## Further reading

| Document | What it has |
| --- | --- |
| [docs/account-model.md](docs/account-model.md) | Every account's layout, size and rent, the addresses, the enums, the constants and the state machine |
| [docs/instructions.md](docs/instructions.md) | Every instruction's accounts, arguments, checks and errors, the pause, and the authority's hand-over |
| [docs/events.md](docs/events.md) | Every event's layout, how the program emits events, and what a reader rebuilds from them |
| [docs/edge-cases.md](docs/edge-cases.md) | Every edge case of the spec (§11): what the program does in it, and the tests that show it |
| [docs/security.md](docs/security.md) | The security checklist, the tooling in CI, the risks accepted and the external audit |
| [docs/releases.md](docs/releases.md) | Releases, pinning a client, `deployments.json` and the drift check |
| [docs/spikes/pig-114-vrf-on-devnet.md](docs/spikes/pig-114-vrf-on-devnet.md) | Why the draw uses ORAO VRF: its latency and cost on devnet, and what it asks you to trust |
| [docs/spikes/pig-133-claim-entries-budget.md](docs/spikes/pig-133-claim-entries-budget.md) | How many NFTs a claim fits in a transaction, by size and by compute |
| [scripts/fixtures/README.md](scripts/fixtures/README.md) | The devnet stand-ins for the Piggy collections, the prizes and the test wallets, and the fixture raffle that accepts a deploy |
| [clients/ts/README.md](clients/ts/README.md) | The TypeScript client on its own |

The two spikes' programs are gone from the tree: `request_draw` and `fulfill_draw` took over from the VRF spike's, and `claim_entries` from the claim spike's. The repository's history has both.
