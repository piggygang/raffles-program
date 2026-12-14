# Account model

|  |  |
| --- | --- |
| Issue | PIG-86, with PIG-141 for what a create writes and the draw fee, PIG-142 for a Core prize, PIG-84 and PIG-143 for what a claim reads, PIG-144 for what it writes, PIG-145 for the Full Gang bonus, PIG-83 for what a draw's request writes, PIG-146 for what its answer writes, PIG-152 for asking again and the cancels, PIG-82 for the prize's claim and its reclaim, PIG-147 for the closes of the entry accounts, and PIG-153 for the close of a raffle |
| Date | 2026-11-15 |
| Code | `programs/raffles/src/state`, `constants.rs` and `error.rs` |
| Status | The accounts, their constants and the state machine's edges. All six accounts are in use ([instructions](instructions.md)): `init_config`, `update_config`, `set_authority` and `accept_authority` write `Config`, `creator_add` and `creator_remove` create and close a `CreatorEntry`, and `allowlist_add` and `allowlist_remove` a `PrizeEntry`. `create_raffle` creates a `Raffle` and its token escrow, funds its draw-fee vault, and writes everything a raffle has before it is entered: its identity, its state, its prize, its terms, its rules and its copy of `Config`. `create_core_raffle` writes the same raffle for a Core asset, which the Raffle then owns. `claim_entries` reads a raffle's membership rules, its state, its end and its cap. It creates an `EntryReceipt` for each NFT it enters and the wallet's `EntryPosition`, and counts both in the Raffle. The claim that completes a wallet's Full Gang set adds the raffle's bonus to the position's entries. `request_draw` moves an ended raffle with entries to Drawing, and writes its randomness request: when it came, in which slot, its number and its seed. Once the retry timeout has passed, it asks again for a raffle that is Drawing, with the next number and seed. `fulfill_draw` reads ORAO's answer and the winner's position, and moves the raffle to Drawn with the randomness, the winning entry, the winner and the time. `cancel_raffle` moves a raffle to Cancelled with its reason: before the draw is requested, or seven days after it as the break-glass cancel. `claim_prize` and `claim_core_prize` move a Drawn raffle to Settled with its prize out, for its winner within the claim window. `reclaim_prize` and `reclaim_core_prize` take the prize back to its creator: they settle a raffle that ended without an entry or whose claim window has closed, and mark a cancelled raffle's prize out, which stays Cancelled. `close_entry_accounts` closes the positions and the receipts of a raffle that is Settled or Cancelled, or Drawn from its backstop on, pays each one's lamports to the wallet it names, and counts them off `open_entry_accounts`. `close_raffle` and `close_core_raffle` close a raffle that is Settled or Cancelled, with its prize out and no entry account open, with its token escrow and its vault, and pay every lamport of them to its creator. |
| Built on | Spec 1.6 §7, holder-proof §5, registries §3, prize escrow §4 and §6, rules §3 to §7, and the PIG-114 and PIG-133 spikes |
| Rent | 5,080 lamports per byte, plus 128 bytes of overhead per account: devnet and mainnet on 2026-11-15 |

## Summary

- **Six account types.** `Config`, `CreatorEntry`, `PrizeEntry`, `Raffle`, `EntryPosition` and `EntryReceipt`. A raffle also has two addresses that hold none of our data: its draw-fee vault and its prize escrow.
- **Every lamport of rent has one fixed address to return to.**
  - Entry accounts name the wallet that paid for them.
  - A raffle names its creator.
  - Registry entries return to the authority.
- **An entrant fronts 0.0025 SOL for a first pig** and 0.0012 SOL for each one after: 0.0132 SOL for ten pigs, 0.0155 SOL at the most. A creator fronts 0.0060 SOL of rent and 0.0155 SOL for the draw, or 0.0045 SOL of rent with a Core prize, which needs no token escrow (section 3).
- **The state machine has five states and six edges** (section 7). "Ended" isn't a state: a raffle has ended when it is still Active and the clock has passed `end_ts`.
- **The tests hold the tables here to the code.** A layout, a size, a rent figure, a seed, a constant, an enum value or a state change can't differ between the two (section 10).
- **Where the design documents left a choice, section 8 records it,** and section 9 lists what each later issue has to keep true.

## 1. Map

```mermaid
flowchart LR
    CFG["Config<br>authority · pause<br>3 membership rules · cap · bonus · bounds"]
    CE["CreatorEntry<br>one per approved wallet"]
    PE["PrizeEntry<br>one per allowlisted collection or mint"]
    RAF["Raffle<br>state · prize · times · draw<br>copy of the rules, cap, bonus and bounds<br>rules hash, URI and title"]
    VAULT["Draw-fee vault<br>system account, no data"]
    ESC["Prize escrow<br>the Raffle's token account,<br>or a Core asset it owns"]
    EP["EntryPosition<br>one per wallet per raffle"]
    ER["EntryReceipt<br>one per NFT per raffle"]
    CFG -->|"copied at create"| RAF
    CE -.->|"read at create only"| RAF
    PE -.->|"read at create only"| RAF
    RAF -->|"owns"| ESC
    RAF -->|"pays its draw from"| VAULT
    RAF -->|"claim_entries creates"| EP
    RAF -->|"claim_entries creates"| ER
```

Dashed edges are reads. Nothing after a raffle's create reads `Config`'s rules, cap, bonus or bounds, or either registry, so no admin change reaches a raffle that already exists (spec D14, E-C6, E-C7). Only the pause flag and the authority are read live.

## 2. Addresses

| Address | Seeds | Notes |
| --- | --- | --- |
| `Config` | `[b"config"]` | One per program: `AreDz3k5FfTvLpjN3dV2kjyGqTiWc8EJKf6bjVmpsrqU` |
| `CreatorEntry` | `[b"creator", wallet]` | |
| `PrizeEntry` | `[b"prize", [kind], address]` | `kind` is one byte, a `PrizeKind`. An address can have an entry of each kind. |
| `Raffle` | `[b"raffle", creator, nonce]` | `nonce` is a `u64`, little-endian, chosen by the creator |
| Draw-fee vault | `[b"vault", raffle]` | Owned by the system program, no data |
| `EntryPosition` | `[b"position", raffle, wallet]` | |
| `EntryReceipt` | `[b"receipt", raffle, nft]` | `nft` is the mint of a Token Metadata pig, or the asset of a Core pig |
| Token escrow | The Raffle's associated token account for `prize_mint` | Classic Token program. A Core prize has no token account: the Raffle PDA owns the asset. |

- **Every bump is the canonical one,** and each account stores its own. The Raffle also stores its vault's.
- **No two kinds of address can collide.** Seeds are hashed end to end, so two kinds could only meet if one prefix began another, and none does. The spec's unprefixed `[raffle, nft_mint]` and `[raffle, wallet]` shared one address space (PIG-133 §6).
- **A raffle's address is known before it exists.** The rules document names the raffle, and its hash goes into the create, so the address can't depend on a counter that another create could move (rules §5).
- **The nonce is the GM period tag.** `raffles-gm` derives it from the period, so a second create for a period fails at `init` for as long as the first raffle exists (rules §6). The issue's "optional GM period tag" needs no field of its own.
- **A nonce can be used again once its raffle is closed.** The address then names a new raffle. Section 9 has what that means for the indexer and the draw.

## 3. Sizes and rent

