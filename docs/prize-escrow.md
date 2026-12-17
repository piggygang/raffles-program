# PiggyGang Raffles — Prize escrow: reclaim and Core prizes

Who can take a prize back out of escrow, and how a Metaplex Core asset gets in and out. The first question decides whether a raffle can stall on an absent creator. The second adds a new escrow path, because a Core asset has no token account.

- **Status:** decided — spec D21 and D22
- **Date:** 2026-11-04
- **Changes:** [spec](spec.md), [registries design](registries.md) and [rules design](rules.md), listed in §8
- **As built:** where the program does something its own way, the "Where this differs from the design documents" sections of the [instructions](instructions.md), the [account model](account-model.md) and the [events](events.md) say so.

## Contents

- [§1 — The answers](#1--the-answers)
- [§2 — Who may call reclaim_prize](#2--who-may-call-reclaim_prize)
- [§3 — What mainnet and mpl-core show](#3--what-mainnet-and-mpl-core-show)
- [§4 — The Core escrow path](#4--the-core-escrow-path)
- [§5 — What can happen to an escrowed Core asset](#5--what-can-happen-to-an-escrowed-core-asset)
- [§6 — close_raffle waits for the prize](#6--close_raffle-waits-for-the-prize)
- [§7 — Hand-offs](#7--hand-offs)
- [§8 — Spec changes](#8--spec-changes)

## §1 — The answers

- **`reclaim_prize` is permissionless, and the prize can only go to `raffle.creator` (D21).** The crank can then settle every raffle, so none waits on its creator (§2).
- **Metaplex Core assets can be prizes (D22).** Mainnet shows Piggy Gang pigs can be escrowed today (§3). The asset is transferred to the Raffle PDA, and the allowlist gains one new kind, `CoreCollection` (§4).
- **`create_raffle` rejects Core assets that could leave escrow.** A permanent transfer, burn or freeze delegate, or any external plugin, fails at create. The Core escrow's plan is confirmed, with this check replacing its "plugins that block the transfer" scope: a blocked transfer already fails on its own, and the real risk is a plugin that still works after escrow (§5).
- **`close_raffle` waits for the prize.** A new `prize_out` flag on the Raffle enforces it. Without the flag, closing a Raffle that still owns a Core asset would lose the asset for good. It also waits for every entry account, so none outlives the Raffle it checks against (§6).

## §2 — Who may call reclaim_prize

| | Creator-only (spec until now) | Permissionless (D21) |
| --- | --- | --- |
| Caller | `raffle.creator` | Anyone; the crank in practice |
| Destination | The creator | Unchanged, and fixed by the program: the ATA of `raffle.creator`, or `raffle.creator` as owner of a Core asset |
| Guards | Zero entries after `end_ts` · claim window expired · Cancelled | Unchanged |
| Pause | Always open | Unchanged |
| Crank sweep | GM raffles only, through the GM bot | Every raffle (the crank's hourly sweep) |

**Why permissionless.**

- **Every raffle settles without its creator.** Reaching Settled no longer depends on a partner remembering to come back.
- **DAO Drops need no proposal.** With the vault as creator, creator-only would mean a Squads vote for every prize that comes back.
- **Entrant rent comes back sooner.** If a winner never claims and the creator is idle, the next hourly pass settles the raffle at claim expiry, not 30 days later at the backstop.
- **There is nothing to gain by calling.** The guards are the same and the destination is fixed, so a stranger can only do the creator a favour, at their own gas cost.

**What it costs.**

- **The caller funds a missing ATA.** Reclaiming an SPL prize uses `init_if_needed`, because wallets often close an emptied token account. That is about 0.002 SOL from the crank's ops budget, only when the ATA is gone. The creator can recover it by closing the ATA. A Core prize has no ATA.
- **A creator can't leave a prize in escrow.** Nothing in the product needs that.
- **A compromised creator key gets the prize automatically.** The crank now does what the attacker could already do unaided. The destination was always that key, so registries §7e stands.

**The backstop stays.** With permissionless reclaim, R2's claim-expiry + 30 d grace looks redundant, but a reclaim can still fail when the prize can't move (E-S10). Entrant rent must not depend on that transfer, so §6 sets out what happens to a raffle stuck in Drawn.

**Sweep order.** Per raffle: `reclaim_prize`, then batched `close_entry_accounts`, then `close_raffle`. A reclaim that fails is retried on the next pass and alerts after repeated failures. It never blocks other raffles, and never blocks that raffle's entry-account closes once they are allowed.

## §3 — What mainnet and mpl-core show

**Piggy Gang on mainnet**, read from public RPC on 2026-11-04:

| Check | Result |
| --- | --- |
| Collection `J3nH…` plugins | `Royalties` only: 5%, one creator, rule set `None`. No external plugins. |
| Plugins on the 745 assets | None. No asset has a plugin of its own, and none is frozen. |
| Collection update authority | `7Nsng…`, the same key as in the [holder-proof design](holder-proof.md) |
| Holders | 103 owners. Neither `7Nsng…` nor the royalty wallet `5VPGC…` holds a pig. |

So a pig can be transferred to a PDA, and no plugin can take it back out. What isn't shown is that the DAO holds any pigs: "obvious first prizes" needs the DAO to fund them from a wallet it names.

**mpl-core source** (`main` on 2026-11-04, crate 0.12.1):

- **`TransferV1` takes no fee and pays no royalties.** `new_owner` can be any address, including a PDA.
- **Owner-managed plugins reset on transfer.** A `TransferDelegate`, `BurnDelegate` or `FreezeDelegate` the creator granted earlier has no power once the asset moves. Only the new owner could grant it again, and a Raffle PDA never does.
- **Permanent delegates can't be added later.** `validate_add_plugin` rejects them on assets and on collections after creation. An asset also can't be moved into a collection that has them (`PermanentDelegatesPreventMove`). So a check at create holds for the whole raffle.
- **Only five plugin types take part in a transfer:** `Royalties`, `FreezeDelegate`, `TransferDelegate`, `PermanentFreezeDelegate` and `PermanentTransferDelegate`. External plugin adapters can also reject one.
- **mpl-core checks the collection account itself.** A wrong one fails with `InvalidCollection`, so the Raffle doesn't need to store it.

## §4 — The Core escrow path

The Raffle PDA holds the prize either way: as the authority of an escrow ATA, or as the owner of a Core asset.

| Step | Token path (D11) | Core path (D22) |
| --- | --- | --- |
| Allowlist | Kinds 0 and 1 | Kind 2, `CoreCollection`: the account belongs to mpl-core with key `CollectionV1`. It admits any asset whose `update_authority` is `Collection(address)`. |
| `create_raffle` | Transfer to the escrow ATA | `TransferV1` CPI, creator signs, `new_owner` = Raffle PDA |
| `claim_prize` | To the winner's ATA | `TransferV1` CPI, Raffle PDA signs, `new_owner` = winner |
| `reclaim_prize` | To the creator's ATA | `TransferV1` CPI, Raffle PDA signs, `new_owner` = `raffle.creator` |
| `close_raffle` | Closes the escrow ATA | Nothing to close |

**Raffle fields** (the account model): `escrow_kind` (`u8`: token account or Core), `prize_out` (`bool`, §6), `open_entry_accounts` (`u32`, §6). `prize_mint` holds the asset address for a Core prize. The collection isn't stored: each instruction takes it as an account, and mpl-core validates it.

**The check at create (E-C10).** On the Core path, `create_raffle` also verifies:

1. The asset belongs to mpl-core with key `AssetV1`, which excludes compressed assets.
2. Its `update_authority` is `Collection(entry.address)`.
3. Neither the asset nor the collection has a `PermanentTransferDelegate`, `PermanentBurnDelegate` or `PermanentFreezeDelegate`.
4. Neither has an external plugin adapter.

Check 3 is the same reasoning as RD10, which keeps Token-2022 out: a prize someone else can reach isn't escrowed.

**Single-asset entries wait.** Kind 3 (`CoreAsset`) stays unassigned. Piggy Gang needs only the collection kind, and a standalone asset is a separate path to test and audit. Adding it later needs a program upgrade but no account migration.

## §5 — What can happen to an escrowed Core asset

| Case | Effect | Handled by |
| --- | --- | --- |
| Permanent transfer or burn delegate | Its authority takes or destroys the prize | Rejected at create, and can't appear later (§3) |
| Permanent freeze delegate | Its authority locks the prize | Rejected at create, and can't appear later |
| External plugin present at create | Can reject the transfer out | Rejected at create |
| Frozen asset, or a rule set that refuses the Raffle program | The transfer in fails | `create_raffle` fails atomically (E-C4) |
| Delegate the creator granted before escrow | None | Reset by the transfer (§3) |
| Update authority adds an Oracle plugin or a blocking rule set **after** escrow | The prize is stuck, but can't be taken | Vetting at allowlisting (registries §7c), then E-S10 |

The last row is the one risk the program can't close. A collection's update authority can block a transfer at any time, as an SPL issuer with a freeze authority can. It can't move the asset. For Piggy Gang that authority is the team's own key. For a partner's Core collection, the admin accepts it when allowlisting.

A rule set that lets the transfer in also lets it out to an ordinary wallet, because mpl-core tests both the signer's and the new owner's owning programs. The two directions only swap those programs.

## §6 — close_raffle waits for the prize

The token path has a natural stop: an account with a balance can't be closed. The Core path has none. Only the Raffle PDA can sign the asset out, so closing the Raffle while it owns a pig loses the pig for good. No instruction could recover it, and the admin has no override.

- **`claim_prize` and `reclaim_prize` set `prize_out`.** `close_raffle` requires it, on both paths.
- **It matters for Cancelled.** Settled always means the prize has left, but a Cancelled raffle holds the prize until `reclaim_prize` runs. The terminal-state guard planned for `close_raffle` isn't enough on its own.
- **It also stops a second reclaim** on a Cancelled raffle, which stays Cancelled after the first.
- **A raffle whose prize can't move stays Drawn.** `close_entry_accounts` opens anyway at `drawn_at` + the claim window + 30 d grace, so entrants get their rent back (E-S8). The state doesn't change, and the prize stays in escrow.
- **The backstop date is fixed on-chain.** Finalize writes `drawn_at` from cluster time in the instruction that enters Drawn, so every Drawn raffle has it. `end_ts` won't do, because the draw can finish long after the raffle ends. The claim window and the grace are program constants, so `close_entry_accounts` needs nothing but the Raffle and the clock.
- **A later reclaim still works.** `reclaim_prize` doesn't need the entry accounts, so once the block lifts it moves the raffle to Settled and `close_raffle` follows. If the block never lifts, the Raffle never closes, and the creator carries its rent and the draw fee.
- **`close_raffle` also waits for every entry account.** `close_entry_accounts` checks its gate against the Raffle, so an account still open when the Raffle closes could never refund. The "or past the backstop" planned for `close_raffle` would allow exactly that. A new `open_entry_accounts` counter replaces it: `claim_entries` adds each account it creates, `close_entry_accounts` subtracts each one it closes, and `close_raffle` requires zero. Anyone can close entry accounts, so nobody can stall a creator's refund by leaving one open.

## §7 — Hand-offs

| To | What |
| --- | --- |
| The account model | `escrow_kind`, `prize_out` and `open_entry_accounts` on the Raffle; `prize_mint` holds a Core asset's address (§4) |
| The allowlist instructions | `allowlist_add` accepts kind 2 with the check in registries §4 |
| `create_raffle` | Branches on the admitting entry's kind. The token path is unchanged, and the Core branch lands with the Core escrow. |
| The Core escrow | **Confirmed.** Scope: the §4 path through `create_raffle`, `claim_prize` and `reclaim_prize`, and the E-C10 check, replacing "plugins that would block the escrow transfer". Test against a cloned mainnet pig and collection. Add cases for each rejected plugin, and for a Cancelled raffle that can't close before the reclaim. |
| `claim_prize`, `reclaim_prize` | `reclaim_prize` takes any signer, pays only `raffle.creator`, funds a missing ATA through `init_if_needed`, and sets `prize_out`, as does `claim_prize` (§2, §6). Test a stranger's reclaim, a redirected destination, and a second reclaim. |
| `close_raffle` | Requires `prize_out` and `open_entry_accounts` = 0, replacing "closed or past the backstop" (§6) |
| `close_entry_accounts` | Scope stands: the backstop close runs on a Drawn raffle past `drawn_at` + the claim window + the grace, and leaves it Drawn. Subtract from `open_entry_accounts`. Add tests: backstop close, then a reclaim that settles the raffle; and a draw that finishes well after `end_ts`, closed just before and just after the boundary (§6). |
| The entry accounts | `claim_entries` adds each account it creates to `open_entry_accounts` (§6) |
| The crank's entry-account sweeps | Also cover Drawn raffles past the backstop (§6) |
| The crank's sweeps | The `reclaim_prize` sweep applies to every raffle, in the §2 order, with failures retried and alerted |
| The GM bot | Drop the own-prize reclaim. Reclaimed prizes land in the GM wallet and count as inventory. |
| The app's `/create` | Core assets in the wallet grid, and the Core accounts in the transaction |
| The app's `/admin` | Kind 2 in the add-prize form |
| The rules page | The `prize.mint` and `prize.escrow` cross-checks for a Core prize ([rules design](rules.md) §4) |
| The indexer's decoding | `escrow_kind` on `RaffleCreated`, and the caller on the reclaim event |
| Runbooks | The Core vetting item in registries §7c |

## §8 — Spec changes

Made in this revision of the [spec](spec.md):

| Where | Change |
| --- | --- |
| §0 | D21 and D22; changelog entry |
| §3 | Reclaim added to the permissionless steps and the crank's row |
| §7 state diagram, transition table, timeline | `reclaim_prize` caller is anyone; the backstop close on a Drawn raffle; `close_raffle` needs the prize out and every entry account closed |
| §7 account model | Prize escrow covers a Core asset; `drawn_at` on the Raffle |
| §8 | Finalize writes `drawn_at` |
| §9 | Rent flow, the critical gate, prize settlement, `close_raffle` and the who-pays table |
| §10, E-C6 | Reclaim rights become the reclaim destination |
| E-C10 (new) | Core prizes that could leave escrow |
| E-D1, E-S1, E-S2, E-S5, E-S6, E-S7, E-S8, E-S9, E-A1 | Follow D21, D22 and the backstop path |
| E-S10, E-S11 (new) | A prize that can't move; a stranger's reclaim |
| §12 | `/me` and the Drawn call to action offer rent back at the backstop |
| §14 | D21 and D22 rows |
| §15 | `crank` updated; `Core prize`, `drawn_at` and `claim expiry` added |
| §16 | Checklist line and issue-update rows, including R2 |

Also changed: registries §3, §4, §5, §7c, §7e and §11 Q2, and the Core values of `prize.mint` and `prize.escrow` in the rules design and in the rules documents the app generates.

Applied in the spec's 1.6 revision: the indexer rebuilds a raffle's state and prize from the Core asset the Raffle PDA owns, as it does from the Raffle PDA and its escrow ATA, and the crank's hourly sweep follows D21 and sweeps Drawn raffles past the backstop.