| Account | Bytes | Rent, lamports | Paid by | Returned to | By |
| --- | ---: | ---: | --- | --- | --- |
| `Config` | 373 | 2,545,080 | The program's upgrade authority, in `init_config` | Nobody | Never closed |
| `CreatorEntry` | 113 | 1,224,280 | The authority | The authority | `creator_remove` |
| `PrizeEntry` | 82 | 1,066,800 | The authority | The authority | `allowlist_remove` |
| `Raffle` | 753 | 4,475,480 | The creator | The creator | `close_raffle`, or `close_core_raffle` for a Core prize |
| Draw-fee vault | 0 | 650,240 | The creator, as part of the draw fee | The creator | `close_raffle`, or `close_core_raffle` for a Core prize |
| Token escrow | 165 | 1,488,440 | The creator | The creator | `close_raffle` |
| `EntryPosition` | 132 | 1,320,800 | The wallet | The wallet | `close_entry_accounts` |
| `EntryReceipt` | 105 | 1,183,640 | The wallet | The wallet | `close_entry_accounts` |

Rent is `(128 + bytes) × 5,080` lamports today. Rent per byte has dropped once already, from 6,960, so the instructions read the Rent sysvar and never assume these figures. The design documents still quote the old rate.

**What each actor fronts:**

- **An entrant.** All of it comes back from `close_entry_accounts`.

  | Claim | Accounts | Lamports | SOL |
  | --- | --- | ---: | ---: |
  | A wallet's first pig in a raffle | 1 position, 1 receipt | 2,504,440 | 0.0025 |
  | Each further pig | 1 receipt | 1,183,640 | 0.0012 |
  | Ten pigs, the cap | 1 position, 10 receipts | 13,157,200 | 0.0132 |
  | Twelve pigs, the most: the cap plus two that complete the Full Gang set | 1 position, 12 receipts | 15,524,480 | 0.0155 |

- **A creator.** The Raffle and a token escrow are 5,963,920 lamports (0.0060 SOL); a Core prize needs no token account, and its creator fronts the Raffle's 4,475,480 alone. The draw fee is 15,515,720 lamports (0.0155 SOL): three randomness requests at 500,000 lamports of the provider's fee and 4,455,160 of rent each, and the vault's own 650,240 (PIG-114 §3). Together a creator fronts 21,479,640 lamports (0.0215 SOL) for a token prize, and 19,991,200 lamports (0.0200 SOL) for a Core prize. The close of the raffle returns the rent and whatever the draw left of the fee: a fulfilled request has returned 3,108,960 of its rent to the vault by then. So a creator whose first request ORAO answered has back all it fronted but 1,846,200 lamports at mainnet's ORAO fee: the fee, and the rent that the request's account keeps ([instructions](instructions.md), section 3).
- **The authority.** 20 creators and 60 prize entries lock 88,493,600 lamports (0.088 SOL), returned as entries are removed.

## 4. Layouts

Anchor accounts, Borsh, little-endian. Offsets count from the start of the account data, discriminator included.

- **`bump` comes first,** at offset 8 of every account.
- **Fixed-size fields come before variable-length ones,** so each has one offset to `memcmp` on. Only the Raffle's `rules_uri` and `title` vary, and they come last.
- **Kinds, states and reasons are a `u8`,** with an enum of the same values next to it in the code (section 5). The program treats a byte it doesn't know as an error.
- **`_reserved` bytes are zero.** They leave room for a later field without a realloc.
- **`SPACE` is the size to allocate:** the discriminator plus Anchor's `INIT_SPACE`.

### Config

The program's settings. `init_config` creates it and nothing closes it.

| Offset | Field | Type | Bytes | Notes |
| ---: | --- | --- | ---: | --- |
| 0 | discriminator | `[u8; 8]` | 8 | `9b0caae01efacc82` |
| 8 | `bump` | `u8` | 1 | |
| 9 | `authority` | `Pubkey` | 32 | The admin: the Squads vault on mainnet (registries §6). It creates raffles without a `CreatorEntry`. |
| 41 | `pending_authority` | `Pubkey` | 32 | Set by `set_authority`, consumed by `accept_authority`. Zero when none is pending. |
| 73 | `paused` | `bool` | 1 | Blocks the two creates, `claim_entries` and `request_draw`, and nothing that pays out (spec §10) |
| 74 | `membership_rules` | `[MembershipRule; 3]` | 225 | Rule `i` is bit `i` of `EntryPosition.collections_seen` |
| 299 | `entry_cap` | `u8` | 1 | Per-NFT entries per wallet per raffle, 1 to `MAX_ENTRY_CAP` |
| 300 | `full_gang_bonus` | `u8` | 1 | Entries the Full Gang bonus adds, on top of the cap |
| 301 | `min_duration` | `u32` | 4 | Seconds |
| 305 | `max_duration` | `u32` | 4 | Seconds |
| 309 | `_reserved` | `[u8; 64]` | 64 | |
| | **total** | | **373** | |

### MembershipRule

How the program recognises one Piggy collection (holder-proof §5). A record inside `Config` and `Raffle`, not an account.

| Offset | Field | Type | Bytes | `TmCreator` | `CoreCollection` |
| ---: | --- | --- | ---: | --- | --- |
| 0 | `kind` | `u8` | 1 | 0 | 1 |
| 1 | `address` | `Pubkey` | 32 | The verified creator | The Core collection |
| 33 | `update_authority` | `Pubkey` | 32 | The metadata update authority | Zero |
| 65 | `symbol` | `[u8; 10]` | 10 | The symbol, padded with zero bytes | Zero |
| | **total** | | **75** | | |

### CreatorEntry

A wallet that may create raffles (registries §3). The account existing is the membership.

| Offset | Field | Type | Bytes | Notes |
| ---: | --- | --- | ---: | --- |
| 0 | discriminator | `[u8; 8]` | 8 | `98376fbe56b7174f` |
| 8 | `bump` | `u8` | 1 | |
| 9 | `wallet` | `Pubkey` | 32 | The approved creator, also the seed |
| 41 | `added_at` | `i64` | 8 | Cluster time of `creator_add` |
| 49 | `label` | `[u8; 32]` | 32 | UTF-8 padded with zero bytes, never empty. A project's name, never personal data. |
| 81 | `_reserved` | `[u8; 32]` | 32 | |
| | **total** | | **113** | |

### PrizeEntry

An asset, or a collection of them, that may be a prize (registries §3). The account existing is the permission.

| Offset | Field | Type | Bytes | Notes |
| ---: | --- | --- | ---: | --- |
| 0 | discriminator | `[u8; 8]` | 8 | `8a222baf2c2b665f` |
| 8 | `bump` | `u8` | 1 | |
| 9 | `kind` | `u8` | 1 | A `PrizeKind`, also a seed |
| 10 | `address` | `Pubkey` | 32 | What the entry admits, read according to `kind`. Also a seed. |
| 42 | `added_at` | `i64` | 8 | Cluster time of `allowlist_add` |
| 50 | `_reserved` | `[u8; 32]` | 32 | |
| | **total** | | **82** | |

### Raffle

One raffle. The creator pays its rent and the close of the raffle returns it. The Raffle PDA is the escrow's authority: the program signs with the Raffle's seeds to move the prize, and with the vault's own seeds to pay for the draw.

| Offset | Field | Type | Bytes | Notes |
| ---: | --- | --- | ---: | --- |
| 0 | discriminator | `[u8; 8]` | 8 | `8f853fad8a0a8ec8` |
| 8 | `bump` | `u8` | 1 | |
| 9 | `vault_bump` | `u8` | 1 | Bump of the draw-fee vault, `[b"vault", raffle]` |
| 10 | `creator` | `Pubkey` | 32 | A seed. The only address a reclaimed prize, the vault's remainder and this account's rent go to. It can't enter. |
| 42 | `nonce` | `u64` | 8 | A seed, chosen by the creator |
| 50 | `state` | `u8` | 1 | A `RaffleState` |
| 51 | `cancel_reason` | `u8` | 1 | A `CancelReason` |
| 52 | `escrow_kind` | `u8` | 1 | An `EscrowKind` |
| 53 | `prize_out` | `bool` | 1 | The prize has left escrow. The closes of the raffle require it (prize escrow §6). |
| 54 | `prize_mint` | `Pubkey` | 32 | A classic SPL Token mint, or the Core asset itself |
| 86 | `prize_amount` | `u64` | 8 | Base units escrowed at create: 1 for an NFT or a Core asset |
| 94 | `start_ts` | `i64` | 8 | Cluster time of the create |
| 102 | `end_ts` | `i64` | 8 | Entries close and the draw opens: `min_duration` to `max_duration` after `start_ts`. It never moves. |
| 110 | `total_entries` | `u32` | 4 | Entries handed out, bonuses included. The next range starts here. |
| 114 | `open_entry_accounts` | `u32` | 4 | Positions and receipts not yet closed. The closes of the raffle require zero (prize escrow §6). |
| 118 | `draw_fee_lamports` | `u64` | 8 | What the creator put into the vault at create (spec R14): `Raffle::draw_fee` at that moment's rent |
| 126 | `draw_requested_at` | `i64` | 8 | Cluster time of the first `request_draw`; zero before. The break-glass cancel counts from it. |
| 134 | `vrf_requests` | `u32` | 4 | Randomness requests so far, re-requests included |
| 138 | `vrf_requested_slot` | `u64` | 8 | Slot that the latest request ran in. The retry timeout counts from it. |
| 146 | `vrf_seed` | `[u8; 32]` | 32 | Seed of the latest request, the only one the draw accepts: `Raffle::draw_seed` (section 6). Zero before the first. |
| 178 | `vrf_randomness` | `[u8; 64]` | 64 | The randomness the winner was drawn from; zero until Drawn |
| 242 | `winner_index` | `u32` | 4 | The winning entry: the first 8 bytes of `vrf_randomness` as a little-endian `u64`, modulo `total_entries`. Set when Drawn. |
| 246 | `winner` | `Pubkey` | 32 | The wallet of the position that holds `winner_index`. Zero until Drawn, and for good without a draw. |
| 278 | `drawn_at` | `i64` | 8 | Cluster time the raffle became Drawn; zero before. The claim window and the backstop count from it. |
| 286 | `membership_rules` | `[MembershipRule; 3]` | 225 | `Config`'s at create (spec D14). Claims are checked against these. |
| 511 | `entry_cap` | `u8` | 1 | The cap its creator set, at most `Config`'s at create (spec D6) |
| 512 | `full_gang_bonus` | `u8` | 1 | `Config`'s at create |
| 513 | `min_duration` | `u32` | 4 | `Config`'s at create: the bound the raffle was checked against |
| 517 | `max_duration` | `u32` | 4 | `Config`'s at create |
| 521 | `_reserved` | `[u8; 32]` | 32 | |
| 553 | `rules_hash` | `[u8; 32]` | 32 | sha256 of the rules document's exact bytes (spec D20). Never zero. |
| 585 | `rules_uri` | `String` | 4 + length, up to 100 | Where the rules document is published: 1 to 96 bytes. `ar://<id>` today. |
| 589 + `rules_uri` length | `title` | `String` | 4 + length, up to 68 | The title, as the rules document states it: 1 to 64 bytes |
| | **total** | | **753** | With both strings at their longest. The account is always allocated at this size. |

### EntryPosition

One wallet's entries in one raffle (spec R4). The wallet's first claim creates it.

| Offset | Field | Type | Bytes | Notes |
| ---: | --- | --- | ---: | --- |
| 0 | discriminator | `[u8; 8]` | 8 | `91b102f4ffdb9c77` |
| 8 | `bump` | `u8` | 1 | |
| 9 | `raffle` | `Pubkey` | 32 | A seed |
| 41 | `wallet` | `Pubkey` | 32 | A seed. Holds the entries, wins if one is drawn, and paid the rent: the only address the close refunds. |
| 73 | `entries_claimed` | `u8` | 1 | Per-NFT entries, which the cap limits. The bonus doesn't count, nor does an NFT that completes the set past the cap. |
| 74 | `collections_seen` | `u8` | 1 | Bit `i`: an NFT of membership rule `i` was entered. `0b111` is the Full Gang set. |
| 75 | `bonus_awarded` | `bool` | 1 | The Full Gang bonus was added, by the claim that completed the set. It is added once. |
| 76 | `range_count` | `u8` | 1 | How many of `ranges` are in use |
| 77 | `ranges` | `[EntryRange; 11]` | 55 | The entry indexes the wallet holds, in claim order |
| | **total** | | **132** | |

- **What a claim writes.** A wallet's first claim in a raffle creates the position, with its bump, the raffle and the wallet. Every claim then goes through `EntryPosition::enter`: each NFT sets the bit of its rule in `collections_seen`, and is one of `entries_claimed` while the wallet has allowance under `Raffle.entry_cap`. The claim's entries are one range from the raffle's `total_entries`. A claim with more NFTs than the wallet has left under the cap changes nothing, but for the one that completes the Full Gang set ([instructions](instructions.md), section 3).
- **The Full Gang bonus.** The claim after which `collections_seen` is `0b111` sets `bonus_awarded`, and its range counts `Raffle.full_gang_bonus` entries on top of its own. So a position has the flag exactly when it has the set, and a wallet holds `entry_cap + full_gang_bonus` entries at the most. That claim's NFTs past the cap are entered for the set: a receipt each, and no entry.
- **Why several ranges.** A wallet that claims in several transactions gets a range per claim, because other wallets claim in between. The draw takes the position whose ranges hold `winner_index` (`EntryPosition::holds_entry`).
- **No two positions hold one index.** A range starts at `total_entries`, which then grows by the range's count. So the ranges of all positions cover the indexes below `total_entries` once each.
- **Why 11.** Only a claim that adds entries adds a range. Under a cap of 10 that is at most ten claims of one entry each, plus one claim that adds only the bonus. `MAX_ENTRY_CAP` keeps the cap at 10 or below, so a position can't run out of ranges.

### EntryRange

A run of consecutive entry indexes that one claim added. A record inside `EntryPosition`.

| Offset | Field | Type | Bytes | Notes |
| ---: | --- | --- | ---: | --- |
| 0 | `start` | `u32` | 4 | The first index: `Raffle.total_entries` when the claim ran |
| 4 | `count` | `u8` | 1 | How many entries: at most the cap plus the bonus |
| | **total** | | **5** | |

### EntryReceipt

Marks an NFT as entered in a raffle. The account existing is the mark, so an NFT enters a raffle once, whoever holds it.

| Offset | Field | Type | Bytes | Notes |
| ---: | --- | --- | ---: | --- |
| 0 | discriminator | `[u8; 8]` | 8 | `02cdbff20c47871d` |
| 8 | `bump` | `u8` | 1 | |
| 9 | `raffle` | `Pubkey` | 32 | A seed |
| 41 | `wallet` | `Pubkey` | 32 | Entered the NFT and paid the rent: the only address the close refunds |
| 73 | `nft` | `Pubkey` | 32 | A seed: the Token Metadata mint, or the Core asset |
| | **total** | | **105** | |

- **A receipt is written once,** by the claim that enters its NFT, and never again. An NFT whose receipt exists is refused, whoever holds it by then ([instructions](instructions.md), section 3).
- **A receipt says that an NFT is entered, and not that it is an entry.** An NFT that completed its wallet's Full Gang set past the cap has a receipt like any other, and no entry of its own. A wallet has as many receipts in a raffle as the cap, and two more at the most.
- **A receipt starts like a position:** `bump`, `raffle`, `wallet`. Next to the discriminator, a `memcmp` on offset 9 finds a raffle's entry accounts and one on offset 41 a wallet's, and `close_entry_accounts` reads the same two fields whichever kind it is given.
- **Why the raffle and the NFT are stored.** They are the seeds too, and keeping them costs 325,120 lamports of fronted rent per pig.
  - `raffle` stays so that anyone can find a raffle's receipts and close them: the refunds must not depend on the indexer (spec §9).
  - `nft` stays because an address can't be turned back into its seeds. Without it a receipt wouldn't say which NFT it marks, to a wallet, an explorer or the indexer's snapshot diff.

## 5. Enums

Each is one byte in its account. A value is never renumbered or reused; new ones are added.

### RuleKind

`MembershipRule.kind` (holder-proof §5).

| Byte | Name | A Piggy is |
| ---: | --- | --- |
| 0 | `TmCreator` | A Token Metadata NFT with the rule's creator verified, and the rule's update authority and symbol, that is no print of another NFT |
| 1 | `CoreCollection` | A Metaplex Core asset whose update authority is the rule's collection |

A Piggy counts for the wallet that holds it and controls it alone. A token that is frozen, or that a delegate can move, isn't admitted, and neither is a Core asset that its own plugins freeze or hand to a delegate. A claim reads nothing of a Core asset's collection: a permanent freeze or transfer delegate that a collection holds over every asset of it isn't checked on-chain, and the authority vouches for it when it names the collection in a rule ([instructions](instructions.md), section 3).

2 is kept for a rule on a certified Token Metadata collection (holder-proof §6, option B).

### PrizeKind

`PrizeEntry.kind` (registries §3).

| Byte | Name | Admits |
| ---: | --- | --- |
| 0 | `Collection` | Any NFT of a Metaplex Certified Collection, named by its collection mint |
| 1 | `Mint` | One classic SPL Token mint: a single NFT or a fungible token |
| 2 | `CoreCollection` | Any asset of a Metaplex Core collection (spec D22) |

3 is kept for a single Core asset.

### RaffleState

`Raffle.state` (spec §7).

| Byte | Name | Meaning |
| ---: | --- | --- |
| 0 | `Active` | Created, with the prize in escrow. Entries can be claimed until `end_ts`. |
| 1 | `Drawing` | Randomness is requested. The entries are final. |
| 2 | `Drawn` | The winner is recorded and can claim the prize. |
| 3 | `Settled` | The prize left escrow, to the winner or back to the creator. Terminal. |
| 4 | `Cancelled` | The admin cancelled the raffle. Its entries are void. Terminal. |

### EscrowKind

`Raffle.escrow_kind` (prize escrow §4).

| Byte | Name | The Raffle PDA holds the prize |
| ---: | --- | --- |
| 0 | `Token` | In its associated token account for `prize_mint` |
| 1 | `Core` | As the owner of the Core asset `prize_mint` names |

### CancelReason

`Raffle.cancel_reason` (spec E-A1). A code, so the app can word it in any language and nothing free-form goes on-chain.

| Byte | Name | Meaning |
| ---: | --- | --- |
| 0 | `NotCancelled` | The raffle isn't cancelled |
| 1 | `PrizeDefect` | The prize isn't what the rules promise, or can't be given away |
| 2 | `RulesDefect` | The published rules misstate the raffle (spec E-I7) |
| 3 | `EntriesCompromised` | The entries can't be trusted, for example because a membership rule's key leaked (holder-proof §4) |
| 4 | `DrawStuck` | The randomness never arrived: the break-glass cancel (spec E-D5) |
| 255 | `Other` | None of the above |

## 6. Constants

The seven seed prefixes of section 2 are constants too, `CONFIG_SEED` to `RECEIPT_SEED`, and so is `VRF_SEED_PREFIX`, `b"raffle-draw"`: what a draw's VRF seed starts with, and no seed of an address. All of them are in the IDL's `constants`, except the two marked.

| Constant | Value | Meaning |
| --- | ---: | --- |
| `CLAIM_WINDOW_SECS` | 2,592,000 | 30 days: the winner's claim window, from `drawn_at` (spec D5) |
| `CLOSE_GRACE_SECS` | 2,592,000 | 30 days: from claim expiry to the backstop (spec E-S8) |
| `BREAK_GLASS_DELAY_SECS` | 604,800 | 7 days: from `draw_requested_at` to the break-glass cancel (spec D15) |
| `VRF_RETRY_TIMEOUT_SLOTS` | 750 | Slots from `vrf_requested_slot` to the next request of a raffle whose latest one none of the provider's authorities has answered (spec E-D4): five minutes at 400 ms a slot |
| `MEMBERSHIP_RULE_COUNT` | 3 | Rules in `Config` and on each raffle. Not in the IDL. |
| `FULL_GANG` | 7 | `0b111`: `collections_seen` with every rule entered |
| `MAX_ENTRY_CAP` | 10 | The highest cap `Config` may hold |
| `MAX_ENTRY_RANGES` | 11 | Ranges in a position: `MAX_ENTRY_CAP + 1`. Not in the IDL. |
| `MAX_RULES_URI_LEN` | 96 | Bytes |
| `MAX_TITLE_LEN` | 64 | Bytes |
| `MAX_DESCRIPTION_LEN` | 100 | Bytes of the description a create takes. No account keeps it. |
| `DRAW_FEE_REQUESTS` | 3 | Randomness requests the draw fee pays for, all pending at once, at the rent of the create |
| `VRF_REQUEST_FEE_LAMPORTS` | 500,000 | What the draw fee holds for the provider's fee, per request: ORAO's on mainnet (PIG-114 §2.3) |
| `VRF_REQUEST_SPACE` | 749 | Bytes of the provider's request account while it is pending: the rent the vault pays per request |
| `VRF_SEED_SLOT_WINDOW` | 152 | How recent the slot is whose hash a request's seed mixes in: one of this many newest entries of the SlotHashes sysvar. As long as the blockhash of the read that named the slot is good for. |

The four timers are constants, not `Config` values, so none can change under a raffle that is already running (spec §15, "claim expiry"). The retry timeout counts slots and the others seconds: ORAO answers in blocks, and a slot is a block's.

The last three make the draw fee, with the Rent sysvar: `DRAW_FEE_REQUESTS × (VRF_REQUEST_FEE_LAMPORTS + rent of VRF_REQUEST_SPACE bytes) + rent of an account without data`. That is `Raffle::draw_fee`, which a create moves into the vault (section 3). They are constants for the reason the timers are: what a creator pays doesn't change with a setting. The fee is counted once, at the rent of the create. The provider's own fee is its to set, and a later request pays the rent of its own moment, so the draw fee is a budget, and not a quote ([instructions](instructions.md), section 3).

A draw's VRF seed is `sha256(b"raffle-draw", raffle, vrf_requests, slot hash)`: the prefix, the raffle's address, the request's number as a little-endian `u32`, counted from 1, and the hash of the slot that the request names. That is `Raffle::draw_seed`, which `request_draw` writes to `vrf_seed`. The slot is one of the `VRF_SEED_SLOT_WINDOW` newest that the SlotHashes sysvar has a hash for, so a seed exists for about a minute at the most before its request lands. The hash is no randomness, and nothing is drawn from it ([instructions](instructions.md), section 3).

`PROGRAM_DATA` is a constant too: the address of the program's ProgramData account, which `init_config` reads the upgrade authority from. It isn't among the IDL's constants: the IDL gives it as that account's address ([instructions](instructions.md), section 3).

## 7. State machine

```mermaid
stateDiagram-v2
    [*] --> Active: create_raffle, or create_core_raffle
    Active --> Active: claim_entries, before end_ts
    Active --> Drawing: request_draw, ended with entries
    Active --> Settled: reclaim_prize or reclaim_core_prize, ended without entries
    Active --> Cancelled: cancel_raffle, before the draw is requested
    Drawing --> Drawing: request_draw again, after the retry timeout
    Drawing --> Drawn: fulfill_draw, the winner is recorded
    Drawing --> Cancelled: cancel_raffle, 7 d in Drawing
    Drawn --> Settled: claim_prize or claim_core_prize, within 30 d
    Drawn --> Settled: reclaim_prize or reclaim_core_prize, after 30 d
    Drawn --> Drawn: close_entry_accounts, 30 d after claim expiry
    Cancelled --> Cancelled: reclaim_prize or reclaim_core_prize
    Settled --> [*]: close_entry_accounts, then close_raffle or close_core_raffle
    Cancelled --> [*]: close_entry_accounts, then close_raffle or close_core_raffle
    note right of Active
        Ended is not a state. A raffle has ended when
        it is Active and the clock has passed end_ts.
    end note
```

### Changes of state

`RaffleState::can_become` has these six edges and no others. Instructions change the state only through `Raffle::transition`, which refuses anything else, so a raffle's state only ever moves forward.

| Edge | Instruction | Caller | Guard, on the Raffle and the clock | Also writes |
| --- | --- | --- | --- | --- |
| Active → Drawing | `request_draw` | Anyone | `now ≥ end_ts` · `total_entries ≥ 1` · not paused. The request names a recent slot, and the provider has no request for its seed. | `draw_requested_at` · `vrf_requests` · `vrf_requested_slot` · `vrf_seed` |
| Active → Settled | `reclaim_prize`, or `reclaim_core_prize` for a Core prize | Anyone | `now ≥ end_ts` · `total_entries = 0` · the prize in escrow | `prize_out` |
| Active → Cancelled | `cancel_raffle` | The authority | Before the draw is requested | `cancel_reason` |
| Drawing → Drawn | `fulfill_draw` | Anyone, also while paused | The latest request is fulfilled · the position passed is the raffle's and holds `winner_index` | `vrf_randomness` · `winner_index` · `winner` · `drawn_at` |
| Drawing → Cancelled | `cancel_raffle` | The authority | `now ≥ draw_requested_at + 7 d` · no quorum has answered the latest request | `cancel_reason` |
| Drawn → Settled | `claim_prize` by the winner, or `reclaim_prize` by anyone, and their Core instructions for a Core prize | See left | Claim: the signer is `winner`, and `now` is before claim expiry. Reclaim: from claim expiry on. | `prize_out` |

- **The first edge has landed (PIG-83).** `Raffle::request_draw` checks its guard and writes its four fields.
- **So has `request_draw` again (PIG-152),** which leaves the state alone (below). `Raffle::request_draw` writes it too: it is the one place a request is written.
- **Drawing → Drawn has landed too (PIG-146).** `Raffle::draw_winner` checks its guard and writes its four fields. One instruction, `fulfill_draw`, reads ORAO's answer and takes the winner's position, so `winner`, `drawn_at` and Drawn land together (spec §8).
- **Both cancel edges have landed (PIG-152).** `Raffle::cancel` checks the guard of each and writes `cancel_reason`: any reason but `NotCancelled` and `DrawStuck` from Active, and `DrawStuck` from Drawing, while no quorum has answered the latest request.
- **The two edges to Settled have landed (PIG-82).** `Raffle::claim_prize` checks the claim's guard, and `Raffle::reclaim_prize` the reclaim's, for both edges. Each writes `prize_out`, and a raffle that is Settled always has it set. Each instruction moves the prize of its own `escrow_kind`, and checks it first.
- **A raffle that settles without a draw keeps `winner` at zero,** and one whose prize went back after the claim window keeps its winner: only the events tell that reclaim from a claim.

### Instructions that leave the state alone

| Instruction | Allowed when | Writes |
| --- | --- | --- |
| `claim_entries` | Active · `now < end_ts` · not paused · the signer isn't `creator` | `total_entries` · `open_entry_accounts`, and it creates the wallet's position and a receipt for each NFT |
| `request_draw`, again | Drawing · the retry timeout has passed since `vrf_requested_slot` · none of the provider's authorities has answered the latest request · not paused | `vrf_requests` · `vrf_requested_slot` · `vrf_seed` |
| `reclaim_prize`, `reclaim_core_prize` | Cancelled · `prize_out` unset | `prize_out` |
| `close_entry_accounts` | Settled or Cancelled, or Drawn from the backstop on | `open_entry_accounts`, and it closes the positions and the receipts it names |
| `close_raffle`, `close_core_raffle` | Settled or Cancelled · `prize_out` set · `open_entry_accounts = 0` | Closes the Raffle and empties its vault, and `close_raffle` burns what the token escrow holds and closes it |

### Times the clock derives

| Name | Is | In code |
| --- | --- | --- |
| Ended | Active and `now ≥ end_ts` | `Raffle::has_ended`; before it, `Raffle::is_live` |
| Claim expiry | `drawn_at + CLAIM_WINDOW_SECS`, while Drawn | `Raffle::claim_expires_at` |
| Backstop | Claim expiry `+ CLOSE_GRACE_SECS`, while Drawn | `Raffle::backstop_at` |
| Retry | `vrf_requested_slot + VRF_RETRY_TIMEOUT_SLOTS`, a slot, while Drawing | `Raffle::retry_slot` |
| Break-glass | `draw_requested_at + BREAK_GLASS_DELAY_SECS`, while Drawing | `Raffle::break_glass_at` |

- **Claim expiry and the backstop exist only while a raffle is Drawn,** and the retry slot and the break-glass time only while it is Drawing. Each helper returns `None` in every other state. With `drawn_at` still zero, a deadline computed anyway would lie in 1970, and a guard written as `now ≥ deadline` would open on raffles that were never drawn.
- **Entry accounts can close in both terminal states, and at the backstop** (spec R2). Settled and Cancelled allow it at once. A raffle stuck in Drawn, because its prize can't move, allows it from the backstop on and stays Drawn. `Raffle::require_closable` is that gate (PIG-147).
- **A raffle closes in both terminal states, once its prize is out and every entry account is closed** (spec E-S9). No clock opens it: a raffle stuck in Drawn never closes, and its creator carries that rent. `Raffle::close_raffle` is that gate (PIG-153).
- **No clock moves a raffle out of Drawing.** It leaves by the draw, or by the authority's break-glass cancel (spec E-D5). An ended raffle whose draw can't be requested, under a pause for example, waits for the authority in the same way. Until then the entrants' rent waits too (section 9).
- **The break-glass delay counts from the first request,** not the latest. A re-request is permissionless, so a clock that restarted with each one could be held back for ever.
- **Pause never moves a time.** It blocks the two creates, `claim_entries` and `request_draw`, a later request included, and `end_ts`, the retry timeout and the break-glass delay keep running (spec E-D10).

## 8. Where this differs from the design documents

Choices the designs left to this issue, and places where a later finding replaced an earlier text.

| Topic | The designs say | The model has | Why |
| --- | --- | --- | --- |
| Entry seeds | `[raffle, nft_mint]` and `[raffle, wallet]` (spec §5, §7, §15) | `[b"receipt", raffle, nft]` and `[b"position", raffle, wallet]` | One address space would let a wallet collide with an NFT's receipt (PIG-133 §6) |
| Raffle seeds | "Such as `[b"raffle", creator, nonce]`" (rules §5) | Exactly that, with a `u64` nonce | The address is known before create |
| GM period tag | An optional field (the issue) | The nonce | Rules §6: as a seed it also stops a second create for the period while the first raffle exists |
| Escrow address | "Escrow ATA" as a Raffle field (the issue) | Not stored | It derives from the Raffle's address and `prize_mint`, so a field would cost 32 bytes and say nothing new |
| Title and description | In `create_raffle`'s instruction data, "or the Raffle PDA" (architecture §9, flag 1) | `title` on the Raffle, 1 to 64 bytes. The description isn't stored. | The rules page checks the document's title against the chain while the raffle is live (rules §4). The description is only shown, so it rides in instruction data and `RaffleCreated`, at most 100 bytes, and the rules document carries it under `rules_hash`. |
| Prize amount | Cross-checked against `RaffleCreated` (rules §4) | `prize_amount` on the Raffle too | A live raffle can be checked from its account. The escrow's balance can't stand in: anyone can add to it. |
| Start time | "Recorded on-chain" (rules template §2) | `start_ts` on the Raffle | The duration bounds are checked against it |
| Duration bounds | Unspecified; the claim spike used `i64` | `u32` seconds | They can't be negative, and a `u32` is a plain number in a TypeScript client |
| Draw fee | "Deposited into the raffle" (spec §8) | In a vault PDA; the Raffle records the amount. The program sets it, from the Rent sysvar and three constants. | The request is paid through the system program, where only an account without data can pay (PIG-114 §3). No raffle can fund less than the program asks ([instructions](instructions.md), section 8). |
| VRF state | Switchboard On-Demand (spec D3) | A seed, a request count, the latest request's slot and 64 bytes of randomness | Switchboard shut down; ORAO is the provider (PIG-114). The fields are what its request and result are. |
| The VRF seed | `sha256` of a tag, the draw and the attempt, with the newest slot's hash mixed in (PIG-114 §3) | `sha256(b"raffle-draw", raffle, vrf_requests, slot hash)`, with a recent slot that the caller names | No client knows the newest slot's hash when it builds its transaction ([instructions](instructions.md), section 8) |
| Break-glass clock | "7 d stuck in Drawing" (spec E-D5) | `draw_requested_at`, written by the first request only | Section 7 |
| Break-glass and an answer that is out | Unspecified: "≥ 7 d stuck in Drawing" (spec E-D5) | Also the latest request unanswered by a quorum | Anyone can record the winner of an answer that is out, so a raffle with one isn't stuck, and the authority doesn't drop a winner it has seen ([instructions](instructions.md), section 8) |
| Retry timeout | "The retry timeout" (spec E-D3, E-D4), "a few minutes" (PIG-114 §3) | `VRF_RETRY_TIMEOUT_SLOTS`: 750 slots from `vrf_requested_slot` | Section 6. The slowest answer that PIG-114 saw took 131 slots. |
| Winning index | Recomputable (spec §8) | `winner_index` on the Raffle too | The draw's result can be read without redoing the modulo |
| Cancel reason | "Reason recorded" (spec E-A1) | A `CancelReason` byte. `DrawStuck` is the break-glass cancel's and no other's. | Section 5. The reason says which cancel it was, and nothing free-form goes on the chain. |
| Rent payer | "Each account records its payer" (spec §9, R4) | `wallet`, which is also the claimer | In v1 the wallet that claims is the one that pays (spec D12 defers delegates). A second key would cost each entrant 32 more bytes of rent per account. |
| Entry cap | A `Config` value (spec D1) | A `Config` value, 10 at most | Positions are sized for 11 ranges (PIG-133 §6). A higher cap needs a program upgrade. |
| A raffle's cap | An optional override of the config's (spec D6) | `entry_cap`, which every create sets: 1 to `Config`'s | The rules document states the cap, so the create states it too, and fails when `Config` no longer allows it ([instructions](instructions.md), section 8) |
| Admin | "Admin authority" (the issue) | `authority` and `pending_authority` | The two-step transfer (registries §4) |
| Enums | "State enum" (the issue) | `u8` fields with enums beside them | Registries §3: the byte values stay explicit and stable |
| `bump` | First in the registry entries (registries §3) | First in every account | One convention |
| Reserved bytes | 32 in each registry entry (registries §3) | Also 64 in `Config` and 32 in the Raffle; none in the entry accounts | A Raffle may need a field while it is running. Entrants front the entry accounts' rent, so those stay minimal. |
| Rent figures | 6,960 lamports per byte | 5,080 | Section 3 |

## 9. What the later issues have to keep true

- **`init_config` and `update_config` (PIG-81).** Landed. Both check the settings they write, whole ([instructions](instructions.md), section 4):
  - `entry_cap` is 1 to `MAX_ENTRY_CAP`.
  - `entry_cap + full_gang_bonus` fits a `u8`: it is the most one `EntryRange.count` holds.
  - `0 < min_duration ≤ max_duration`.
  - The membership rules pass holder-proof §5's checks.
- **Registry instructions (PIG-140).** Landed ([instructions](instructions.md), section 3).
  - The entries are registries §3's layouts, byte for byte. An add writes every field: `added_at` from the clock, and `_reserved` at zero.
  - A remove closes the entry whole and pays everything it holds to the authority that signs, which need not be the one that paid.
  - An entry exists from its add to its remove and at no other time. For a create, the account being there is the whole permission.
- **`create_raffle` and `create_core_raffle` (PIG-85, PIG-141, PIG-142).** Landed: the first for a token prize, the second for a Core asset ([instructions](instructions.md), section 3).
  - Every field is written, through `Raffle::new`. The create itself gives the bumps, the creator, the nonce, `start_ts` from the clock, `prize_mint`, `prize_amount`, `escrow_kind` and the draw fee. The terms give `end_ts`, `entry_cap`, `rules_hash`, `rules_uri` and `title`, and `Config` the rules, the bonus and the bounds. What hasn't happened yet is zero.
  - `end_ts` is `min_duration` to `max_duration` after `start_ts`, by the bounds the raffle keeps. `entry_cap` is 1 to `Config`'s cap at that moment, so with `full_gang_bonus` it fits one `EntryRange.count`.
  - `rules_uri` is 1 to `MAX_RULES_URI_LEN` bytes, `rules_hash` isn't zero, and `title` is 1 to `MAX_TITLE_LEN` bytes.
  - The token escrow is created unless it exists. The rules document publishes the raffle's address before the raffle exists, so anyone can create the escrow first, and a plain create would then fail.
  - `prize_amount` is what the creator put up, and at least that is in the escrow from the create on.
  - The vault is funded with `draw_fee_lamports`, and holds at least that from the create on. Lamports already sent to its address are no obstacle, and come on top.
  - `create_core_raffle` writes the same raffle through the same `Raffle::new`, with the escrow kind `Core`, the asset's address as `prize_mint` and a `prize_amount` of 1. It creates no escrow account: mpl-core makes the Raffle PDA the asset's owner, and the Raffle is that from the create on.
  - A raffle's address has one raffle at a time, whichever create made it: the two share the seeds, and a creator's nonces.
- **`claim_entries` (PIG-84, PIG-143, PIG-144, PIG-145).**
  - Landed: when a raffle takes a claim, what a rule of each kind admits, what entering an NFT writes, and the Full Gang bonus ([instructions](instructions.md), section 3).
  - A `MembershipRule` is checked as the raffle holds it. `MembershipRule::admits_token` reads a `TmCreator` rule's three fields, and a `CoreCollection` rule admits no token. `MembershipRule::admits_asset` reads a `CoreCollection` rule's address, and a `TmCreator` rule admits no asset.
  - Each proof gives the claim the NFT that a receipt derives from: `admits_token` returns the mint, which the token account names, and a Core asset is the account the claim was passed.
  - Receipts are found with `find_program_address` and created with `create_account_allow_prefund` (PIG-133 §6). A receipt holds its bump, the raffle, the wallet that signed the claim and the NFT.
  - Each new position and each new receipt adds one to `open_entry_accounts`, and each entry one to `total_entries`, an NFT's or the bonus's: through `Raffle::count_claim`, with checked arithmetic (spec E-D9).
  - A claim that adds entries appends one range, starting at `total_entries`: through `EntryPosition::enter`, which holds `entries_claimed` to the raffle's `entry_cap` and adds the bonus.
  - The wallet that signs pays the rent of every account the claim creates. The model has no separate payer (section 8).
  - A claim tells a position it has just opened by its `raffle`, which is zero in an account that Anchor has only created (`EntryPosition::is_blank`). So a position's `raffle` is never cleared while the account is the program's.
  - The claim that completes the Full Gang set sets `bonus_awarded`, and its range counts the raffle's `full_gang_bonus` on top of its entries (PIG-145). No layout changed for it. Nothing clears the flag, or a bit of `collections_seen`, while the position exists.
  - A range's count isn't its claim's NFTs: it has the bonus in it, and none of the NFTs that completed the set past the cap. The draw needs neither: it reads ranges.
- **The draw (PIG-83, PIG-146, PIG-152).**
  - Landed: a raffle's first request ([instructions](instructions.md), section 3). `Raffle::request_draw` is the one place a request is written: it moves an Active raffle that has ended with an entry to Drawing, and writes `draw_requested_at`, `vrf_requests`, `vrf_requested_slot` and `vrf_seed`.
  - Landed: the winner (PIG-146). `Raffle::draw_winner` is the one place a winner is written: it moves a raffle that is Drawing to Drawn, and writes `vrf_randomness`, `winner_index`, `winner` and `drawn_at`. The randomness is the answer to the request of `vrf_seed`, the latest, and `winner_index` is `Raffle::winner_index` of it and `total_entries`.
  - A request is paid from the vault, which the program signs for with the vault's seeds and `vault_bump`. The draw fee is sized for `DRAW_FEE_REQUESTS` of them pending at once, at the rent of the create (section 6). A request that the vault can't pay fails whole ([instructions](instructions.md), section 9).
  - Only the first request writes `draw_requested_at`.
  - `vrf_requests` counts from 1, and a request's number is in its seed. `vrf_requested_slot` is the slot the request ran in, and not the one whose hash its seed mixes in: that one is the instruction's argument.
  - A pause blocks `request_draw` whole, the re-request included (spec §10).
  - The position passed as the winner's belongs to this raffle and holds `winner_index`: the ranges of a raffle's positions hold each index below `total_entries` once, so one position does.
  - `fulfill_draw` reads only the request of `vrf_seed`. A later request replaces the seed, and leaves an earlier request's answer unread for good.
  - Landed: the later request (PIG-152). `Raffle::request_draw` takes a raffle that is Drawing from its `retry_slot` on, `VRF_RETRY_TIMEOUT_SLOTS` after `vrf_requested_slot`, and only while none of the provider's authorities has answered the latest request: an answer that is out stands (PIG-114 §3), and a later request mustn't race one on its way (security finding F-3, PIG-449). It writes `vrf_requests`, `vrf_requested_slot` and `vrf_seed`, and leaves the state and `draw_requested_at` as they are. `Raffle::replaced_seed` is the seed whose answer the instruction reads first.
  - The VRF seed never repeats for a later raffle at the same address (PIG-114 §3). A reused nonce numbers its requests from 1 again, and the hash of a slot of its own time gives each a seed of its own. A seed that the provider has a request for is refused in any case.
- **`cancel_raffle` (PIG-152).** Landed ([instructions](instructions.md), section 3).
  - `Raffle::cancel` is the one place a raffle is cancelled. It moves the raffle to Cancelled through `Raffle::transition`, writes a `cancel_reason` other than `NotCancelled`, and nothing else: `CancelReason::cancels` says which reason fits which edge.
  - The break-glass edge counts from `draw_requested_at` (`Raffle::break_glass_at`), which only the first request writes.
  - The break-glass cancel also requires the latest request to be unanswered by a quorum: PIG-152 decided it, for the reason PIG-114 §3 gives a re-request. A result that is already public should stand, and `fulfill_draw` is open to anyone, the pause or not, so a raffle with an answer is Drawing only until somebody sends it. Answers short of a quorum don't stop the cancel, though they stop a re-request (PIG-449): a raffle whose quorum never completes has no other way out. `Raffle::stuck_seed` is the seed whose answer the instruction reads first.
  - A cancel leaves the prize in escrow, the vault as it is and the entry accounts open: `reclaim_prize` takes a Cancelled raffle's prize back to its creator once, and `close_entry_accounts` closes its entry accounts at once (PIG-147).
- **The claims and the reclaims of a prize (PIG-82).** Landed ([instructions](instructions.md), section 3).
  - Each sets `prize_out`, and nothing else does. A reclaim checks it before the state, so a prize leaves once: a cancelled raffle stays Cancelled, and only the flag stops its second reclaim (prize escrow §6).
  - A token's pays out the escrow's whole balance, not `prize_amount`: anyone can send tokens to the escrow, and lamports to a wrapped SOL escrow, which the payout has the Token program sync first. The escrow stays, empty, for `close_raffle`.
  - A Core prize is the asset `prize_mint` names, and no other asset that the Raffle owns: anyone can send it one. The program signs the asset out as the Raffle, with its seeds and `bump` ([instructions](instructions.md), section 9).
  - The claim window comes from `claim_expires_at`, which is `None` unless the raffle is Drawn: the claim before it, the reclaim from it on. A claim pays `winner` and nobody else, and a reclaim `creator`.
  - Each instruction moves the prize of its own `escrow_kind`, and refuses a raffle of the other with `EscrowKindMismatch`. A new kind of escrow, a programmable NFT's for one, gets instructions of its own, or a place in these.
- **`close_entry_accounts` (PIG-147).** Landed ([instructions](instructions.md), section 3).
  - It checks each account's type and `raffle`, refunds only its `wallet`, every lamport the account holds, and subtracts from `open_entry_accounts`: through `Raffle::close_entry_accounts`, the one place a close is counted. The count can't go below zero, and stops there rather than fail if it ever would: nothing about it may hold a refund back.
  - On a raffle that isn't terminal it opens only from `backstop_at`, which is `None` unless the raffle is Drawn: `Raffle::require_closable`, before any account is read. The close leaves the state alone, a Drawn raffle's included.
  - It closes each account completely, as Anchor's `close` does: lamports out, data cleared, owner back to the system program. The accounts arrive as remaining accounts, so this part is hand-written. An account that only lost its lamports could be funded again in the same transaction and outlive its raffle. At a reused raffle address, a position that survived would hold entries it never claimed there, and a receipt that survived would keep its NFT out.
  - A position and a receipt start alike, `bump`, `raffle`, `wallet`, and a close tells them apart by their discriminators (section 4). No layout changed for it.
- **`close_raffle` and `close_core_raffle` (PIG-153).** Landed: `close_raffle` for a token prize and `close_core_raffle` for a Core asset ([instructions](instructions.md), section 3).
  - Each requires a terminal state, `prize_out` and `open_entry_accounts = 0`, and pays only `creator`: through `Raffle::close_raffle`, the one place a close of a raffle is checked, which also holds each instruction to its `escrow_kind`. It writes nothing: the Raffle goes whole, as Anchor's `close` leaves an account, and its vault with it.
  - `close_raffle` empties the token escrow before closing it: it burns what the escrow holds. Tokens can arrive after the payout too, and a token account with a balance doesn't close: one base unit would hold the creator's rent for good. A wrapped SOL escrow burns nothing: its close pays its lamports to the creator.
  - A request that the provider fulfils after the close refunds its rent to the vault's address (PIG-114 §2.1), which nothing empties by then. PIG-153 added no instruction to return it ([instructions](instructions.md), section 8). `creator` and `nonce` still derive that address, so the lamports wait there for a raffle of the same creator and nonce, whose vault they are then part of, and whose close returns them.
  - No layout changed for it.
- **The IDL (PIG-117).**
  - Anchor lists an account in the IDL only once an instruction's accounts struct names it. Today the IDL has the constants, the errors, the events ([events](events.md)), twenty-one instructions ([instructions](instructions.md)), one record that an instruction takes, `RaffleTerms`, and five accounts: `Config`, `CreatorEntry`, `PrizeEntry`, `Raffle` and `EntryPosition`, which `claim_entries` names. `request_draw` names no account of the program's but `Config` and the `Raffle`: the VRF provider's it takes untyped. `fulfill_draw` names the `Raffle` and an `EntryPosition`, and takes ORAO's request account untyped too, as `request_draw` takes the previous request's and `cancel_raffle` the latest's. `close_entry_accounts` names the `Raffle` alone, and takes the entry accounts after its own. The two closes of a raffle name the `Raffle`, and `close_raffle` the prize's mint and its escrow, which are the Token program's.
  - `EntryReceipt` will never be listed: claims and closes pass receipts as remaining accounts. A decoder takes the receipt from this document or from the program's crate, and its address from either client ([releases](releases.md), section 2).
  - The IDL shows the enums as `u8`. Their values are in section 5.
  - The released clients are generated from the IDL, so each gains an account with the instruction that names it. The Rust client already derives every address of section 2 ([releases](releases.md)).
- **The indexer (PIG-118, PIG-119, PIG-78).**
  - The `memcmp` offsets and discriminators are in section 4.
  - A raffle's address can name a second raffle after the first is closed (section 2). History keyed by address alone would merge the two; the transaction that created each tells them apart.
  - A Settled raffle's account doesn't say who took the prize. `winner` stays set when the creator reclaims after the claim window, so only the events tell a claim from a reclaim.
- **The app and `raffles-gm` (PIG-73, PIG-124).** They pick a nonce the creator hasn't used before: a random one, or the GM period.
- **The design documents.** They belong to piggygang/raffles, so these are proposals:
  - The prefixed seeds in spec §5, §7 and §15.
  - Today's rent in holder-proof §5, registries §3 and rules §3.
  - Section 8's rows.
  - Prize escrow §4, §5 and §7, and registries §5, for a Core prize: an instruction of its own next to `create_raffle`, its three errors, and what §5's "can't be taken" rests on in mpl-core ([instructions](instructions.md), sections 3 and 8).
  - Spec §9 says no path leaves entrant rent locked. Two wait for the authority (section 7): a raffle in Drawing whose randomness never arrives, and an ended raffle whose draw can't be requested. Whether a permissionless cancel after a longer delay should cover them is the spec's call. The model already has what one would need: `end_ts`, `draw_requested_at`, both cancel edges, which the authority's cancel uses, and `DrawStuck`.

## 10. Tests

```sh
cargo test -p raffles
```

- **Layout.** For each account, a test in `programs/raffles/src/state` lists the fields in order, and the compiler checks each name and type. The test checks the list against the bytes the program writes: the discriminator, each field at its offset, and the total. The table in section 4 has to be exactly those rows, and the bytes have to read back as the same account.
- **Enums.** Every byte of section 5 converts both ways, every other byte is an error, and each table has to be exactly those values.
- **State machine.** All 25 pairs of states are checked against the six edges, and section 7's table of state changes has to be exactly those edges.
- **Addresses and constants.** The tables of sections 2 and 6 are rebuilt from the constants.
- **Sizes and rent.** Section 3's tables are recomputed from the account sizes at 5,080 lamports per byte. That rate is the one read from devnet and mainnet, and the only number here that the tests take on trust. The `claim` tests set that rate, and hold what an entrant fronts to its table, row by row.
- **Entries.** The tests in `state/entry_position.rs` enter claims into a position, from every allowance under every cap, and hold its ranges to the indexes it then holds. They hold the bonus to the one claim that completes the set, at the cap and under it, on every position that claims can reach. The ones in `state/raffle.rs` take a raffle's two counts to the last value each can hold.
- **The draw's request.** The tests in `state/raffle.rs` take a raffle through `Raffle::request_draw`: the four fields it writes, each part of its guard, and a refused request, which leaves the raffle as it was. They hold the seed to section 6's recipe, with fixed values.
- **The draw's answer.** The tests in `state/raffle.rs` take a raffle through `Raffle::draw_winner`: the four fields it writes, each part of its guard, and a refused answer, which leaves the raffle as it was. They hold `winner_index` to fixed values, and its bias to the figures that [instructions](instructions.md), section 3, gives.
- **Asking again.** The tests in `state/raffle.rs` take a raffle that is Drawing through a later request: the retry timeout to the slot, counted from the latest request, the three fields it writes, a request answered by a quorum or by fewer of the provider's authorities, and the order of its checks. They hold the retry slot and the break-glass time to a raffle that is Drawing.
- **The cancels.** The tests in `state/raffle.rs` take a raffle through `Raffle::cancel`: each reason against each state, a cancel before the request at any time, the break-glass delay to the second, counted from the first request after a later one, an answered request, a raffle past its draw, and the order of the checks.
- **The closes.** The tests in `state/raffle.rs` take a raffle through `Raffle::require_closable` and `Raffle::close_entry_accounts`: each terminal state, by each way there, at any time; a Drawn raffle to the second of its backstop, counted from `drawn_at`; every state that keeps its entry accounts; and the count, down to zero and no further. A refused close leaves the raffle as it was.
- **The close of a raffle.** The tests in `state/raffle.rs` take a raffle through `Raffle::close_raffle`: each terminal state, by each way there, once its prize is out and its entry accounts are closed; every state that isn't over, a Drawn raffle past its backstop among them; a prize in escrow; entry accounts open; each escrow kind against the other's instruction; and the order of the checks.
- **The prize's way out.** The tests in `state/raffle.rs` take a raffle through `Raffle::claim_prize` and `Raffle::reclaim_prize`: the two fields each writes, each part of each guard, the second of claim expiry, where one ends and the other begins, a prize that leaves once, each escrow kind against the other's instructions, and the order of the checks of each. A refused claim or reclaim leaves the raffle as it was.

Each table is compared whole, up to its last column: a row the code doesn't back fails as surely as a missing one. The last column and the text around the tables are prose, which no test reads.

LiteSVM 0.16's Rent sysvar still has the old rate, 6,960 lamports per byte. A test that checks lamports inside the VM therefore sees larger figures than section 3, unless it sets the sysvar first.

A change to an account fails these tests until this document says the same.
