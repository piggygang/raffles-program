# Instructions

|  |  |
| --- | --- |
| Issue | PIG-81 for the config and its authority, PIG-140 for the registries, PIG-85 and PIG-141 for `create_raffle`, PIG-142 for `create_core_raffle`, PIG-84, PIG-143, PIG-144 and PIG-145 for `claim_entries`, PIG-83 for `request_draw`, PIG-146 for `fulfill_draw`, PIG-152 for asking again and for `cancel_raffle`, PIG-82 for the prize's claim and its reclaim, PIG-147 for `close_entry_accounts`, and PIG-153 for `close_raffle` and `close_core_raffle` |
| Date | 2026-11-17, 2026-11-28 for the registries, 2026-11-30 for `create_raffle`, 2026-12-02 for `create_core_raffle`, 2026-12-03 for `claim_entries`, 2026-12-04 for what a claim enters, for the Full Gang bonus, for `request_draw`, for `fulfill_draw`, for asking again and the cancels, and for the prize's claim and its reclaim, and 2026-12-05 for the closes of the entry accounts and of a raffle |
| Code | `programs/raffles/src/instructions`, `state/config.rs`, `state/membership_rule.rs`, `state/creator_entry.rs`, `state/prize_entry.rs`, `state/raffle.rs`, `state/entry_position.rs`, `state/entry_receipt.rs`, `vrf.rs` and `error.rs` |
| Status | The config and its authority: `init_config`, `update_config`, `set_authority` and `accept_authority`. The two registries: `creator_add`, `creator_remove`, `allowlist_add` and `allowlist_remove`. `create_raffle`, for a token prize: who may create, what admits the prize, the raffle's terms and its copy of `Config`, the prize's escrow and the draw fee. `create_core_raffle`, the same for a Metaplex Core asset, which the Raffle comes to own. `claim_entries`: when a raffle takes a claim and from whom, how a claim's batch of NFTs is read, what makes a Token Metadata NFT or a Core asset a Piggy that its wallet holds, and what entering one writes: its receipt, the wallet's position under the raffle's cap, the Full Gang bonus for the full set, and the raffle's counts. `request_draw`: when a raffle's draw opens and to whom, what it asks ORAO for and with which seed, who pays for it, what it writes, and when it asks again. `fulfill_draw`: when a raffle's winner is recorded and by whom, how ORAO's answer picks the winning entry, which position wins, and what the bias of the pick is. `cancel_raffle`: when the authority cancels a raffle, the break-glass cancel of a draw that is stuck among them, and what it records. `claim_prize` and `claim_core_prize`: the winner's claim of a token or of a Core asset within the claim window. `reclaim_prize` and `reclaim_core_prize`: the return of a prize to its creator, which anyone asks for, after an end without an entry, a claim window that closed, or a cancel. `close_entry_accounts`: when a raffle's entry accounts close and who closes them, where their rent goes, and what a close takes. `close_raffle` and `close_core_raffle`: when a raffle closes and who closes it, where the lamports of the Raffle, its escrow and its vault go, and what becomes of tokens sent to the escrow after the payout and of ORAO's answers after the close. A later instruction lands with its own issue, and gets its section here. |
| Built on | Spec 1.6 §5 to §11, registries §3 to §7, holder-proof §3 to §5, prize escrow §2 to §6, rules §2 to §7, the PIG-114 and PIG-133 spikes, the [account model](account-model.md) and the [events](events.md) |

## Summary

- **Twenty-one instructions.** `init_config` creates `Config`, `update_config` changes its settings, and `set_authority` with `accept_authority` hands the authority on. `creator_add` and `creator_remove` keep the Creator Registry, and `allowlist_add` and `allowlist_remove` the Prize Allowlist. `create_raffle` creates a raffle and escrows its prize, a token, and `create_core_raffle` does the same for a Metaplex Core asset. `claim_entries` enters a batch of a wallet's NFTs in a raffle, each for an entry while the raffle's cap lasts. `request_draw` requests the randomness that an ended raffle's winner is drawn from, and asks again where it doesn't come, and `fulfill_draw` records the winner once the randomness is there. `cancel_raffle` is the authority's cancel of a raffle. `claim_prize` pays a raffle's prize to its winner, and `reclaim_prize` returns it to its creator: `claim_core_prize` and `reclaim_core_prize` do the same for a Core asset. `close_entry_accounts` closes a raffle's positions and receipts, and returns their rent to the wallets that paid it. `close_raffle` closes a raffle that is over, with its escrow and its vault, and returns their lamports to its creator, and `close_core_raffle` does the same for a raffle of a Core asset (section 2).
- **Only the program's upgrade authority can run `init_config`.** It is the one key known to be ours when the program is deployed, so nobody can create the config ahead of us (section 3).
- **`update_config` changes the settings it names and no other.** A pause is 7 bytes of arguments, and can't undo a change that landed while it waited for its signatures (section 4).
- **The authority moves in two steps.** The successor has to sign before it is the authority, so an address that can't sign never becomes one (section 7).
- **A registry is a set of accounts.** An add creates the entry of a wallet or of a prize, and a remove closes it and returns its rent to the authority. The entry existing is the permission, and only a create reads it (section 3).
- **A create is where the registries are read.** The creator is the authority or has a `CreatorEntry`, a `PrizeEntry` admits the prize, and the raffle exists only with its prize in escrow: a token in the Raffle's own token account, or a Core asset that the Raffle owns (section 3).
- **Nobody else reaches a Core prize in escrow.** `create_core_raffle` refuses an asset when it or its collection has a permanent transfer, burn or freeze delegate, an external plugin, or a plugin the program doesn't know. The update authority of the asset's collection can still block the prize, and can't take it (section 3).
- **A raffle is created on its terms.** The creator sets when it ends and its entry cap, within what `Config` allows, and gives its rules document's hash and URI, its title and a description (sections 3 and 4).
- **A raffle has the end, the cap and the Full Gang bonus that its create states.** The create states them as the rules document gives them, and fails when `Config` doesn't allow them. A change of `Config` after the document was written fails only a create whose terms it no longer allows, and gives no raffle another end, cap or bonus. The program checks the terms against `Config`, and not against the document, which it can't read (section 3).
- **The creator pays for the draw at create.** The program moves the draw fee into the raffle's vault: 15,515,720 lamports at today's rent, for three randomness requests. No argument sets it, so no raffle exists that paid less (section 3).
- **A claim is a batch of NFTs, each checked against the rule it names.** The rules are the raffle's own copy. A Token Metadata NFT is a Piggy when the rule's creator has verified it, under the rule's update authority and symbol, and it is no print of another NFT. A Core asset is one when its update authority is the rule's collection. One NFT that fails fails the claim (section 3).
- **The wallet that signs holds each NFT, and controls it alone.** An NFT that is frozen, or that a delegate can move, doesn't count: a listed or a staked one, which never left the wallet. For a token that is what its token account says, and for a Core asset what the asset's own plugins say (section 3).
- **A Core asset is proved from its own account.** A claim isn't passed the asset's collection. What a collection's own plugins do to every asset of it, the authority vouches for when it names the collection in a rule (section 3).
- **An NFT enters a raffle once, whoever holds it afterwards.** A claim gives each NFT a receipt, an account at the address of the raffle and the NFT, and refuses an NFT that has one. Selling a Piggy after entering it gives its buyer no entry in that raffle (section 3).
- **A wallet's entries are in its position, under the raffle's cap.** A claim's entries are one range of the raffle's entry indexes. A claim with more NFTs than the wallet has left under the cap fails whole, unless it is the one that completes the Full Gang set, and a raffle's creator can't enter it (section 3).
- **An entrant fronts the rent of what its claim creates.** At today's rent a wallet's first pig in a raffle costs it 2,504,440 lamports, and each further one 1,183,640. `close_entry_accounts` returns all of it (section 3).
- **The Full Gang set adds the raffle's bonus, once.** A position keeps the collections its wallet has entered. The claim that brings the last of the three adds the bonus to its range, in however many claims the set came together: 13 entries for a wallet at the most, under a cap of 10 and a bonus of 3 (section 3).
- **A wallet at its cap still completes the set.** The claim that completes it can go past the wallet's allowance by the NFTs it needs for that, one of each collection the wallet hasn't entered. They get their receipts, and are no entries of their own. Any other claim past the allowance fails whole (section 3).
- **Anyone requests an ended raffle's draw, and the raffle pays for it.** No account signs. The sender pays its transaction's fee, and the raffle's vault, which its creator funded, pays ORAO for the randomness (section 3).
- **A request binds a raffle to randomness that doesn't exist yet.** Its seed mixes in the hash of a recent slot, so nobody could ask ORAO for it ahead, and a request that somebody did ask ORAO for first is refused (section 3).
- **The randomness is ORAO's, and a slot's hash is none.** Nothing is drawn from the hash: it only keeps a seed from being known before its time (section 3).
- **A vault that can't pay for a request fails it whole.** The raffle stays as it was, anyone can send the vault what is missing, and the request then goes through (section 3).
- **Anyone records the winner once ORAO has answered, in one instruction.** `fulfill_draw` reads the answer to the raffle's latest request, and moves the raffle to Drawn with its winner: the claim window opens. No account signs (section 3).
- **The winning entry is the randomness's, and the winner the position that holds it.** The entry is the first 8 bytes of the randomness, modulo the raffle's entries. The caller passes the position whose ranges hold it, and any other position fails. The modulo's bias is below 2⁻⁴⁹ for 25,000 entries, which the spec accepts (section 3).
- **A request that ORAO doesn't answer is asked for again.** Anyone sends `request_draw` again once 750 slots, about five minutes, have passed since the raffle's latest request, and only while none of ORAO's authorities has answered that one: an answer that is out stands, and so does one on its way. The new request has a seed of its own, the draw takes its answer and no earlier one, and the vault pays for it as for the first (section 3).
- **The authority cancels a raffle before its draw is requested.** `cancel_raffle` records a reason, a `CancelReason`, and the raffle is Cancelled: its entries are void, and it is never drawn (section 3).
- **Once a draw is requested, the only cancel is the break-glass cancel.** Seven days after the first request, the authority cancels a raffle whose draw is stuck, for the reason `DrawStuck`, while ORAO hasn't answered its latest request. A raffle whose answer is out has a winner that anyone can record, and the authority doesn't drop it (section 3).
- **The winner claims its prize within 30 days of the draw.** `claim_prize` pays a token to the winner's associated token account, which the winner pays for where it has none, and `claim_core_prize` makes the winner a Core asset's owner. The raffle is Settled, with its prize out (section 3).
- **Anyone returns a prize to its creator, and to nobody else** (spec D21). Once a raffle has ended without an entry, once its winner's claim window has closed, or once it is cancelled, `reclaim_prize` or `reclaim_core_prize` pays the prize to `Raffle.creator`, whoever asks. The crank settles every raffle so, and a DAO Drop's prize goes back to its vault without a proposal (section 3).
- **A prize leaves escrow once, to the winner or to the creator.** The claim and the reclaim are the only ways out, and each sets `prize_out`, which the closes of a raffle wait for. A token's whole escrow goes, and a Core asset's collection is the one it names when it moves (section 3).
- **What can hold a prize back is what could at the create** (spec E-S10). A token's issuer can freeze an account, and a Core collection's update authority can add an oracle that refuses. The window runs on, and the same claim or reclaim goes through once the block lifts (section 3).
- **Anyone closes a raffle's entry accounts once it is over, and each one's rent goes to the wallet that paid it** (spec §9, E-S6). `close_entry_accounts` takes a batch of positions and receipts, each with the wallet it names, once the raffle is Settled or Cancelled. Every lamport of each goes to that wallet and to no other, so an entry costs a wallet nothing once its accounts close. A close before the raffle allows it fails, and so does one that names another account in a wallet's place (section 3).
- **A raffle whose prize can't move lets its entry accounts close at its backstop** (spec R2, E-S8): 60 days after its draw, whatever became of the prize. It stays Drawn, its prize in escrow, and the entrants' rent doesn't wait for the prize (section 3).
- **Anyone closes a raffle once it is over, and every lamport of it goes to its creator** (spec §9, E-S9). Once a raffle is Settled or Cancelled, its prize is out and every entry account is closed, `close_raffle` closes the Raffle, its token escrow and its draw-fee vault, and `close_core_raffle` the Raffle and its vault. The creator has back their rent, what the draw left of the fee, and what anyone sent them: all a creator fronted but what its draw cost (section 3).
- **What can hold a close back is what can hold a prize back** (spec E-S10). A raffle whose prize can't move stays Drawn, and doesn't close. An escrow that its issuer froze after the payout holds the close back only while it holds tokens that somebody sent it, which a frozen account can't burn. Its creator, not its entrants, carries that rent. Tokens sent to an escrow that isn't frozen are burned, and a pause blocks no close (section 3).
- **An answer that ORAO gives after the close returns its rent to the vault's address,** where nothing takes it back until the creator creates a raffle of the same nonce. No instruction sweeps it (section 8).
- **A config edit reaches later raffles only,** and so does a registry change. A raffle copies the rules, the bonus and the bounds when it is created, with the cap its creator set, and keeps no reference to an entry. The pause flag and the authority are read live (section 5).
- **Each instruction emits one event,** as an inner instruction ([events](events.md)).
- **The authority's nine stay open while the program is paused,** `cancel_raffle` among them, and so does `fulfill_draw`: an answer that is out stands. So do the claims and the reclaims, `close_entry_accounts` and the two closes of a raffle: a pause never holds a prize or rent back. The two creates, `claim_entries` and `request_draw` are blocked, a later request included, and a pause moves no clock (section 5).
- **The tests hold the tables here to the code.** An instruction, an account, an argument or an error can't differ between the two (section 10).
- **Where the design documents left a choice, section 8 records it,** and section 9 lists what each later issue has to keep true.

## 1. How an instruction is called

- **The data** is the instruction's 8-byte discriminator, then its arguments in Borsh, little-endian. A discriminator is the first 8 bytes of `sha256("global:<name>")`.
- **The accounts** come in the order of the instruction's table in section 3. The IDL has the same order, and both released clients build from it ([releases](releases.md)).
- **`claim_entries` and `close_entry_accounts` take more accounts than their tables have:** a claim those of each NFT it claims with, after its own, the NFT's receipt among them, and a close each entry account it closes, with the wallet that the account names after it. The IDL doesn't list them, so a caller appends them to what a client builds (section 3).
- **An instruction that emits ends with two accounts:** the event authority and the program itself ([events](events.md), section 1). The TypeScript client fills both in, and the Rust client has `pda::event_authority`.
- **"Signer" means a signature the runtime vouches for.** A wallet signs the transaction. A program's address, such as a Squads vault, signs when its program calls the instruction for it (section 7). `request_draw`, `fulfill_draw`, `close_entry_accounts` and the two closes of a raffle have no signer: whoever pays the transaction's fee sends them. A reclaim's signer is anyone, and pays for what the reclaim creates.
- **Addresses are checked.** `Config`, `program_data` and the event authority each have one address, and another account in its place fails the instruction. A registry entry's address derives from the instruction's arguments ([account model](account-model.md), section 2), and `allowlist_add`'s `prize` is the account at its `address` argument. `create_raffle` derives the raffle from its creator and its `nonce`, the vault from the raffle, and the creator's entry, the prize's metadata and the escrow from its other accounts. `create_core_raffle` derives the raffle, the vault and the creator's entry the same way, and takes `prize_collection` at the address its `prize_entry` names. `claim_entries` takes the raffle at the address of the raffle's own creator and nonce, the wallet's position at the address of the raffle and the wallet, and each NFT's receipt at the address of the raffle and the NFT. `request_draw` takes the raffle the same way, the raffle's vault at the address of the raffle, the SlotHashes sysvar and ORAO's network state at their own addresses, and ORAO's request account at ORAO's address for the request's seed. A later request takes the latest one's too, at ORAO's address for the raffle's `vrf_seed`. `fulfill_draw` takes the raffle the same way, ORAO's request account at ORAO's address for the raffle's `vrf_seed`, and the winner's position at the address of the raffle and the position's own wallet. `cancel_raffle` takes the raffle the same way, and for a raffle that is Drawing ORAO's request account at ORAO's address for the raffle's `vrf_seed`. The claims and the reclaims take the raffle the same way, and the prize at the raffle's own `prize_mint`: a token's mint or a Core asset. The two of a token take the escrow at the Raffle's associated token address for the mint, and the account the prize goes to at the winner's or the creator's. A reclaim takes the creator at the raffle's own `creator`. `close_entry_accounts` takes the raffle the same way, each entry account where the program created it for the raffle, and its wallet at the address that the entry account names. The two closes of a raffle take the raffle the same way, its creator at the raffle's own `creator`, and the vault at the address of the raffle. `close_raffle` takes the prize at the raffle's own `prize_mint` too, and the escrow at the Raffle's associated token address for the mint. The program itself only has to be among the instruction's accounts: the runtime needs it there for the event.
- **An optional account that isn't passed** is the program's own address in its place: Anchor's convention, which both clients follow. `create_raffle` has two, and `create_core_raffle`, `request_draw`, `cancel_raffle`, `claim_core_prize` and `reclaim_core_prize` one each. That address in an optional account's place also counts as the program being among the accounts.
- **Errors.** The program's own start at 6000 (section 6). Anchor's account checks keep Anchor's numbers:

  - 102 `InstructionDidNotDeserialize`: the data doesn't read as the instruction's arguments. For a create, a string that isn't UTF-8, or data that stops short. For a claim, data that stops short of its rule indexes, for a request, of its slot, and for a cancel, of its reason. Data that announces a string or a list of more bytes than the program's memory holds, 32 KiB, never gets that far: Borsh sets the memory aside before it reads them, and the program stops in the runtime, with `ProgramFailedToComplete` and no number.
  - 3005 `AccountNotEnoughKeys`: the instruction has fewer accounts than it takes. For a claim, fewer than its NFTs bring, and for a close, an entry account without its wallet after it (section 3).
  - 3010 `AccountNotSigner`: an account that has to sign didn't.
  - 3012 `AccountNotInitialized`: `Config` doesn't exist yet, or a remove names an entry that doesn't exist. For a create, there is no `PrizeEntry` at `prize_entry`. For a claim, a request or a cancel, there is nothing at `raffle`, and for `fulfill_draw` nothing at `raffle` or at `entry_position`. For a claim or a reclaim of a prize, there is nothing at `raffle`, or for a token's nothing at `escrow`. For a close of entry accounts, there is nothing at `raffle`, or at an entry account's place: none was ever there, or a close has closed it. For a close of a raffle, there is nothing at `raffle`, the raffle closed already for one, or for a token's nothing at `escrow`.
  - 3007 `AccountOwnedByWrongProgram`: the account in `Config`'s place isn't the program's, or the one in `program_data`'s isn't the loader's. For a remove, the entry's address holds lamports that someone sent there, and no entry. For a create, `prize_entry` isn't the program's. For `create_raffle`, `prize_mint` or `creator_token` isn't the classic Token program's: a Token-2022 mint, for one. For a claim, a request, `fulfill_draw` or a cancel, `raffle` isn't the program's, and for `fulfill_draw` `entry_position` isn't either. For a claim or a reclaim of a prize, `raffle` isn't the program's, or for a token's `prize_mint` isn't the classic Token program's: a Core raffle's asset, for one. For a close of entry accounts, `raffle` or an entry account isn't the program's. For a close of a raffle, `raffle` isn't the program's, or for a token's `prize_mint` isn't the classic Token program's: a Core raffle's asset, for one.
  - 3002 `AccountDiscriminatorMismatch`: the account in `Config`'s place, or in an entry's for a remove, is the program's but of another type. So is the one in `prize_entry`'s place for a create, the one in `raffle`'s for a claim, a request, `fulfill_draw`, a cancel, a claim or reclaim of a prize or a close of either kind, and the one in `entry_position`'s for `fulfill_draw`. For a close of entry accounts, an entry account is the program's, and neither a position nor a receipt.
  - 3001 `AccountDiscriminatorNotFound`: for a close of entry accounts, an entry account is the program's, and too short for a discriminator. No instruction writes one.
  - 3011 `AccountNotSystemOwned`: the account in `vault`'s place for a create, a request or a close of a raffle isn't the system program's.
  - 2000 `ConstraintMut`: an account that the instruction writes without creating it isn't passed as writable. For a create that is the creator and the vault, with the creator's token account for `create_raffle` and the asset for `create_core_raffle`. For a claim it is the raffle, and the wallet with its position once the position exists. A claim also gives it for an NFT's receipt, which it creates itself (section 3). For a request it is the raffle, its vault, and ORAO's three: its network state, its treasury and the request account. For `fulfill_draw` and a cancel it is the raffle. For a claim or a reclaim of a prize it is the signer, the raffle, and the prize: a token's escrow and the token account the prize goes to, or a Core asset. For a close of entry accounts it is the raffle, each entry account and each wallet. For a close of a raffle it is the raffle, its creator and its vault, and for a token's the mint and the escrow too.
  - 2005 `ConstraintRentExempt`: for a claim, the wallet's position exists and holds less than the rent of one is today (section 3).
  - 2006 `ConstraintSeeds`: the account in `Config`'s place is a config at another address, or the one in an entry's place isn't at the address the arguments derive. For `init_config`, any other address. For a create, an account that isn't at the address its row derives. For a claim, a `Raffle` that isn't at the address of its own creator and nonce, a position that isn't the wallet's in the raffle, or a receipt that isn't the NFT's in the raffle. For a request, a `Raffle` that isn't at that address, a vault that isn't the raffle's, a request account that isn't ORAO's for the request's seed, or, for a later request, a previous one that isn't ORAO's for the raffle's `vrf_seed`. For `fulfill_draw`, a `Raffle` that isn't at that address, a position that isn't at the address of the raffle and its own wallet, or a request account that isn't ORAO's for the raffle's `vrf_seed`. For a cancel, a `Raffle` that isn't at that address, or, for the break-glass cancel, a request account that isn't ORAO's for the raffle's `vrf_seed`. For a claim or a reclaim of a prize, a `Raffle` that isn't at that address. For a close of entry accounts, a `Raffle` that isn't at that address, or an entry account of another raffle. For a close of a raffle, a `Raffle` that isn't at that address, or a vault that isn't the raffle's.
  - 2009 `ConstraintAssociated`: for a claim, a reclaim or a close of a token's raffle, the token account in `escrow`'s place is the Raffle's, and not its associated one.
  - 2012 `ConstraintAddress`: `program_data` isn't this program's ProgramData account, the event authority isn't the program's, `allowlist_add`'s `prize` isn't the account at `address`, `create_core_raffle`'s `prize_collection` isn't the account at its entry's `address`, or `request_draw`'s `slot_hashes` isn't the sysvar or its `vrf_network_state` isn't ORAO's. For a claim or a reclaim of a prize, `prize_mint` or `prize_asset` isn't the raffle's `prize_mint`, or a reclaim's `creator` isn't the raffle's `creator`. For a close of entry accounts, the account after an entry account isn't the wallet that it names. For a close of a raffle, `creator` isn't the raffle's `creator`, or for a token's `prize_mint` isn't its `prize_mint`.
  - 2014 `ConstraintTokenMint` and 2015 `ConstraintTokenOwner`: a token account that `create_raffle` takes isn't of the prize's mint, or isn't its owner's. So for a claim or a reclaim of a token: the escrow isn't the Raffle's, or the account the prize goes to isn't the winner's or the creator's. And for `close_raffle`: the escrow isn't the Raffle's.
  - 3014 `AccountNotAssociatedTokenAccount`: the token account in `escrow`'s place for a create is the Raffle's, and not its associated one. So is the one in `winner_token`'s place for a claim, the winner's, and the one in `creator_token`'s for a reclaim, the creator's.
  - 2020 `ConstraintAccountIsNone`: `create_raffle` needs an optional account that wasn't passed, and so do a later request and the break-glass cancel: ORAO's request account for the raffle's `vrf_seed`.
  - 3008 `InvalidProgramId`: the account in the place of a program that a create, a claim, a request, a claim or a reclaim of a prize, or a close of a raffle calls is another program: Token-2022, for one.

  Another program's error keeps that program's number: the system program's and the Token program's, where `create_raffle` calls them, mpl-core's, where `create_core_raffle` does, the system program's again, where a claim has it create an account, and ORAO's, with the system program's under it, where a request has ORAO take its fee and create the request account. A claim or a reclaim of a prize gets the Token program's or mpl-core's where the prize doesn't move, and the system program's where it creates the token account the prize goes to. `close_raffle` gets the Token program's where the escrow is frozen with tokens in it (section 3).

  Without the program among its accounts an instruction fails in the runtime, with `MissingAccount` and no number: it can't emit.

## 2. The instructions

| Instruction | Discriminator | Signed by | Writes | Emits |
| --- | --- | --- | --- | --- |
| `init_config` | `17eb73e8a86001e7` | The program's upgrade authority | Creates `Config` | `ConfigInitialized` |
| `update_config` | `1d9efcbf0a53db63` | `Config.authority` | `Config`'s settings | `ConfigUpdated` |
| `set_authority` | `85fa25156ea31a79` | `Config.authority` | `Config.pending_authority` | `AuthorityProposed` |
| `accept_authority` | `6b56c65b210c6ba0` | `Config.pending_authority` | `Config.authority` and `pending_authority` | `AuthorityAccepted` |
| `creator_add` | `0ea775eba2c53f15` | `Config.authority` | Creates the wallet's `CreatorEntry` | `CreatorAdded` |
| `creator_remove` | `5bd538f6d7ed1c75` | `Config.authority` | Closes the wallet's `CreatorEntry` | `CreatorRemoved` |
| `allowlist_add` | `2a05819f37a567cb` | `Config.authority` | Creates a `PrizeEntry` | `PrizeAllowlisted` |
| `allowlist_remove` | `1e1453d2bc9bd3a3` | `Config.authority` | Closes a `PrizeEntry` | `PrizeDelisted` |
| `create_raffle` | `e2ce9f22d5cf627e` | The creator: `Config.authority`, or a wallet of the Creator Registry | Creates a `Raffle`, and its token escrow unless it exists, and funds its draw-fee vault | `RaffleCreated` |
| `create_core_raffle` | `ddd4957f3b53d6b7` | The creator, as for `create_raffle` | Creates a `Raffle`, makes it the owner of the prize, a Core asset, and funds its draw-fee vault | `RaffleCreated` |
| `claim_entries` | `7f90385a1d119168` | The wallet that holds the NFTs | Creates an `EntryReceipt` for each NFT, and the wallet's `EntryPosition` unless it exists. Writes the position's entries and the raffle's two counts. | `EntriesClaimed` |
| `request_draw` | `16b408512f15569f` | Nobody: anyone sends it | The raffle's randomness request, and its state with the first. Has ORAO create the request account, which the raffle's vault pays for. | `DrawRequested` |
| `fulfill_draw` | `882e16332199e8ea` | Nobody: anyone sends it | The raffle's state and its winner: the randomness, the winning entry, the winner and the time | `WinnerDrawn` |
| `cancel_raffle` | `87bfdf8dc0baeafe` | `Config.authority` | The raffle's state and its `cancel_reason` | `RaffleCancelled` |
| `claim_prize` | `9de98b79f63eeaeb` | `Raffle.winner` | The raffle's state and `prize_out`. Moves the escrow's tokens to the winner's associated token account, which it creates unless it exists. | `PrizeClaimed` |
| `claim_core_prize` | `5e3b74e7e5392e07` | `Raffle.winner` | The raffle's state and `prize_out`. Has mpl-core make the winner the asset's owner. | `PrizeClaimed` |
| `reclaim_prize` | `4af0d7f77ee3f687` | Anyone | The raffle's `prize_out`, and its state unless it is Cancelled. Moves the escrow's tokens to the creator's associated token account, which it creates unless it exists. | `PrizeReclaimed` |
| `reclaim_core_prize` | `175a6f99eb247ae1` | Anyone | The raffle's `prize_out`, and its state unless it is Cancelled. Has mpl-core make the creator the asset's owner again. | `PrizeReclaimed` |
| `close_entry_accounts` | `6379ed1442615943` | Nobody: anyone sends it | Closes the positions and the receipts it names, each one's lamports to its wallet, and writes the raffle's `open_entry_accounts` | `EntryAccountsClosed` |
| `close_raffle` | `dc8180334642d17c` | Nobody: anyone sends it | Burns what the escrow holds, closes the escrow, empties the vault and closes the `Raffle`, every lamport of the three to the creator | `RaffleClosed` |
| `close_core_raffle` | `dde8b7f09d2b4623` | Nobody: anyone sends it | Empties the vault and closes the `Raffle`, every lamport of the two to the creator | `RaffleClosed` |

No instruction closes `Config`. The two creates write a raffle whole, and read the registries and `Config` without writing them. `claim_entries` writes a raffle's two counts and nothing else of it, and `request_draw` the fields of its request, three of them when it asks again, and with the first request the state and `draw_requested_at` too. Both read `Config` without writing it. `fulfill_draw` writes a raffle's state and the four fields of its winner, and reads no `Config`. `cancel_raffle` writes a raffle's state and its reason, and reads `Config` for its authority. The claims and the reclaims of a prize write a raffle's state and `prize_out`, a cancelled raffle's `prize_out` alone, and read no `Config`. `close_entry_accounts` closes a raffle's entry accounts and writes its `open_entry_accounts`, and reads no `Config` either. The two closes of a raffle write nothing of it: they close it whole, with its vault and a token's escrow, and read no `Config`.

## 3. Accounts and checks

### init_config

Creates `Config` with the settings it is given. Argument: `settings`, a `ConfigSettings` (section 4).

| # | Account | Writable | Signer | Is |
| ---: | --- | --- | --- | --- |
| 0 | `authority` | yes | yes | The program's upgrade authority. It pays `Config`'s rent and becomes `Config.authority`. |
| 1 | `config` | yes | no | `Config`, at `[b"config"]`. Created here. |
| 2 | `program_data` | no | no | The program's ProgramData account, `FEHLLCTkmEfFUxmkVBnQ4dnhzekUFzS5tLiJMoLRsvtU`: where the upgradeable loader keeps the upgrade authority |
| 3 | `system_program` | no | no | |
| 4 | `event_authority` | no | no | The event authority |
| 5 | `program` | no | no | The raffles program |

**It fails:**

- with `InvalidInitializer`, unless `authority` is the upgrade authority that `program_data` names. A program without an upgrade authority can't be initialized by anyone.
- with the error of the rule that `settings` break (section 4).
- with the system program's error 0, "already in use", once `Config` exists. It runs once. Anchor creates the account before the program checks the signer, so from then on every caller gets this error, the upgrade authority included.

**It writes** `Config`: the signer as `authority`, no pending authority, the settings, and `_reserved` at zero. It emits `ConfigInitialized` with the authority and every setting.

- **Why the upgrade authority.** Anyone can read a deploy off the chain. If the first caller became the authority, whoever called first after the deploy would own the config. The upgrade authority is the one key that is ours at that moment (registries §6), and the program reads it from the loader's own account instead of holding a key in its code.
- **The ProgramData address is fixed.** The loader keeps a program's ProgramData at `[program id]` under its own address, so the program knows the address at build time, and the instruction needs no account for the program itself. The Rust client has it as `pda::program_data`. Another account in its place fails with `ConstraintAddress`, whoever signs.
- **It needs the upgradeable loader,** which `solana program deploy` uses. A program under another loader has no ProgramData account, and could not be initialized.
- **Lamports at `Config`'s address are no obstacle.** Anyone can send some there before the config exists. The signer then pays only what is missing.
- **The signer pays 2,545,080 lamports of rent** at today's rate ([account model](account-model.md), section 3). Nothing returns them: `Config` is never closed.
- **The upgrade authority and the config's authority are two keys from here on.** Moving one doesn't move the other. Once `Config` exists, the upgrade authority has no say over it, short of upgrading the program.

### update_config

Changes the settings its argument names. Argument: `update`, a `ConfigUpdate` (section 4).

| # | Account | Writable | Signer | Is |
| ---: | --- | --- | --- | --- |
| 0 | `authority` | no | yes | `Config.authority` |
| 1 | `config` | yes | no | `Config` |
| 2 | `event_authority` | no | no | The event authority |
| 3 | `program` | no | no | The raffles program |

**It fails:**

- with `Unauthorized`, unless `authority` is `Config.authority`.
- with the error of the rule that the settings would break once the update is applied (section 4). The update is judged by what it leaves, not by what it names: a new shortest duration fails when it passes the longest one the config has, and passes when the update moves both.

**It writes** each setting that `update` names, and leaves the others. It emits `ConfigUpdated` with every setting as it then is.

- **An update that changes nothing succeeds, and emits.** It names nothing, or names the value a setting already has. So the second of two pauses in an incident isn't an error, and the change log shows an entry without a difference.
- **It never touches the authority or a pending transfer,** and it writes no raffle.

### set_authority

Proposes the authority's successor. Argument: `new_authority`, a `Pubkey`.

| # | Account | Writable | Signer | Is |
| ---: | --- | --- | --- | --- |
| 0 | `authority` | no | yes | `Config.authority` |
| 1 | `config` | yes | no | `Config` |
| 2 | `event_authority` | no | no | The event authority |
| 3 | `program` | no | no | The raffles program |

**It fails** with `Unauthorized`, unless `authority` is `Config.authority`.

**It writes** `new_authority` to `Config.pending_authority`, and nothing else: `authority` stays in charge of everything. It emits `AuthorityProposed`.

- **A later call replaces an earlier proposal.** A typo is fixed by calling again.
- **The zero address withdraws a proposal.** `accept_authority` then fails for everyone.
- **`new_authority` isn't checked.** The program can't tell whether an address can sign. That is what `accept_authority` is for. It can also be the authority itself, or the zero address with nothing pending: both succeed, and emit.

### accept_authority

Completes the transfer. It takes no argument.

| # | Account | Writable | Signer | Is |
| ---: | --- | --- | --- | --- |
| 0 | `new_authority` | no | yes | `Config.pending_authority` |
| 1 | `config` | yes | no | `Config` |
| 2 | `event_authority` | no | no | The event authority |
| 3 | `program` | no | no | The raffles program |

**It fails:**

- with `NoPendingAuthority`, when `Config.pending_authority` is zero: nothing was proposed, the proposal was withdrawn, or it was already accepted.
- with `Unauthorized`, unless `new_authority` is `Config.pending_authority`.

**It writes** `Config.authority`, which becomes the signer, and `Config.pending_authority`, which becomes zero. It emits `AuthorityAccepted`.

- **The old authority is out at once.** Its next `update_config` or `set_authority` fails with `Unauthorized`, and so does its next registry change.
- **Nothing else changes.** The settings stay, and so do the registries and every raffle.

### creator_add

Adds a wallet to the Creator Registry: it creates the wallet's `CreatorEntry` ([account model](account-model.md), section 4). Arguments: `wallet`, a `Pubkey`, and `label`, a `[u8; 32]`.

| # | Account | Writable | Signer | Is |
| ---: | --- | --- | --- | --- |
| 0 | `authority` | yes | yes | `Config.authority`. It pays the entry's rent. |
| 1 | `config` | no | no | `Config` |
| 2 | `creator_entry` | yes | no | The wallet's `CreatorEntry`, at `[b"creator", wallet]`. Created here. |
| 3 | `system_program` | no | no | |
| 4 | `event_authority` | no | no | The event authority |
| 5 | `program` | no | no | The raffles program |

**It fails:**

- with the system program's error 0, "already in use", when the wallet has an entry. Anchor creates the account before the signer is compared with `Config`, so every caller gets this error, a stranger included.
- with the system program's error 1, "insufficient funds", when the signer can't pay the entry's rent. That too comes before the signer is compared with `Config`: a stranger without the rent gets this error, and not `Unauthorized`.
- with `Unauthorized`, unless `authority` is `Config.authority`.
- with `InvalidCreator`, when `wallet` is the zero address.
- with `InvalidLabel`, unless `label` is 1 to 32 bytes of UTF-8 without a zero byte, then only zero bytes.

**It writes** the entry: the wallet, the label as given, the cluster time as `added_at`, and `_reserved` at zero. It emits `CreatorAdded` with the wallet and the label's 32 bytes.

- **The entry existing is the membership.** From here on a create admits the wallet (PIG-85). Nothing else reads the entry.
- **A duplicate is loud.** A label changes by removing the wallet and adding it again, which one transaction can do.
- **Any address but zero.** The program can't tell whose a wallet is: the authority vouches for that. An address off the curve is a partner's own Squads vault. The authority's own gets an entry it doesn't need, since it creates raffles without one (registries RD4).
- **The label is a project's name, never personal data.** It is all the chain says about who stands behind a wallet (registries RD11).
- **The authority pays 1,224,280 lamports of rent** at today's rate ([account model](account-model.md), section 3). `creator_remove` returns them.
- **Lamports at the entry's address are no obstacle.** Anyone can send some there before the entry exists. The authority then pays only what is missing.
- **A stranger's call leaves nothing behind.** Anchor creates the entry at the signer's cost before it finds the signer isn't the authority. The instruction fails, and with it the create.

### creator_remove

Removes a wallet from the Creator Registry: it closes the wallet's `CreatorEntry`. Argument: `wallet`, a `Pubkey`.

| # | Account | Writable | Signer | Is |
| ---: | --- | --- | --- | --- |
| 0 | `authority` | yes | yes | `Config.authority`. It takes the entry's rent. |
| 1 | `config` | no | no | `Config` |
| 2 | `creator_entry` | yes | no | The wallet's `CreatorEntry`. Closed here. |
| 3 | `event_authority` | no | no | The event authority |
| 4 | `program` | no | no | The raffles program |

**It fails:**

- with Anchor's `AccountNotInitialized`, when the wallet has no entry: it was never added, or it is removed already.
- with `Unauthorized`, unless `authority` is `Config.authority`.

**It closes** the entry, and pays every lamport the entry holds to `authority`. It emits `CreatorRemoved`.

- **It gates the wallet's next create, and nothing else.** The wallet's raffles run on. A raffle keeps no reference to the entry, and a reclaimed prize, the rent and the rest of the draw fee still go to `Raffle.creator` (spec E-C6).
- **The rent goes to the authority that removes,** not to the one that paid. After the bootstrap of section 7 that is the vault, for entries the deployer's key paid for.
- **A removed wallet can be added again.** The new entry has its own `added_at` and label. The account keeps no history: the events do.
- **A creator key that leaked is removed, and its raffles aren't cancelled.** A cancel would make their prizes reclaimable to that key (registries §7e).

### allowlist_add

Adds an entry to the Prize Allowlist: it creates the `PrizeEntry` for a kind and an address. Arguments: `kind`, a `u8` that is a `PrizeKind` ([account model](account-model.md), section 5), and `address`, a `Pubkey`.

| # | Account | Writable | Signer | Is |
| ---: | --- | --- | --- | --- |
| 0 | `authority` | yes | yes | `Config.authority`. It pays the entry's rent. |
| 1 | `config` | no | no | `Config` |
| 2 | `prize_entry` | yes | no | The `PrizeEntry` at `[b"prize", [kind], address]`. Created here. |
| 3 | `prize` | no | no | The account at `address`: the mint or the Core collection that the entry admits |
| 4 | `system_program` | no | no | |
| 5 | `event_authority` | no | no | The event authority |
| 6 | `program` | no | no | The raffles program |

**It fails:**

- with the system program's error 0, "already in use", when the entry exists. Anchor creates the account before the signer is compared with `Config`, so every caller gets this error, a stranger included.
- with the system program's error 1, "insufficient funds", when the signer can't pay the entry's rent: before the signer is compared with `Config`, as for a `CreatorEntry`.
- with `Unauthorized`, unless `authority` is `Config.authority`.
- with Anchor's `ConstraintAddress`, unless `prize` is the account at `address`.
- with `InvalidPrizeKind`, unless `kind` is 0, 1 or 2. 3 is kept for a single Core asset, which isn't built.
- with `InvalidPrizeAddress`, unless the account at `address` fits `kind`:

  | `kind` | `PrizeKind` | The account at `address` is |
  | ---: | --- | --- |
  | 0 | `Collection` | A mint of the classic SPL Token program, initialized, with no decimals |
  | 1 | `Mint` | A mint of the classic SPL Token program, initialized |
  | 2 | `CoreCollection` | An account of mpl-core that it keys as `CollectionV1` |

**It writes** the entry: the kind, the address, the cluster time as `added_at`, and `_reserved` at zero. It emits `PrizeAllowlisted`.

- **The entry existing is the permission.** From here on a create admits what the entry admits: `create_raffle` under kinds 0 and 1, and `create_core_raffle` under kind 2 (PIG-85, PIG-142). Nothing else reads the entry.
- **The check catches a slip, not a bad prize.** A pasted wallet, a token account or a Token-2022 mint fails it. Whether a collection or a token is one to give away is the authority's call, by the checklist of registries §7c.
- **A `Collection`'s address is the collection NFT's mint,** and the program can't tell that it is one: the authority vouches for that. Any NFT can be a collection's: its update authority verifies other NFTs into it, and `create_raffle` then admits them, since it compares the prize's verified collection with the entry's address (registries §5). So an entry of this kind trusts that update authority, and a 1/1 belongs under `Mint`.
- **A `CoreCollection` entry trusts the collection's update authority** too. That key signs assets into the collection, and can block one of them in escrow (`create_core_raffle`, below). The add doesn't read the collection's plugins: `create_core_raffle` does, at every create.
- **Only the classic Token program's mints,** for kinds 0 and 1. Token-2022's are another program's accounts, and fail (registries RD10).
- **An address can have an entry of each kind it fits.** A collection NFT's mint fits `Mint` as well. The kind is a seed, so the two are two accounts, and each says what it admits.
- **A SOL prize is wSOL:** a `Mint` entry for the wSOL mint.
- **The authority pays 1,066,800 lamports of rent** at today's rate ([account model](account-model.md), section 3). `allowlist_remove` returns them. As for a `CreatorEntry`, lamports at the entry's address are no obstacle, and a stranger's call leaves nothing behind.

### allowlist_remove

Removes an entry from the Prize Allowlist: it closes the `PrizeEntry` for a kind and an address. Arguments: `kind`, a `u8`, and `address`, a `Pubkey`, as the entry was added with.

| # | Account | Writable | Signer | Is |
| ---: | --- | --- | --- | --- |
| 0 | `authority` | yes | yes | `Config.authority`. It takes the entry's rent. |
| 1 | `config` | no | no | `Config` |
| 2 | `prize_entry` | yes | no | The `PrizeEntry` for `kind` and `address`. Closed here. |
| 3 | `event_authority` | no | no | The event authority |
| 4 | `program` | no | no | The raffles program |

**It fails:**

- with Anchor's `AccountNotInitialized`, when there is no entry for `kind` and `address`: it was never added, it is removed already, or the program doesn't know the kind.
- with `Unauthorized`, unless `authority` is `Config.authority`.

**It closes** the entry, and pays every lamport the entry holds to `authority`. It emits `PrizeDelisted`.

- **It gates the next create with such a prize, and nothing else.** A raffle that holds one runs on. The prize is in escrow, and the raffle keeps no reference to the entry (spec E-C7).
- **It takes neither the mint nor the collection.** An entry can go, whatever became of what it admitted.
- **It closes one entry.** The entry of another kind for the same address stays. So does every other entry that admits the same prize: an NFT with a `Mint` entry of its own stays a prize for as long as its collection has a `Collection` entry.
- **The rent goes to the authority that removes,** as for a `CreatorEntry`.

### create_raffle

Creates a raffle, escrows its prize and pays for its draw. Arguments: `nonce`, a `u64`, `prize_amount`, a `u64`, and `terms`, a `RaffleTerms` (section 4).

| # | Account | Writable | Signer | Is |
| ---: | --- | --- | --- | --- |
| 0 | `creator` | yes | yes | `Config.authority`, or a wallet with a `CreatorEntry`. It pays the Raffle's rent, the escrow's and the draw fee, and signs the prize over. |
| 1 | `config` | no | no | `Config` |
| 2 | `creator_entry` | no | no | Optional. The creator's `CreatorEntry`, at `[b"creator", creator]`. |
| 3 | `prize_entry` | no | no | The `PrizeEntry` that admits the prize |
| 4 | `raffle` | yes | no | The `Raffle`, at `[b"raffle", creator, nonce]`. Created here. |
| 5 | `vault` | yes | no | The raffle's draw-fee vault, at `[b"vault", raffle]`: a system account without data. Funded here. |
| 6 | `prize_mint` | no | no | The prize: a mint of the classic SPL Token program |
| 7 | `prize_metadata` | no | no | Optional. Token Metadata's account for `prize_mint`, at `[b"metadata", Token Metadata's address, prize_mint]` under Token Metadata. |
| 8 | `creator_token` | yes | no | The creator's token account that the prize comes from |
| 9 | `escrow` | yes | no | The Raffle's associated token account for `prize_mint`. Created here, unless it exists. |
| 10 | `token_program` | no | no | The classic SPL Token program |
| 11 | `associated_token_program` | no | no | |
| 12 | `system_program` | no | no | |
| 13 | `event_authority` | no | no | The event authority |
| 14 | `program` | no | no | The raffles program |

**It fails** at the first of these that holds, in this order:

1. with Anchor's `InstructionDidNotDeserialize`, when the data doesn't read as the three arguments: a string that isn't UTF-8, or data that stops short.
2. with Anchor's error for an account that isn't what its row says (section 1): `creator` didn't sign, `Config` or the `PrizeEntry` isn't there, the account in `vault`'s place isn't the system program's, `prize_mint` or `creator_token` isn't the classic Token program's, or one of the three programs is another.
3. with Anchor's `ConstraintSeeds`, unless `raffle` is at the address of `creator` and `nonce`.
4. with the system program's error 0, "already in use", when the creator has a raffle with this `nonce`.
5. with the system program's error 1, "insufficient funds", when the creator can't pay the Raffle's rent, or then the escrow's.
6. with Anchor's `ConstraintTokenMint` or `ConstraintTokenOwner`, when a token account in `escrow`'s place isn't the Raffle's for the mint, and with `AccountNotAssociatedTokenAccount` when it is, at another address than the associated one. An address with nothing at it fails in the runtime, with `MissingAccount`: the Associated Token program is asked for the Raffle's own account, which the instruction didn't bring.
7. with Anchor's `ConstraintSeeds`, unless `creator_entry`, `vault` and `prize_metadata` are each at the address their row gives, and `prize_entry` is at the address of its own kind and address.
8. with Anchor's `ConstraintTokenMint` or `ConstraintTokenOwner`, unless `creator_token` is a token account of `prize_mint` that `creator` owns.
9. with `Paused`, while the program is paused (section 5).
10. with `CreatorNotApproved`, unless `creator` is `Config.authority`, or the account at `creator_entry` is its `CreatorEntry`.
11. with Anchor's `ConstraintAccountIsNone`, when `prize_entry` is a `Collection`'s and `prize_metadata` isn't passed.
12. with the error its kind gives, unless `prize_entry` admits `prize_mint`:

    | `kind` | `PrizeKind` | The entry admits | Otherwise |
    | ---: | --- | --- | --- |
    | 0 | `Collection` | An NFT of the collection at the entry's `address`: `prize_metadata` names that collection with the verified flag set, and the mint has a supply of one and no decimals | `PrizeNotAllowlisted` when the metadata names another collection or none, then `PrizeCollectionUnverified` when the flag isn't set, then `PrizeNotNft` |
    | 1 | `Mint` | The mint at the entry's `address` | `PrizeNotAllowlisted` |
    | 2 | `CoreCollection` | No token. A Core collection's assets have no mint: `create_core_raffle` takes one. | `PrizeNotAllowlisted` |

13. with `InvalidPrizeAmount`, when `prize_amount` is zero.
14. with the error of the first rule that `terms` break, in the order of their table in section 4: `InvalidDuration`, `InvalidRaffleCap`, `FullGangBonusMismatch`, `InvalidRulesHash`, `InvalidRulesUri`, `InvalidTitle`, `InvalidDescription`.
15. with the Token program's error, when the prize doesn't move: 1, "insufficient funds", when `creator_token` holds less than `prize_amount`, and 17, "account is frozen", when `creator_token` or `escrow` is.
16. with the system program's error 1, "insufficient funds", when the creator can't pay the draw fee.

Anchor does the first eight before the program runs: it reads the arguments and the accounts, creates the Raffle and then the escrow at the creator's cost, and checks the rest. So a create with a nonce in use gets the system program's error whatever the program itself would refuse, the pause included. From 9 on the checks are the program's own.

**It writes** the Raffle, every field of it:

- its bump and the vault's, `creator`, `nonce`, the state Active, the escrow kind `Token`, `prize_mint`, `prize_amount`, the cluster time as `start_ts`, and the draw fee
- from `terms`: `end_ts`, `entry_cap`, `rules_hash`, `rules_uri` and `title`
- from `Config`, as it is at that moment: the membership rules, the Full Gang bonus and the duration bounds
- zero for the rest, which is what hasn't happened yet

It moves `prize_amount` of the prize from `creator_token` to `escrow` and the draw fee from `creator` to `vault`, and emits `RaffleCreated`, which carries the description as well.

- **A raffle takes entries, has its winner drawn, its prize paid out, its entrants' rent returned, and closes.**
  - `claim_entries` enters a raffle, `request_draw` requests its draw and `fulfill_draw` records its winner (below). `claim_prize` pays the prize to the winner, and `reclaim_prize` returns it to the creator: after an end without an entry, a claim window that closed, or a cancel (below). `close_entry_accounts` then closes the entry accounts, and returns their rent to the wallets that paid it (below).
  - `close_raffle` closes the raffle last, with its escrow and its vault, and returns their lamports to the creator (below). `close_core_raffle` does the same for a Core asset.
- **The registries are read here, and nowhere else.** The create reads both entries and writes neither, and the Raffle holds no reference to them. Removing a creator or delisting a prize gates the next create, and changes nothing for a raffle that exists (spec E-C6, E-C7).
- **The authority needs no entry, and gets no way around the allowlist** (registries RD4, RD5). The authority is whoever `Config.authority` names when the create runs. The event's `created_by_authority` says which way the creator was admitted, and its `allowlist_kind` and `allowlist_address` which entry admitted the prize.
- **Either optional account can always be passed.**
  - The program reads `creator_entry` unless the creator is the authority, and `prize_metadata` under a `Collection` entry.
  - A client that follows the IDL derives both and passes both. One that counts bytes leaves out what its create doesn't need: 32 bytes each.
- **A wallet that isn't approved gets `CreatorNotApproved`,** whether it passes no entry, the address its entry would have, or the one a removed entry had. The program takes the account at that address for an entry only if the program owns it and it is a `CreatorEntry`.
- **The client picks the prize's entry:** the mint's own `Mint` entry if it has one, and else its collection's `Collection` entry (registries §5). An entry that doesn't exist fails with Anchor's `AccountNotInitialized`.
- **What a `Collection` entry reads.** The collection that the prize's Token Metadata names, and its verified flag. A key that anyone can write into their own metadata is no membership, so a look-alike has an error of its own. A token without Token Metadata is of no collection.
- **The verified flag is Token Metadata's word, and all the program asks.**
  - Token Metadata sets it when the update authority of the collection's NFT verifies a prize into the collection.
  - It also copies it onto every edition printed from a verified NFT. So a print is admitted like the NFT, and whoever holds that NFT prints one alone, as far as its print supply goes.
  - Whether a collection's NFTs can be printed is for the authority to weigh before it lists the collection (registries §7c). A print that should be a prize where its collection isn't listed gets a `Mint` entry.
- **An NFT is a mint with one token and no decimals.** The program doesn't ask who may mint more of it. Whoever verifies a token into a collection vouches for it, as the authority vouched for the collection (registries §7c).
- **A `Mint` entry asks nothing more of the mint.** It admits an NFT, or any amount of a fungible token, with or without Token Metadata. Whether the token is one to give away, its freeze authority included, was the authority's call when it listed the mint (registries §7c).
- **A SOL prize is wrapped SOL:** a `Mint` entry for the native mint. The escrow then holds the prize as lamports, on top of its rent.
- **The nonce is the creator's own number for the raffle:** any `u64`. With the creator it makes the raffle's address, so the address is known before the raffle exists, and a creator uses a nonce once at a time. `raffles-gm` derives it from the period, which makes its create for a period idempotent ([account model](account-model.md), section 2).
- **A raffle exists only with its prize in escrow and its draw paid for** (spec E-C4, E-C9). When the prize or the fee doesn't move, the Raffle and the escrow that Anchor had created are gone with the failed instruction.
- **The escrow is the Raffle's associated token account.** Only the program signs for a Raffle, so nothing else moves what the escrow holds. Anyone can create it before the raffle exists, and send tokens to it. Neither is an obstacle, and the tokens aren't the prize: `prize_amount` is what the creator put up.
- **A programmable NFT can't be a prize yet.** Its token account is frozen, and only Token Metadata's own transfer moves it (registries §11, Q1). The create fails with the Token program's error 17.
- **The cap is the raffle's own, and the rest is a copy of `Config`** (spec D14, D6).
  - The raffle keeps the membership rules, the Full Gang bonus and the duration bounds that `Config` holds when the create runs. Nothing reads them from `Config` for this raffle again: a later `update_config` reaches the raffles created after it (section 5).
  - The cap is the one its creator sets, 1 to `Config.entry_cap` (spec E-A4). A GM raffle takes 1.
- **The terms are checked against `Config`, and the rules document against the terms.**
  - The document is written before the create, which carries its hash. It gives the end time, the cap, the bonus and the title (rules §4), and the creator states the same in the terms.
  - The program checks the terms against `Config` as it is when the create runs, and against nothing else. A create that states a cap, a bonus or an end which `Config` doesn't allow fails, and the creator publishes the rules again.
  - That closes one gap: a `Config` whose cap or bonus changed between the document and the create. A raffle that took either from `Config` without stating it would then have a number that neither its document nor its create gave, and only a cancel would end it (spec E-I7). It is why the terms state the bonus, which a creator doesn't choose, and always state the cap.
  - A change of `Config` doesn't fail every create that follows it. Terms that the changed `Config` still allows pass, and the raffle has the end, the cap and the bonus they state: a cap of 2 passes under a `Config` cap of 10, and under one of 9.
  - It doesn't make the document right. The program can't read it: terms that `Config` allows pass, whatever the document behind the hash says. That the two agree is the generator's work, and the rules page checks the document against the chain (rules §3, §4).
- **The end is a time, not a duration.**
  - The document names the moment the raffle closes, so the create does too.
  - The program counts from the cluster time at which the create runs: the end is `min_duration` seconds away at the least and `max_duration` at the most (spec E-C3).
  - A create that waits for its signatures, as a vault transaction does, fails once its end is closer than the shortest duration.
  - `end_ts` never moves afterwards, not even under a pause.
- **Rules, title and description.**
  - `rules_uri` is 1 to 96 bytes, and `rules_hash` isn't all zero (spec E-C8). The program reads neither. The generators write `ar://<id>`, 48 bytes, and the rules page refuses anything else before it fetches (rules §2).
  - The title is 1 to 64 bytes. The Raffle keeps it, and the rules page checks the document's title against it.
  - The description is at most 100 bytes, and can be empty. No account keeps it: it is in the instruction's data and in `RaffleCreated`, where the indexer reads it (architecture §9, flag 1).
  - A length is in bytes of UTF-8, and the program reads no text: a blank title is a title.
- **The draw fee** (spec R14, E-C9).
  - The program moves it from the creator into the raffle's vault. No argument sets it, so no raffle exists that paid less for its draw.
  - It pays for three randomness requests that are all pending at once: for each, 500,000 lamports for the provider's fee and the rent of its request account, 749 bytes. On top comes the least the vault itself may hold. The rent is read from the Rent sysvar when the create runs (PIG-114 §3).
  - The draw fee is 15,515,720 lamports at today's rent ([account model](account-model.md), section 3). A request that is fulfilled returns most of its rent to the vault, and `close_raffle` returns what the vault then holds to the creator.
  - The vault is a system account without data at `[b"vault", raffle]`, and only the program signs for it. Its address is known before the raffle exists. Lamports that someone sent there are no obstacle, and aren't the fee: the creator pays the whole fee on top, and `draw_fee_lamports` is what the creator paid.
  - The fee is counted once, at the create's prices: the rent of that moment, and the program's constant for ORAO's fee. A request is paid at the rent and at ORAO's fee of its own moment. Once either has risen, the vault pays for fewer than three pending requests. At 6,960 lamports per byte, the rate before the last change, it pays for two, where three would need 5,186,920 lamports more.
  - So the fee is a budget, and no guarantee. Anyone can send the vault more. What a request does when the vault can't pay for it, and who then funds the vault, is the draw's to settle (section 9).
- **The creator pays 21,479,640 lamports** at today's rate: as rent 4,475,480 for the Raffle and 1,488,440 for the escrow, unless it exists, and the draw fee ([account model](account-model.md), section 3). `close_raffle` returns the rent and what the draw left of the fee. Lamports that someone sent to the Raffle's address or the escrow's are no obstacle: the creator pays what is missing of the rent.
- **What it pays must leave the creator empty, or with an account's own minimum:** 650,240 lamports at today's rate. A create that would leave it with less fails in the runtime, with `InsufficientFundsForRent` and no program's error. That holds for every account that pays a rent.
- **It fits one transaction.**
  - `create_raffle`'s data is 80 to 338 bytes: the discriminator, the two numbers and the terms.
  - The largest create, with both optional accounts, every string at its longest and the creator paying its own fee, is 939 bytes of the 1,232 a transaction has, and 991 with a priority fee: the two instructions that set a compute-unit limit and a price.
  - In the tests that create used about 58,400 compute units with each of its addresses found at the first try. A search for a bump tries 255 first, and each further try costs 1,500 units. The create searches for four of its addresses once, the creator's entry, the raffle, the vault and the prize's metadata, and for the escrow's three times over, between Anchor and the Associated Token program. That is seven further tries on average, about 10,500 units, and how many varies with the creator, the nonce and the prize: one create in 240 uses more than 100,000 units.
  - An instruction has 200,000 units by default. With the create at 70,000, well above what the tests see, that leaves the searches room for 80 further tries, which fewer than one create in thirty million needs. So a create needs no budget instruction, and a simulation sees its searches exactly.
- **A Squads vault creates like a wallet, with less room and less compute to spare.**
  - A DAO Drop is the authority's own raffle: one vault transaction lists the prize with `allowlist_add` and creates the raffle (registries RD5). A partner's vault creates with its entry, like any wallet of the registry.
  - A vault transaction's message is the data of the transaction that creates it, so a create has less room there than in a wallet's own transaction. That is what the description's limit comes from.
  - With every string at its longest, a partner's largest create makes a `vault_transaction_create` of 1,225 bytes, and a DAO Drop's two instructions one of 1,213. Both are counted as the tests send them: signed by the member that proposes and by a separate fee payer. A member that pays its own fee sends 96 bytes less.
  - The tests send the proposal and its first approval in a transaction of their own. Next to the largest create they fit only when the member pays the fee itself, and then barely. Squads v4 also takes a message in pieces, through its transaction buffer, which the tests don't use.
  - The create runs inside Squads' one instruction, with Squads' own work on top. In the tests the transaction that executes it used about 105,000 to 145,000 units, and stays under the 200,000 that one instruction has by default.

### create_core_raffle

Creates a raffle whose prize is a Metaplex Core asset: `create_raffle` for a prize that has no mint (spec D22). It makes the Raffle the asset's owner and pays for the draw. Arguments: `nonce`, a `u64`, and `terms`, a `RaffleTerms` (section 4).

| # | Account | Writable | Signer | Is |
| ---: | --- | --- | --- | --- |
| 0 | `creator` | yes | yes | `Config.authority`, or a wallet with a `CreatorEntry`. It pays the Raffle's rent and the draw fee, and signs the prize over. |
| 1 | `config` | no | no | `Config` |
| 2 | `creator_entry` | no | no | Optional. The creator's `CreatorEntry`, at `[b"creator", creator]`. |
| 3 | `prize_entry` | no | no | The `PrizeEntry` that admits the prize: its collection's, of the kind `CoreCollection` |
| 4 | `raffle` | yes | no | The `Raffle`, at `[b"raffle", creator, nonce]`. Created here. |
| 5 | `vault` | yes | no | The raffle's draw-fee vault, at `[b"vault", raffle]`: a system account without data. Funded here. |
| 6 | `prize_asset` | yes | no | The prize: a Core asset of the entry's collection. The Raffle owns it from here on. |
| 7 | `prize_collection` | no | no | The asset's collection: the account at `prize_entry`'s `address` |
| 8 | `mpl_core_program` | no | no | Metaplex Core, `CoREENxT6tW1HoK8ypY1SxRMZTcVPm7R94rH4PZNhX7d` |
| 9 | `system_program` | no | no | |
| 10 | `event_authority` | no | no | The event authority |
| 11 | `program` | no | no | The raffles program |

**It fails** at the first of these that holds, in this order:

1. with Anchor's `InstructionDidNotDeserialize`, when the data doesn't read as the two arguments.
2. with Anchor's error for an account that isn't what its row says (section 1): `creator` didn't sign, `Config` or the `PrizeEntry` isn't there, the account in `vault`'s place isn't the system program's, or one of the two programs is another.
3. with Anchor's `ConstraintSeeds`, unless `raffle` is at the address of `creator` and `nonce`.
4. with the system program's error 0, "already in use", when the creator has a raffle with this `nonce`, whatever its prize.
5. with the system program's error 1, "insufficient funds", when the creator can't pay the Raffle's rent.
6. with Anchor's `ConstraintSeeds`, unless `creator_entry` and `vault` are each at the address their row gives, and `prize_entry` is at the address of its own kind and address.
7. with Anchor's `ConstraintAddress`, unless `prize_collection` is the account at `prize_entry`'s `address`.
8. with `Paused`, while the program is paused (section 5).
9. with `CreatorNotApproved`, unless `creator` is `Config.authority`, or the account at `creator_entry` is its `CreatorEntry`.
10. with `PrizeNotAllowlisted`, unless `prize_entry` admits `prize_asset`:
    - the entry is a `CoreCollection`'s
    - `prize_asset` is an account of mpl-core's that it keys as `AssetV1`, and its update authority is the collection at the entry's `address`
    - `prize_collection` is an account of mpl-core's that it keys as `CollectionV1`
11. with `PrizeUnknownPlugin`, when the asset or the collection has a plugin the program doesn't know.
12. with `PrizePermanentDelegate`, when either has a `PermanentTransferDelegate`, a `PermanentBurnDelegate` or a `PermanentFreezeDelegate`.
13. with `PrizeExternalPlugin`, when either has an external plugin.
14. with the error of the first rule that `terms` break, as for `create_raffle`.
15. with mpl-core's error, when the asset doesn't move: 26, `NoApprovals`, when `creator` isn't the one that may move it, and 9, `InvalidAuthority`, when the asset is frozen or its collection's royalties refuse the transfer.
16. with the system program's error 1, "insufficient funds", when the creator can't pay the draw fee.

Anchor does the first seven before the program runs, as for `create_raffle`. From 8 on the checks are the program's own, and 15 is mpl-core's.

**It writes** the Raffle as `create_raffle` does, every field of it, with the escrow kind `Core`, the asset's address as `prize_mint` and 1 as `prize_amount`. It has mpl-core make the Raffle the asset's owner, moves the draw fee from `creator` to `vault`, and emits `RaffleCreated`.

- **It is `create_raffle` in everything but the prize.**
  - Who may create, the nonce, the terms, the copy of `Config`, the draw fee and its vault are that instruction's, and the same code does them: its section has each.
  - A creator's nonces are one series. A raffle of an asset and a raffle of a token are both at `[b"raffle", creator, nonce]`, so the two can't share a nonce.
  - The event is `RaffleCreated` for both. Its `escrow_kind` says which create it was, and its `allowlist_kind` is 2 here.
  - It takes no amount: an asset is one of a kind.
- **The asset leaves escrow by `claim_core_prize` or `reclaim_core_prize`** (PIG-82): to the winner, or back to the creator, and to nobody else (below). `close_core_raffle` closes the Raffle once the asset has left it (below).
- **The Raffle is the escrow.**
  - A Core asset has no token account. mpl-core keeps an asset's owner in the asset's own account, and the create has it write the Raffle's address there: mpl-core's `TransferV1`, signed by the creator (prize escrow §4).
  - Only the program signs for a Raffle. So nobody moves or burns the asset from then on: not the creator, and not the update authority of its collection.
  - Nothing is created for the prize, and mpl-core takes no fee for the transfer.
- **The client passes the asset, its collection and the collection's entry.** The entry is at `[b"prize", [2], collection]`. The IDL places neither the asset nor the collection, so a builder takes both from its caller.
- **What a `CoreCollection` entry admits.**
  - An asset whose update authority is `Collection(address)`: the collection the entry names. mpl-core writes that only with the signature of the collection's own update authority, or of an update delegate that the collection names. So it is mpl-core's word that the asset is of the collection, as the verified flag is Token Metadata's.
  - An asset that names the collection's address as a plain update authority is what anyone can make, and isn't of it.
  - A compressed asset isn't admitted: its account holds a hash, and no update authority to read.
  - `prize_collection` is the account at the entry's `address`, and no other. The create reads the collection's plugins there, so it has to be the entry's own.
  - An entry of another kind names a mint, and admits no asset.
- **A plugin that reaches an asset in escrow is refused** (spec E-C10). The asset's plugins and its collection's are both read: a collection's plugin holds for every asset of it.
  - **A permanent transfer, burn or freeze delegate.** Its authority moves, destroys or locks the asset whoever owns it. A permanent freeze delegate is refused whether or not it has frozen the asset yet.
  - **An external plugin, of any kind.** It gives an oracle or another program a say in what happens to the asset. A kind that only holds data is refused with the rest: the rule is that the asset and its collection have none.
  - **A plugin the program doesn't know.** mpl-core is upgradeable, and can come to write a plugin, or an authority, of a kind that this build can't read. Such a plugin could be the next permanent delegate, so it is refused until a release of the program knows it.
- **Every other plugin passes.**
  - The update authority's own, such as the `Royalties` that Piggy Gang's collection has, or `Attributes`: they change what the asset says, and not who holds it.
  - The owner's own, whoever the creator handed them to: a `TransferDelegate`, a `BurnDelegate` or a `FreezeDelegate` that hasn't frozen the asset. mpl-core gives an owner's plugins to the new owner with the asset. After the create they are the Raffle's, which hands out nothing (prize escrow §3).
  - `PermanentFreezeExecute`, which is permanent and no delegate. It keeps the asset's owner from acting through the asset, and has no say in a transfer or a burn.
- **A permanent delegate can't appear later.** mpl-core takes one only where it creates an asset or a collection, and moves no asset into a collection that has one. So that part of the check holds for as long as the raffle does (prize escrow §3).
- **What mpl-core refuses itself.** The create fails with mpl-core's error, and nothing of it stays (spec E-C4).
  - The creator isn't the asset's owner: error 26. mpl-core moves an asset for its owner, or for a delegate the owner named.
  - The asset is frozen: error 9. Thawed, it is a prize.
  - The royalties of its collection refuse the transfer: error 9. A rule set lists the programs that an asset may move between, or may not. mpl-core asks it about the program that owns the sender and about the one that owns the receiver: a creator's wallet is the system program's, and a Raffle is this program's. So an allow list has to name both, and a rule set that lets an asset into escrow lets it out to a wallet again (prize escrow §5).
- **What the update authority of the collection can still do** (prize escrow §5, spec E-S10).
  - It can block the prize, as a token's issuer can freeze an escrow: it can add an oracle that refuses a transfer, or change the royalties' rule set so that it refuses this program. The claim and the reclaim then fail until the block lifts (`claim_core_prize`, below).
  - It can also move the asset into another collection of its own, or out of any. That blocks nothing: the claim and the reclaim pass the collection that the asset names by then, or none.
  - It can't take the prize. It moves and burns nothing, before or after any of that, and it gets no permanent delegate onto the asset or its collection.
  - That is what the mpl-core that mainnet runs today does, which the tests run: it takes an oracle only to refuse, and no lifecycle hook at all. An mpl-core that took a plugin which approves a transfer would let whoever adds one take an escrowed asset (section 9).
  - So the authority vouches for a Core collection's update authority when it lists the collection, as it does for a token's issuer (registries §7c). For Piggy Gang that is the team's own key.
- **A collection is read at every create,** and not when it is listed. One that gains an external plugin admits no further prize, and the raffles that hold its assets run on.
- **An asset sent to a Raffle's address isn't its prize.** A Raffle's address is known before the raffle exists, and anyone can make it an asset's owner. The prize is the asset the create names, which its creator signs over. Nothing moves any other asset out again (`claim_core_prize`, below).
- **The creator pays 19,991,200 lamports** at today's rate: 4,475,480 for the Raffle, and the draw fee ([account model](account-model.md), section 3). That is a token prize's cost less the escrow's rent. What it pays must leave the creator empty or with an account's own minimum, as for `create_raffle`.
- **It fits one transaction.**
  - `create_core_raffle`'s data is 72 to 330 bytes: `create_raffle`'s without the amount.
  - The largest create, with the creator's entry, every string at its longest and the creator paying its own fee, is 832 bytes of the 1,232 a transaction has, and 884 with a priority fee.
  - In the tests it used about 45,000 to 50,000 compute units, mpl-core's transfer included.
- **A Squads vault raffles an asset it owns.**
  - A DAO Drop of a pig is one vault transaction: the `allowlist_add` for the pig's collection, unless it is listed, and the `create_core_raffle` (registries RD5). The vault owns the asset itself, and signs it over inside the vault transaction.
  - With every string at its longest, a partner's largest create makes a `vault_transaction_create` of 1,118 bytes, and a DAO Drop's two instructions one of 1,138: about a hundred bytes less than a token prize takes.
  - In the tests the transaction that executes one used about 85,000 to 110,000 compute units.

### claim_entries

Enters a batch of the signer's NFTs in a raffle, while the raffle is live: an entry for each NFT, while the wallet has allowance under the raffle's cap, and the Full Gang bonus for the full set. Argument: `rule_indexes`, a `Vec<u8>` with one byte per NFT: the place of the membership rule that the NFT is claimed under, among the raffle's three.

| # | Account | Writable | Signer | Is |
| ---: | --- | --- | --- | --- |
| 0 | `wallet` | yes | yes | The wallet that holds every NFT of the claim. It pays the rent of its position and of the receipts. |
| 1 | `config` | no | no | `Config` |
| 2 | `raffle` | yes | no | The `Raffle` to enter, at `[b"raffle", creator, nonce]` of its own creator and nonce |
| 3 | `entry_position` | yes | no | The wallet's `EntryPosition` in the raffle, at `[b"position", raffle, wallet]`. Created here, unless it exists. |
| 4 | `system_program` | no | no | |
| 5 | `event_authority` | no | no | The event authority |
| 6 | `program` | no | no | The raffles program |

- **Each NFT's accounts follow these seven,** in the order of `rule_indexes`. None of them signs. The kind of an NFT's rule says which accounts it brings ([account model](account-model.md), section 5), and its receipt comes last:

  | `kind` | `RuleKind` | The NFT brings |
  | ---: | --- | --- |
  | 0 | `TmCreator` | The wallet's token account for the NFT, then Token Metadata's account for the NFT's mint, then the NFT's `EntryReceipt` |
  | 1 | `CoreCollection` | The asset, which is mpl-core's account for the NFT, then the NFT's `EntryReceipt` |

- **The receipt is the account at `[b"receipt", raffle, nft]`,** passed as writable: the claim creates it. `nft` is a Token Metadata NFT's mint, which its token account names, or a Core asset's own address. An NFT's other accounts are only read.
- **The mint isn't passed.** The rule reads nothing of it, and the token account names it (PIG-133 §6).
- **Nor is a Core asset's collection.** The asset names it, and a claim reads nothing of the collection's own account (below).

**It fails** at the first of these that holds, in this order:

1. with Anchor's `InstructionDidNotDeserialize`, when the data doesn't read as `rule_indexes`: it stops short of the count, or of the indexes the count announces.
2. with Anchor's error for an account that isn't what its row says (section 1): `wallet` didn't sign, `Config` isn't there, the account at `raffle` isn't a `Raffle` of the program's, or the account in the system program's place is another program.
3. with Anchor's `ConstraintSeeds`, unless `entry_position` is at the address of `raffle` and `wallet`.
4. with the system program's error 1, "insufficient funds", when the wallet has no position in the raffle yet and can't pay the rent of one, and with Anchor's `ConstraintRentExempt`, when it has one that holds less than a position's rent is by now.
5. with Anchor's `ConstraintMut`, unless a position that exists is passed as writable, and then unless `wallet` is.
6. with Anchor's `ConstraintSeeds`, unless `config` is at its one address, and then unless `raffle` is at the address of its own creator and nonce.
7. with Anchor's `ConstraintMut`, unless `raffle` is passed as writable.
8. with `Paused`, while the program is paused (section 5).
9. with `RaffleNotLive`, unless the raffle is Active and the cluster time is before its `end_ts` (spec E-E6).
10. with `CreatorCannotEnter`, when `wallet` is the raffle's creator (spec E-E12).
11. with `EmptyClaim`, when `rule_indexes` is empty.
12. with `EntryCapExceeded`, when the claim has more NFTs than the wallet's allowance: the raffle's `entry_cap`, less the entries the wallet has claimed in the raffle (spec E-E1). One claim goes past it: the one that completes the Full Gang set, where every rule index is 0, 1 or 2 and each NFT past the allowance is the claim's only one of a collection that the wallet hasn't entered (spec E-E16).
13. for each NFT, in the claim's order:
    1. with `InvalidRuleIndex`, unless its rule index is 0, 1 or 2.
    2. with Anchor's `AccountNotEnoughKeys`, when the claim has fewer accounts left than the kind of its rule takes: three for a Token Metadata NFT, two for a Core asset.
    3. for a Token Metadata NFT:
        1. with `InvalidTokenAccount`, unless the first of the three is a token account of the classic Token program.
        2. with `NftNotHeld`, unless that account is `wallet`'s own and holds exactly one token.
        3. with `NftDelegatedOrFrozen`, when the account is frozen, or has a delegate that can move the token.
        4. with `InvalidNftMetadata`, unless the second is Token Metadata's account for the mint that the token account names.
        5. with `MembershipRuleNotMet`, unless that metadata has the rule's update authority, the rule's symbol, and the rule's creator among its creators, verified, and isn't a print's.
    4. for a Core asset:
        1. with `InvalidCoreAsset`, unless the first of the two is mpl-core's, keyed as `AssetV1`, with its base record whole.
        2. with `NftNotHeld`, unless `wallet` is the asset's owner.
        3. with `NftUnknownPlugin`, when the asset has a plugin the program doesn't know.
        4. with `NftDelegatedOrFrozen`, when a freeze delegate of the asset's own has frozen it, when its `TransferDelegate` is in the hands of an address or of the update authority, or when it has a `PermanentTransferDelegate` in anybody's hands.
        5. with `MembershipRuleNotMet`, unless the asset's update authority is the rule's collection.
    5. with Anchor's `ConstraintSeeds`, unless the last of its accounts is at the address of the NFT's receipt in the raffle.
    6. with `NftAlreadyEntered`, when that receipt exists (spec E-E3, E-E9).
    7. with Anchor's `ConstraintMut`, unless the receipt is passed as writable.
    8. with the system program's error 1, "insufficient funds", when the wallet can't pay the receipt's rent.
14. with `ClaimAccountsLeftOver`, when accounts are left after the last NFT's.
15. with `RaffleFull`, when the raffle's `total_entries` or its `open_entry_accounts` can't count what the claim adds (spec E-D9).

Anchor does the first seven before the program runs: it reads the arguments and the accounts, finds the position's address, creates the position at the wallet's cost unless it exists, and checks the rest. So a wallet that can't pay for its position gets the system program's error whatever the program itself would refuse, the pause included. From 8 on the checks are the program's own. Three of them give an error of Anchor's: `AccountNotEnoughKeys`, which names no account, and the two for a receipt, which name `entry_receipt`.

**It creates** an `EntryReceipt` for each NFT, and the wallet's `EntryPosition` unless it exists, all at the wallet's cost. **It writes:**

- each receipt: its bump, the raffle, the wallet and the NFT
- the position: with the wallet's first claim, its bump, the raffle and the wallet. With every claim, `entries_claimed` grows by the claim's NFTs, or by what the allowance had left where the claim goes past it, each NFT sets the bit of its rule in `collections_seen`, and the claim's range joins `ranges`. The claim that completes the Full Gang set sets `bonus_awarded`.
- the raffle: `total_entries` grows by the claim's range, which is the entries of its NFTs and the bonus where the claim adds it, and `open_entry_accounts` by the accounts the claim created. Nothing else of the raffle changes.

It emits `EntriesClaimed`, with the NFTs it entered, the range it added, how much of the range is the bonus, and what the position and the raffle then hold.

- **An NFT that passes its rule is entered** (PIG-144).
  - It gets its receipt, and is one entry of the wallet's, for as long as the wallet has allowance under the raffle's cap (below).
  - A claim's entries are one range of the raffle's entry indexes. It starts at the raffle's `total_entries`, and has an index for each entry: the NFTs', and behind them the bonus's, where the claim adds it.
  - So the ranges of all positions cover the indexes below `total_entries` once each. The draw picks one of them, and the position whose ranges hold it is the winner's ([account model](account-model.md), section 4).
- **An NFT enters a raffle once, whoever holds it** (spec §5, E-E3, E-E9).
  - The receipt is the mark: the account existing says that the NFT is entered. Only the program signs for its address, so nothing but a claim puts an account there.
  - The claim finds the receipt's bump itself, and takes none from its caller: with another bump the NFT would have a second address, and a second entry.
  - A claim that brings an NFT whose receipt exists fails with `NftAlreadyEntered`. That is a wallet's second claim with the NFT, the NFT twice in one claim, and the claim of whoever holds the NFT by then.
  - So selling a Piggy after entering it gives its buyer no entry in that raffle. The seller's entry stands, in the seller's name (spec E-E8).
  - Of two claims that race for one NFT, the second fails whole. The app says "this pig was just used", and rechecks its batch on the chain (spec §6).
  - Receipts are a raffle's own. The same NFT enters every raffle that is live, each once (spec E-E11).
  - An NFT is proved before its receipt is looked at. A wallet that no longer holds an entered NFT gets `NftNotHeld`, and not `NftAlreadyEntered`.
- **A receipt in another place is a malformed claim.**
  - An account that isn't at the address of the raffle and the NFT fails with Anchor's `ConstraintSeeds`, and a receipt that isn't writable with Anchor's `ConstraintMut`: what an account of the instruction's own gets at the wrong address, or without the flag (section 1). Both name the account `entry_receipt`.
  - Each NFT has its own. Another NFT's receipt, or this NFT's in another raffle, is at another address.
- **Lamports at a receipt's address are no obstacle,** nor at a position's (PIG-133 §6).
  - Anyone knows both addresses before a claim: the raffle's with the NFT's, and the raffle's with the wallet's. Anyone can send lamports to either.
  - A plain create fails on an address that holds any. One transfer of what an account without data has to hold, 650,240 lamports at today's rent, would keep an NFT out of a raffle for good, or a wallet.
  - The claim creates a receipt with the system program's `CreateAccountAllowPrefund`, and Anchor a position with the same instruction where its address holds lamports. The wallet pays what is missing of the rent, and what was sent stays the account's.
- **The cap is on what a wallet entered** (spec D1, E-E1, E-E2).
  - A wallet's allowance in a raffle is the raffle's `entry_cap`, less its position's `entries_claimed`.
  - A claim with more NFTs than the allowance fails whole, with `EntryCapExceeded`, before any of its NFTs is read, unless it is the one claim that completes the Full Gang set (below). Nothing of a claim is cut down to fit: the app reads the allowance, and builds a claim that fits.
  - The cap is the raffle's own: the one its creator set, at most `Config`'s when the raffle was created. A claim reads no cap of `Config`'s, so a later change of it reaches no raffle that exists (spec D14, E-A4). A GM raffle has a cap of 1.
  - The cap counts the entries a wallet claimed, and not the NFTs it holds. An NFT that an earlier holder entered is out of the raffle, and fails a claim that brings it. It takes nothing off the wallet's allowance: of ten pigs with three that their seller entered, a wallet enters seven, and then three more of its own (spec E-E2).
  - The cap is each wallet's. A holder with several wallets has an allowance in each, and each NFT still enters once.
- **The wallet's position** ([account model](account-model.md), section 4).
  - A wallet's first claim in a raffle creates it, and every later one finds it. Its address derives from the raffle's and the wallet's, so both clients place it ([releases](releases.md), section 2).
  - A wallet that claims in several transactions gains a range with each. Other wallets claim in between, so its ranges aren't one run (spec R4).
  - A position has room for eleven ranges. Each holds at least one entry of the cap, but for the one that is the bonus alone, and no raffle's cap is above ten: a position can't run out.
  - `collections_seen` has a bit for each of the raffle's three rules. An NFT sets the bit at its rule index, and a bit stays set: the position knows the collections a wallet entered, and not the ones it holds (spec E-E15).
- **A position that exists is held to the rent of the day.**
  - Anchor checks the balance of an account that it creates when needed against the Rent sysvar, with every claim, whether it has just created the account or found it.
  - A position holds the rent of the claim that opened it. Where the rent has dropped since, that is more than it needs, and nothing changes.
  - Where the rent has risen, the wallet's next claim in the raffle fails with Anchor's `ConstraintRentExempt`, which names `entry_position`, until the position holds the difference. Anyone can send it, in one transfer, since the runtime takes no credit that leaves an account short of its rent. At the rate before the last change the difference is 488,800 lamports.
  - A receipt is created at the rent of its own claim, and nothing reads its balance again. The entries a wallet has stand either way.
- **A raffle's creator can't enter it** (spec D10, E-E12).
  - A claim that `Raffle.creator` signs fails with `CreatorCannotEnter`, whatever it holds.
  - That is the one key, and nothing more. A creator enters another creator's raffle, and the config's authority every raffle it didn't create. The members of a multisig that creates raffles enter with their own wallets.
- **The Full Gang set adds the raffle's bonus, once** (spec D2, E-E7, PIG-145).
  - A wallet has the set once it has entered an NFT under each of the raffle's three rules: its position's `collections_seen` is then `0b111`.
  - The claim that brings the last of the three adds the bonus: `Raffle.full_gang_bonus` entries, behind the entries of its own NFTs, in the same range. It sets the position's `bonus_awarded`, and its event's `bonus_entries` says how much of the range the bonus is.
  - The bonus is evaluated with every claim, against those two fields of the position: the set is complete, and the bonus isn't in yet. So it comes once, with whichever claim completes the set: in one transaction or across many, days apart, in any order of the collections. No later claim adds it again, also not one that brings the whole set a second time.
  - The set is what the wallet entered in this raffle, and not what it holds (spec E-E15). A wallet that holds a pig of each collection and enters two of them has no bonus until it enters the third. A collection that it entered stays entered when the NFT is sold. An NFT that its seller entered completes nothing for its buyer: it is out of the raffle.
  - The bonus is the raffle's own: `Config`'s when the raffle was created, which the create's terms stated (`create_raffle`, above). A claim reads no bonus of `Config`'s, so a later change of it reaches no raffle that exists (spec D14, E-A2).
  - The bonus comes on top of the cap, whatever the cap is. `entries_claimed` counts the entries of the NFTs and not the bonus, so a wallet has `entry_cap + full_gang_bonus` entries at the most: 13 under the spec's 10 and 3, and 4 in a GM raffle, whose cap is 1.
  - The bonus is entries and no account: it costs a wallet nothing.
  - The bonus is each wallet's, like the cap. A holder with a full set in each of two wallets has the bonus in both, and each NFT still enters once.
  - A raffle's cap and its bonus fit one range's count. `Config` holds its own two to that, and a raffle's cap is at most its config's (section 4). A claim still adds them with checked arithmetic, and would fail with `InvalidFullGangBonus` on a raffle that no create can write.
  - A raffle whose bonus is zero has a set all the same. The claim that completes it sets `bonus_awarded`, and adds nothing.
- **A wallet at its cap still completes the set** (spec E-E16).
  - Otherwise a wallet that filled its cap with one collection could never have the bonus.
  - The claim that completes the set is the one claim that can have more NFTs than the wallet's allowance. As many of its NFTs as the allowance has left are entries. Each of the others has to be a completing one: the claim's only NFT of a collection that the wallet hasn't entered.
  - A completing NFT past the allowance is proved like any other, and gets its receipt. It is no entry: `entries_claimed` stays at the cap. A wallet with no allowance left gains a range that is the bonus alone.
  - Which of a claim's NFTs are the entries makes no difference to what the claim adds. So the order of a claim's NFTs makes none either.
  - Everything else past the allowance fails whole, with `EntryCapExceeded`. That is a claim that leaves the set short, such as an NFT of one of two collections that are missing. It is also a claim with an NFT to spare: a second one of a collection that completes the set, or one of a collection that the wallet has entered. No claim takes an NFT that is neither an entry nor needed for the bonus.
  - The check reads the claim's rule indexes and the position, before any NFT is read, like the cap's own.
  - So a wallet enters twelve NFTs in a raffle at the most: the ten of the cap, and two that complete the set. A claim of three completing NFTs has none for an entry, and a wallet without allowance has entered a collection.
  - A rule index that names no rule names no collection, and no NFT that a claim can enter: it completes nothing, and is no entry. A claim with one fails with `EntryCapExceeded` where it has more NFTs than the allowance, before any NFT is read, and with `InvalidRuleIndex` where it hasn't.
- **The spec's worked examples** (spec §5), under its cap of 10 and its bonus of 3. The tests run each row through the program:

  | A wallet | Per-NFT | Bonus | Total | It enters |
  | --- | ---: | ---: | ---: | --- |
  | holds 3 SOL Gang | 3 | 0 | 3 | The three |
  | holds 200 Piggy Gang | 10 | 0 | 10 | Ten of them. An eleventh is past the cap. |
  | holds 4 SOL Gang, 3 Girl Gang and 2 Piggy Gang | 9 | 3 | 12 | The nine. The claim with its first pig of the third collection adds the bonus. |
  | holds 120 SOL Gang, 40 Girl Gang and 40 Piggy Gang | 10 | 3 | 13 | Ten, and where those leave a collection out, a pig of it past the cap: twelve NFTs at the most |
  | entered 10 SOL Gang, then buys 1 Girl Gang and 1 Piggy Gang | 10 | 3 | 13 | The two, in one claim at the cap: no entry of their own, and the bonus |
  | holds 10 pigs, 3 of which their seller entered | 7 | 0 | 7 | The seven. The three are out of the raffle, and take nothing off its allowance. |

- **A Squads vault enters like a wallet.** A vault that holds an NFT signs the claim inside its vault transaction, and pays the two rents from its own balance. The position and the receipt name the vault, and the event is one level further down (section 7).
- **Two claims in one transaction are two claims.** The second finds the position that the first opened. An NFT that both name fails the second, and the transaction with it.
- **The wallet pays, and gets it back** (spec §9).
  - The wallet that signs pays the rent of every account its claim creates. No account names another payer ([account model](account-model.md), section 8).
  - At today's rent that is 2,504,440 lamports for a wallet's first NFT in a raffle, which is a position and a receipt, and 1,183,640 for each further one: 13,157,200 for ten ([account model](account-model.md), section 3).
  - `close_entry_accounts` returns each account's rent to the wallet it names, all of it (below).
  - A wallet that can't pay enters nothing: the system program's error 1. What a claim leaves it has to be nothing, or an account's own minimum, as for a create (`create_raffle`, above).
  - The transaction's fee is its payer's, which needn't be the wallet.
- **The raffle counts what a claim adds** (spec E-D9).
  - `total_entries` is where the next range starts, and what the draw picks below. `open_entry_accounts` is what `close_raffle` waits to see at zero.
  - Both are added to with checked arithmetic. A raffle that can't count a claim refuses it with `RaffleFull`, and stays as it was: a count that wrapped would hand out indexes that a wallet already holds.
  - 25,000 Piggies come nowhere near either count's `u32`.
- **The accounts it writes are passed as writable:** the wallet, the raffle and the position.
  - Where the position exists, one of them that isn't fails with Anchor's `ConstraintMut`.
  - Where the position is still to be created, the system program is asked to create it. For a wallet or a position that the claim can't write, that fails in the runtime, with `PrivilegeEscalation` and no number.
- **A claim's accounts close once the raffle is over** (PIG-147).
  - A raffle takes entries until its end, `request_draw` then requests its draw, `fulfill_draw` records its winner, and the winner claims the prize, or anyone returns it to the creator (below).
  - Once the raffle is Settled or Cancelled, or Drawn past its backstop, anyone closes its positions and its receipts with `close_entry_accounts`, and each one's rent goes back to the wallet that paid it (below).
- **A claim is checked against the raffle's own rules** (spec D14, E-A2). The raffle copied `Config`'s three rules when it was created. A claim reads those, and nothing of `Config` but the pause flag. Rules that the authority changes afterwards reach the raffles created after the change: an NFT that was a Piggy stays one in a raffle that exists, and one that became a Piggy isn't one there.
- **The claim names each NFT's rule** (holder-proof §5).
  - A rule's place among the three is its index. Under mainnet's rules 0 is SOL Gang's, 1 Girl Gang's and 2 Piggy Gang's.
  - The program checks an NFT against the rule at its index and against no other. It searches nothing.
  - A Piggy claimed under another collection's rule fails. The place of its rule is the bit it sets in the wallet's `collections_seen`, so the wrong rule would count it for the wrong collection.
  - The kind of the rule says how the NFT is proved, and so which accounts it brings. An NFT under a rule of the other kind is read as that kind's, and isn't one: a Core asset is no token account, and neither account of a Token Metadata NFT is an asset.
- **What makes a Token Metadata NFT a Piggy** (spec D19, holder-proof §4).
  - The rule's creator is among the metadata's creators with its verified flag set, at whatever place. Token Metadata sets that flag with the creator's own signature and with nothing else, so it is the one thing a look-alike can't have.
  - The metadata's update authority is the rule's, and its symbol is the rule's. Anyone can write a symbol, and hand an update authority to any address. The two prove nothing alone: they tell one creator's collections apart, SOL Gang from Girl Gang, and both from that creator's other pieces.
  - The symbol is compared as text: exactly, case included, without the zero bytes at its end. Token Metadata padded a symbol to ten bytes when the Piggies were minted, and doesn't promise to keep the padding.
  - Nothing else of the metadata is read: not the collection, which no Piggy has, nor the account's size, which is one of two (holder-proof §3). The program reads the account from its start through its token standard, each field where the lengths before it put it, and nothing after.
  - The program can't tell whether a rule names the Piggies. The authority vouches for that when it sets the rules (section 4). Whoever holds the creator's key can make a Piggy (holder-proof §4).
- **A print of a Piggy is no Piggy.**
  - The verified flag takes the creator's signature on the NFT itself. Token Metadata also copies an NFT's creators, their flags included, onto every edition that the NFT's holder prints from it. The holder prints alone, as far as the NFT's print supply goes, and names any address as the print's update authority: that address signs nothing.
  - So a print of a Piggy has the creator verified, the rule's update authority and its symbol, under a mint of its own. Counted as a Piggy, it would be one more for every edition its holder prints.
  - Token Metadata gives every print the token standard of an edition: `NonFungibleEdition`, or `ProgrammableNonFungibleEdition` for a programmable NFT's. A print's own update authority can't change that. The program refuses both, with `MembershipRuleNotMet`.
  - A Piggy has the standard `NonFungible`, or none: 5,024 of them were minted before Token Metadata had token standards (holder-proof §3). Both pass.
  - A Piggy whose master edition prints nothing has no print at all. Whether mainnet's can be printed is worth reading off the chain (section 9). The program doesn't rely on the answer.
- **The metadata is the mint's, without its address** (PIG-133 §6).
  - The claim isn't passed the mint, and derives no address.
  - The token account names the mint. The metadata is an account that Token Metadata owns, that it keys as a metadata account, and that names the same mint.
  - Token Metadata creates a mint's metadata at one address and writes the mint into it. So the three make the account that mint's metadata, and deriving the address would say nothing more.
  - A copy of a Piggy's metadata under another program fails with `InvalidNftMetadata`. So do another mint's metadata, another account of Token Metadata's, and what Token Metadata leaves of a burned NFT's metadata: one byte.
- **The wallet holds a Token Metadata NFT, and controls it alone** (spec §6, E-E4).
  - The token account is of the classic Token program, the signer's own, with exactly one token. Any token account of the wallet's counts, not only the associated one.
  - An NFT that was sold, or moved into a marketplace's escrow, is in somebody else's account. The wallet's own is empty or gone, and the claim fails with `NftNotHeld`.
  - An NFT that is listed or staked without leaving the wallet is still in the wallet's account. That account then has a delegate that can move the token, or is frozen. Such an NFT doesn't count, and fails with `NftDelegatedOrFrozen`.
  - The owner takes the delegate away with the Token program's `Revoke`, and claims: one transaction can do both. A frozen account has to be thawed first, by whoever froze it.
  - A delegate without an allowance moves nothing, and is no obstacle.
  - A programmable NFT's token account is frozen for as long as it exists, so none is claimed with. No Piggy is one (section 9).
  - NFTs in another wallet don't count. A claim's NFTs are checked against its signer (spec D12).
- **What makes a Core asset a Piggy** (spec D19, holder-proof §4).
  - Its update authority is `Collection(address)`: the collection that the rule names. mpl-core writes that only with the signature of the collection's own update authority, or of an update delegate that the collection names. So it is mpl-core's word that the asset is of the collection, as the verified flag is Token Metadata's word for a creator.
  - An asset that names the collection's address as a plain update authority is what anyone can make, and is no Piggy. Nor is an asset of another collection, whoever its update authority is.
  - A pig is one for as long as it is of the collection. The collection's update authority can move an asset into another collection of its own, or out of any, and the asset then fails its rule.
  - The asset is an account that mpl-core owns and keys as `AssetV1`, with its base record whole. A copy of a pig under another program fails with `InvalidCoreAsset`. So do the collection itself, a compressed asset, which is a hash, and what mpl-core leaves of a burned asset: one byte.
  - The program can't tell whether a rule names Piggy Gang. The authority vouches for that when it sets the rules (section 4). Whoever holds the update authority of the collection can make a Piggy, and so can an update delegate that it names in a plugin of the collection (holder-proof §4). Piggy Gang's collection has no such plugin.
- **The wallet owns a Core asset, and controls it alone** (spec §6, E-E4).
  - mpl-core keeps an asset's owner in the asset's own account, and that owner is the signer. An asset that was sold, or that a marketplace holds in escrow, names another owner there, and fails with `NftNotHeld`.
  - An asset that is listed or staked without leaving its owner is still its owner's. What a token account says with a delegate and a freeze, a Core asset says with plugins of its own. The policy is the token account's, and so is the error: an asset that is frozen, or that a delegate can move, fails with `NftDelegatedOrFrozen`.
  - **Frozen:** a `FreezeDelegate` or a `PermanentFreezeDelegate` of the asset's has frozen it. Its owner doesn't move the asset then, nor does a delegate that the owner named. Whoever holds the plugin thaws it: the owner, when it froze the asset itself, or the program that the owner handed the plugin to. While the asset is frozen, the owner can't take the plugin back.
  - **A delegate can move it:** the asset's `TransferDelegate` is in the hands of an address or of the update authority. mpl-core then moves the asset for that delegate, without its owner's signature. The owner takes the plugin back with mpl-core's `RevokePluginAuthorityV1`, and claims: one transaction can do both.
  - A `TransferDelegate` in its owner's own hands, or in nobody's, moves the asset for nobody else, and is no obstacle. mpl-core leaves the plugin with the owner after a revoke, and hands it to the new owner with the asset. Nobody but the owner takes it from there.
  - A freeze delegate that hasn't frozen the asset is no obstacle either, in whoever's hands. It locks nothing yet, and never moves an asset.
  - **The permanent delegates count too.** A `PermanentFreezeDelegate` that has frozen the asset is a freeze like the other. A `PermanentTransferDelegate` counts in anybody's hands, the owner's own included: it is the update authority's to hand out, so the update authority takes it back from whoever holds it, and mpl-core then moves the asset for it. Only in nobody's hands is it no obstacle, since nobody takes it back from there.
  - mpl-core takes a permanent delegate only where it creates an asset. So a pig without one never gets one, and no pig of Piggy Gang's has one (prize escrow §3).
  - Every other plugin is no obstacle. A burn delegate destroys an asset and moves none: nobody else comes to hold it, and an entry stands when its NFT is burned afterwards (spec E-E8). What the update authority holds, such as an asset's attributes, changes what the asset says, and not who has it.
  - A plugin the program doesn't know fails the claim with `NftUnknownPlugin`. mpl-core is upgradeable, and can come to write a plugin, or an authority, of a kind that this build can't read. Such a plugin could freeze the asset or hand it to a delegate, so the asset is refused until a release of the program knows it.
- **A claim reads a Core asset's own account, and no other account for it.**
  - The asset is read in place: its key, its owner and its update authority where holder-proof §4 has them, then the registry of its plugins, record by record, with mpl-core's own type for a record. Nothing is allocated at a length that the account gives.
  - The collection isn't among a claim's accounts. A collection can hold a `PermanentFreezeDelegate` or a `PermanentTransferDelegate` over every asset of it, and a claim sees neither: an asset of such a collection counts, frozen or within that delegate's reach as it may be.
  - So the authority vouches for a collection's own plugins when it names the collection in a rule, as it vouches for the collection itself (section 4). mpl-core takes a permanent delegate only where it creates a collection, so a collection without one never gets one. Piggy Gang's has its royalties and no other plugin (prize escrow §3).
  - A collection takes no `FreezeDelegate` and no `TransferDelegate`, and the update authority of a collection gives somebody's asset neither. So the two are on the asset, where its owner put them, or nowhere.
  - That is what the mpl-core that mainnet runs today does, which the tests run. Section 9 has what to read again when it changes.
  - External plugins aren't read. An oracle that refuses a transfer says so in an account of its own, which no claim brings.
  - Nor is a rule set of the collection's royalties. It names the programs an asset may move between (`create_core_raffle`, above), and says nothing of who has the asset.
- **One NFT that fails fails the claim** (spec §6). A claim is one instruction: nothing of a failed one stands, also for the NFTs before the one that failed. Their receipts are gone with it, and so is a position that the claim had opened.
- **A count past the program's memory fails without a number.** Borsh sets memory aside for the indexes that the count announces before it reads one, and a program has 32 KiB. Data that announces more indexes than that stops the program in the runtime, with `ProgramFailedToComplete`: nothing of the claim is read, and no claim that a transaction can hold comes near it.
- **A claim's accounts come out even with its NFTs.** One that is short of an NFT's account fails with Anchor's `AccountNotEnoughKeys`, like an instruction without one of its own accounts. One with accounts left over fails with `ClaimAccountsLeftOver`: an NFT that a claim brought and didn't name would otherwise be left out without a word.
- **It fits one transaction, as PIG-133 sized it.**
  - The sizes are of a claim as a wallet sends it: the wallet pays its own fee, and two instructions in front set a compute-unit limit and a price.
  - Such a claim is 400 bytes before its first NFT, and 100 for each Token Metadata NFT: three addresses, their three places in the instruction, and the rule index.
  - A Core asset is 67: two addresses, their places and the rule index.
  - That is PIG-133's rule with the 34 bytes of the event's two accounts: `400 + 100 × Token Metadata + 67 × Core ≤ 1,232` ([events](events.md), section 7).
  - The batch PIG-133 sized is 8 Token Metadata NFTs, which is 1,200 bytes of the 1,232 a transaction has. Its batch of the other kind is 12 Core assets, which is 1,204. Its mix takes SOL Gang, Girl Gang and Piggy Gang in turn, which is 6 Token Metadata NFTs and 3 Core assets: 1,201 bytes.
  - None of the three takes one more of its NFTs: not a ninth Token Metadata NFT, not a thirteenth Core asset, and not the mix's tenth, which is SOL Gang's. 5 of each kind are three bytes too many (PIG-133 §2, [events](events.md), section 7).
  - A wallet enters twelve NFTs in a raffle at the most: the ten of the cap, and two that complete the Full Gang set past it. Ten Core assets are one transaction, and ten Token Metadata NFTs two. No twelve need a third: the two that complete the set go with the rest of the second, or are a claim of their own behind ten that fit one.
  - A claim needs no lookup table (PIG-133 §3).
- **Its compute is its receipts, and no limit.**
  - In the tests a claim of 8 Token Metadata NFTs used about 67,700 compute units, one of 10 Core assets about 73,200, and the mix of 6 and 3, which completes the Full Gang set, about 71,700. That is with every address found at the first try, the two instructions in front included.
  - A claim costs about 21,400 units before its first NFT, of which opening the wallet's position is 2,400. A Token Metadata NFT adds about 5,800, and a Core asset 5,200. Most of either is the receipt: the search for its bump, its create and its write (PIG-133 §4.2). The cap and the bonus are a few hundred units of a claim.
  - The dearest claim that fits one transaction is eleven NFTs, under rules like mainnet's: 2 Token Metadata NFTs with 9 Core assets, ten for the cap and one that completes the set past it. It used about 79,600 units.
  - A search for a bump tries 255 first, and each further try costs 1,500 units. A claim searches for each receipt's bump, and Anchor for the position's with every claim. Half of all addresses need a second try, and one more is the average, so a claim costs 1,500 units more for each of its addresses on average: 8 Token Metadata NFTs about 81,200. How much more varies with the wallet and the NFTs.
  - One claim in 128 costs about 20 units on top. Anchor checks every instruction for an account that it writes back and was passed twice: it puts the addresses of the raffle and of the position into a hash set, and compares the two in full where their hashes share the set's 7-bit tag. That is the same for a wallet's every claim in a raffle, and a simulation sees it.
  - An instruction has 200,000 units by default, which covers every claim. A claim sets a limit all the same, since the priority fee is charged on it: what a simulation of the claim used, plus 10%. A simulation sees the searches exactly (PIG-133 §4.4).
  - Without a simulation, 150,000. The dearest claim has twelve addresses to find, and needs twelve further tries between them on average. The limit leaves it room for 40 further tries, which fewer than one claim in thirty thousand needs.
  - A raffle's creator picks its nonce, and with it the raffle's address, which every position and receipt of the raffle derives from. A nonce that was searched for gives one wallet's or one NFT's address a longer search. Each further try doubles the nonces to search through, so a few dozen tries are the most that anyone computes: tens of thousands of units for that one claim. It costs the claim compute, and never the entry, and a simulation sees it.
- **The clients place the position, and not the NFTs' accounts.** The IDL has the seven accounts of the table, and derives the position's address from the raffle and the wallet. A caller appends each NFT's accounts to the instruction that a client builds, in the claim's order: the NFT's own read-only, then its receipt, writable ([releases](releases.md), section 2).

### request_draw

Requests the randomness that an ended raffle's winner is drawn from, and moves the raffle to Drawing. For a raffle that is Drawing it asks again, once the retry timeout has passed and while none of ORAO's authorities has answered. Anyone sends it: no account signs. Argument: `slot`, a `u64`: the recent slot whose hash the request's seed mixes in.

| # | Account | Writable | Signer | Is |
| ---: | --- | --- | --- | --- |
| 0 | `config` | no | no | `Config` |
| 1 | `raffle` | yes | no | The `Raffle` to draw, at `[b"raffle", creator, nonce]` of its own creator and nonce |
| 2 | `vault` | yes | no | The raffle's draw-fee vault, at `[b"vault", raffle]`. It pays ORAO's fee and the rent of the request account. |
| 3 | `slot_hashes` | no | no | The SlotHashes sysvar, `SysvarS1otHashes111111111111111111111111111` |
| 4 | `vrf_network_state` | yes | no | ORAO's network state, `5ER1oENnV4srxYdAynUfRzWeQCPQaqMiAp4VqyMbSqnK`: its settings, with its fee and its treasury |
| 5 | `vrf_treasury` | yes | no | ORAO's treasury, which its network state names. The fee goes there. |
| 6 | `vrf_previous_request` | no | no | Optional. For a raffle that is Drawing, ORAO's request account for the raffle's `vrf_seed`: the latest request, which this one replaces, and which none of ORAO's authorities may have answered. A first request passes none. |
| 7 | `vrf_request` | yes | no | ORAO's request account for the request's seed, at `[b"orao-vrf-randomness-request", seed]` under ORAO. Created here. |
| 8 | `vrf_program` | no | no | ORAO VRF, `VRFzZoJdhFWL8rkvu87LpKM3RbcVezpMEc6X5GVDr7y` |
| 9 | `system_program` | no | no | |
| 10 | `event_authority` | no | no | The event authority |
| 11 | `program` | no | no | The raffles program |

**It fails** at the first of these that holds, in this order:

1. with Anchor's `InstructionDidNotDeserialize`, when the data doesn't read as `slot`: it stops short of its eight bytes.
2. with Anchor's error for an account that isn't what its row says (section 1): `Config` isn't there, the account at `raffle` isn't a `Raffle` of the program's, the one in `vault`'s place isn't the system program's, or one of the two programs is another.
3. with Anchor's error for the first account, in the table's order, that isn't at its address, or isn't passed as writable where its row says so: `ConstraintSeeds` for `config`, `raffle` and `vault`, `ConstraintAddress` for `slot_hashes` and `vrf_network_state`, and `ConstraintMut` for the five that a request writes.
4. with `Paused`, while the program is paused (section 5).
5. with `InvalidTransition`, unless the raffle is Active or Drawing: it is past its draw, or cancelled (spec E-D3).
6. for a raffle that is Active, the first request:
    1. with `RaffleNotEnded`, while the cluster time is before the raffle's `end_ts` (spec E-D3).
    2. with `RaffleHasNoEntries`, when the raffle's `total_entries` is zero (spec E-D1).
7. for a raffle that is Drawing, a later request:
    1. with `VrfRequestTooRecent`, until `VRF_RETRY_TIMEOUT_SLOTS` slots, which is 750, have passed since the raffle's `vrf_requested_slot` (spec E-D3, E-D4).
    2. with Anchor's `ConstraintAccountIsNone`, unless `vrf_previous_request` is passed, and with Anchor's `ConstraintSeeds`, unless it is at ORAO's address for the raffle's `vrf_seed`.
    3. with `VrfRequestFulfilled`, when a quorum of ORAO's authorities has answered that request.
    4. with `VrfRequestPartlyAnswered`, when one or more of them have answered it, short of a quorum (security finding F-3).
8. with `SeedSlotNotRecent`, unless `slot` is one of the 152 newest slots that the SlotHashes sysvar has a hash for.
9. with Anchor's `ConstraintSeeds`, unless `vrf_request` is at ORAO's address for the request's seed.
10. with `VrfRequestExists`, when that account exists: somebody has asked ORAO for the seed.
11. with what ORAO refuses, or the system program under it: ORAO's error 6009, `UnknownTreasuryGiven`, unless `vrf_treasury` is the treasury that ORAO's network state names, and the errors of a vault that can't pay (below).

Anchor does the first three before the program runs. From 4 on the checks are the program's own. The second check of a later request and the ninth give errors of Anchor's, which name `vrf_previous_request` and `vrf_request`, and 11 is ORAO's.

**It writes** the raffle. The first request writes the state Drawing and the cluster time as `draw_requested_at`, and every request its number as `vrf_requests`, the slot it runs in as `vrf_requested_slot`, and its seed as `vrf_seed`. Nothing else of the raffle changes: a later request leaves the state and `draw_requested_at` as they are. It has ORAO create the request account, pending, with the vault as its client, and take its fee from the vault into its treasury. It emits `DrawRequested`, with what the raffle then holds and the address of the request account.

- **Anyone requests a draw, and pays its transaction's fee and nothing else** (spec E-D2, R14).
  - No account of the instruction signs. Whoever sends the transaction pays its fee.
  - The crank sends it for each raffle that has ended (PIG-75). Where it doesn't, anyone else can: an entrant, the creator, or the raffle's page.
  - The raffle's vault pays ORAO: its fee, and the rent of the request account. The program signs for the vault, with `[b"vault", raffle]` and `Raffle.vault_bump`.
  - The creator funded the vault at the create, and pays nothing at the draw. Nor does an entrant.
  - The program's signature for the vault is ORAO's to use within the request, so the vault is ORAO's to charge. It holds the draw fee and nothing else of the raffle's: the prize is the Raffle's own, which signs nothing here.
- **A draw opens at the raffle's end, for a raffle with an entry** (spec §7, E-D1, E-D3).
  - The end is `end_ts`, to the second: the second at which a claim is too late is the one at which a request is in time (spec E-E6).
  - Nothing lapses. A raffle whose draw nobody requested at its end is requested whenever somebody does, and `draw_requested_at` is the time of the request, not of the raffle's end.
  - A raffle without an entry has nobody to draw. Its prize returns to its creator instead, which is `reclaim_prize`'s (below). The two never both apply: one entry draws, and none reclaims (spec R17).
- **A raffle's draw opens once** (spec E-D3).
  - The first request moves the raffle to Drawing, and only an Active raffle takes one. A raffle that is Drawn, Settled or Cancelled takes no request: `InvalidTransition`.
  - A second request finds the raffle Drawing, and fails with `VrfRequestTooRecent` until the retry timeout has passed since the first, whatever slot it names. It costs the vault nothing.
  - The entries are final from the first request on: `claim_entries` takes an Active raffle and no other.
- **A request that ORAO doesn't answer is asked for again** (spec E-D4).
  - Once `VRF_RETRY_TIMEOUT_SLOTS` slots have passed since the slot that the raffle's latest request ran in, its `vrf_requested_slot`, anyone sends `request_draw` again. That is 750 slots: five minutes at 400 ms a slot. On devnet ORAO answered in a median of 7 slots, and in 131 at the slowest (PIG-114 §2.2), so a request that has waited 750 has most likely been dropped.
  - The later request is the raffle's next: its number is `vrf_requests` plus 1, it names a slot of its own time, and its seed is another one, whose request account has to be new like the first's. The raffle stays Drawing, with the new request's number, slot and seed, and the draw takes the new seed's answer and no other (`fulfill_draw`, below).
  - It takes the latest request's account, `vrf_previous_request`: ORAO's request account for the raffle's `vrf_seed`, which the program derives itself. It reads ORAO's request there with ORAO's own type, as `fulfill_draw` does, and asks again only while none of ORAO's authorities has answered it.
  - An answer that is out stands (PIG-114 §3). Once a quorum of ORAO's authorities has answered the latest request, a later request fails with `VrfRequestFulfilled`, however long after the timeout, and anyone records the winner with `fulfill_draw`. Otherwise whoever didn't like the winner could ask again, and drop it.
  - So does an answer on its way (security finding F-3, PIG-449). ORAO's randomness is the XOR of a quorum's answers, and each authority answers in a transaction of its own. Whoever sees the answer that completes the quorum before it lands, a slot's leader or an RPC node that it passes through, knows the winner it draws. A later request let through then could land ahead of that answer, for a second draw, as often as ORAO is that slow. So once one or more of ORAO's authorities have answered the latest request, short of a quorum, a later request fails with `VrfRequestPartlyAnswered`, however long after the timeout. The answers so far reveal nothing, since the others are still to come.
  - That costs little. A request with some answers waits for the rest of the quorum, which a new request would need just as much (PIG-114 §2.5). Where the quorum never completes, the break-glass cancel takes the raffle: answers short of a quorum don't stop it (`cancel_raffle`, below).
  - The request it replaces stays with ORAO. ORAO may still answer it, and the rent that the answer frees comes back to the vault, but the draw never reads that answer.
  - `draw_requested_at` stays the first request's: the break-glass delay counts from it (`cancel_raffle`, below). So a later request, which anyone can send, never holds the delay back.
  - The retry timeout counts from the latest request, so each request waits for its own. A pause blocks a later request like the first, and moves no clock: the timeout counts on through the pause (section 5, spec E-D10).
  - Asking again helps where ORAO dropped a request. It doesn't where one of ORAO's authorities is down: a new request needs the same ones (PIG-114 §2.5). That is what the break-glass cancel is for.
  - A first request replaces nothing, and passes no previous request: the program's own address in that place, Anchor's none. An account passed there anyway isn't read.
  - Every attempt is on the chain: a `DrawRequested` for each, with its number, and an account of ORAO's.
- **The randomness is ORAO's** (PIG-114).
  - ORAO VRF keeps a request in an account of its own, at the address of the request's seed. Its authorities each sign the seed. Once enough of them have, the account holds the XOR of their signatures: 64 bytes, which the winner is drawn from (`fulfill_draw`, below).
  - The request account is the draw's proof. `DrawRequested` names it as `vrf_request`, and anyone can read it, with the transactions in which ORAO's authorities answered.
  - A draw is as fair as ORAO's authorities are honest. An authority that wanted a particular result could sign to get it, and the program can't tell (PIG-114 §2.5). Nothing about a request changes that.
  - Only they could work out an answer before a request exists, and only from the moment its slot's hash does (below).
  - Switchboard On-Demand, which the spec decided on, shut down in September 2026 (section 8).
- **The seed is the raffle's own for the request.**
  - It is `sha256(b"raffle-draw", raffle, vrf_requests, slot hash)`: the prefix `b"raffle-draw"`, which is `VRF_SEED_PREFIX`, the raffle's address, the request's number as a little-endian `u32`, and the 32-byte hash of the slot that `slot` names. The number is `vrf_requests` as the request leaves it: 1 for the first, and one more for each later one.
  - That is `Raffle::draw_seed`. A caller derives the request account from it, so the recipe is part of the interface.
  - The prefix makes it this program's seed for a draw. The raffle and the number make it this request's: no other raffle has it, and nor has a later request of this one.
  - The slot's hash makes it a seed that didn't exist until that slot ended (below).
  - ORAO refuses a seed that is all zero. No sha256 comes to that in practice, and a request with one would fail in ORAO, like any that ORAO refuses.
- **The slot's hash is no randomness.**
  - Nothing is drawn from it. The winner comes from what ORAO answers for the seed, and the hash only says which seed that is.
  - It is there so that nobody knows the seed ahead. A seed made of the raffle and a number alone is known from the create on. Anyone could ask ORAO for it while the raffle still takes entries, read the answer, and enter with the winner in view.
  - With the hash of a recent slot in it, a seed exists for 152 blocks at the most before its request lands: about a minute.
  - It also keeps a later raffle at the same address, whose requests are numbered from 1 again, on seeds of its own ([account model](account-model.md), section 2).
- **The caller names the slot, among the 152 newest.**
  - The SlotHashes sysvar has an entry for each of the last 512 blocks: the slot, and the hash of its block. A request names a slot of the 152 newest entries, and the program reads its hash from the sysvar itself, at the sysvar's own address.
  - The caller has to name it. The request account is at the seed's address, and a transaction lists its accounts before it runs: whoever builds it has to know the hash by then.
  - No client knows the newest hash of the slot its transaction lands in. A read of the chain shows the hashes up to the slot before the one it read, and a transaction built on it lands in a later slot, where the sysvar has a newer entry (section 8).
  - The window is as long as the blockhash of the read that named the slot is good for. A block takes a transaction while its blockhash is one of the 151 newest: of ages 0 to 150, where 0 is the block before it. A read at a block gives that block's blockhash, with the block's SlotHashes, whose newest entry is the block before. So a read's newest slot is the 152nd newest entry in the last block that takes the read's blockhash.
  - A request that names the newest slot of a read, with the same read's blockhash, lapses with its transaction, and not before: also one that a person signs in a wallet, long after it was built. On a local validator, a blockhash read at `processed` was taken up to 151 blocks after the read, one past the `lastValidBlockHeight` that the RPC gave with it.
  - The window counts blocks, and not slot numbers. A slot in which no block was made has no hash, and can't be named, and nor can the slot that the request itself runs in.
  - A caller that names an older slot of the window gains nothing by it: it knows the answer to none of them (below).
- **The request account has to be new.**
  - Anyone can ask ORAO for any seed at its own cost, a raffle's next one among them, and see what ORAO answers.
  - A raffle that took such a request for its own would be bound to randomness that somebody may know. Whoever sent the `request_draw` could have looked first, and named another slot where it didn't like the winner.
  - So a request account that exists fails the request with `VrfRequestExists`, pending or answered, and the raffle stays as it was. The next request names another slot, which makes another seed.
  - A raffle is therefore only ever bound to a seed that ORAO has no request for. ORAO takes a seed once and closes no request, so nobody gets a second answer to one.
  - Asking ORAO for a raffle's seeds ahead of it only delays the draw. Each one costs its sender ORAO's fee, and a request account's rent for good. A seed can't be asked for before its slot has ended, so nothing can be prepared, and one `request_draw` that lands first ends it.
  - The program derives the request account's address itself, with the bump that `find_program_address` gives. An account elsewhere fails with Anchor's `ConstraintSeeds`, which names `vrf_request`.
  - Lamports at the address are no obstacle. Anyone can send some there, which is no request: ORAO still creates the account, and the vault pays what is missing of its rent.
- **What a request costs, and what comes back.**
  - At today's rent and ORAO's fee on mainnet, a request takes 4,955,160 lamports out of the vault: 500,000 for ORAO's fee, and 4,455,160 for the rent of the request account, which is 749 bytes while it is pending.
  - ORAO's answer shrinks the account to 137 bytes, and returns 3,108,960 of them to the vault: ORAO names the vault as the request's client.
  - So a draw that ORAO answers costs its creator 1,846,200 lamports: the fee, and the rent that the request account keeps for good, since ORAO closes none. The rest of the draw fee returns with the close of the raffle (`close_raffle`, below).
  - A later request costs the same. The request it replaces keeps its whole rent until ORAO answers it, if ORAO ever does.
  - On devnet ORAO's fee is 300,000 lamports.
  - ORAO can also take its fee in a token of its own, into a treasury of that token, from token accounts that the payer brings. A request brings none, and pays in lamports: with the token's treasury in `vrf_treasury`'s place it fails in ORAO, and moves nothing.
- **A request is paid at the prices of its own moment.**
  - The draw fee was counted once, at the create's rent and at the program's constant for ORAO's fee (`create_raffle`, above). A request pays ORAO's fee as ORAO's network state has it, and the rent as the Rent sysvar has it, when it runs.
  - The program doesn't check that the vault can pay. ORAO and the system program take what a request costs. A check here would have to copy ORAO's fee and the size of its account, and could refuse a request that ORAO would take.
  - The fee was counted for three requests that are all pending at once: the first and two later ones, while none is answered. So the vault is short of its first only once a request costs about three times what it did at the create, and short of a fourth at the create's prices.
- **A vault that can't pay fails the request whole** (section 9).
  - Nothing of a failed request stays: the raffle is as it was, Active with nothing requested or Drawing with its latest request, and ORAO has no new request.
  - It fails in one of three ways, by what the vault is short of:
    - Of the request account's rent: with the system program's error 1, "insufficient funds". ORAO creates the account before it takes its fee.
    - Of ORAO's fee on top of that rent: in ORAO, with the runtime's `InsufficientFunds` and no number.
    - Of its own minimum: the vault would be left with less than an account may hold, and more than nothing. The runtime fails the transaction, with `InsufficientFundsForRent` and no program's error.
  - A vault that holds the fee and the rent to the lamport pays both and is gone, since an account can hold nothing. ORAO's answer brings it back.
  - Anyone can send the vault lamports, with a plain transfer. The request then goes through: the same one, while its slot is recent.
  - What the vault holds at the end is its creator's: the close of the raffle pays it all to the creator (`close_raffle`, below). So lamports that somebody else sends are a gift to the creator, and a shortfall is the creator's to cover: it has back what the draw doesn't spend. The crank sends none, and says how much is missing (section 9).
  - A later request is where a vault runs short: the request it replaces still holds its whole rent. At the create's prices the vault pays for two later requests, and the creator sends the vault what a third costs.
- **What follows a request** (PIG-146, PIG-152, PIG-82, PIG-147, PIG-153).
  - A raffle that is Drawing waits for ORAO's answer, and `fulfill_draw` then records its winner (below). Where the answer doesn't come, a later request asks again, and seven days after the first request the authority can cancel the raffle as stuck (`cancel_raffle`, below).
  - Once it is Drawn, its winner claims the prize within the claim window, and anyone returns it to the creator after that. A cancelled raffle's prize goes back too (below).
  - Once it is Settled or Cancelled, or Drawn past its backstop, anyone closes its entry accounts (`close_entry_accounts`, below). Once it is Settled or Cancelled, with its prize out and its entry accounts closed, anyone closes the raffle (`close_raffle`, below).
- **It fits one transaction.**
  - `request_draw`'s data is 16 bytes: the discriminator and the slot.
  - A request as anyone sends it, with the sender paying the fee, is 517 bytes of the 1,232 a transaction has, and 569 with a priority fee: the program's address takes the previous request's place.
  - A later request is 549 bytes, and 601 with a priority fee: 32 bytes more, for the latest request's account.
- **Its compute is one search, made twice, and a later request's one more.**
  - In the tests a request used about 33,100 compute units with the request account's address found at the first try, the two instructions of a priority fee included.
  - A search for a bump tries 255 first, and each further try costs 1,500 units. The program searches for the request account's bump, and ORAO searches for it again: 3,000 units for each further try, of which a request has one on average. How many differs from one seed to the next.
  - Nothing else of a first request is searched for. The raffle has its own bump and its vault's, and ORAO's network state is at a fixed address.
  - A later request searches for the latest request's address as well, once: 1,500 units for each further try of that one. In the tests a later request used about 35,100 compute units with both addresses found at the first try.
  - An instruction has 200,000 units by default, which covers a request. A sender sets a limit all the same, since the priority fee is charged on it: what a simulation of the request used, plus 10%. A simulation sees the search exactly.
  - Without a simulation, 100,000. That leaves room for 18 further tries, which fewer than one request in five hundred thousand needs. A later request has room for 16 further tries of the new request's address, with the latest one's on top.
- **The clients place eight of its accounts, and the caller three, or four for a later request.**
  - A caller passes the raffle, ORAO's treasury and the request account, with `slot`, and for a later request ORAO's request account for the raffle's `vrf_seed`. The IDL fixes or derives the others, and a builder places them. A builder that isn't given the previous request places the program's address there.
  - The treasury is the address that ORAO's network state names: the 32 bytes from offset 40 of that account's data.
  - The slot is one that the caller read from the SlotHashes sysvar: after the account's first 8 bytes, each entry is a slot as a little-endian `u64` and then its hash, the newest first.
  - The request account derives from the seed, which the IDL can't say. The Rust client has `draw_seed` and `pda::vrf_request`, and the TypeScript client `getDrawSeed` and `findVrfRequestPda` ([releases](releases.md), section 2).

### fulfill_draw

Records the winner of a raffle that is Drawing, from ORAO's answer to its latest request, and moves the raffle to Drawn. Anyone sends it: no account signs. It takes no argument.

| # | Account | Writable | Signer | Is |
| ---: | --- | --- | --- | --- |
| 0 | `raffle` | yes | no | The `Raffle` whose draw ORAO has answered, at `[b"raffle", creator, nonce]` of its own creator and nonce |
| 1 | `vrf_request` | no | no | ORAO's request account for the raffle's `vrf_seed`, at `[b"orao-vrf-randomness-request", vrf_seed]` under ORAO. The answer is in it. |
| 2 | `entry_position` | no | no | The winner's `EntryPosition`: the one whose ranges hold the winning entry, at `[b"position", raffle, wallet]` of its own wallet |
| 3 | `event_authority` | no | no | The event authority |
| 4 | `program` | no | no | The raffles program |

**It fails** at the first of these that holds, in this order:

1. with Anchor's error for an account that isn't what its row says (section 1): the account at `raffle` isn't a `Raffle` of the program's, or the one at `entry_position` isn't an `EntryPosition` of the program's.
2. with Anchor's error for the first account, in the table's order, that isn't at its address, or isn't passed as writable where its row says so: `ConstraintSeeds` and then `ConstraintMut` for `raffle`, and `ConstraintSeeds` for `entry_position`, unless it is at the address of the raffle and its own wallet.
3. with `InvalidTransition`, unless the raffle is Drawing: its draw isn't requested yet, or it has its winner, or it is cancelled.
4. with Anchor's `ConstraintSeeds`, unless `vrf_request` is at ORAO's address for the raffle's `vrf_seed`.
5. with `VrfRequestNotFulfilled`, unless that account is ORAO's request and a quorum of ORAO's authorities has answered it.
6. with `NotWinningPosition`, unless one of `entry_position`'s ranges holds the winning entry (spec E-D6).

Anchor does the first two before the program runs. From 3 on the checks are the program's own. The fourth gives an error of Anchor's, which names `vrf_request`.

**It writes** the raffle: the state Drawn, ORAO's randomness as `vrf_randomness`, the winning entry as `winner_index`, the position's wallet as `winner`, and the cluster time as `drawn_at`. Nothing else of the raffle changes, and no other account. It emits `WinnerDrawn`, with what the raffle then holds and the address of the request account.

- **Anyone records the winner, and pays its transaction's fee and nothing else** (spec E-D2).
  - No account of the instruction signs, and it creates none. Whoever sends the transaction pays its fee.
  - The crank sends it once ORAO has answered (PIG-75). Where it doesn't, anyone else can: an entrant, the winner, the creator, or the raffle's page.
- **One instruction is both halves of the draw** (spec §8).
  - The spec has a fulfil step, in which the provider delivers the randomness, and a finalize step, which passes the winner's position in the instruction that moves the raffle to Drawn.
  - With ORAO the first is ORAO's own: its authorities write their answer into the request account, and call nothing of the program's. So `fulfill_draw` reads the answer and takes the position, and the winner, `drawn_at` and Drawn land together (section 8).
- **The answer is ORAO's, to the raffle's latest request and to no other.**
  - The raffle's `vrf_seed` is its latest request's seed, and the request account is at ORAO's address for it: `vrf::find_request_address`, which the program derives itself. An account elsewhere fails with Anchor's `ConstraintSeeds`, which names `vrf_request`.
  - ORAO creates a seed's request at that address and nowhere else, and closes none. `request_draw` had ORAO create it there, new, so no answer existed before the raffle was bound to it (`request_draw`, above).
  - The program reads the account with ORAO's own type, behind ORAO's discriminator, and only where ORAO owns it.
  - Until a quorum of ORAO's authorities has answered, the request is pending and the instruction fails with `VrfRequestNotFulfilled`. The raffle stays Drawing, and a later try goes through. On devnet ORAO answered in a median of 7 slots, about 3 seconds, and in 131 slots at the slowest (PIG-114 §2.2).
- **The winning entry is the randomness's** (spec §8).
  - It is the first 8 of the randomness's 64 bytes as a little-endian `u64`, modulo the raffle's `total_entries`: `Raffle::winner_index`. The other 56 bytes aren't read.
  - The entries are final since the request: `claim_entries` takes an Active raffle and no other. A raffle that is Drawing has an entry, which its request needed.
  - The randomness is no slot's hash and no blockhash. The request's seed mixes in a slot's hash, and nothing is drawn from it (`request_draw`, above).
- **The modulo's bias is accepted** (spec E-D8).
  - Of the 2⁶⁴ values that the 8 bytes can take, each index below `2⁶⁴ mod total_entries` is drawn by one value more than each index above it.
  - So no index is likelier than another by more than one part in `⌊2⁶⁴ / total_entries⌋`: one in 737,869,762,948,382 for 25,000 entries, which is below 2⁻⁴⁹, and at most 2⁻⁴⁰ for up to 2²⁴ entries, which is 16,777,216.
  - There is no rejection sampling. The winners page can say the same (spec §8).
- **The position that holds the winning entry is the winner's, and the only one that passes** (spec E-D6, R18).
  - Each claim's range starts at the raffle's `total_entries` of that moment, so the ranges of a raffle's positions hold each index below `total_entries` once ([account model](account-model.md), section 4). One position holds the winning entry, in one of its ranges: its wallet's first claim's, a later one's, or the one that is the Full Gang bonus alone.
  - A position is at the address of its raffle and its own wallet. One of another raffle fails with Anchor's `ConstraintSeeds`, which names `entry_position`.
  - A position of the raffle that doesn't hold the entry fails with `NotWinningPosition`. Whoever sends the instruction has no choice: the randomness picked the entry, and the entry picks the wallet.
  - The winner is the position's `wallet`: the wallet that claimed the entry. An entry stays its claimer's when its NFT is sold or burned afterwards (spec E-E8).
  - The position is only read. Nothing reads its balance: its rent is its wallet's, which `close_entry_accounts` returns (PIG-147).
- **The winner's position is found from the index** (spec §8, R18).
  - A caller reads the raffle's `vrf_seed` and `total_entries`, then ORAO's request account for the seed. In a fulfilled request's data, byte 8 is 1, and the randomness is the 64 bytes from offset 73, after the client and the seed.
  - The winning entry is `winner_index` of the randomness and `total_entries`: the Rust client has `winner_index`, and the TypeScript client `getWinnerIndex` ([releases](releases.md), section 2).
  - The raffle's positions are the program's accounts of `EntryPosition`'s discriminator with the raffle at offset 9 ([account model](account-model.md), section 4). The winner's is the one whose ranges hold the entry. The indexer knows it from the `wallet` and the `range` of each `EntriesClaimed`.
- **A raffle has one winner.** Only a raffle that is Drawing moves to Drawn, so a second `fulfill_draw` fails with `InvalidTransition`, whatever it passes. So does one for a raffle whose draw isn't requested yet, and one for a raffle that is Settled or Cancelled.
- **A pause doesn't block it** (section 5). ORAO's answer is out once its authorities give it, and anyone can read it. An answer that is out stands: nobody can hold the winner back, the authority included, and wait for a break-glass cancel to take the raffle (PIG-152).
- **The claim window opens.** `drawn_at` is the cluster time of this instruction, and the winner has `CLAIM_WINDOW_SECS` from then on to claim the prize (`claim_prize`, below). The window counts from the draw and not from the raffle's end: a draw can finish long after the end ([account model](account-model.md), section 7).
- **It moves no lamports.** ORAO's answer shrank the request account to 137 bytes, and returned the rent it no longer needs to the vault, the request's client (`request_draw`, above).
- **It fits one transaction.**
  - `fulfill_draw`'s data is 8 bytes: the discriminator, and no argument.
  - A `fulfill_draw` as anyone sends it, with the sender paying the fee, is 310 bytes of the 1,232 a transaction has, and 362 with a priority fee.
- **Its compute is one search.**
  - In the tests it used about 15,100 compute units with the request account's address found at the first try, the two instructions of a priority fee included.
  - The program searches for the request account's bump: 1,500 units for each further try, of which an answer has one on average. How many differs from one seed to the next. The raffle and the position have bumps of their own, and the event authority's search costs the same every time.
  - An instruction has 200,000 units by default, which covers it. A sender sets a limit all the same, since the priority fee is charged on it: what a simulation used, plus 10%. A simulation sees the search exactly.
  - Without a simulation, 60,000. That leaves room for 20 further tries, which fewer than one answer in two million needs.
- **The clients place two of its accounts, and the caller three.**
  - A caller passes the raffle, the request account and the winner's position. The builders place the event authority and the program.
  - The IDL gives the raffle's and the position's seeds, which are their own fields: a caller has to read the accounts for them, so the builders can't place them. The request account derives from the raffle's `vrf_seed`: `pda::vrf_request` in Rust, and `findVrfRequestPda` in TypeScript ([releases](releases.md), section 2).

### cancel_raffle

Cancels a raffle for a reason, which the raffle keeps: before its draw is requested, or as the break-glass cancel of a draw that has been stuck for seven days. Only the authority sends it. Argument: `reason`, a `u8` that is a `CancelReason` ([account model](account-model.md), section 5).

| # | Account | Writable | Signer | Is |
| ---: | --- | --- | --- | --- |
| 0 | `authority` | no | yes | `Config.authority` |
| 1 | `config` | no | no | `Config` |
| 2 | `raffle` | yes | no | The `Raffle` to cancel, at `[b"raffle", creator, nonce]` of its own creator and nonce |
| 3 | `vrf_request` | no | no | Optional. For a raffle that is Drawing, ORAO's request account for the raffle's `vrf_seed`, at `[b"orao-vrf-randomness-request", vrf_seed]` under ORAO: the latest request, which the break-glass cancel finds unanswered by a quorum. A raffle whose draw isn't requested needs none. |
| 4 | `event_authority` | no | no | The event authority |
| 5 | `program` | no | no | The raffles program |

**It fails** at the first of these that holds, in this order:

1. with Anchor's `InstructionDidNotDeserialize`, when the data doesn't read as `reason`: it stops short of its byte.
2. with Anchor's error for an account that isn't what its row says (section 1): `authority` didn't sign, `Config` isn't there, or the account at `raffle` isn't a `Raffle` of the program's.
3. with Anchor's `ConstraintSeeds`, unless `config` is at its one address.
4. with `Unauthorized`, unless `authority` is `Config.authority`.
5. with Anchor's `ConstraintSeeds`, unless `raffle` is at the address of its own creator and nonce, and then with `ConstraintMut`, unless it is passed as writable.
6. with `InvalidTransition`, unless the raffle is Active or Drawing: it has its winner, or it is settled or cancelled (spec E-D7).
7. for a raffle that is Drawing, the break-glass cancel (spec E-D5):
    1. with `DrawNotStuck`, until `BREAK_GLASS_DELAY_SECS`, which is seven days, have passed since the raffle's `draw_requested_at` (spec E-D7).
    2. with Anchor's `ConstraintAccountIsNone`, unless `vrf_request` is passed, and with Anchor's `ConstraintSeeds`, unless it is at ORAO's address for the raffle's `vrf_seed`.
    3. with `VrfRequestFulfilled`, when a quorum of ORAO's authorities has answered that request.
8. with `InvalidCancelReason`, unless `reason` is a `CancelReason`: 0 to 4, or 255.
9. with `CancelReasonMismatch`, unless `reason` is the one for the raffle's cancel: `DrawStuck` for a raffle that is Drawing, and `PrizeDefect`, `RulesDefect`, `EntriesCompromised` or `Other` for one that is Active.

Anchor does the first five before the program runs: the fourth is the program's error, from Anchor's `has_one` on `Config`. From 6 on the checks are the program's own. The second check of the break-glass cancel gives an error of Anchor's, which names `vrf_request`.

**It writes** the raffle: the state Cancelled, and `reason` as its `cancel_reason`. Nothing else of the raffle changes, and no other account. It emits `RaffleCancelled`, with the raffle, the authority and the reason.

- **The authority's, and open under a pause** (spec §3, §10).
  - The signer is `Config.authority` as it is when the cancel runs: on mainnet a Squads vault, whose members approve the cancel as a proposal (section 7). The raffle's creator can't cancel its raffle, unless it is the authority.
  - A pause doesn't block it, like every instruction of the authority. A pause blocks every request, so under one nobody asks again while a break-glass cancel waits for its approvals (section 7).
  - The authority pays its transaction's fee and nothing else. The cancel creates no account and moves no lamports.
- **Before its draw is requested, a raffle is cancelled at any time** (spec E-A1).
  - Live, with entries claimed or without, or ended and waiting for its request. The raffle is Cancelled, and takes no claim, no request and no answer from then on.
  - Its entries are void: nobody wins. They stay counted in `total_entries` and in the positions, and `close_entry_accounts` closes their accounts from the cancel on, and returns their rent (below).
  - The prize stays in escrow, for `reclaim_prize` to return to the creator at any time, and the raffle stays Cancelled (below). The draw fee stays in the vault, for `close_raffle` (below).
  - The reason is the authority's to give: `PrizeDefect`, `RulesDefect`, `EntriesCompromised` or `Other`. It is a code, which the app words (spec §12): nothing free-form goes on the chain.
  - An ended raffle whose draw can't be requested, under a pause or with a vault that nobody tops up, is cancelled the same way ([account model](account-model.md), section 7).
- **Once its draw is requested, a raffle has randomness in flight, and isn't cancelled** (spec E-D7).
  - From its first request a raffle is Drawing. The authority can't cancel it then: the winner is ORAO's to pick, and the cancel window is the time before the request. `DrawNotStuck` says so.
  - A raffle that is Drawn has its winner, and one that is Settled or Cancelled is past it: `InvalidTransition`.
- **The break-glass cancel: a draw that has been stuck for seven days** (spec D15, E-D5).
  - `BREAK_GLASS_DELAY_SECS` after the raffle's `draw_requested_at`, which is its first request's time, the authority cancels a raffle that is still Drawing, for the reason `DrawStuck`.
  - The delay counts from the first request, and a later request doesn't move it: anyone can ask again, and a clock that started over with each request could be held back for good ([account model](account-model.md), section 7).
  - The cancel finds the raffle's latest request unanswered. It takes that request's account, ORAO's for the raffle's `vrf_seed`, which the program derives itself, and reads it as `fulfill_draw` does. Answers short of a quorum are no answer here, though they stop a later request (`request_draw`, above): a raffle whose quorum never completes can't ask again, and this cancel is its way out.
  - An answer that is out stands. A raffle whose latest request ORAO has answered has a winner that anyone can record, the pause or not, so its cancel fails with `VrfRequestFulfilled`, and `fulfill_draw` records the winner. The authority never drops a winner that it has seen.
  - So a raffle that is still Drawing seven days after its first request is one whose latest request ORAO hasn't answered: an authority of ORAO's that is down, which asking again doesn't help with (PIG-114 §2.5).
  - An answer to an earlier request, which ORAO gave after the raffle had asked again, is never read, and stops no cancel.
  - The request stays with ORAO. If ORAO answers it after the cancel, the rent it frees comes back to the vault, and nothing reads the answer.
- **The reason is the cancel's own.** `DrawStuck` is the break-glass cancel's and no other cancel's: a cancel before the request with it fails with `CancelReasonMismatch`, and so does the break-glass cancel with any other reason. `NotCancelled` is no reason. A byte that is no `CancelReason` fails with `InvalidCancelReason`.
- **A creator key that leaked is no reason to cancel.** The prize would become reclaimable to that key. `creator_remove` stops its next create, and its raffles run on (registries §7e, `creator_remove`, above).
- **It fits one transaction.**
  - `cancel_raffle`'s data is 9 bytes: the discriminator and the reason.
  - A cancel before the request, as the authority sends it and pays its fee, is 280 bytes of the 1,232 a transaction has, and 332 with a priority fee. The break-glass cancel is 312 bytes, and 364 with a priority fee: ORAO's request account is 32 bytes more.
  - Its compute is Anchor's reading of the accounts and the event, and for the break-glass cancel one search, for the request account's bump. An instruction has 200,000 units by default, which covers it.
- **The clients place three of its accounts, and the caller two, or three for the break-glass cancel.**
  - A caller passes the authority, which signs, and the raffle, with the reason, and for the break-glass cancel ORAO's request account for the raffle's `vrf_seed`: `pda::vrf_request` in Rust, and `findVrfRequestPda` in TypeScript.
  - The IDL gives `Config`'s address, which the `…Async` builder derives, and the builders place the event authority and the program. The raffle's seeds are its own fields, which a builder can't read. A builder that isn't given the request account places the program's address there.

### claim_prize

Pays a raffle's prize, a token, to its winner, and moves the raffle to Settled. The winner sends it, within the claim window. It takes no argument.

| # | Account | Writable | Signer | Is |
| ---: | --- | --- | --- | --- |
| 0 | `winner` | yes | yes | `Raffle.winner`. It pays the rent of its token account for the prize, where it has none. |
| 1 | `raffle` | yes | no | The `Raffle` whose prize is claimed, at `[b"raffle", creator, nonce]` of its own creator and nonce |
| 2 | `prize_mint` | no | no | The prize: the mint at the raffle's `prize_mint` |
| 3 | `escrow` | yes | no | The Raffle's associated token account for the mint |
| 4 | `winner_token` | yes | no | The winner's associated token account for the mint, where the prize goes. Created here, unless it exists. |
| 5 | `token_program` | no | no | The classic SPL Token program |
| 6 | `associated_token_program` | no | no | |
| 7 | `system_program` | no | no | |
| 8 | `event_authority` | no | no | The event authority |
| 9 | `program` | no | no | The raffles program |

**It fails** at the first of these that holds, in this order:

1. with Anchor's error for an account that isn't what its row says (section 1): `winner` didn't sign, the account at `raffle` isn't a `Raffle` of the program's, the one at `prize_mint` isn't a mint of the classic Token program, there is no token account at `escrow`, or one of the three programs is another.
2. while the winner has no token account for the prize, which Anchor creates first:
    1. with the system program's error 1, "insufficient funds", when the signer can't pay the rent of one.
    2. in the runtime, with `MissingAccount` and no number, when `winner_token` isn't at the associated address of the signer and the mint, or `prize_mint` isn't the raffle's: the Associated Token program is asked for an account that the claim didn't bring. With `PrivilegeEscalation`, when `winner` or `winner_token` isn't passed as writable.
3. once the winner has one: with Anchor's `ConstraintTokenMint` or `ConstraintTokenOwner`, unless the token account in `winner_token`'s place is of the mint and the signer's, then with `AccountNotAssociatedTokenAccount`, unless it is the associated one, and with `ConstraintMut`, unless it is passed as writable.
4. with Anchor's `ConstraintMut`, unless `winner` is passed as writable.
5. with Anchor's `ConstraintSeeds`, unless `raffle` is at the address of its own creator and nonce, and then with `ConstraintMut`, unless it is passed as writable.
6. with Anchor's `ConstraintAddress`, unless `prize_mint` is the raffle's `prize_mint`.
7. with Anchor's `ConstraintTokenOwner`, unless the token account at `escrow` is the Raffle's, then with `ConstraintAssociated`, unless it is the associated one, and with `ConstraintMut`, unless it is passed as writable.
8. with `EscrowKindMismatch`, unless the raffle's prize is a token. No raffle of the program's reaches this with a Core asset: the account at its `prize_mint` is an asset, which fails 1.
9. with `InvalidTransition`, unless the raffle is Drawn: its draw isn't done, its prize is out, or it is cancelled (spec E-S3).
10. with `NotWinner`, unless `winner` is the raffle's `winner` (spec E-S4).
11. with `ClaimWindowClosed`, from the raffle's claim expiry on: `drawn_at` and `CLAIM_WINDOW_SECS` (spec D5, E-S1).
12. with the Token program's error 17, "account is frozen", when the escrow or the winner's token account is (spec E-S10).

Anchor does the first seven before the program runs: it reads the accounts, creates the winner's token account at the signer's cost unless it exists, and checks the rest. So a signer that can't pay for the account gets the system program's error whatever the program itself would refuse, `NotWinner` included. From 8 on the checks are the program's own, and 12 is the Token program's.

**It writes** the raffle: the state Settled, and `prize_out`. Nothing else of the raffle changes: its winner stays. It moves everything that the escrow holds to the winner's token account, which it creates unless it exists, and emits `PrizeClaimed`, with the amount it moved.

- **The winner claims, and nobody else** (spec E-S4).
  - The winner is the wallet of the position whose ranges held the winning entry (`fulfill_draw`, above), and the claim's signer has to be it. Another wallet fails with `NotWinner`: another entrant, a stranger, the raffle's creator, the authority.
  - A winner that can't sign never claims: a program's address that signs for nothing, or a key that is lost. Its prize goes back to the creator once the claim window has closed (spec E-S2). No instruction gives a prize to anyone else, the authority's included.
  - A Squads vault that won signs the claim inside its vault transaction, as it signed its claim of entries.
- **The claim window is 30 days from the draw** (spec D5, E-S1).
  - The winner claims before `drawn_at` and `CLAIM_WINDOW_SECS`: `Raffle::claim_expires_at`. The window counts from the draw and not from the raffle's end, so a draw that finished late leaves its winner the whole window ([account model](account-model.md), section 7).
  - The last second before claim expiry is the claim's, and from expiry on the prize is `reclaim_prize`'s: each second belongs to one of the two.
  - Nothing is drawn again (spec D5).
  - A pause moves no time: the window runs on under one, and the claim is open (section 5).
- **The prize goes to the winner's associated token account, and to no other account** (spec E-S5).
  - The claim takes no destination. The account is the one the IDL derives from the winner and the mint, and Anchor refuses any other: the claim can't be talked into paying someone else. The winner moves the prize on from there, if it wants it elsewhere.
  - The winner pays for that account where it has none: Anchor creates it, with the Associated Token program, before anything else is checked. At today's rent that is 1,488,440 lamports, the account's own, which the winner has back when it closes the account once it is empty ([account model](account-model.md), section 3). A winner that holds the token pays its fee and nothing else.
  - Because Anchor creates the account first, a stranger's claim creates the stranger's own account before it fails, and a stranger that can't pay for it gets the system program's error 1 and not `NotWinner`. The instruction fails either way, and leaves nothing behind.
- **Everything in the escrow goes.** That is the prize, and whatever anyone sent the escrow on top: `PrizeClaimed.amount` is what moved, at least `prize_amount`. The escrow stays, empty and the Raffle's, for `close_raffle` (below).
- **Wrapped SOL arrives wrapped, with whatever was sent to its escrow.**
  - A wrapped SOL escrow's tokens are the lamports it holds on top of its rent. Lamports that anyone sent it directly, past the Token program, count only once the Token program syncs the account, which anyone can ask for.
  - So the claim has the Token program sync the escrow first, with its `SyncNative`: such lamports leave with the prize, and none stay behind.
  - The winner's token account for the native mint holds the prize as lamports on top of its rent, and the winner has them when it closes the account.
- **A prize is claimed once** (spec E-S3). The claim moves the raffle to Settled in the instruction that moves the prize. A second claim finds it Settled, and fails with `InvalidTransition`, also in the same transaction, which then fails whole. A reclaim finds the prize out: `PrizeOut`.
- **A cancelled raffle's entries win nothing.** A raffle that is Cancelled has no winner, and is never Drawn: a claim fails with `InvalidTransition`, also for the wallet whose entry ORAO's answer would have drawn after a break-glass cancel.
- **A frozen account holds the prize back** (spec E-S10).
  - A token's issuer can freeze the escrow, or the winner's token account. The Token program then refuses the transfer, with its error 17, and the claim fails whole.
  - The window runs on, and the same claim goes through once the issuer thaws the account. Nobody else can: the authority vouched for the issuer when it listed the mint (registries §7c).
  - A prize that never moves stays in escrow, and the entrants' rent waits for the backstop, not for the prize ([account model](account-model.md), section 7).
- **It reads no `Config`,** and no pause guard holds it back (spec §10, D13).
- **It fits one transaction.**
  - `claim_prize`'s data is 8 bytes: the discriminator, and no argument.
  - A claim as the winner sends it, paying its fee, is 443 bytes of the 1,232 a transaction has, and 495 with a priority fee.
- **Its compute is searches for two addresses.**
  - In the tests a claim used about 36,900 compute units with every address found at the first try, the winner's token account created and the two instructions of a priority fee included.
  - A search for a bump tries 255 first, and each further try costs 1,500 units. Anchor searches for the escrow's address once. It searches for the winner's token account's address once where the account exists, and between it and the Associated Token program three times where the claim creates it, as the create does for the escrow.
  - An instruction has 200,000 units by default. Above 50,000, well above what the tests see, that leaves room for 100 further tries. A sender sets a limit all the same, since the priority fee is charged on it: what a simulation used, plus 10%.
- **The clients place seven of its accounts, and the caller three.** A caller passes the winner, which signs, the raffle and its `prize_mint`. The IDL derives the escrow and the winner's token account from them, and gives the three programs. The builders place the event authority and the program.

### claim_core_prize

Pays a raffle's prize, a Metaplex Core asset, to its winner: `claim_prize` for a prize that has no mint (spec D22). The winner comes to own the asset. It takes no argument.

| # | Account | Writable | Signer | Is |
| ---: | --- | --- | --- | --- |
| 0 | `winner` | yes | yes | `Raffle.winner`. It comes to own the asset, and signs mpl-core's transfer as its payer. |
| 1 | `raffle` | yes | no | The `Raffle` whose prize is claimed, at `[b"raffle", creator, nonce]` of its own creator and nonce |
| 2 | `prize_asset` | yes | no | The prize: the Core asset at the raffle's `prize_mint`, which the Raffle owns |
| 3 | `prize_collection` | no | no | Optional. The collection that the asset names when the claim runs, if it names one. |
| 4 | `mpl_core_program` | no | no | Metaplex Core, `CoREENxT6tW1HoK8ypY1SxRMZTcVPm7R94rH4PZNhX7d` |
| 5 | `system_program` | no | no | |
| 6 | `event_authority` | no | no | The event authority |
| 7 | `program` | no | no | The raffles program |

- **Accounts after these eight go to mpl-core,** with its transfer, as they came and never as signers. They are for mpl-core to hear an oracle on the asset or its collection, which takes the oracle's account (below). The IDL doesn't list them.

**It fails** at the first of these that holds, in this order:

1. with Anchor's error for an account that isn't what its row says (section 1): `winner` didn't sign, the account at `raffle` isn't a `Raffle` of the program's, or one of the two programs is another.
2. with Anchor's `ConstraintMut`, unless `winner` is passed as writable.
3. with Anchor's `ConstraintSeeds`, unless `raffle` is at the address of its own creator and nonce, and then with `ConstraintMut`, unless it is passed as writable.
4. with Anchor's `ConstraintMut`, unless `prize_asset` is passed as writable, and then with `ConstraintAddress`, unless it is the raffle's `prize_mint`.
5. with `EscrowKindMismatch`, unless the raffle's prize is a Core asset: a token's raffle has a mint there.
6. with `InvalidTransition`, unless the raffle is Drawn (spec E-S3).
7. with `NotWinner`, unless `winner` is the raffle's `winner` (spec E-S4).
8. with `ClaimWindowClosed`, from the raffle's claim expiry on (spec D5, E-S1).
9. with mpl-core's error, when the asset doesn't move: 25, `MissingCollection`, when the asset names a collection and the claim passes none; 19, `InvalidCollection`, when it passes another; 34, `MissingExternalPluginAdapterAccount`, when an oracle on the asset or its collection has a say in a transfer and its account isn't among the accounts after the claim's own; and 9, `InvalidAuthority`, when that oracle refuses the transfer, or the rule set of the collection's royalties does (spec E-S10).

Anchor does the first four before the program runs. From 5 on the checks are the program's own, and 9 is mpl-core's.

**It writes** the raffle as `claim_prize` does: the state Settled, and `prize_out`. It has mpl-core make the winner the asset's owner, and emits `PrizeClaimed`, with an amount of 1.

- **It is `claim_prize` in everything but the prize.** `Raffle::claim_prize` checks both: the escrow, the state, the winner and the window, in that order. The window, who may claim and what a claim is once are that instruction's, and the event is `PrizeClaimed` for both.
- **The winner comes to own the asset, and nobody else** (spec E-S5).
  - mpl-core's `TransferV1` moves it, which the program signs as the Raffle, the asset's owner: with `[b"raffle", creator, nonce]` and the Raffle's `bump` (prize escrow §4). Its new owner is the claim's signer.
  - mpl-core moves the asset and changes nothing else of it. A plugin of the owner's passes to the winner with the asset, as it passed to the Raffle at the create.
  - The winner signs mpl-core's transfer as its payer. mpl-core takes no fee and creates nothing for it, so the winner pays its transaction's fee and nothing else.
- **The collection is the one the asset names now, or none.**
  - The update authority of the collection can have moved the asset since the create, into another collection or out of any (prize escrow §5). The Raffle doesn't store the collection: the caller reads the asset's update authority, and passes the collection it names, or none for an asset of no collection.
  - mpl-core checks it: the claim fails with 25 where the asset names a collection and none is passed, and with 19 where another is.
- **An oracle holds the prize back while it refuses** (spec E-S10, prize escrow §5).
  - The update authority can put an oracle on the asset, or on its collection, after the create. mpl-core then asks the oracle about every transfer, and refuses the transfer when the oracle does: 9.
  - mpl-core also refuses a transfer whose oracle's account it isn't given: 34. So the claim passes the accounts after its own on to mpl-core. The caller appends the oracle's account, and an oracle that lets the asset go doesn't hold it.
  - The window runs on while an oracle refuses, and the claim goes through once it passes, or once it is gone. A rule set of the collection's royalties that refuses this program blocks the claim the same way, with 9.
- **Only the prize leaves the Raffle.** The asset is the raffle's `prize_mint`: another account in its place fails with Anchor's `ConstraintAddress`. Anyone can make a Raffle's address an asset's owner, and nothing moves such an asset out again: the program signs the prize out, and nothing else (section 8).
- **Nothing freezes an asset in escrow.** The create refused a permanent freeze delegate, and an owner's freeze delegate passed to the Raffle, which hands out nothing (`create_core_raffle`, above). A collection's oracle and its rule set are what can block one.
- **It fits one transaction.**
  - `claim_core_prize`'s data is 8 bytes: the discriminator, and no argument.
  - A claim as the winner sends it, paying its fee, is 377 bytes of the 1,232 a transaction has, and 429 with a priority fee. An oracle's account adds 33 bytes.
- **Its compute is mpl-core's transfer.** In the tests it used about 21,200 compute units, the two instructions of a priority fee included. Nothing is searched for: the raffle has its own bump. An instruction has 200,000 units by default, which covers it.
- **The clients place four of its accounts, and the caller four.** A caller passes the winner, which signs, the raffle, the asset, which is the raffle's `prize_mint`, and the collection that the asset names, or none: a builder that isn't given one places the program's address there. The caller appends an oracle's account to the instruction that a builder returns.

### reclaim_prize

Returns a raffle's prize, a token, to the raffle's creator. Anyone sends it: once the raffle has ended without an entry, once its winner's claim window has closed, or once the raffle is cancelled. It takes no argument.

| # | Account | Writable | Signer | Is |
| ---: | --- | --- | --- | --- |
| 0 | `caller` | yes | yes | Anyone. It pays the rent of the creator's token account for the prize, where that has none. |
| 1 | `raffle` | yes | no | The `Raffle` whose prize goes back, at `[b"raffle", creator, nonce]` of its own creator and nonce |
| 2 | `creator` | no | no | `Raffle.creator`: where the prize goes |
| 3 | `prize_mint` | no | no | The prize: the mint at the raffle's `prize_mint` |
| 4 | `escrow` | yes | no | The Raffle's associated token account for the mint |
| 5 | `creator_token` | yes | no | The creator's associated token account for the mint, where the prize goes. Created here, unless it exists. |
| 6 | `token_program` | no | no | The classic SPL Token program |
| 7 | `associated_token_program` | no | no | |
| 8 | `system_program` | no | no | |
| 9 | `event_authority` | no | no | The event authority |
| 10 | `program` | no | no | The raffles program |

**It fails** at the first of these that holds, in this order:

1. with Anchor's error for an account that isn't what its row says (section 1): `caller` didn't sign, the account at `raffle` isn't a `Raffle` of the program's, the one at `prize_mint` isn't a mint of the classic Token program, there is no token account at `escrow`, or one of the three programs is another.
2. while `creator` has no token account for the prize, which Anchor creates first: with the system program's error 1, "insufficient funds", when the caller can't pay the rent of one, and in the runtime, with `MissingAccount` or `PrivilegeEscalation`, as for `claim_prize`.
3. once it has one: with Anchor's `ConstraintTokenMint` or `ConstraintTokenOwner`, unless the token account in `creator_token`'s place is of the mint and `creator`'s, then with `AccountNotAssociatedTokenAccount`, unless it is the associated one, and with `ConstraintMut`, unless it is passed as writable.
4. with Anchor's `ConstraintMut`, unless `caller` is passed as writable.
5. with Anchor's `ConstraintSeeds`, unless `raffle` is at the address of its own creator and nonce, and then with `ConstraintMut`, unless it is passed as writable.
6. with Anchor's `ConstraintAddress`, unless `creator` is the raffle's `creator`, and then unless `prize_mint` is the raffle's `prize_mint`.
7. with Anchor's `ConstraintTokenOwner`, unless the token account at `escrow` is the Raffle's, then with `ConstraintAssociated`, unless it is the associated one, and with `ConstraintMut`, unless it is passed as writable.
8. with `EscrowKindMismatch`, unless the raffle's prize is a token, as for `claim_prize`.
9. with `PrizeOut`, once the prize has left escrow: it was claimed, or reclaimed before (prize escrow §6).
10. with `InvalidTransition`, while the raffle is Drawing: its draw is in flight.
11. for a raffle that is Active:
    1. with `RaffleNotEnded`, while the cluster time is before its `end_ts` (spec E-D1).
    2. with `RaffleHasEntries`, when its `total_entries` isn't zero (spec R17).
12. for a raffle that is Drawn: with `ClaimWindowOpen`, until its claim expiry (spec E-S1).
13. with the Token program's error 17, "account is frozen", when the escrow or the creator's token account is (spec E-S10).

Anchor does the first seven before the program runs, the creator's token account first. So a `creator` that isn't the raffle's fails at 3, where the token account passed isn't its own, and else at 6. And where the creator has closed its token account, a caller that can't pay for another gets the system program's error 1 before the program reads `prize_out`, whether the prize is out or not: only a caller that can pay is told `PrizeOut`. From 8 on the checks are the program's own, and 13 is the Token program's.

**It writes** the raffle: `prize_out`, and for a raffle that is Active or Drawn the state Settled. A cancelled raffle stays Cancelled. Nothing else of the raffle changes: a Drawn raffle keeps its winner. It moves everything that the escrow holds to the creator's token account, which it creates unless it exists, and emits `PrizeReclaimed`, with the caller, the state the raffle is then in and the amount it moved.

- **Anyone reclaims, and the prize goes to the creator and nowhere else** (spec D21, E-S11).
  - The signer is anyone. The creator is the raffle's own `creator`, and the account the prize goes to the creator's associated one, which the IDL derives: a caller can't name another.
  - So the crank returns every prize that has to go back, and no raffle waits for its creator to come back (PIG-158). A DAO Drop's prize goes back to the vault that created the raffle without a proposal: the vault signs nothing (section 7).
  - The caller gains nothing by it, and pays its transaction's fee. Where the creator's token account is gone, the caller pays its rent too: 1,488,440 lamports at today's rent, which the creator has back when it closes the account (prize escrow §2).
- **A raffle that ended without an entry** (spec E-D1).
  - Its prize goes back from its `end_ts` on, to the second: the second at which a claim of entries is too late is the one at which the reclaim is in time. Before it, the raffle still takes entries, and the reclaim fails with `RaffleNotEnded`.
  - A raffle that ended with an entry has its prize drawn instead, and the reclaim fails with `RaffleHasEntries`. One entry draws, and none reclaims: `request_draw` takes the one, and the reclaim the other (spec R17).
  - The raffle is Settled with no winner.
- **A prize that its winner didn't claim** (spec E-S1, E-S2).
  - It goes back from the raffle's claim expiry on, to the second. Until then it is the winner's, and the reclaim fails with `ClaimWindowOpen`, whoever asks: the creator included.
  - The raffle is Settled, and keeps its `winner`: a `PrizeReclaimed` after its `WinnerDrawn` is what tells this reclaim from a claim ([events](events.md), section 5). Nothing is drawn again (spec D5).
- **A cancelled raffle's prize** (spec E-A1, E-D5). It goes back at any time after the cancel, before the draw or as stuck, and the raffle stays Cancelled, with its reason: `PrizeReclaimed.state` says so.
- **A raffle that is Drawing keeps its prize.** Its randomness is in flight: the prize waits for the draw, or for the break-glass cancel. The reclaim fails with `InvalidTransition`.
- **A prize leaves escrow once** (prize escrow §6).
  - Each claim and each reclaim sets `prize_out`. The reclaim checks it before the raffle's state, so every reclaim of a prize that is out fails with `PrizeOut`: a second reclaim of a cancelled raffle, which stays Cancelled, a reclaim after the claim, and one after a reclaim.
  - The crank takes `PrizeOut` to mean that somebody else settled the raffle. It reads `prize_out` before it sends a reclaim, all the same: a caller that can't pay for the creator's token account, where the creator has closed it, gets the system program's error 1 first, for a prize that is out as for one that isn't.
- **The creator is the raffle's, whatever the registry says.** A creator removed from the registry since the create gets its prize back like any other: the raffle keeps no reference to its entry (spec E-C6). So does a creator whose key leaked: registries §7e has why such a raffle isn't cancelled.
- **Everything in the escrow goes,** as for `claim_prize`: the prize, and whatever anyone sent the escrow on top. The escrow stays, empty, for `close_raffle`.
- **It reads no `Config`,** and no pause guard holds it back (spec §10, D13).
- **A frozen account holds the prize back** (spec E-S10). The issuer can freeze the escrow, or the creator's token account, and the reclaim fails with the Token program's error 17 until it thaws the account. A raffle that is Drawn and whose prize never moves stays Drawn, and its entry accounts close at the backstop ([account model](account-model.md), section 7).
- **It fits one transaction.**
  - `reclaim_prize`'s data is 8 bytes: the discriminator, and no argument.
  - A reclaim as anyone sends it, paying its fee, is 476 bytes of the 1,232 a transaction has, and 528 with a priority fee.
- **Its compute is searches for two addresses, as a claim's.** In the tests a reclaim used about 20,600 compute units with every address found at the first try and the creator's token account there, the two instructions of a priority fee included. Anchor searches for the escrow's address once, and for the creator's token account's once where it exists, and three times with the Associated Token program where the reclaim creates it. An instruction has 200,000 units by default, which leaves room for 100 further tries above 50,000.
- **The clients place seven of its accounts, and the caller four.** A caller passes itself, which signs, the raffle, its `creator` and its `prize_mint`. The IDL derives the escrow and the creator's token account from them, and gives the three programs. The builders place the event authority and the program.

### reclaim_core_prize

Returns a raffle's prize, a Metaplex Core asset, to the raffle's creator: `reclaim_prize` for a prize that has no mint (spec D22). Anyone sends it, in the same three cases. It takes no argument.

| # | Account | Writable | Signer | Is |
| ---: | --- | --- | --- | --- |
| 0 | `caller` | yes | yes | Anyone. It signs mpl-core's transfer as its payer. |
| 1 | `raffle` | yes | no | The `Raffle` whose prize goes back, at `[b"raffle", creator, nonce]` of its own creator and nonce |
| 2 | `creator` | no | no | `Raffle.creator`: the asset's owner again |
| 3 | `prize_asset` | yes | no | The prize: the Core asset at the raffle's `prize_mint`, which the Raffle owns |
| 4 | `prize_collection` | no | no | Optional. The collection that the asset names when the reclaim runs, if it names one. |
| 5 | `mpl_core_program` | no | no | Metaplex Core, `CoREENxT6tW1HoK8ypY1SxRMZTcVPm7R94rH4PZNhX7d` |
| 6 | `system_program` | no | no | |
| 7 | `event_authority` | no | no | The event authority |
| 8 | `program` | no | no | The raffles program |

- **Accounts after these nine go to mpl-core,** with its transfer, as for `claim_core_prize`.

**It fails** at the first of these that holds, in this order:

1. with Anchor's error for an account that isn't what its row says (section 1): `caller` didn't sign, the account at `raffle` isn't a `Raffle` of the program's, or one of the two programs is another.
2. with Anchor's `ConstraintMut`, unless `caller` is passed as writable.
3. with Anchor's `ConstraintSeeds`, unless `raffle` is at the address of its own creator and nonce, and then with `ConstraintMut`, unless it is passed as writable.
4. with Anchor's `ConstraintAddress`, unless `creator` is the raffle's `creator`.
5. with Anchor's `ConstraintMut`, unless `prize_asset` is passed as writable, and then with `ConstraintAddress`, unless it is the raffle's `prize_mint`.
6. with `EscrowKindMismatch`, unless the raffle's prize is a Core asset: a token's raffle has a mint there.
7. with `PrizeOut`, once the prize has left escrow (prize escrow §6).
8. with `InvalidTransition`, while the raffle is Drawing.
9. for a raffle that is Active: with `RaffleNotEnded` before its `end_ts`, and then with `RaffleHasEntries` when it has an entry (spec E-D1, R17).
10. for a raffle that is Drawn: with `ClaimWindowOpen`, until its claim expiry (spec E-S1).
11. with mpl-core's error, when the asset doesn't move, as for `claim_core_prize`: 25, 19, 34 or 9 (spec E-S10).

Anchor does the first five before the program runs. From 6 on the checks are the program's own, and 11 is mpl-core's.

**It writes** the raffle as `reclaim_prize` does: `prize_out`, and the state Settled for a raffle that is Active or Drawn. It has mpl-core make `creator` the asset's owner again, and emits `PrizeReclaimed`, with an amount of 1.

- **It is `reclaim_prize` in everything but the prize.** `Raffle::reclaim_prize` checks both: the escrow, the prize, the state and what the state asks. Who may reclaim, the three cases and a prize that leaves once are that instruction's, and the event is `PrizeReclaimed` for both.
- **The creator owns the asset again, and nobody else** (spec D21). mpl-core's `TransferV1` moves it, signed by the program as the Raffle. Its new owner is `creator`, which has to be the raffle's own: the caller names nobody else.
- **The caller pays nothing but its fee.** It signs mpl-core's transfer as its payer, which takes nothing for it. A Core prize has no token account to create again (prize escrow §2).
- **The collection and an oracle are `claim_core_prize`'s.** The caller passes the collection that the asset names now, or none, and appends an oracle's account. An oracle that refuses holds the prize back from its creator as it does from a winner (spec E-S10).
- **Only the prize leaves the Raffle,** as for `claim_core_prize`: another asset at the Raffle's address stays there.
- **It fits one transaction.**
  - `reclaim_core_prize`'s data is 8 bytes: the discriminator, and no argument.
  - A reclaim as anyone sends it, paying its fee, is 410 bytes of the 1,232 a transaction has, and 462 with a priority fee. An oracle's account adds 33 bytes.
- **Its compute is mpl-core's transfer.** In the tests it used about 22,000 compute units, the two instructions of a priority fee included. Nothing is searched for. An instruction has 200,000 units by default, which covers it.
- **The clients place four of its accounts, and the caller five.** A caller passes itself, which signs, the raffle, its `creator`, the asset, which is its `prize_mint`, and the collection that the asset names, or none.

### close_entry_accounts

Closes a batch of a raffle's entry accounts, its wallets' positions and its NFTs' receipts, and returns each one's rent to the wallet that paid it. Anyone sends it, once the raffle is Settled or Cancelled, or once a raffle that is still Drawn has reached its backstop: no account signs. It takes no argument.

| # | Account | Writable | Signer | Is |
| ---: | --- | --- | --- | --- |
| 0 | `raffle` | yes | no | The `Raffle` whose entry accounts close, at `[b"raffle", creator, nonce]` of its own creator and nonce |
| 1 | `event_authority` | no | no | The event authority |
| 2 | `program` | no | no | The raffles program |

- **Each entry account follows these three, with its wallet right after it.** Neither signs, and both are written:

  | Account | Writable | Is |
  | --- | --- | --- |
  | The entry account | yes | A position or a receipt of the raffle's: at `[b"position", raffle, wallet]` or `[b"receipt", raffle, nft]`. Closed here. |
  | Its wallet | yes | The `wallet` that the entry account names: the one that paid its rent, and where all of it goes |

- **Any mix, in any order.** Positions and receipts, of one wallet or of many, as many as fit the transaction (below). The program tells a position from a receipt by its discriminator, and takes no argument for it.

**It fails** at the first of these that holds, in this order:

1. with Anchor's error for an account that isn't what its row says (section 1): the account at `raffle` isn't a `Raffle` of the program's.
2. with Anchor's error for the first account, in the table's order, that isn't at its address, or isn't passed as writable where its row says so: `ConstraintSeeds` for `raffle`, unless it is at the address of its own creator and nonce, then `ConstraintMut`, unless it is passed as writable, and `ConstraintAddress` for the event authority.
3. with `CloseTooEarly`, unless the raffle lets its entry accounts close: it is Settled or Cancelled, or it is Drawn and the cluster time has reached its backstop, `CLAIM_WINDOW_SECS` and `CLOSE_GRACE_SECS` after its `drawn_at` (spec R2, E-S6, E-S8).
4. with `EmptyClose`, when no entry account follows the instruction's own.
5. for each entry account, in the close's order:
    1. with Anchor's `AccountNotEnoughKeys`, when no account follows it for its wallet.
    2. with Anchor's error for an account that isn't an entry account of the program's: `AccountNotInitialized` where nothing is at its address, `AccountOwnedByWrongProgram` where another program owns it, and `AccountDiscriminatorNotFound` or `AccountDiscriminatorMismatch` where it is the program's, and neither a position nor a receipt.
    3. with Anchor's `ConstraintSeeds`, unless it is an entry account of this raffle: one of another raffle's names that raffle.
    4. with Anchor's `ConstraintMut`, unless it is passed as writable.
    5. with Anchor's `ConstraintAddress`, unless the account after it is the wallet that it names (spec E-S6).
    6. with Anchor's `ConstraintMut`, unless that wallet is passed as writable.

Anchor does the first two before the program runs. From 3 on the checks are the program's own, and those of 5 give errors of Anchor's: `AccountNotEnoughKeys`, which names no account, and the others, which name `entry_account` or `wallet`.

**It closes** each entry account whole: every lamport it holds goes to its wallet, its data is cleared, and the system program is its owner again. **It writes** the raffle's `open_entry_accounts`, less the accounts it closed. Nothing else of the raffle changes, its state included. It emits `EntryAccountsClosed`, with the wallets of the positions and the NFTs of the receipts it closed, in its order, and what the raffle then has open.

- **Anyone closes, and pays its transaction's fee and nothing else** (spec §9, E-S7).
  - No account signs. Whoever sends it pays its fee, and gains nothing: the rent goes to the wallets that paid it.
  - The crank sweeps the closes of every raffle that allows them (PIG-123). Where it doesn't, anyone else can: a wallet its own, from `/me`, or the raffle's page.
- **When a raffle's entry accounts close** (spec §7, §9, R2).
  - A raffle that is Settled or Cancelled lets them close at once, and for good: whether its winner claimed the prize, its creator had it back at claim expiry or without an entry, or the authority cancelled it before its draw or as stuck.
  - A raffle that is still Drawn lets them close from its backstop on, to the second: `CLOSE_GRACE_SECS`, 30 days, after its claim expiry, so 60 days after its draw (spec E-S8). That is a raffle whose prize couldn't move in time: its issuer froze the escrow, or an oracle refuses (spec E-S10). The close leaves it Drawn, with its prize in escrow, and its reclaim stays open: once the block lifts, the reclaim settles it without the entry accounts.
  - The backstop counts from `drawn_at`, and not from the raffle's end: a draw that finished late leaves its entrants the whole window and the grace after it. Both periods are constants, so once a raffle is Drawn its backstop never moves ([account model](account-model.md), section 7).
  - Before that a close is too early, and fails with `CloseTooEarly`, whoever sends it (spec E-S6). A raffle that is Active takes claims, which read its positions and its receipts. One that is Drawing needs its winner's position for `fulfill_draw`, however long the draw takes. One that is Drawn keeps them until its prize has moved, or until its backstop.
  - Two kinds of raffle wait for the authority before their entry accounts close: an ended one whose draw can't be requested, and one whose randomness never comes. The authority's cancel lets them close ([account model](account-model.md), section 9).
- **The rent goes to the wallet that paid it, and to no other** (spec §9, E-S6).
  - Each entry account names its wallet: the one that signed the claim that created it, and paid its rent ([account model](account-model.md), section 8). The close pays that wallet, and the account after the entry account has to be it.
  - A close that names another account there fails with Anchor's `ConstraintAddress`, whoever it names: the sender, the raffle's creator, another entrant. One wrong wallet fails the whole batch, which moves nothing.
  - Every lamport the account holds goes: its rent, and what anyone sent it. A receipt created at an address that held lamports keeps those, and they go to its wallet too (`claim_entries`, above).
  - A wallet that has emptied its account since its claim has it back: the close pays its address, and a system account is there again, with the rent.
  - At today's rent a wallet has back 2,504,440 lamports for its first NFT in a raffle and 1,183,640 for each further one, 13,157,200 for ten: all that it fronted. So an entry costs a wallet nothing once its accounts close (spec §2, Invariant 1).
- **Which accounts a close takes.**
  - An entry account of the raffle's: the program's, of the type `EntryPosition` or `EntryReceipt`, that names the raffle. The program creates them at the address of their raffle and their wallet or NFT, and nowhere else, so it doesn't derive the address again.
  - An account of another raffle fails with Anchor's `ConstraintSeeds`, with the address that this raffle's would be at. One that isn't an entry account fails as Anchor fails an account of the wrong owner or type, and an address with nothing at it with `AccountNotInitialized`: one that a close has closed, for one, also earlier in the same close.
  - A raffle's entry accounts close in as many closes as it takes, and in any order: a wallet its own, the crank the rest. Each close counts down `open_entry_accounts`, and its event says what is still open.
- **An account closes whole** ([account model](account-model.md), section 9).
  - Every lamport goes to the wallet, the data is cleared, and the system program is the owner again, as Anchor's `close` leaves an account. The entry accounts come after the instruction's own, where Anchor's `close` doesn't reach, so the program does it itself.
  - So nothing of the account survives the transaction, also where an instruction after the close sends its address lamports: that makes a plain account of the system program's, without data. A position that survived would hold entries at an address that a later raffle may have, and a receipt would keep its NFT out of it.
- **The raffle's count** (prize escrow §6).
  - `open_entry_accounts` counts each position and each receipt from the claim that creates it to the close that closes it, and the closes of the raffle wait for it to be zero (below). `Raffle::close_entry_accounts` takes off what a close closed.
  - The count can't go below zero: a close takes off accounts that the raffle counts, and nothing else. Were it ever to, it stops at zero rather than fail. Nothing about the count holds a refund back.
- **A pause doesn't block it** (spec §10, D13). Rent refunds are never gated: it reads no `Config`, and closes the same under a pause.
- **A cancelled raffle's entry accounts close at once.** Its closes and the return of its prize wait for nothing of each other: the reclaim reads no entry account, and the close no prize (prize escrow §6).
- **It fits one transaction.**
  - `close_entry_accounts`'s data is 8 bytes: the discriminator, and no argument.
  - A close as anyone sends it, paying its fee, is 244 bytes before its first entry account, and 296 with a priority fee. Each entry account adds 34 bytes: its address, and its place and its wallet's in the instruction. Each wallet adds 32, its address, once however many of its accounts the close names: `244 + 34 × accounts + 32 × wallets ≤ 1,232`.
  - So a wallet's whole entry in a raffle, a position and twelve receipts at the most, is 718 bytes. Three wallets' 26 entry accounts fit one transaction, and 24 behind a priority fee. Nine wallets that entered one NFT each fit one either way.
- **Its compute is its accounts, and no search.**
  - In the tests a close of a wallet's first NFT, its position and its receipt, used about 12,100 compute units, the two instructions of a priority fee included. Each further entry account adds about 1,100, and the 24 of three wallets that fit a transaction behind a priority fee used about 36,100.
  - The program derives no address: an entry account is where its raffle and its wallet or NFT put it, which its type and its `raffle` say. The event authority's search costs the same every time. So the same close costs the same every time, and a simulation sees it exactly.
  - An instruction has 200,000 units by default, which covers any close that fits a transaction. A sender sets a limit all the same, since the priority fee is charged on it: what a simulation used, plus 10%.
- **The clients place two of its accounts, and the caller the raffle and the entry accounts.**
  - A caller passes the raffle, and the builders place the event authority and the program. The IDL gives the raffle's seeds, which are its own fields: a caller has to read the account for them.
  - The caller appends each entry account to the instruction that a builder returns, writable, with its wallet after it, writable too: the IDL lists neither. `pda::entry_position` and `pda::entry_receipt` in Rust, or `findEntryPositionPda` and `findEntryReceiptPda` in TypeScript, give their addresses, from the raffle and the wallet or the NFT ([releases](releases.md), section 2).
  - A raffle's entry accounts are the program's accounts of `EntryPosition`'s or `EntryReceipt`'s discriminator with the raffle at offset 9, and each names its wallet at offset 41 ([account model](account-model.md), section 4). The indexer knows them from the raffle's `EntriesClaimed` events.

### close_raffle

Closes a raffle whose prize is a token, with its escrow and its draw-fee vault, and pays every lamport the three hold to the raffle's creator. Anyone sends it, once the raffle is Settled or Cancelled, its prize is out and every entry account is closed: no account signs. It takes no argument.

| # | Account | Writable | Signer | Is |
| ---: | --- | --- | --- | --- |
| 0 | `raffle` | yes | no | The `Raffle` to close, at `[b"raffle", creator, nonce]` of its own creator and nonce. Closed here. |
| 1 | `creator` | yes | no | `Raffle.creator`: where every lamport goes |
| 2 | `vault` | yes | no | The raffle's draw-fee vault, at `[b"vault", raffle]`. Emptied here. |
| 3 | `prize_mint` | yes | no | The prize: the mint at the raffle's `prize_mint`. What the escrow still holds of it is burned. |
| 4 | `escrow` | yes | no | The Raffle's associated token account for the mint. Closed here. |
| 5 | `token_program` | no | no | The classic SPL Token program |
| 6 | `system_program` | no | no | |
| 7 | `event_authority` | no | no | The event authority |
| 8 | `program` | no | no | The raffles program |

**It fails** at the first of these that holds, in this order:

1. with Anchor's error for an account that isn't what its row says (section 1): the account at `raffle` isn't a `Raffle` of the program's, the one at `vault` isn't the system program's, the one at `prize_mint` isn't a mint of the classic Token program, there is no token account at `escrow`, or one of the two programs is another.
2. with Anchor's `ConstraintSeeds`, unless `raffle` is at the address of its own creator and nonce, and then with `ConstraintMut`, unless it is passed as writable.
3. with Anchor's `ConstraintMut`, unless `creator` is passed as writable, and then with `ConstraintAddress`, unless it is the raffle's `creator`.
4. with Anchor's `ConstraintSeeds`, unless `vault` is the raffle's, and then with `ConstraintMut`, unless it is passed as writable.
5. with Anchor's `ConstraintMut`, unless `prize_mint` is passed as writable, and then with `ConstraintAddress`, unless it is the raffle's `prize_mint`.
6. with Anchor's `ConstraintTokenOwner`, unless the token account at `escrow` is the Raffle's, then with `ConstraintAssociated`, unless it is the associated one, and with `ConstraintMut`, unless it is passed as writable.
7. with `EscrowKindMismatch`, unless the raffle's prize is a token. No raffle of the program's reaches this with a Core asset: the account at its `prize_mint` is an asset, which fails 1.
8. with `RaffleNotOver`, unless the raffle is Settled or Cancelled: it is Active, Drawing, or Drawn, also past its backstop (spec E-S9).
9. with `PrizeInEscrow`, until the prize has left escrow: a cancelled raffle's, until it is reclaimed (prize escrow §6).
10. with `EntryAccountsOpen`, while the raffle's `open_entry_accounts` isn't zero (spec E-S9).
11. with the Token program's error 17, "account is frozen", when the escrow holds tokens that somebody sent it, and its issuer has frozen it (spec E-S10).

Anchor does the first six before the program runs. From 7 on the checks are the program's own, and 11 is the Token program's.

**It closes** the escrow, once it has burned what the escrow still holds, empties the vault, and closes the Raffle whole: every lamport the three hold goes to `creator`. It emits `RaffleClosed`, with the raffle and its creator.

- **Anyone closes, and pays its transaction's fee and nothing else** (spec §9, E-S9).
  - No account signs. Whoever sends it pays its fee, and gains nothing: every lamport goes to the creator.
  - The crank closes every raffle that is over, once it has returned the prize and closed the entry accounts (prize escrow §2). Where it doesn't, anyone else can, the creator from the raffle's page among them. A DAO Drop closes without a proposal (section 7).
- **When a raffle closes** (spec §9, E-S9, prize escrow §6).
  - Once it is Settled or Cancelled, its prize is out, and every entry account is closed: `Raffle::close_raffle` checks the three, in that order. A Settled raffle's prize is out, since the claim or the reclaim settled it. A Cancelled raffle's is out once anyone has returned it to the creator.
  - A raffle that is Active, Drawing or Drawn isn't over, and fails with `RaffleNotOver`, whoever sends the close. That includes a raffle that ended without an entry, which is Active until its prize goes back, and a Drawn raffle past its backstop whose entry accounts are closed: its prize is still in escrow, and its reclaim still open.
  - A cancelled raffle's prize goes back first, with `reclaim_prize`. `PrizeInEscrow` says that it hasn't.
  - Its entry accounts close first, with `close_entry_accounts`, which checks its gate against the Raffle: one that outlived it could never refund. Anyone can close them, so nobody holds a creator's close back by leaving one open. `EntryAccountsOpen` says that some are.
- **A raffle whose prize never moves never closes** (spec E-S9, E-S10). Its issuer froze the escrow before the payout, so neither the claim nor the reclaim goes through: the raffle stays Drawn, and its entry accounts close at its backstop. The creator, not the entrants, carries the rent of the Raffle and the escrow, and what the vault holds, for as long as the prize is stuck. Once the issuer thaws the escrow, the reclaim settles the raffle, and the close follows.
- **Every lamport goes to the creator, and to no other account** (spec §9, E-S9).
  - The creator is the raffle's own `creator`, and the close names no destination of its own. Another account in its place fails with Anchor's `ConstraintAddress`, whoever it names: the sender, the winner, the raffle's vault.
  - The Raffle's lamports go: its rent, and what anyone sent it. So do the escrow's, by the Token program's `CloseAccount`, signed for as the Raffle, and the vault's, by the system program's transfer, signed for with `[b"vault", raffle]` and the Raffle's `vault_bump`.
  - The vault holds what the draw left of the fee: the fee, less ORAO's fee for each request and the rent that each request's account keeps for good, and what anyone sent it. A vault that paid its last lamport to a request holds nothing, and pays nothing.
  - At today's rent and mainnet's ORAO fee a creator fronts 21,479,640 lamports for a raffle of a token ([account model](account-model.md), section 3). Once the raffle is closed it has back all of them but 1,846,200, where ORAO answered the first request: ORAO's fee, and the rent that the request's account keeps (`request_draw`, above).
  - A creator that emptied its account since its create has the lamports all the same: the close pays its address, and a system account is there again.
- **Tokens that somebody sent the escrow after the payout are burned** (section 8).
  - The claim and the reclaim move everything the escrow holds, and anyone can send it tokens after that. The Token program closes no account that holds tokens, so one base unit would hold the close back for good.
  - So the close burns what the escrow holds, signed for as the Raffle, before it closes the escrow, and the mint's supply shrinks by that much. No instruction moves such tokens anywhere: the prize was out before they came.
  - A wrapped SOL escrow's tokens are lamports, which its close pays to the creator with its rent. Nothing is burned, and the Token program syncs nothing first: the close takes every lamport the account holds.
  - An issuer can freeze the escrow after the payout too. A frozen escrow that is empty closes all the same: the Token program closes a frozen account that holds nothing. One that holds tokens fails the close with the Token program's error 17, since a frozen account's tokens can't be burned, until the issuer thaws it.
- **The close takes the escrow, and no other account of the Raffle's.** The escrow is the Raffle's associated token account for the raffle's own `prize_mint`. A token account of the Raffle's at another address, which anyone can make, fails with Anchor's `ConstraintAssociated`, and another mint with `ConstraintAddress`.
- **The Raffle closes whole** ([account model](account-model.md), section 9). Every lamport goes to the creator, the data is cleared, and the system program is the owner again, as Anchor's `close` leaves an account. The program closes it in the handler, before the event ([events](events.md), section 7).
- **The address is free again** ([events](events.md), section 5). The same creator and nonce create another raffle there, also in the close's own transaction: a raffle that is new in every field, with a vault of its own fee and an escrow of its own prize.
- **A raffle closes once.** A second close finds nothing at the raffle's address, and fails with Anchor's `AccountNotInitialized`.
- **An answer that ORAO gives after the close returns its rent to the vault's address** (section 8).
  - A raffle can close while ORAO still has a request of its: one that a later request replaced, and the latest of a raffle cancelled as stuck. ORAO names the vault as the request's client, and returns the rent that an answer frees to the vault whenever it answers.
  - Nothing empties the vault after the close. What such an answer returns, 3,108,960 lamports at today's rent, stays at the vault's address, a plain account of the system program's. The creator has it back only with another raffle of the same nonce, whose vault holds it on top of the fee, and whose close returns both.
- **What isn't the raffle's own stays at its address.** A token account of another mint that anyone made for the Raffle, and a Core asset that anyone sent it, are owned by the Raffle's address before the close and after it. The program signs the prize out and nothing else (section 8).
- **A pause doesn't block it** (spec §10, D13). Rent refunds are never gated: it reads no `Config`, and closes the same under a pause.
- **It fits one transaction.**
  - `close_raffle`'s data is 8 bytes: the discriminator, and no argument.
  - A close as anyone sends it, paying its fee, is 442 bytes of the 1,232 a transaction has, and 494 with a priority fee.
- **Its compute is a search for one address.**
  - In the tests a close used about 17,700 compute units with the escrow's address found at the first try, the two instructions of a priority fee included, and about 19,500 when it burns.
  - Anchor searches for the escrow's address once: 1,500 units for each further try. An instruction has 200,000 units by default. Above 50,000, well above what the tests see, that leaves room for 100 further tries.
- **The clients place six of its accounts, and the caller three.** A caller passes the raffle, its `creator` and its `prize_mint`, which it reads off the raffle. The IDL derives the vault and the escrow from them, and gives the two programs. The builders place the event authority and the program.

### close_core_raffle

Closes a raffle whose prize is a Metaplex Core asset, with its draw-fee vault, and pays every lamport the two hold to the raffle's creator: `close_raffle` for a prize that has no escrow account (spec D22). Anyone sends it, in the same case. It takes no argument.

| # | Account | Writable | Signer | Is |
| ---: | --- | --- | --- | --- |
| 0 | `raffle` | yes | no | The `Raffle` to close, at `[b"raffle", creator, nonce]` of its own creator and nonce. Closed here. |
| 1 | `creator` | yes | no | `Raffle.creator`: where every lamport goes |
| 2 | `vault` | yes | no | The raffle's draw-fee vault, at `[b"vault", raffle]`. Emptied here. |
| 3 | `system_program` | no | no | |
| 4 | `event_authority` | no | no | The event authority |
| 5 | `program` | no | no | The raffles program |

**It fails** at the first of these that holds, in this order:

1. with Anchor's error for an account that isn't what its row says (section 1): the account at `raffle` isn't a `Raffle` of the program's, the one at `vault` isn't the system program's, or `system_program` is another.
2. with Anchor's `ConstraintSeeds`, unless `raffle` is at the address of its own creator and nonce, and then with `ConstraintMut`, unless it is passed as writable.
3. with Anchor's `ConstraintMut`, unless `creator` is passed as writable, and then with `ConstraintAddress`, unless it is the raffle's `creator`.
4. with Anchor's `ConstraintSeeds`, unless `vault` is the raffle's, and then with `ConstraintMut`, unless it is passed as writable.
5. with `EscrowKindMismatch`, unless the raffle's prize is a Core asset: a token's raffle has its escrow to close.
6. with `RaffleNotOver`, unless the raffle is Settled or Cancelled.
7. with `PrizeInEscrow`, until the asset has left the Raffle (prize escrow §6).
8. with `EntryAccountsOpen`, while the raffle's `open_entry_accounts` isn't zero.

Anchor does the first four before the program runs. From 5 on the checks are the program's own.

**It closes** the Raffle whole and empties the vault, as `close_raffle` does: every lamport of the two goes to `creator`. It emits `RaffleClosed`.

- **It is `close_raffle` in everything but the escrow.** `Raffle::close_raffle` checks both: the escrow kind, the state, the prize and the entry accounts, in that order. Who closes, when, where the lamports go, the vault, the pause and the address that is free again are that instruction's, and the event is `RaffleClosed` for both.
- **A Core asset has no escrow account.** The Raffle owned the asset itself, so there is nothing to burn and nothing more to close.
- **The asset has to be out** (prize escrow §6). Only the program signs for a Raffle, and it signs the asset out of one that exists. A Raffle closed while it owned the asset would lose it for good: no instruction could recover it, the authority's included. So a cancelled raffle of an asset closes only once anyone has returned the asset to its creator, with `reclaim_core_prize`.
- **Another asset at the Raffle's address stays there.** Anyone can make a Raffle's address an asset's owner, and nothing moves such an asset out, before the close or after it (section 8).
- **A token's raffle isn't one of its.** It fails with `EscrowKindMismatch`, which the program checks first: this close would take the Raffle and leave the token escrow and its rent where nothing could close them. `close_raffle` on a raffle of a Core asset fails in Anchor instead, since the account at its `prize_mint` is no mint.
- **It fits one transaction.**
  - `close_core_raffle`'s data is 8 bytes: the discriminator, and no argument.
  - A close as anyone sends it, paying its fee, is 343 bytes of the 1,232 a transaction has, and 395 with a priority fee.
- **Its compute is the Raffle's close and the vault's transfer.** In the tests it used about 11,700 compute units, the two instructions of a priority fee included. Nothing is searched for: the raffle has its own bump, and the vault's. An instruction has 200,000 units by default, which covers it.
- **The clients place four of its accounts, and the caller two.** A caller passes the raffle and its `creator`. The IDL derives the vault, and gives the system program. The builders place the event authority and the program.

## 4. Arguments

Borsh, little-endian, like the accounts. An instruction's data is its discriminator, then its arguments in the order its section gives them (section 3). The three below are the arguments that are structs. `create_raffle` takes two numbers in front of its `terms`, and `create_core_raffle` one. `claim_entries` takes one list of bytes, `rule_indexes`: its count as a `u32`, then a byte for each NFT. `request_draw` takes one number, `slot`: a `u64`, and `cancel_raffle` one byte, `reason`: a `CancelReason` (section 3). The claims and the reclaims of a prize take no argument, and nor do `close_entry_accounts` and the two closes of a raffle: their data is their discriminator.

### ConfigSettings

Everything the authority sets in `Config`. `init_config` takes it whole.

| Field | Type | Bytes | Notes |
| --- | --- | ---: | --- |
| `paused` | `bool` | 1 | A config can start paused |
| `membership_rules` | `[MembershipRule; 3]` | 225 | Rule `i` is bit `i` of `EntryPosition.collections_seen` ([account model](account-model.md), section 4) |
| `entry_cap` | `u8` | 1 | Per-NFT entries per wallet per raffle |
| `full_gang_bonus` | `u8` | 1 | Entries the Full Gang bonus adds |
| `min_duration` | `u32` | 4 | Seconds |
| `max_duration` | `u32` | 4 | Seconds |
| **total** | | **236** | |

### ConfigUpdate

What `update_config` changes: one option per setting. `None` leaves the setting as it is.

| Field | Type | Bytes | Notes |
| --- | --- | ---: | --- |
| `paused` | `Option<bool>` | 1 or 2 | |
| `membership_rules` | `Option<[MembershipRule; 3]>` | 1 or 226 | All three rules or none: they are checked as a set |
| `entry_cap` | `Option<u8>` | 1 or 2 | |
| `full_gang_bonus` | `Option<u8>` | 1 or 2 | |
| `min_duration` | `Option<u32>` | 1 or 5 | |
| `max_duration` | `Option<u32>` | 1 or 5 | |
| **total** | | **6 to 242** | |

- **An option is one byte,** 0 for none and 1 for a value, and then the value.
- **A pause is 7 bytes:** `01 01 00 00 00 00 00`. With the discriminator, the instruction's data is 15 bytes.
- **Why options.** On mainnet an update is a Squads proposal, which waits for its signatures while other proposals land. An update that carried every setting would write back the values its author read, and undo whatever changed in between. An update that names one setting can't.

### What the settings have to be

`init_config` and `update_config` check the settings they are about to write, all of them. A setting that breaks a rule fails the instruction with that rule's error, and nothing is written.

| Rule | Error | Why |
| --- | --- | --- |
| `entry_cap` is 1 to `MAX_ENTRY_CAP`, which is 10 | `InvalidEntryCap` | An `EntryPosition` has room for the ranges of ten single claims and one bonus ([account model](account-model.md), section 4) |
| `entry_cap + full_gang_bonus` is at most 255 | `InvalidFullGangBonus` | One claim can add the cap and the bonus in one range, and `EntryRange.count` is a `u8` |
| `min_duration` is above zero, and at most `max_duration` | `InvalidDurationBounds` | No raffle could be created otherwise |
| A rule's `kind` is 0 or 1 | `InvalidRuleKind` | 2 is kept for a certified-collection rule, which isn't built (holder-proof §5) |
| A rule's `address` isn't zero | `InvalidRuleAddress` | |
| `TmCreator`: `update_authority` isn't zero. `CoreCollection`: it is zero. | `InvalidRuleUpdateAuthority` | A field its kind doesn't read stays zero, so two rules that admit the same NFTs are the same bytes |
| `TmCreator`: `symbol` is 1 to 10 bytes of UTF-8 without a zero byte, then zero bytes. `CoreCollection`: it is all zero. | `InvalidRuleSymbol` | A claim compares the NFT's symbol, without its trailing zero bytes, with the rule's |
| No two rules are the same | `DuplicateMembershipRule` | Two NFTs of one collection would set two bits, and earn the Full Gang bonus without the full set |

- **The program can't tell whether the addresses are the Piggy collections.** The authority vouches for that, and every change is an event in the change log (holder-proof §5).
- **Rules that differ can still overlap.** An NFT enters once per raffle whichever rule it is claimed under, so an overlap can't count one NFT twice. Keeping the three rules apart is the authority's job. Mainnet's are: two symbols under one creator, and a Core collection.
- **`full_gang_bonus` can be zero,** which turns the bonus off.
- **The bounds have no ceiling of their own.** A `u32` of seconds is 136 years, and the spec's 30 days is a setting (D4).

### RaffleTerms

What a creator decides about its raffle beyond the prize. `create_raffle` takes it after `nonce` and `prize_amount`, and `create_core_raffle` after `nonce`.

| Field | Type | Bytes | Notes |
| --- | --- | ---: | --- |
| `end_ts` | `i64` | 8 | Cluster time at which entries close and the draw opens, in seconds |
| `entry_cap` | `u8` | 1 | Per-NFT entries per wallet in this raffle |
| `full_gang_bonus` | `u8` | 1 | The bonus the rules document states, which is `Config`'s |
| `rules_hash` | `[u8; 32]` | 32 | sha256 of the rules document's exact bytes (spec D20) |
| `rules_uri` | `String` | 4 + length, up to 100 | Where the rules document is published: `ar://<id>` today |
| `title` | `String` | 4 + length, up to 68 | As the rules document states it |
| `description` | `String` | 4 + length, up to 104 | The organizer's free text. The Raffle doesn't keep it. |
| **total** | | **54 to 314** | |

- **A string** is its length in bytes as a `u32`, then that many bytes of UTF-8.
- **With the discriminator and the two numbers,** `create_raffle`'s data is 80 to 338 bytes: no create has a URI or a title shorter than one byte. `create_core_raffle` has no amount, and 8 bytes less.

### What the terms have to be

A create checks the terms against `Config`'s settings as they are when it runs, in this order. Terms that break a rule fail the instruction with that rule's error, and nothing is created.

| Rule | Error | Why |
| --- | --- | --- |
| `end_ts` is `Config.min_duration` to `Config.max_duration` seconds after the cluster time of the create | `InvalidDuration` | Spec E-C3. An end that isn't in the future is shorter than the shortest duration. |
| `entry_cap` is 1 to `Config.entry_cap` | `InvalidRaffleCap` | Spec D6, E-A4: a creator lowers the cap for its raffle, and never raises it |
| `full_gang_bonus` is `Config.full_gang_bonus` | `FullGangBonusMismatch` | A creator doesn't choose it. The rules document gives it, and the raffle takes `Config`'s (section 3). |
| `rules_hash` isn't all zero | `InvalidRulesHash` | Spec E-C8: the hash is what makes the rules tamper-evident |
| `rules_uri` is 1 to `MAX_RULES_URI_LEN` bytes, which is 96 | `InvalidRulesUri` | Spec E-C8: published rules are a legal requirement. The Raffle has room for 96 bytes. |
| `title` is 1 to `MAX_TITLE_LEN` bytes, which is 64 | `InvalidTitle` | Every raffle is listed by its title, and the Raffle has room for 64 bytes |
| `description` is at most `MAX_DESCRIPTION_LEN` bytes, which is 100 | `InvalidDescription` | The largest create has to fit a Squads vault transaction (section 3) |

- **The settings need no second check.** `Config` keeps its own cap and bonus within one entry range (above), so a raffle's lower cap fits it too.
- **`end_ts` has no bound of its own.** The two durations are `Config`'s, which holds them between a second and 136 years (above).
- **The program reads no text.** It doesn't parse the URI, and it takes a blank title. What a URI may be is the rules page's check, before it fetches anything (rules §2).

## 5. The pause, and what a change reaches

**The pause flag blocks creating, entering and requesting a draw: four instructions,** and nothing that records a draw's winner, pays out a prize or returns rent (spec §10, D13):

| Instruction | While paused | Lands with |
| --- | --- | --- |
| `create_raffle`, `create_core_raffle` | Blocked | PIG-85, PIG-142 |
| `claim_entries` | Blocked | PIG-84, PIG-144 |
| `request_draw`, a later request included | Blocked | PIG-83, PIG-152 |
| `fulfill_draw` | Open | PIG-146 |
| `cancel_raffle`, the break-glass cancel included | Open | PIG-152 |
| `claim_prize`, `claim_core_prize`, `reclaim_prize`, `reclaim_core_prize` | Open | PIG-82 |
| `close_entry_accounts`, `close_raffle`, `close_core_raffle` | Open | PIG-147, PIG-153 |
| The authority's other instructions, these eight among them | Open | |

- **One guard.** A blocked instruction calls `Config::require_not_paused`, which fails with `Paused`. Nothing else reads the flag.
- **Pausing is `update_config` with `paused` alone,** and unpausing the same. The flag has no instruction of its own.
- **A pause moves no time.** `end_ts` keeps running, and the claim window starts when a raffle is Drawn ([account model](account-model.md), section 7). The retry timeout and the break-glass delay keep running too: a raffle whose request went unanswered under a pause asks again as soon as the pause is lifted (spec E-D10).
- **A pause doesn't hold a draw's answer back.** Once ORAO has answered a raffle's request, anyone can read the answer, and anyone can record the winner with `fulfill_draw`, paused or not. An answer that is out stands: a pause that held it back would let the authority wait for the break-glass cancel, and drop a winner that it had seen (section 8). Nor does the break-glass cancel take a raffle whose latest request is answered. A pause still stops a draw from being requested, and asked for again.
- **The authority keeps working under a pause.** It lifts the pause, changes a setting, adds to a registry or removes from one, can hand the authority on, and cancels a raffle. Mainnet can start paused, and open once the registries are seeded (PIG-175).

**What a change reaches:**

| What changes | Read by | A change reaches |
| --- | --- | --- |
| `Config`'s `membership_rules`, `entry_cap`, `full_gang_bonus`, `min_duration`, `max_duration` | The two creates, which check the terms against them and copy them onto the raffle, the cap as its creator set it | Raffles created from then on (spec D14, E-A2) |
| `Config.paused` | The four blocked instructions | Every raffle, at once |
| `Config.authority` | Every instruction of the authority, and the two creates, where it needs no `CreatorEntry` | Everything, at once |
| A `CreatorEntry` | The two creates, for a creator that isn't the authority | Raffles created from then on (spec E-C6) |
| A `PrizeEntry` | `create_raffle` for a token, and `create_core_raffle` for a Core asset | Raffles created from then on (spec E-C7) |

A raffle that exists is checked against its own copy and never against `Config`, so no update can change the rules of a raffle that is running: `claim_entries` reads a raffle's membership rules and its cap from the raffle, `request_draw` reads the pause flag and nothing else of `Config`, `fulfill_draw` reads nothing of it, `cancel_raffle` its authority, and the claims and the reclaims of a prize, `close_entry_accounts` and the closes of a raffle nothing at all (section 3). Nor does a raffle keep a reference to the entries that admitted its creator and its prize: removing either changes nothing for it.

## 6. Errors

| Number | Error | Message | Returned by |
| ---: | --- | --- | --- |
| 6000 | `InvalidRuleKind` | not a membership rule kind the program knows | `init_config`, `update_config` |
| 6001 | `InvalidPrizeKind` | not a prize kind the program knows | `allowlist_add` |
| 6002 | `InvalidEscrowKind` | not an escrow kind the program knows | The claims and the reclaims of a prize, and the closes of a raffle, for an escrow kind byte that no instruction writes |
| 6003 | `InvalidRaffleState` | not a raffle state the program knows | `request_draw`, `fulfill_draw`, `cancel_raffle`, the claims and the reclaims of a prize, `close_entry_accounts` and the closes of a raffle, for a state byte that no instruction writes |
| 6004 | `InvalidCancelReason` | not a cancel reason the program knows | `cancel_raffle`, for a reason byte that is no `CancelReason` |
| 6005 | `InvalidTransition` | the raffle can't move to that state from the one it is in | `request_draw` and `cancel_raffle`, for a raffle that is neither Active nor Drawing, `fulfill_draw`, for one that isn't Drawing, the two claims of a prize, for one that isn't Drawn, and the two reclaims, for one that is Drawing |
| 6006 | `Unauthorized` | the signer isn't the authority this instruction takes | `update_config`, `set_authority`, `accept_authority`, the four registry instructions, and `cancel_raffle` |
| 6007 | `InvalidInitializer` | the signer isn't the program's upgrade authority | `init_config` |
| 6008 | `NoPendingAuthority` | no authority transfer is pending | `accept_authority` |
| 6009 | `Paused` | the program is paused | `create_raffle`, `create_core_raffle`, `claim_entries`, `request_draw` |
| 6010 | `InvalidEntryCap` | the entry cap isn't between 1 and the highest the program allows | `init_config`, `update_config` |
| 6011 | `InvalidFullGangBonus` | the entry cap and the Full Gang bonus don't fit one entry range | `init_config`, `update_config` |
| 6012 | `InvalidDurationBounds` | the shortest duration is zero, or longer than the longest | `init_config`, `update_config` |
| 6013 | `InvalidRuleAddress` | a membership rule's address is zero | `init_config`, `update_config` |
| 6014 | `InvalidRuleUpdateAuthority` | a membership rule's update authority doesn't fit its kind | `init_config`, `update_config` |
| 6015 | `InvalidRuleSymbol` | a membership rule's symbol doesn't fit its kind | `init_config`, `update_config` |
| 6016 | `DuplicateMembershipRule` | two membership rules are the same | `init_config`, `update_config` |
| 6017 | `InvalidCreator` | a creator's wallet is the zero address | `creator_add` |
| 6018 | `InvalidLabel` | a creator's label is empty, or isn't UTF-8 padded with zero bytes | `creator_add` |
| 6019 | `InvalidPrizeAddress` | the account at a prize entry's address doesn't fit the entry's kind | `allowlist_add` |
| 6020 | `CreatorNotApproved` | the creator is neither the authority nor in the Creator Registry | `create_raffle`, `create_core_raffle` |
| 6021 | `PrizeNotAllowlisted` | the prize entry doesn't admit the prize | `create_raffle`, `create_core_raffle` |
| 6022 | `PrizeCollectionUnverified` | the prize names the entry's collection, but isn't verified as part of it | `create_raffle` |
| 6023 | `PrizeNotNft` | a collection entry admits an NFT only: one token, no decimals | `create_raffle` |
| 6024 | `InvalidPrizeAmount` | the prize amount is zero | `create_raffle` |
| 6025 | `InvalidDuration` | the raffle's end isn't between the shortest and the longest duration from now | `create_raffle`, `create_core_raffle` |
| 6026 | `InvalidRaffleCap` | the raffle's entry cap isn't between 1 and the config's | `create_raffle`, `create_core_raffle` |
| 6027 | `FullGangBonusMismatch` | the Full Gang bonus isn't the config's | `create_raffle`, `create_core_raffle` |
| 6028 | `InvalidRulesHash` | the rules hash is all zero | `create_raffle`, `create_core_raffle` |
| 6029 | `InvalidRulesUri` | the rules URI is empty, or longer than the program allows | `create_raffle`, `create_core_raffle` |
| 6030 | `InvalidTitle` | the title is empty, or longer than the program allows | `create_raffle`, `create_core_raffle` |
| 6031 | `InvalidDescription` | the description is longer than the program allows | `create_raffle`, `create_core_raffle` |
| 6032 | `PrizeUnknownPlugin` | the Core prize or its collection has a plugin the program doesn't know | `create_core_raffle` |
| 6033 | `PrizePermanentDelegate` | the Core prize or its collection has a permanent transfer, burn or freeze delegate | `create_core_raffle` |
| 6034 | `PrizeExternalPlugin` | the Core prize or its collection has an external plugin | `create_core_raffle` |
| 6035 | `RaffleNotLive` | the raffle isn't taking entries: it has ended, or it isn't active | `claim_entries` |
| 6036 | `EmptyClaim` | the claim names no NFT | `claim_entries` |
| 6037 | `InvalidRuleIndex` | an NFT's rule index names no membership rule of the raffle | `claim_entries` |
| 6038 | `InvalidTokenAccount` | an NFT's token account isn't a token account of the classic Token program | `claim_entries` |
| 6039 | `NftNotHeld` | the signer doesn't hold the NFT: its token account isn't the signer's or doesn't hold exactly one token, or its Core asset has another owner | `claim_entries` |
| 6040 | `NftDelegatedOrFrozen` | the NFT is frozen, or a delegate can move it | `claim_entries` |
| 6041 | `InvalidNftMetadata` | an NFT's metadata account isn't Token Metadata's account for its mint | `claim_entries` |
| 6042 | `MembershipRuleNotMet` | the NFT doesn't meet its membership rule | `claim_entries` |
| 6043 | `ClaimAccountsLeftOver` | accounts are left over after the claim's last NFT | `claim_entries` |
| 6044 | `InvalidCoreAsset` | an NFT's asset account isn't an asset of Metaplex Core | `claim_entries` |
| 6045 | `NftUnknownPlugin` | the NFT's Core asset has a plugin the program doesn't know | `claim_entries` |
| 6046 | `CreatorCannotEnter` | a raffle's creator can't enter its own raffle | `claim_entries` |
| 6047 | `EntryCapExceeded` | the claim has more NFTs than the wallet can still enter under the raffle's entry cap | `claim_entries` |
| 6048 | `NftAlreadyEntered` | the NFT has already entered this raffle | `claim_entries` |
| 6049 | `RaffleFull` | the raffle can't count another entry or entry account | `claim_entries` |
| 6050 | `RaffleNotEnded` | the raffle hasn't ended: its entries are still open | `request_draw`, for a first request, and the two reclaims of a prize, for a raffle that is Active |
| 6051 | `RaffleHasNoEntries` | the raffle has no entry to draw a winner from | `request_draw`. `fulfill_draw` too, for a raffle that is Drawing without an entry, which no instruction writes. |
| 6052 | `SeedSlotNotRecent` | the slot named for the draw's seed isn't one of the most recent slots with a hash | `request_draw` |
| 6053 | `VrfRequestExists` | the VRF request account for the draw's seed exists already | `request_draw` |
| 6054 | `VrfRequestNotFulfilled` | the VRF request for the draw's latest seed isn't answered yet | `fulfill_draw` |
| 6055 | `NotWinningPosition` | the entry position doesn't hold the winning entry | `fulfill_draw` |
| 6056 | `VrfRequestTooRecent` | the draw's latest VRF request was made less than the retry timeout ago | `request_draw`, for a raffle that is Drawing, before `VRF_RETRY_TIMEOUT_SLOTS` have passed since its latest request |
| 6057 | `VrfRequestFulfilled` | the VRF request for the draw's latest seed is answered already | `request_draw` and the break-glass `cancel_raffle`, for a raffle whose latest request ORAO has answered |
| 6058 | `DrawNotStuck` | the raffle's draw was requested less than the break-glass delay ago | `cancel_raffle`, for a raffle that is Drawing, before `BREAK_GLASS_DELAY_SECS` have passed since its first request |
| 6059 | `CancelReasonMismatch` | the cancel reason isn't one for the raffle's state | `cancel_raffle`, for `DrawStuck` before the request, any other reason once Drawing, and `NotCancelled` |
| 6060 | `EscrowKindMismatch` | the raffle escrows its prize another way than this instruction moves one | `claim_core_prize`, `reclaim_core_prize` and `close_core_raffle`, for a token's raffle. `claim_prize`, `reclaim_prize` and `close_raffle` too, for a raffle whose prize isn't a token, which no create writes with a mint. |
| 6061 | `NotWinner` | the signer isn't the raffle's winner | `claim_prize` and `claim_core_prize` |
| 6062 | `ClaimWindowClosed` | the winner's claim window has closed | `claim_prize` and `claim_core_prize`, from the raffle's claim expiry on |
| 6063 | `PrizeOut` | the prize has left escrow already | `reclaim_prize` and `reclaim_core_prize`, once the prize was claimed or reclaimed |
| 6064 | `RaffleHasEntries` | the raffle has entries, and its prize is for the winner of its draw | `reclaim_prize` and `reclaim_core_prize`, for a raffle that ended with an entry |
| 6065 | `ClaimWindowOpen` | the winner's claim window hasn't closed yet | `reclaim_prize` and `reclaim_core_prize`, for a Drawn raffle before its claim expiry |
| 6066 | `CloseTooEarly` | the raffle's entry accounts can't close before it is settled, cancelled, or drawn past its backstop | `close_entry_accounts`, for a raffle that is Active or Drawing, or Drawn before its backstop |
| 6067 | `EmptyClose` | the close names no entry account | `close_entry_accounts` |
| 6068 | `RaffleNotOver` | the raffle can't close before it is settled or cancelled | `close_raffle` and `close_core_raffle`, for a raffle that is Active, Drawing or Drawn |
| 6069 | `PrizeInEscrow` | the prize hasn't left escrow yet | `close_raffle` and `close_core_raffle`, for a cancelled raffle whose prize isn't reclaimed yet |
| 6070 | `EntryAccountsOpen` | the raffle has entry accounts that aren't closed yet | `close_raffle` and `close_core_raffle`, while the raffle's `open_entry_accounts` isn't zero |
| 6071 | `VrfRequestPartlyAnswered` | the VRF request for the draw's latest seed is partly answered already | `request_draw`, for a raffle whose latest request one or more of ORAO's authorities have answered, short of a quorum |

An error's number is 6000 plus its place in `RaffleError`, and clients match on the number. A new error goes at the end.

## 7. The authority

`Config.authority` is the admin: a Squads v4 vault on mainnet, and a single keypair on devnet and localnet (registries §6).

**From deploy to the vault** (registries §7a):

1. Deploy the program. The deployer's key is the upgrade authority.
2. `init_config`, signed by that key. It is now the config's authority too.
3. Seed the registries from the same key: a `creator_add` for each first creator, and an `allowlist_add` for each first prize.
4. `set_authority` with the vault's address.
5. The vault runs `accept_authority`, as a vault transaction. Until it does, the deployer's key stays the authority.
6. Move the program's upgrade authority to the vault as well (PIG-67).

If the upgrade authority moves first, the vault runs `init_config` itself, as a vault transaction, and pays `Config`'s rent from its own balance. Steps 4 and 5 then fall away, and the vault seeds the registries.

- **Propose the vault, never the multisig account.** Inside a vault transaction only the vault signs. Nothing can sign for the multisig account, so as the authority it would lock the config for good (registries §6).
- **The second step is what makes that mistake harmless.** A proposed address that can't sign can't accept. The proposal stays open, the authority stays in charge, and it proposes again.
- **An accepted transfer can't be taken back** by the old authority. The second step proves that the successor can sign, not that it is the right one.
- **Most key rotation never reaches the program.** Replacing a member or changing the threshold happens inside Squads, and the vault's address stays (registries §7g). `set_authority` is for moving to another multisig.
- **How a vault transaction looks to the program.** Squads' `vault_transaction_execute` calls the instruction with the vault as a signer. The instruction is then an inner instruction, and its event one level further down, at stack height 3 instead of 2 ([events](events.md), section 1).
- **The vault inherits the registries.** The entries stay as the deployer's key made them, so the members review them before they accept (registries §7a). From then on the vault removes them, and their rent is its own.
- **One vault transaction can hold several instructions.** Onboarding a partner is a `creator_add` and the `allowlist_add`s its prizes need (registries §7b), and rotating a creator's key is an add and a remove (registries §7f). Each instruction emits its event, in the order they ran.
- **A vault needs a balance for what it creates:** `Config` in `init_config`, and an entry in each `creator_add` and `allowlist_add`. A remove returns its entry's rent, and the other instructions of the authority create no account. A rotation adds before it removes, so the vault pays the new entry's rent before it has the old one's back. Registries §6 starts the vault with about 0.2 SOL.
- **A vault that creates raffles pays for those too:** the Raffle's rent, its escrow's and the draw fee in each `create_raffle`. `close_raffle` returns the rent, and what the draw left of the fee. It holds the prize in a token account of its own, and signs it over inside the vault transaction. A Core asset it owns itself: `create_core_raffle` costs it the Raffle's rent and the draw fee.
- **A vault's raffle has its prize back without a proposal** (spec D21). A reclaim is anyone's to send, and pays the raffle's `creator` and nobody else: the crank, or anyone, returns a DAO Drop's prize to the vault that created the raffle, and the vault signs nothing. For a token it goes to the vault's associated token account, which the caller pays for where it is gone, and an asset becomes the vault's own again.
- **A vault's raffle closes without a proposal, too** (spec E-S9). A close is anyone's to send, and pays the raffle's `creator` and nobody else: once a DAO Drop is over, the crank, or anyone, closes it, and the vault has its rent back with what the draw left of the fee. The vault signs nothing.
- **A vault that wins claims as a proposal.** `claim_prize` takes the winner's signature, so a vault that entered and won signs its claim inside a vault transaction, which has to execute within the claim window.
- **A vault cancels a raffle as one proposal:** `cancel_raffle` with its reason. The cancel itself creates no account and moves no lamports.
  - A vault transaction fixes its accounts when it is created. The break-glass cancel takes ORAO's account for the raffle's `vrf_seed`, and a later request that lands while the proposal waits for its approvals replaces that seed: the execution then fails with Anchor's `ConstraintSeeds`, and the transaction stays approved and unexecuted. The members propose again, with the new seed's account.
  - Anyone can ask again only once the retry timeout has passed, and only while the vault can pay, which it can for two later requests at the create's prices (section 3). Somebody who sends the vault what each further request costs can go on asking, every five minutes, and keep a proposal stale. The authority then pauses the program, which blocks every request and no cancel, cancels, and lifts the pause (section 5).

## 8. Where this differs from the design documents

| Topic | The designs say | The program has | Why |
| --- | --- | --- | --- |
| `update_config`'s arguments | "Config updates" (spec §10); an event with every setting ([events](events.md)) | One option per setting. The event still carries every setting. | Section 4: a proposal that waits must not undo what lands meanwhile |
| The pause flag | A flag in `Config` (spec §10). The events left open whether it gets an instruction of its own. | A setting of `update_config` | One instruction and one event for every setting. A pause is 7 bytes either way. |
| An update without a change | Unspecified | Succeeds, and emits | Section 3: a second pause isn't an error |
| `init_config`'s arguments | "Config params" (registries §4) | `ConfigSettings`, the pause flag included | Mainnet can start paused, and open once the registries are seeded (PIG-175) |
| Who runs `init_config` on mainnet | The deployer's key, before the authority moves (registries §7a) | Whoever holds the upgrade authority: the deployer's key, or the vault once the upgrade authority has moved | PIG-67 moves the upgrade authority, and PIG-175 initializes after it |
| Limits on the settings | The cap, the bonus and the bounds are values the admin sets (spec §10); the rules' checks are holder-proof §5's | Also the three limits of section 4 on the cap, the bonus and the bounds | The entry accounts are sized for the first two ([account model](account-model.md), section 9), and bounds that fit no raffle are a mistake |
| The upgrade authority check | "Read from the upgradeable loader's ProgramData account" (registries §4) | The same, with the account's address fixed at build time | Section 3. Anchor's usual form takes the program account as well, to read the address from it. |
| `accept_authority` by the wrong signer | "`pending_authority != default` and signer matches it" (registries §4) | `NoPendingAuthority` when nothing is pending, `Unauthorized` otherwise | Two causes, two errors |
| A rule's symbol | "1–10 bytes, NUL-padded, with no NUL before the last non-NUL byte" (holder-proof §5) | Also UTF-8 | Token Metadata's symbol is a string. A rule that isn't one could never match. |
| Errors | `Unauthorized`, `InvalidInitializer`, `NoPendingAuthority` (registries §4) | Those, one per rule of section 4, and `Paused` | An admin page can say which setting is wrong |
| The scaffold's `hello` | "Goes once a real instruction exists" | Removed | It did |
| A creator's label | "Non-empty, valid UTF-8 after trimming zero padding" (registries §4) | Also no zero byte before the padding | The name reads the same whether a reader stops at the first zero byte or drops the trailing ones. A rule's symbol has the same form (section 4). |
| `allowlist_add`'s account | `address_account`, with "`address_account.key == address`" (registries §4) | `prize`. Another account in its place fails with Anchor's `ConstraintAddress`. | A wrong account is a malformed instruction, like any account at the wrong address (section 1). `InvalidPrizeAddress` says that the right account doesn't fit. |
| The order of an add's checks | The validation, then `init` (registries §4) | Anchor creates the entry, then the signer is compared with `Config`, then the arguments are checked | Section 3: an entry that exists fails every add with the system program's error, whoever signs. Whatever fails, the instruction leaves nothing behind. |
| A remove without an entry | "Entry exists at its seeds" (registries §4) | Anchor's `AccountNotInitialized` | The account's absence is the fact, and Anchor reports it before the program runs |
| The seed of a prize entry's kind | `&[kind]` (registries §3) | The same byte, spelled `kind.to_le_bytes()` in the accounts structs | Anchor writes that spelling into the IDL and not the other, and the clients derive an entry's address from the IDL |
| `create_raffle`'s `creator_entry` | A typed account: Anchor fails the create when the entry "no longer deserializes" (registries §5) | An account the program reads itself, at the creator's entry address. It is an entry only if the program owns it and it is a `CreatorEntry`. | Section 3: a wallet that isn't approved gets `CreatorNotApproved` whatever it passes, and a client that follows the IDL can pass the address for every creator, the authority included, which has no entry |
| `create_raffle`'s `prize_metadata` | "Owner + derivation checked in the handler" (registries §5) | The derivation is in the accounts struct, and so in the IDL. The handler checks the owner. | The clients derive the address from the IDL. An account at another address fails with Anchor's `ConstraintSeeds`, also where the create doesn't read it. |
| A `Collection` entry without `prize_metadata` | "Required iff `prize_entry.kind == Collection`" (registries §5) | Anchor's `ConstraintAccountIsNone` | An account that is missing is a malformed instruction, like one at the wrong address |
| A token without Token Metadata, under a `Collection` entry | Unspecified | `PrizeNotAllowlisted` | A token without metadata names no collection |
| A Core prize's instruction | A `create_raffle` that "branches on the admitting entry's kind" (prize escrow §7), with the asset and its collection "in place of `prize_mint` and `prize_metadata`" (registries §5) | An instruction of its own, `create_core_raffle`. `create_raffle` refuses a `CoreCollection` entry with `PrizeNotAllowlisted`. | `create_raffle` takes a mint, two token accounts and two programs for them, and Anchor checks each. A Core asset has none of the five: a branch would make them optional, and leave their checks to the handler. The two instructions share the code of everything but the prize. |
| A Core prize's amount | Unspecified | No argument: `prize_amount` is 1 | An asset is one of a kind |
| An account that is no asset of the collection | Checks 1 and 2 of E-C10 (prize escrow §4) | `PrizeNotAllowlisted` | It is what the entry doesn't admit, as a token of another collection is |
| E-C10's errors | One edge case (spec E-C10) | `PrizePermanentDelegate` and `PrizeExternalPlugin` | Two causes, two errors: the create page can say which |
| A plugin the program doesn't know | Unspecified. Prize escrow §3 has the plugins that take part in a transfer as mpl-core was on 2026-11-04. | Refused, with `PrizeUnknownPlugin` | mpl-core is upgradeable. A plugin this build can't read could do what a permanent delegate does. |
| A permanent plugin that is no delegate | The three permanent delegates are refused (prize escrow §4). `PermanentFreezeExecute` isn't named. | It passes | It has no say in a transfer or a burn (section 3). The tests escrow an asset that has one, frozen. |
| The collection of a Core prize | "Each instruction takes it as an account, and mpl-core validates it" (prize escrow §4) | `prize_collection`, at the entry's `address`. Another account in its place fails with Anchor's `ConstraintAddress`. | The create reads the collection's plugins before mpl-core sees the account, so it has to be the entry's own |
| A transfer that mpl-core refuses | "`create_raffle` fails atomically (E-C4)" (prize escrow §5) | mpl-core's error: 26 or 9 | As the Token program's error for a token that doesn't move |
| What reaches an escrowed asset | "The prize is stuck, but can't be taken" (prize escrow §5) | The same, for the mpl-core that mainnet runs today | Section 3. The tests run prize escrow §3 and §5 against that mpl-core, and fail on a later one that takes a plugin which approves a transfer. |
| A prize of zero | "Zero amounts reject" (spec E-C4) | `InvalidPrizeAmount` | It needed a name |
| The order of `create_raffle`'s checks | The gates, then the escrow (registries §5) | Anchor creates the Raffle and the escrow, then the program checks the pause, the creator, the prize and the amount, then the prize moves | Section 3: a nonce in use fails with the system program's error before the program checks anything of its own. Whatever fails, the instruction leaves nothing behind. |
| The escrow's creation | An escrow ATA (spec D11) | Created unless it exists | [Account model](account-model.md), section 9: the raffle's address is public before the raffle exists, so anyone can create the escrow first |
| Programmable NFTs | Open: "without that path, a pNFT prize fails atomically at create" (registries §11, Q1) | They fail at the transfer, with the Token program's error 17 | Token Metadata's own transfer isn't built. The allowlist needs no change when it is. |
| A collection-level entry for a legacy Token Metadata collection | "Likely the same creator/symbol rule shape" as a membership rule (PIG-88's plan, which the issue repeats) | None. The three kinds of registries §3. | Registries §7c decided it: such a collection's NFTs are listed one by one, as `Mint` entries. A `PrizeEntry` has no room for a rule ([account model](account-model.md), section 4). Once SOL Gang and Girl Gang are certified collections (PIG-223), a `Collection` entry admits each. |
| The cap override | Optional, "bounded `1..=snapshot cap`" (spec E-A4, D6) | `entry_cap` in the terms, always given: 1 to `Config.entry_cap` | Rules §7's hardening. The rules document states the cap, so every create knows it. A cap left out would be whatever `Config` holds when the create lands, which need not be the document's. |
| The Full Gang bonus at create | Copied from `Config` (spec D14). As an "optional hardening", assert that it equals `Config`'s (rules §7) | The terms state it, and the create fails with `FullGangBonusMismatch` unless it is `Config`'s | The document gives the bonus. An update of the bonus between the document and the create would otherwise make a raffle that contradicts its rules (spec E-I7). |
| The end of a raffle | "Duration within bounds" (spec §7) | `end_ts`, a time. The duration is counted from the cluster time of the create. | The rules document names the closing time (rules §4), and the create carries the document's hash |
| The draw fee's amount | "Deposited by the creator" (spec §8). "Compute the fee from the Rent sysvar at create time" (PIG-114 §3). | Set by the program, from the Rent sysvar and three constants. No argument. | Spec E-C9 holds without a check: no create can fund less. A fee that the creator chose would need a floor made of the same constants. |
| An unfunded draw fee | "Reject" (spec E-C9) | The system program's error 1, when the creator can't pay it | The fee is a transfer the program makes. When it fails, nothing of the create stays. |
| Lamports already in the vault | "No obstacle" ([account model](account-model.md), section 9) | No obstacle, and not counted: the creator pays the whole fee | `draw_fee_lamports` is what the creator paid. What was in the vault before returns to the creator with the rest. |
| The title | "At most `MAX_TITLE_LEN` bytes" (the account model, as PIG-86 left it) | 1 to 64 bytes | Every raffle is listed by its title, and the rules generator refuses an empty one (rules §4) |
| The description | "A description or its hash" in the instruction's data (architecture §9, flag 1). Its limit was left to this issue ([events](events.md), section 7). | The text, at most 100 bytes | The indexer shows it without fetching the rules document. 100 bytes is what the largest create leaves in a Squads vault transaction (section 3). |
| The GM period tag | "Optional GM period tag" (PIG-141) | The nonce | [Account model](account-model.md), section 2: as a seed it also stops a second create for the period while the first raffle exists |
| `rules_uri`'s form | "1–96 bytes of UTF-8", and the program "doesn't parse the scheme" (rules §2) | The same | A later change of storage needs no upgrade. A `String` is UTF-8 by its type. |
| An NFT's accounts in a claim | "Per NFT: mint, token account, metadata" (the issue), "account triples" (spec §6) | The token account and the metadata, then the NFT's receipt. No mint. | PIG-133 §6: the rule reads nothing of the mint, and the token account names it. Without it a transaction takes 8 Token Metadata NFTs where it took 6. |
| The metadata's address | "Re-deriving the PDA is equivalent" (holder-proof §4) | Not derived | Section 3: Token Metadata's ownership, the account's key and the mint it names bind it to the mint. A derivation would cost a search for every NFT (PIG-133 §6). |
| How the metadata is read | "Borsh-decode the account up to and including `creators`" (holder-proof §4). The spike decoded into a struct of byte lists. | Read in place, through the token standard: each field is a slice of the account's own data, where the lengths before it put it | The same bytes mean the same. A length that the account doesn't back fails the read, and can't ask for memory. The four fields after the creators are read for the print (below). |
| A print of a Piggy | "Only the verified flag authenticates", and setting it "takes `Pigv3g…`'s signature". `token_standard` is "deliberately not checked" (holder-proof §4). | Refused: an NFT whose token standard is an edition's fails its rule. A missing standard still passes. | Token Metadata copies a verified creator onto each print, and takes any address as a print's update authority, so the rule's three fields don't tell a print from a Piggy. The tests print one with the Token Metadata program that mainnet runs: it has all three, and only its token standard keeps it out. The design didn't weigh prints. It checked that no other metadata met the rules on 2026-11-01, which says that no print existed then, and not that none can. |
| An NFT that is listed or frozen in its owner's account | "Ownership check fails (owner ≠ signer or amount ≠ 1)" (spec E-E4). The policy was left to this issue (holder-proof §0). | `NftDelegatedOrFrozen`: the token account is frozen, or has a delegate with an allowance | The owner and the amount alone admit an NFT that never left the wallet, and spec §6 says a listed or delegated one doesn't count. The token account says both, so the check needs no account more (PIG-133 §3). A Core asset has its own rows, below. |
| A delegate without an allowance | Unspecified | No obstacle | It can move nothing, and Token Metadata doesn't freeze an account for one |
| How a Core asset is read | "All three fields sit at fixed offsets in the asset's base record" (holder-proof §4). The spike read those 66 bytes. | The base record whole, in place, then the registry of the asset's own plugins | The three fields are where holder-proof has them. The plugins come after the asset's name and its URI, so the record is read to its end, and what doesn't read as one is no asset. |
| A Core asset that is listed, staked or frozen | "How Core freeze and transfer delegates (listings) are handled belongs to PIG-84 (E-E4)" (holder-proof §4), which left it to PIG-143 | `NftDelegatedOrFrozen`: the asset's `FreezeDelegate` has frozen it, or its `TransferDelegate` is in the hands of an address or of the update authority | A token account's policy, on what a Core asset has in a token account's place (section 3) |
| An asset's permanent delegates | Unspecified | They count too: a `PermanentFreezeDelegate` that has frozen the asset, and a `PermanentTransferDelegate` in anybody's hands | The policy asks whether the asset is frozen and who can move it, and not who arranged that. A frozen token account is refused whoever froze it. The update authority takes a permanent transfer delegate back from whoever holds it, so the owner's own hands are no safer than a delegate's. |
| Who signs an asset into a collection | "An asset joins `Collection(J3nH…)` only with the signature of that collection's update authority" (holder-proof §4) | Also an update delegate that the collection names | mpl-core takes that signature for a create in the collection, which the tests run. The trust is the update authority's own: it names its delegates, and the authority vouches for a collection with the plugins it has (section 9). |
| A burn delegate | Unspecified | No obstacle | It destroys an asset and moves none. Nobody else comes to hold the asset, and an entry stands when its NFT is burned (spec E-E8). |
| A freeze delegate that hasn't frozen the asset | Unspecified | No obstacle, in whoever's hands | It locks nothing until it freezes, and never moves an asset. A token account's delegate is refused because it can move the token. |
| A collection's plugins in a claim | "On a Core asset both are plugins, the asset's own or its collection's" (this document, as PIG-84 left it) | Not read: a Core NFT brings its asset, and nothing else | An owner's freeze and transfer delegates are only ever on the asset. What a collection can hold over its assets is a permanent delegate, which mpl-core takes only where it creates the collection: the authority vouches for it with the rule (section 3). Reading it would cost every claim the collection's address, and PIG-133's batch its twelfth Core asset. |
| A plugin the program doesn't know, on a claimed asset | Unspecified | Refused, with `NftUnknownPlugin` | As for a Core prize: mpl-core is upgradeable, and a plugin this build can't read could freeze the asset or hand it to a delegate. |
| External plugins and royalties on a claimed asset | Unspecified | Not read | An oracle's say is in an account of its own, which no claim brings. A rule set names programs, and not who has an asset. |
| An account that is no Core asset | `NotCoreAsset` (the spike) | `InvalidCoreAsset` | One error each for the asset's account, for who owns it, for who controls it, and for the rule, as for a token (below) |
| A claim that is short of an account | `MissingAccounts` (the spike) | Anchor's `AccountNotEnoughKeys` | A missing account is a malformed instruction, like one at the wrong address (section 1) |
| Accounts left over, and a claim without an NFT | Unspecified. The spike refused both. | `ClaimAccountsLeftOver` and `EmptyClaim` | Section 3: a claim's accounts come out even with its NFTs |
| The raffle's address in a claim | Unspecified | Checked against the raffle's own creator and nonce | Every account of the program's is taken at its address (section 1) |
| A claim's errors | One `RuleMismatch` for every part of the rule (the spike) | `MembershipRuleNotMet` for the rule, and one error each for the token account, for who holds it, for who controls it, and for the metadata | The claim page can say which: a look-alike, a sold pig, a listed one |
| A claim's ranges | "Emit `EntriesClaimed` with the new range(s)" (PIG-144) | One range for a claim | Nothing else enters the raffle while a claim runs, so its entries are one run of indexes ([events](events.md), section 6) |
| Entry seeds | `[raffle, nft_mint]` and `[raffle, wallet]` (spec §5, §7) | `[b"receipt", raffle, nft]` and `[b"position", raffle, wallet]` | [Account model](account-model.md), section 8: one address space would let a wallet collide with an NFT's receipt |
| How a receipt is created | "Init `EntryReceipt` PDA per NFT" (PIG-84) | By the claim itself, with the system program's `CreateAccountAllowPrefund` | A receipt follows its NFT's accounts, where Anchor's `init` doesn't reach. A plain create fails on an address that holds lamports, which anyone can send (PIG-133 §6). |
| An NFT that is entered | "Fails if it exists" (PIG-84). `AlreadyEntered` (the spike). | `NftAlreadyEntered`, checked before the create | The system program's own answer is its error 0, "already in use", which says nothing of an NFT |
| A receipt at another address, or one that isn't writable | `WrongReceipt` for the first (the spike) | Anchor's `ConstraintSeeds` and `ConstraintMut`, naming `entry_receipt` | A malformed instruction, like an account of the instruction's own at the wrong address (section 1). Without the second check the create would fail in the runtime, without a number. |
| How a position is created | `init_if_needed` (the spike) | The same. A claim tells a position it has just opened by its `raffle`, which is still zero. | Anchor hands over a new account with every byte zero, and a position names its raffle from its first claim on |
| When the cap is checked | "The batch rejects as a whole if it would exceed the remaining allowance" (spec E-E1). The spike counted NFT by NFT. | Before any NFT is read, on the claim's rule indexes | The indexes say whether a claim fits: how many NFTs it has, and of which collections. A claim past the cap creates no receipt on its way to failing, and what the claim allocates is bounded by the cap and the three collections. |
| An NFT past the cap that completes the Full Gang set | "Accepted at cap for the bonus" (spec E-E16) | Entered in the claim that completes the set, for a receipt and no entry: one NFT for each collection that the wallet hasn't entered and the claim brings once | Section 3: the claim then adds the bonus, and nothing else is past the allowance |
| An NFT past the cap that adds a collection and leaves the set short | Unspecified. The spike entered it, for no entry, and left the rest to the app, which "sends them only as a full set" (PIG-133 §6, spec §6). | Refused, with `EntryCapExceeded` | Spec E-E1 refuses a claim past the allowance but for a completing NFT, "for the bonus". An NFT entered short of the set uses up its one entry in the raffle and earns its wallet nothing. The program backs the app's rule here, as it backs the app's count of the allowance. |
| The order of a claim's NFTs | Unspecified. The spike gave the allowance to a claim's first NFTs, and asked each one past it for a collection that nothing before it had brought. | No order: a claim fits by its rule indexes, whichever of its NFTs are the entries. A claim fits exactly when the spike's rule takes it in some order, and it completes the set. | The same NFTs would otherwise fit in one order and fail in another. The app sends the completing NFTs last (spec §6), which fits either way. |
| A set completed in a raffle without a bonus | Unspecified | Completed and marked, for no entry | One rule for every bonus that `Config` can hold |
| The bonus in a raffle with a cap of its own | "On top of the cap", with a cap of 10 (spec §5). A GM raffle has "one entry per holder" (spec §4). | On top of any cap: a GM raffle's wallet has 1, and 3 more for the set | The bonus is `Config`'s in every raffle, and a create can't state another (above). The program has no raffle types (section 9). |
| The creator's exclusion | "`claim_entries` rejects `signer = raffle.creator`" (spec E-E12). A constraint on the raffle (the spike). | `CreatorCannotEnter`, in the handler, after the pause and the raffle's state | A constraint runs before the handler, and the pause comes before every other check of the program's own (section 9) |
| A count that doesn't fit | "Checked math regardless" (spec E-D9) | `RaffleFull` | It needed a name. `open_entry_accounts` is checked like `total_entries`. |
| Who pays an entry account's rent | "Receipts and positions record the rent payer" (PIG-84) | `wallet`, which each account names | [Account model](account-model.md), section 8: the wallet that claims is the one that pays |
| NFTs in one transaction | "~6 NFT proofs per tx" (spec §5), "normally two" transactions for ten | 8 Token Metadata NFTs or 12 Core assets. Ten Core assets are one transaction, and any ten two at the most. | Section 3: the mint isn't passed, and the receipt's 33 bytes are counted |
| The draw's provider | Switchboard On-Demand, with a commit and a reveal (spec D3 and §8, ADR-1, the issue's title) | ORAO VRF: one request, which ORAO's authorities answer | PIG-114: Switchboard shut down in September 2026, and ADR-1 names ORAO as its fallback. There is nothing to commit or to reveal. |
| Who sends `request_draw` | "Permissionless" (spec §8). The spike's request had no signer either. | No account signs | The sender pays its transaction's fee, which the transaction says. The instruction has nothing to ask of it. |
| The slot whose hash the seed mixes in | The newest entry of SlotHashes: "the crank passes the slot it expects to be newest", and "each landing slot has exactly one valid hash" (PIG-114 §3) | A slot that the caller names, one of the 152 newest with a hash | No client can do the first. On a local validator, a read at `processed` showed the newest hash one slot behind the slot it read, and a transaction sent at once landed in the next slot, where the sysvar had a newer entry: the one that the request would have had to name. Section 3 has what the window is. |
| A request that somebody asked ORAO for first | "Check its address and owner and adopt it" (PIG-114 §3) | Refused, with `VrfRequestExists` | The spike's seed was known ahead, so a request that it couldn't adopt would have blocked it for good. A seed with a slot's hash in it is replaced by the next slot's. Adopting would let whoever sends the request look at ORAO's answer first, and choose between this seed and another. |
| What a draw's fairness rests on | Three assumptions: ORAO helps nobody choose, ORAO never fulfills a request within the slot it lands in, and an honest crank lands early (PIG-114 §3) | The first, and the program's own rule that a request account is new | The second was there for an adopted request, and a request is no longer adopted. The third was there for a caller that knows an answer before it requests. Only ORAO's authorities could, since a raffle is bound to a seed before ORAO has a request for it: that is the first assumption, as before (section 3). |
| A second request | "Re-request only after the retry timeout" (the issue, spec E-D4) | `request_draw` again, for a raffle that is Drawing, once `VRF_RETRY_TIMEOUT_SLOTS` have passed since its latest request, and while none of ORAO's authorities has answered that one | PIG-152. One instruction for every request: the later one takes the latest request's account too, as an optional one. `Raffle::request_draw` writes both kinds (section 9). |
| The retry timeout | "The retry timeout" (spec E-D3, E-D4). "A few minutes leaves ample margin" (PIG-114 §3). | 750 slots, about five minutes, from the slot that the latest request ran in | Slots, because ORAO answers in blocks: in a median of 7 and in 131 at the slowest on devnet (PIG-114 §2.2). A constant, like the other timers, so that it can't change under a raffle ([account model](account-model.md), section 6). |
| A later request and an answer | "Only while the current request is still unfulfilled" (PIG-114 §3) | Only while none of ORAO's authorities has answered it: `VrfRequestFulfilled` once a quorum has, and `VrfRequestPartlyAnswered` once one or more have, short of a quorum | An answer that is out stands. Otherwise whoever didn't like the winner could ask again, and drop it. Nor may a later request race the answer that completes the quorum, which whoever sees it before it lands can read the winner from: security finding F-3, fixed in PIG-449 (section 3). |
| A request too early, twice, or without an entry | "Reject" (spec E-D3, E-D1) | `RaffleNotEnded`, `VrfRequestTooRecent`, `RaffleHasNoEntries` | Three causes, three errors: the crank takes the second for somebody else's request, and treats it as done |
| A vault that can't pay | "A request that the vault can't pay for fails whole" (this document, as PIG-141 left it) | The same, with the error of whoever refuses the payment: the system program, ORAO or the runtime | Section 3: the program has no check of its own, which would have to copy ORAO's prices |
| Who funds a shortfall | Left open: "the cranker never pays net, so the decision has to name who does" (PIG-141's comment on PIG-83) | The raffle's creator. The program has no instruction for it: a plain transfer to the vault does. | What the vault holds returns to the creator, so it is the one party that a top-up costs nothing but what the draw spends. PIG-152 confirmed it: a later request is where a shortfall arises, and the tests run the creator's top-up for a fourth request (section 3). |
| The provider seam | "`fulfill_draw` verifies a provider-specific proof account", and "the crank drives providers behind a trait" (ADR-1) | `src/vrf.rs` is the one module that names ORAO, and the accounts are `vrf_network_state`, `vrf_treasury`, `vrf_request` and `vrf_program` | Another provider replaces that module and what those accounts are. The Raffle's fields and the events name no provider. |
| The draw's tests | "Deterministic tests with mocked VRF" (PIG-83), "mocked-randomness tests" (PIG-146), "a mocked randomness account" (architecture §8) | No mock: the ORAO program that devnet runs, with keys of the tests' as its fulfillment authorities. A test that needs a given entry to win picks the keys whose answer draws it. | PIG-114 §2.1: ORAO's own request and fulfillment run in LiteSVM. What ORAO takes and refuses in the tests is what it does on a cluster, and what the program reads is what ORAO writes. |
| The draw's second half | A `fulfill_draw` "callback" of the provider's (spec §3), then a permissionless finalize that passes the winner's position (spec §7, §8, the issue) | One instruction, `fulfill_draw`, which anyone sends: it reads ORAO's answer and takes the position | ORAO calls no program: its authorities write the answer into the request account, where anyone reads it. Spec §8 has the winner, `drawn_at` and Drawn land in the finalize. A step before it would only store `winner_index` early, which the answer already fixes, and cost a second transaction. |
| The winning entry | `winner_index = randomness % total_entries`, of "u64 randomness" (spec §8, E-D8) | The first 8 of ORAO's 64 bytes as a little-endian `u64`, modulo `total_entries` | ORAO's randomness is 64 bytes. The spike's `consume` read the first 8 the same way (PIG-114). |
| The pause and the draw's answer | The pause blocks `request_draw`, and "freezes progression, never funds" (spec §10). Finalize isn't in the pause matrix. | `fulfill_draw` is open while the program is paused | An answer is out once ORAO gives it. A pause that held it back would let the authority wait for the break-glass cancel, and drop a winner that it had seen. The request, which starts a draw, stays blocked (section 5). |
| A wrong position | "Constraints verify the account belongs to this raffle and its range contains `winner_index`" (spec E-D6) | Anchor's `ConstraintSeeds` for a position of another raffle, and `NotWinningPosition` for a position of the raffle that doesn't hold the entry | The position's address is checked like any account's (section 1). Its ranges are the program's to read. |
| An answer that isn't there yet | Unspecified | `VrfRequestNotFulfilled`, and the raffle stays Drawing | The crank waits for ORAO, and sends again |
| The proof's reference | "Store the winner, the randomness/proof reference and `drawn_at`" (the issue) | `vrf_randomness` on the Raffle. `WinnerDrawn` names the request account. | The Raffle's `vrf_seed` derives the request account, and the transactions that answered it hold ORAO's authorities' signatures (PIG-114 §2.1). A field with the address would say nothing new. |
| `cancel_raffle` in the instruction inventory | Missing from the original inventory (the issue). "Admin, before `request_draw`, reason recorded" (spec E-A1, §7). | `cancel_raffle`, the authority's, with a `reason` argument | The issue added it. One instruction for both edges, as the events' one `RaffleCancelled` has it ([events](events.md), section 7). |
| The recorded reason | "Reason recorded" (spec E-A1). "The app labels the raffle Cancelled with the reason." | A `CancelReason` byte, which the raffle keeps and the event carries | A code, which the app words in any language ([account model](account-model.md), section 5). Nothing free-form goes on the chain. |
| Which reason which cancel takes | Unspecified | `DrawStuck` is the break-glass cancel's and no other's: `CancelReasonMismatch` otherwise | `DrawStuck` says "the randomness never arrived" ([account model](account-model.md), section 5), which no raffle before its request can say. So the reason says which cancel it was. |
| The break-glass cancel and an answer that is out | "≥ 7 d stuck in Drawing" (spec E-D5). The account model left it to this issue. | Also the latest request unanswered by a quorum: `VrfRequestFulfilled` otherwise | A raffle whose answer is out isn't stuck: anyone records its winner with `fulfill_draw`, the pause or not. Without this rule the authority could drop a winner that it had seen, as a pause that held answers back would let it (section 5). |
| A cancel once Drawing, before the delay | "Not allowed once Drawing ... except the E-D5 timeout path" (spec E-D7) | `DrawNotStuck` before the delay, and `InvalidTransition` once Drawn or later | Two causes, two errors: the admin page can say when the break-glass cancel opens. |
| Who cancels | "Admin" (spec §7), "the admin may cancel" (spec E-D5) | `Config.authority`, with `has_one`, and no pause guard | The authority's instructions all work so ([account model](account-model.md), section 9). A pause doesn't block a cancel (spec §10). |
| A Core prize's claim and reclaim | `claim_prize` and `reclaim_prize` for both kinds, through `TransferV1` for an asset (prize escrow §4) | `claim_core_prize` and `reclaim_core_prize`, instructions of their own | As for the create (above): a token's take a mint, two token accounts and three programs, and Anchor checks each. The two of a kind share the payout, and all four the checks, `Raffle::claim_prize` and `Raffle::reclaim_prize`, and the events. |
| Who reclaims | Anyone, with the destination fixed to `raffle.creator` (spec D21) | The same: `caller` signs, and `creator` is the raffle's own | As decided. Anchor refuses another creator, and another destination than its associated token account. |
| Where a token prize goes | "An ATA of the winning wallet" (spec E-S5), the creator's ATA, with `init_if_needed` for the reclaim (prize escrow §2) | The associated token account of the winner or of the creator, which Anchor creates at the signer's cost unless it exists, for the claim too | A winner that never held the token has no account for it. The account and its rent are the winner's own. |
| What a token's claim or reclaim moves | The prize | Everything in the escrow, which `amount` in the event says | Anyone can send the escrow tokens, and a token account with a balance doesn't close ([account model](account-model.md), section 9) |
| The claim window's edge | "Within 30 d", and "after 30 d unclaimed" (spec §7, E-S1) | The claim before `drawn_at` and `CLAIM_WINDOW_SECS`, the reclaim from it on | Each second belongs to one of the two, as `end_ts` splits a claim of entries from a request |
| A second claim, and a reclaim of a prize that is out | "State gate" (spec E-S3); `prize_out` stops a second reclaim of a cancelled raffle (prize escrow §6) | `InvalidTransition` for a claim. `PrizeOut` for a reclaim, checked before the state. | A claim takes a Drawn raffle and no other. One error for every prize that is out tells the crank that the raffle is done, whatever its state. |
| The errors of a claim and a reclaim | "Reject" (spec E-S4), "after expiry" (spec E-S1), "entries = 0" (spec E-D1) | `NotWinner`, `ClaimWindowClosed`, `ClaimWindowOpen`, `RaffleHasEntries` and `PrizeOut`, with `RaffleNotEnded` again | One cause, one error: the raffle's page can say which |
| An instruction for the other escrow | Unspecified | `EscrowKindMismatch`, which the program checks first. A token's instruction on a Core raffle fails in Anchor before that: the account at its `prize_mint` is no mint. | A Core instruction on a token's raffle would otherwise hand mpl-core a mint |
| The collection in a Core claim or reclaim | "Each instruction takes it as an account, and mpl-core validates it" (prize escrow §4) | Optional: the one the asset names when the instruction runs, or none | The update authority can move the asset out of any collection (prize escrow §5). mpl-core refuses a collection that isn't the asset's, and a missing one where the asset names one. |
| An oracle on an escrowed asset | "The prize is stuck, but can't be taken" (prize escrow §5) | Stuck while the oracle refuses. The accounts after the instruction's own go to mpl-core, the oracle's among them. | mpl-core refuses a transfer whose oracle's account it isn't given. Without them every oracle would hold the prize, one that lets it go included. |
| An asset at a Raffle's address that isn't its prize | Unspecified. "PIG-82 and PIG-153 decide whether anything returns one" (this document, as PIG-142 left it) | Nothing returns it: only the raffle's `prize_mint` moves | The program signs as the Raffle for its prize and for nothing else. Whoever sent the Raffle an asset gave it away, as one gives away a token sent to any program's address. |
| Who closes entry accounts | "Permissionless" (spec §9) | No account signs | The sender pays its fee and gains nothing: the rent goes to the wallets that paid it. The instruction has nothing to ask of it. |
| When a close is allowed | `state ∈ {Settled, Cancelled}`, or a Drawn raffle from `drawn_at` + 30 d + 30 d on (spec §7, E-S8) | The same: `Raffle::require_closable`, before any entry account is read | As decided. The backstop is `Raffle::backstop_at`, of two constants. |
| An early close | "Early ... closes fail" (spec §9, E-S6) | `CloseTooEarly`, whatever the state | It needed a name. The raffle's state and its `drawn_at` say when its closes open, so one error says it. |
| The recorded payer | "Lamports always return to the recorded payer" (spec §9) | The entry account's `wallet`. The account after the entry account has to be it. | [Account model](account-model.md), section 8: the wallet that claims is the one that pays. A close names no destination of its own. |
| A redirected close | "Fail" (spec §9, E-S6) | Anchor's `ConstraintAddress`, naming `wallet` | A wallet at another address is a malformed instruction, like a reclaim's `creator` that isn't the raffle's (section 1) |
| A batch of closes | "Batched (many accounts per transaction)" (the issue) | Each entry account with its wallet after it, after the instruction's own | Its discriminator tells a position from a receipt, so no argument says which is which. A wallet's address is in a transaction once, however many of its accounts follow, and each of its places takes a byte. |
| An account that is no open entry account of the raffle | Unspecified | Anchor's errors for an account of the wrong owner, type or address, naming `entry_account` | A malformed instruction, as for an account of the instruction's own (section 1). An account that a close has closed is no account at all: `AccountNotInitialized`. |
| A close of nothing | Unspecified | `EmptyClose` | As `EmptyClaim`: a close without an entry account would only emit an event |
| How an entry account closes | "Close" (spec §9) | Whole, as Anchor's `close` leaves an account, written by hand | The entry accounts follow the instruction's own, where Anchor's `close` doesn't reach. One that only lost its lamports could be funded again in the same transaction ([account model](account-model.md), section 9). |
| The count of open entry accounts | "Subtract from `open_entry_accounts`" (prize escrow §7) | Subtracted, and held at zero rather than below | Nothing about the count may hold a refund back (spec §2, Invariant 1). A close takes off only what the raffle counts, so it never goes below zero in any case. |
| A Core prize's close | One `close_raffle` (spec §9), which has "nothing to close" for a Core prize (prize escrow §4) | `close_core_raffle`, an instruction of its own | As for the create, the claim and the reclaim: a token's close takes a mint, the escrow and the Token program, and Anchor checks each. A Core asset has none of the three. The two share `Raffle::close_raffle`, the close of the vault and the Raffle, and the event. |
| When a raffle closes | "After a terminal state, with its entry accounts closed or past the backstop" (the issue). `prize_out` and `open_entry_accounts` = 0, "replacing 'closed or past the backstop'" (prize escrow §6, §7). | Settled or Cancelled, with `prize_out` set and `open_entry_accounts` at zero: `Raffle::close_raffle` | As prize escrow §6 decided. A raffle past its backstop is still Drawn, with its prize in escrow: it waits for the reclaim, as a Core asset has to. |
| A close too early | "Closing a non-terminal raffle fails" (the issue) | `RaffleNotOver`, `PrizeInEscrow` and `EntryAccountsOpen`, in that order | One cause, one error: the crank reclaims after `PrizeInEscrow`, closes the entry accounts after `EntryAccountsOpen`, and waits after `RaffleNotOver` (section 9) |
| Who closes a raffle | "Creator/anyone" (spec §7). "Permissionless caller, fixed destination" (the issue). | No account signs. Every lamport goes to the raffle's `creator`. | The sender pays its fee and gains nothing. The instruction has nothing to ask of it. |
| Tokens sent to the escrow after the payout | "It empties the token escrow before closing it" ([account model](account-model.md), as PIG-86 left it) | Burned, signed for as the Raffle, and then the escrow closes | Decided in PIG-153. The Token program closes no account that holds tokens, so one base unit would hold the close back for good. A burn needs no signer and no account but the mint. Paying them to the creator would put a signer and three accounts in every close, and its sender would pay for the creator's token account where it is gone, even for an empty escrow. No instruction moves such tokens anywhere: the prize was out before they came. |
| An answer that ORAO gives after the close | "PIG-153 decides whether to add" an instruction that returns its rent to the creator ([account model](account-model.md), as PIG-86 left it) | None. The rent stays at the vault's address, until a raffle of the same creator and nonce takes it in with its fee. | Decided in PIG-153. Such an answer is to a request that a later one replaced, or to a raffle cancelled as stuck, and returns 3,108,960 lamports at today's rent. An instruction of its own, with an event of its own and a sweep that watches closed raffles' vaults, would cost more than it returns. |
| What the Raffle owns besides its own accounts | "PIG-153 can weigh" an asset left at a closed Raffle's address for good (this document, as PIG-82 left it) | Left where it is: an asset that anyone sent the Raffle, and a token account of another mint that anyone made for it | The close changes nothing for either. The program signs the prize out and nothing else, before the close as after it, so whoever sent the Raffle an asset, or tokens, gave them away. |

## 9. What the later issues have to keep true

- **Every instruction.**
  - It has a module in `src/instructions`, a row in section 2 and a section in section 3, with its accounts in a table. The tests fail until it does.
  - Its accounts struct has `#[event_cpi]`, and it emits once, after its last change ([events](events.md), section 7).
  - A new error goes at the end of `RaffleError`, with a row in section 6.
- **The authority's instructions.** `Config` with `has_one = authority @ RaffleError::Unauthorized`, and no pause guard: `cancel_raffle` too (PIG-152).
- **The two creates, what landed (PIG-85, PIG-141, PIG-142) and has to stay.**
  - Each calls `Config::require_not_paused`, before every other check of its own.
  - The creator is the authority exactly when it is `Config.authority` at that moment. Any other creator needs its `CreatorEntry`, the account at `[b"creator", creator]` (registries §5).
  - Each takes the `PrizeEntry` that admits the prize, and checks the prize against it by its kind (registries §5, prize escrow §4). `allowlist_add` checked only what section 3 lists: not that a `Collection`'s mint is a certified collection, nothing about a `Mint`'s supply or its freeze authority, and nothing about a Core collection's plugins.
  - Each reads both entries and writes neither, and the raffle stores no reference to them (spec E-C6, E-C7). The authority gets no way around the allowlist (registries RD5).
  - A `PrizeEntry`'s seeds are its own `kind` and `address` there (registries §5). [Releases](releases.md), section 7, has what that means for the IDL and the clients.
  - The Raffle is written whole, by `Raffle::new`: a field the create doesn't set is zero because the code says so.
  - Each checks the terms after the pause, the creator and the prize, and `create_raffle` after the amount too, against `Config::settings` as it is when the create runs. The raffle keeps that copy and the cap of its terms, and no later instruction reads `Config`'s rules, cap, bonus or bounds for a raffle (spec D14).
  - The fee is `Raffle::draw_fee`, from the Rent sysvar. No argument sets it, and the whole of it moves, whatever the vault held before.
  - The description is in the event and in the instruction's data, and in no account.
  - What isn't about the prize is one piece of code for both: `is_creator_entry`, `RaffleTerms::validate`, `Raffle::new`, `fund_vault` and `raffle_created`. A change to one of them changes both creates.
- **`request_draw`, what landed (PIG-83, PIG-152) and has to stay.**
  - It calls `Config::require_not_paused` before every other check of its own, and reads nothing else of `Config`. No account signs.
  - `Raffle::request_draw` is the one place a request is written, the first and every later one, and the whole of what a request asks of a raffle. A first request: the state, the end, the entries and the slot, in that order. A later one: the state, the retry timeout, the latest request's answer and the slot. Only the first moves the raffle, through `Raffle::transition`, and writes `draw_requested_at`.
  - `Raffle::replaced_seed` says which request's answer a later request reads: the raffle's `vrf_seed`, once `Raffle::retry_slot` has come. The handler reads it from `vrf_previous_request` with `latest_request`, at the address that `check_request_address` holds it to, and `vrf::answered` says how far ORAO's authorities have answered it: `Answered::No`, `Partly` or `Fully`. It asks again only while none has. Never ask again once the latest request is answered: whoever didn't like the winner could drop it (PIG-114 §3). Nor once one of ORAO's authorities has answered it: whoever sees the answer that completes the quorum before it lands could ask again ahead of it, for a second draw (security finding F-3, PIG-449).
  - The retry timeout counts from `vrf_requested_slot`, the latest request's, and the break-glass delay from `draw_requested_at`, the first request's. A later request mustn't move the second: anyone can send one.
  - `Raffle::draw_seed` is the seed. Its recipe is part of the interface, like an address's seeds: a caller derives the request account from it, and both clients have it ([releases](releases.md), section 2).
  - The hash in the seed is of the slot that the caller names, read from the SlotHashes sysvar at the sysvar's own address, among its `VRF_SEED_SLOT_WINDOW` newest entries. It is no randomness: nothing is ever drawn from a slot's hash, or from a blockhash.
  - The request account is at the address that `vrf::find_request_address` gives for the seed, and new. Never adopt one that exists: its answer may be known (section 3).
  - The vault pays, signed for with `[b"vault", raffle]` and `Raffle.vault_bump`. The program checks no balance: a request that the vault can't pay for fails whole, in ORAO or under it, and leaves the raffle as it was.
  - `src/vrf.rs` is the one module that names ORAO. A unit test there holds `VRF_REQUEST_SPACE` and ORAO's two addresses to ORAO's own crate, and the `draw` tests run ORAO's own program.
  - It emits `DrawRequested` after ORAO has the request, with the Raffle's fields as they then are and the request account's address ([events](events.md), section 7).
- **The draw fee and the vault (PIG-141, PIG-83, PIG-152, PIG-153).**
  - The fee covers `DRAW_FEE_REQUESTS` requests that are pending at once: for each, `VRF_REQUEST_FEE_LAMPORTS` and the rent of `VRF_REQUEST_SPACE` bytes. The fee is ORAO's on mainnet as PIG-114 read it, and devnet's is lower: read mainnet's network state again before the first raffle there (PIG-175).
  - The fee is counted once, at the create's rent and at that constant. A request is paid at the rent and at the provider's fee of its own moment. So the vault pays for fewer than three pending requests once either has risen, and never for a fourth (section 3). The program can't rule out a rise between a create and its draw.
  - A shortfall is the creator's to cover, with a plain transfer to the vault: what the vault holds returns to it. Anyone else can send the lamports too, as a gift to the creator. The first request is short only once a request costs about three times what it did at the create, so the later requests are where one arises. PIG-152 confirmed it: at the create's prices the fee pays for the first request and two later ones, and the creator sends the vault what a fourth costs.
  - Whatever the vault holds when the raffle closes, the close returns to the creator: what is left of the fee, the rent that fulfilled requests returned, and what anyone sent (PIG-153). An answer that ORAO gives after the close returns its rent to the vault's address, where it stays until a raffle of the same creator and nonce takes it in with its fee (section 8).
- **`fulfill_draw`, what landed (PIG-146) and has to stay.**
  - It reads ORAO's request at the address of the raffle's `vrf_seed`, the latest one and no other: `vrf::find_request_address`, which `WinnerDrawn.vrf_request` names. `vrf::fulfilled_randomness` is the whole of what an answer is: an account that ORAO owns, of ORAO's own type, fulfilled.
  - `Raffle::draw_winner` is the one place a winner is written, and the whole of what an answer asks of a raffle: the state, the answer and the position, in that order. It moves the raffle through `Raffle::transition`, and writes `vrf_randomness`, `winner_index`, `winner` and `drawn_at`.
  - `Raffle::winner_index` is the winning entry: the first 8 bytes of the randomness as a little-endian `u64`, modulo `total_entries`, which is at least 1 for a raffle that is Drawing and can't change (spec §8, E-D8). The recipe is part of the interface: a caller finds the winner's position with it, and both clients have it, held to the program's fixed values ([releases](releases.md), section 2).
  - The position is the raffle's, at the address of the raffle and its own wallet, and one of its ranges holds the winning entry (spec E-D6). It is only read.
  - It has no pause guard, and reads nothing of `Config`: an answer that is out stands (section 5). No account signs.
  - It emits `WinnerDrawn` after the raffle is written ([events](events.md), section 7).
  - ORAO returns a fulfilled request's spare rent to the vault by itself. Nothing has to collect it.
  - `check_request_address`, in `request_draw.rs`, is where every request account's address is checked: `fulfill_draw`'s, a request's own, the one a later request replaces, and the break-glass cancel's. Each is ORAO's for its seed, which the program derives itself, and another account gets Anchor's `ConstraintSeeds` with the account's name.
- **The PIG-114 spike is gone (PIG-146).**
  - `programs/vrf-spike` had the shape of `request_draw` and `fulfill_draw` on ORAO, and `spikes/vrf-driver` measured it on devnet. Both went with this issue, once the two were whole in the raffles program. Its findings stay: `docs/spikes/pig-114-vrf-on-devnet.md`. The repository's history has the spike.
  - The driver's end-to-end run on devnet never ran. The raffles program on devnet takes its place: a draw from create to winner, with ORAO's live authorities (architecture §8).
- **`cancel_raffle`, what landed (PIG-152) and has to stay.**
  - `Config` with `has_one = authority @ RaffleError::Unauthorized`, and no pause guard, like every instruction of the authority.
  - `Raffle::cancel` is the one place a raffle is cancelled, and the whole of what a cancel asks of it: the state, then for a raffle that is Drawing the break-glass delay and the latest request's answer, and then the reason. It moves the raffle through `Raffle::transition`, and writes `cancel_reason` and nothing else.
  - `Raffle::stuck_seed` says which request's answer the break-glass cancel reads: the raffle's `vrf_seed`, once `Raffle::break_glass_at` has come. The handler reads it from `vrf_request` with `latest_request`, as `request_draw` reads the one it replaces, and `latest_request_answered` reads a quorum's answer there, with `vrf::fulfilled_randomness`.
  - The break-glass cancel needs the latest request unanswered by a quorum. Answers short of one don't stop it, as they stop a later request: a raffle whose quorum never completes can't ask again, and this cancel is its way out. An answer that is out stands: anyone can record its winner, the pause or not, so the authority never drops a winner that it has seen.
  - `CancelReason::cancels` says which reason fits which edge: `DrawStuck` the break-glass cancel, and the others but `NotCancelled` a cancel before the request. A new reason gets its place there.
  - A cancel leaves the prize, the vault and the entry accounts as they are. `reclaim_prize` and `close_entry_accounts` take it from there (below).
  - It emits `RaffleCancelled` after the raffle is written ([events](events.md), section 7).
- **`close_entry_accounts`, what landed (PIG-147) and has to stay.**
  - It reads no `Config`, and has no pause guard: rent refunds are never gated (spec D13). No account signs.
  - `Raffle::require_closable` is the gate, and comes before any entry account is read: a raffle that is Settled or Cancelled, or Drawn from `Raffle::backstop_at` on (spec R2, E-S8). Everything else is too early, a raffle that is Drawing past the break-glass delay included: only the authority's cancel opens that one.
  - `Raffle::close_entry_accounts` is the one place a close is counted. It checks the gate again, and takes what the close closed off `open_entry_accounts`, stopping at zero.
  - Each entry account is the program's, a position or a receipt by its discriminator, and names this raffle. Its rent goes to the `wallet` that it names and to no other address, and the account after it has to be that wallet: a close names no destination of its own (spec E-S6). `close_entry_account`, in `close_entry_accounts.rs`, checks each pair as Anchor checks an account of the instruction's own.
  - Each account closes whole: every lamport to its wallet, the system program its owner, and its data cut to nothing. One that only lost its lamports would still be the program's until the transaction ends.
  - It emits `EntryAccountsClosed` once the last account has closed and the raffle has counted them ([events](events.md), section 7).
  - A Cancelled raffle's entry accounts close at once, for the wallets that paid for them. Its prize goes back to its creator with `reclaim_prize`, once, which sets `prize_out` and leaves the raffle Cancelled (prize escrow §6). Neither waits for the other.
  - After the break-glass cancel ORAO still has the raffle's pending requests. An answer that comes later returns the rent it frees to the vault, which `close_raffle` empties: one that comes after `close_raffle` lands at the vault's address, as for a drawn raffle (section 8).
- **A Core prize's check, what landed (PIG-142) and has to stay.**
  - `PrizeEntry::admits_asset` is the whole of it. It reads the asset and the collection with mpl-core's own types, before mpl-core is called, and refuses what it can't read.
  - A release that moves to a later `mpl-core` crate goes through the plugins the crate gained. One that reaches an asset whoever owns it joins the three that `admits_asset` refuses. The unit tests put every plugin type on one side or the other, and fail on a new one.
  - `scripts/dump-fixtures.sh` brings mainnet's mpl-core, which is upgradeable, and Piggy Gang's collection with one of its pigs. The `create_core` tests run prize escrow §3 and §5 against that mpl-core: an owner's plugins pass to the new owner, a permanent delegate is taken only where an asset or a collection is created, and no external plugin approves a transfer. A test that fails after a new dump says which of them no longer holds. Section 3's "can block, can't take" has to be read again before that mpl-core is trusted with a prize.
- **The claims and the reclaims, what landed (PIG-82) and has to stay.**
  - `Raffle::claim_prize` is the one place a claim is written, and the whole of what a claim asks of a raffle: the escrow, the state, the winner and the window, in that order. `Raffle::reclaim_prize` is the same for a reclaim: the escrow, the prize, the state, and what the state asks. Each moves an Active or a Drawn raffle to Settled through `Raffle::transition`, and sets `prize_out`. Nothing else writes the flag.
  - A reclaim checks `prize_out` before the state, so every prize that is out gets one answer, `PrizeOut`, whatever the raffle's state. The crank relies on it. A cancelled raffle stays Cancelled, so the flag is all that stops its second reclaim.
  - Each instruction moves the prize of its own escrow, and checks `Raffle.escrow_kind` for it, with `EscrowKindMismatch`. A Core prize has instructions of its own, as its create does.
  - The destination is fixed by the raffle: its `winner` for a claim, which signs, and its `creator` for a reclaim, whoever signs (spec D21). Nobody chooses another, and no instruction of the authority's redirects a prize (spec E-S2).
  - A token moves by the Token program's `TransferChecked`, signed as the Raffle, and everything in the escrow goes: `pay_out_tokens`, in `claim_prize.rs`, for both. A wrapped SOL escrow is synced first, so lamports sent to it past the Token program leave with the prize. It goes to the winner's or the creator's associated token account, which Anchor creates at the signer's cost unless it exists, and to no other account (spec E-S5). The escrow stays, empty, for `close_raffle`.
  - A Core asset moves by mpl-core's `TransferV1`, signed as the Raffle with `[b"raffle", creator, nonce]` and its `bump`: `pay_out_asset`, in `claim_core_prize.rs`, for both. The asset is `Raffle.prize_mint`, and no other asset that the Raffle owns. The collection is the one the asset names when the instruction runs, or none, which mpl-core checks. The accounts after the instruction's own go to mpl-core as they came, and never as signers: mpl-core refuses a transfer whose oracle's account it isn't given.
  - That holds for the mpl-core that mainnet runs, which reads an oracle's account and calls no other program for a transfer: it takes no lifecycle hook (`create_core_raffle`, above). An mpl-core that called a hook's program would call it inside a transfer that the Raffle signs, with accounts that the caller chose. The `create_core` tests fail on a dump of such an mpl-core, and the forwarding has to be read again with prize escrow §5 before it is trusted.
  - `TransferV1` takes a payer that signs. A Raffle holds data and can't be one, so the signer is the payer: mpl-core takes nothing from it for a transfer.
  - The claim window is `Raffle::claim_expires_at`, from `drawn_at`: the claim before it, and the reclaim from it on, to the second. `CLAIM_WINDOW_SECS` is a constant, so no setting changes it under a raffle that is Drawn (spec D5).
  - Neither reads `Config`, and neither has a pause guard: funds-out is never gated (spec D13).
  - A prize that can't move fails its instruction whole, which can run again once the block lifts (spec E-S10). The raffle stays as it was: a Drawn raffle stays Drawn, its reclaim stays open, and its entry accounts close at the backstop, `Raffle::backstop_at` (PIG-147).
  - Each emits after the prize has moved ([events](events.md), section 7): `PrizeClaimed` or `PrizeReclaimed`, with what left the escrow, 1 for an asset.
  - The `prize` tests run every way out of escrow for a token and for an asset, and a pig from create to claim and from create to reclaim on the clone of Piggy Gang's mainnet pig and its collection (prize escrow §7).
- **The closes of a raffle, what landed (PIG-153) and has to stay.**
  - Neither reads `Config`, and neither has a pause guard: rent refunds are never gated (spec D13). No account signs.
  - `Raffle::close_raffle` is the one place a close of a raffle is checked, and the whole of what a close asks of a raffle: the escrow kind, the state, the prize and the entry accounts, in that order. Settled or Cancelled, `prize_out` set, and `open_entry_accounts` at zero. It writes nothing: the account goes.
  - A raffle that is Drawn isn't over, also past its backstop with its entry accounts closed: its prize is still in escrow. Never let a raffle close with its prize in it: a Core asset left on a closed Raffle could never be signed out (prize escrow §6).
  - `open_entry_accounts` comes down to zero through `close_entry_accounts` alone, which anyone sends. A raffle whose entrants never close their own has them closed by the crank's sweep first.
  - Every lamport of the Raffle, the escrow and the vault goes to `Raffle.creator`, and to no other address. The creator is the raffle's own, at Anchor's `address` constraint, and the close names no destination.
  - The escrow is the Raffle's associated token account for its `prize_mint`, and no other account of the Raffle's. What it holds is burned before the Token program's `CloseAccount`, both signed for as the Raffle: never let tokens that somebody sent after the payout hold the close back. A wrapped SOL escrow burns nothing: its close pays its lamports to the creator.
  - The vault is emptied by the system program's transfer, signed for with `[b"vault", raffle]` and `vault_bump`, and the Raffle is closed whole in the handler, before the event, as Anchor's `close` closes an account: `close_vault_and_raffle`, in `close_raffle.rs`, for both.
  - Each instruction closes the raffles of its own escrow, and checks `Raffle.escrow_kind` first, with `EscrowKindMismatch`. A token's raffle closed by `close_core_raffle` would leave its escrow behind for good.
  - Each emits `RaffleClosed` once the Raffle is closed ([events](events.md), section 7).
  - Nothing returns what ORAO's answers bring the vault's address after the close (section 8). If a later issue adds an instruction for it, that instruction needs an event of its own ([events](events.md), section 7).
  - An asset or a token account that the Raffle owns besides its prize stays at its address after the close, as it was before: the program signs the prize out and nothing else.
- **Programmable NFTs.** If they become prizes, the create moves them with Token Metadata's `TransferV1`, and the claim and the reclaim do the same (registries §11, Q1). A programmable NFT's mint is a token's mint, so such a prize gets an escrow kind of its own: `claim_prize` and `reclaim_prize` then refuse it with `EscrowKindMismatch`, and don't try a plain transfer.
- **`claim_entries`, what landed (PIG-84, PIG-143) and has to stay.**
  - It calls `Config::require_not_paused` before every other check of its own, and reads nothing else of `Config`. It is open while `Raffle::is_live`.
  - Each NFT is checked against the raffle's own rule at its `rule_index`, and against no other. The cap is the raffle's own too, and so is the bonus.
  - `MembershipRule::admits_token` is the whole of a Token Metadata NFT's proof: who holds it, who controls it, whose metadata it is, and the rule. It returns the mint, which is what the NFT's receipt derives from and what the event names.
  - `MembershipRule::admits_asset` is the whole of a Core asset's proof: the asset's account, who owns it, who controls it, and the rule. The errors it shares with a token's proof come in a token's order. The asset's address is the NFT, as a token's mint is.
  - An NFT's accounts are taken in the claim's order, by the kind of its rule, its receipt last, and a claim's accounts come out even with its NFTs.
- **The Core proof, what landed (PIG-143) and has to stay.**
  - It reads the asset's own account, in place, and each record of its plugin registry with mpl-core's own type. It refuses what it can't read: nothing is taken from bytes that aren't there, and nothing is allocated at a length the account gives. A registry, or a freeze delegate's data, that isn't where mpl-core lays one out doesn't read either: the header, then the plugins' data, then the registry.
  - Four plugins of the asset's own say who controls it: `FreezeDelegate` and `PermanentFreezeDelegate` by their frozen flag, `TransferDelegate` by who holds it, and `PermanentTransferDelegate` unless nobody does.
  - A plugin's holder is judged by who can come to hold it. A `TransferDelegate` is the owner's to hand out, and a `PermanentTransferDelegate` the update authority's, which takes it back from the owner too. A later plugin that moves an asset is judged the same way: by whose it is to hand out.
  - A release that moves to a later `mpl-core` crate goes through the plugins the crate gained, as for a Core prize (above). One that freezes an asset, or moves it for somebody other than its owner, joins those four. The unit tests put every plugin type on one side or the other, and fail on a new one.
  - The `claim` tests run what the proof takes mpl-core's word for against the mpl-core among the fixtures. A collection takes no freeze or transfer delegate of an owner's, and once it exists no permanent one. The update authority of a collection gives somebody's asset neither. The update authority takes over neither where the owner holds one. An asset takes a permanent delegate only where it is created. An asset's plugins follow its base record, however long its name and its URI come to be. A test that fails after a new dump says which of them no longer holds. Section 3's "the asset's own account" has to be read again before that mpl-core is trusted with a claim.
  - A Core NFT brings one account. If a claim ever has to read a collection's plugins, it brings the collection once, and PIG-133's batch of Core assets is 11.
  - An asset that is frozen for as long as it exists never counts, as no programmable NFT does: a soulbound one made with a `PermanentFreezeDelegate` of its own, for one. If a rule ever names a collection of those, the check has to change. A collection that is frozen through a plugin of its own isn't seen at all (section 3).
- **Receipts, positions and the cap, what landed (PIG-144) and has to stay.**
  - Each NFT brings its `EntryReceipt` after its own accounts, and `create_receipt` is the whole of how one comes to be. The address is the one that `find_program_address` gives for the raffle and the NFT, a receipt that exists refuses the NFT, and the create is `CreateAccountAllowPrefund`. Nothing takes a receipt's bump from a caller.
  - The receipt is an NFT's one mark. An instruction that enters an NFT in another way than a claim does would have to create the same account.
  - The wallet's `EntryPosition` is Anchor's `init_if_needed`, at the address of the raffle and the wallet. `EntryPosition::is_blank` tells a position that the claim has just opened from one it found: a position keeps its `raffle` for as long as it exists, and a close clears the account whole ([account model](account-model.md), section 9).
  - `init_if_needed` holds a position that exists to the rent of each claim's moment (section 3). An instruction that takes a position without creating it, as the draw takes the winner's, checks no balance: only a claim can fail on a rent that rose.
  - `EntryPosition::enter` is the one place that counts an entry against the cap and appends a range. The cap is the raffle's own `entry_cap`, a claim is entered whole or not at all, and the claim checks its rule indexes against the allowance before it reads an NFT, with `EntryPosition::admits` (spec E-E1).
  - `Raffle::count_claim` is the one place a claim moves the raffle's counts, with checked arithmetic (spec E-D9). Every position and every receipt that a claim creates is one of `open_entry_accounts`, and `close_entry_accounts` takes each off again (PIG-147).
  - A range starts at the raffle's `total_entries`, and `total_entries` then grows by the range's count. So the ranges of all positions cover the indexes below `total_entries` once each, which the draw relies on to find its winner (PIG-83, PIG-146).
  - The creator's exclusion is in the handler, after the pause and the raffle's state: a constraint would run before the pause is checked.
  - The event's `range`, `bonus_entries`, `entries_claimed`, `collections_seen`, `bonus_awarded` and `total_entries` are what the claim left, and `nfts` the mints and assets it entered, in its order ([events](events.md), section 7).
  - The claim's tests measure a claim's bytes and its compute with the receipts, and take the bump searches out of what they compare (section 10). A change that adds an account to a claim, or to each NFT, moves PIG-133's rule and the batches with it.
- **The Full Gang bonus, what landed (PIG-145) and has to stay.**
  - The bit an NFT sets in `collections_seen` is its `rule_index`, and nothing clears a bit while a position exists. The bonus is the raffle's own `full_gang_bonus`.
  - `EntryPosition::enter` is the one place that adds the bonus: with the claim after which `collections_seen` is the full set and `bonus_awarded` isn't set, which it then sets. Nothing else writes the flag. So a position has the bonus exactly when it has the set, and has it once (spec D2, E-E7).
  - A range's count is its claim's entries and the bonus, and not its NFTs. `Raffle::count_claim` takes a claim's entries and its accounts as two numbers for that, and the event has `bonus_entries`.
  - `EntryPosition::admits` is the whole of what a claim past the allowance has to be: the claim that completes the set, with every rule index one of the raffle's three and each NFT past the allowance the claim's only one of a collection that the wallet hasn't entered. It reads the rule indexes and the position, and the claim asks it before it reads an NFT. A claim that leaves the set short fails whole, and so does one with an NFT to spare (spec E-E1, E-E16).
  - `entries_claimed` never passes the raffle's cap. An NFT that completes the set past it has its receipt and is no entry, so a wallet has the cap's receipts and two more at the most in a raffle.
  - A position's eleventh range is for the claim that adds the bonus and no entry of an NFT's. `MAX_ENTRY_CAP` and `MAX_ENTRY_RANGES` move together: a higher cap needs larger positions ([account model](account-model.md), section 9).
  - `Config` keeps `entry_cap + full_gang_bonus` within a `u8`, which is what one range counts. A raffle's cap is at most its config's, and its bonus is its config's, so the same holds for every raffle.
  - The draw reads ranges, and nothing of the bonus: an entry of the bonus is an index like any other (`fulfill_draw`).
  - No position has the full set without the bonus. The build before this one kept `collections_seen` and added nothing, and no cluster ran it: `deployments.json` records no deployment, so there is no position to reconcile. One that it had written would get the bonus with its wallet's next claim under the cap, and never at the cap, where no claim of its wallet's fits any more.
- **The claim spike is gone (PIG-145).**
  - `programs/claim-spike` prototyped the claim for PIG-133, and stayed while it was the only `claim_entries` with the Full Gang bonus. The claim here is whole now, and stricter than the spike's in each of its parts (section 8).
  - Its findings stay: `docs/spikes/pig-133-claim-entries-budget.md`. The numbers there are the spike's. The `claim` tests measure the real claim's bytes and its compute (section 10).
  - The stand-ins' dumps are in `programs/raffles/tests/fixtures/stand-ins`, where `scripts/fixtures/localnet.sh` writes them. `scripts/dump-fixtures.sh` reads the two mainnet Piggies' metadata that the spike's own script used to read.
- **Prints, mainnet and the design documents (PIG-175).**
  - Before mainnet's rules are set, read each Piggy's master edition off the chain. One whose print supply isn't zero can be printed by its holder. The program refuses such a print either way. What the read says is whether one can come to exist at all: metadata that meets a rule's three fields and is in none of the indexer's mint lists (holder-proof §7).
  - Holder-proof §4 belongs to piggygang/raffles, so this is a proposal: "only the verified flag authenticates" holds for an NFT that is no print, and the rule has a fourth part.
  - `MembershipRule::admits_token` keeps refusing an edition's token standard for as long as a rule reads a creator's verified flag. Token Metadata is immutable on mainnet, so the standards are the six it has today.
- **A Core asset's control and the design documents.** Holder-proof §4 and spec E-E4 belong to piggygang/raffles, so these are proposals:
  - Holder-proof §4's Core rule gains what it left open: an asset counts unless a freeze delegate of its own has frozen it, its `TransferDelegate` is in a delegate's hands, or it has a `PermanentTransferDelegate` that anybody holds (section 3).
  - Holder-proof §4's "Core membership needs the collection's update authority" holds for a collection without an `UpdateDelegate`, as Piggy Gang's is. With one, the delegates it names sign assets in too.
  - Spec E-E4's "ownership check fails" becomes two answers for a Core asset too: `NftNotHeld` for one that left the wallet, and `NftDelegatedOrFrozen` for one that is listed or staked where it is.
  - Holder-proof §5's values for mainnet stand. What is worth adding next to them is what the authority vouches for with a Core rule: the collection has no permanent freeze or transfer delegate of its own, and no update delegate that the DAO doesn't know.
- **The bonus and the design documents.** Spec §4 to §6 and the rules template belong to piggygang/raffles, so these are proposals:
  - Spec §6 has the app send completing pigs past the allowance "only as a full set, because a partial set earns no entry and no bonus". The program now refuses a partial set there, with `EntryCapExceeded`: the sentence can say so.
  - The rules template's "An NFT entered after you reach the cap earns no entry itself, but still counts toward the Full Gang set" holds for the NFTs that complete the set together. It reads as if one could be entered alone and the next one later. Something like "After you reach the cap you can still enter the NFTs that complete your Full Gang set, together in one transaction: they earn no entry themselves, and the set earns the bonus" says what a claim takes.
  - Spec §4 gives a GM raffle "one entry per holder", and spec §5 puts the bonus on top of the cap. Under a bonus of 3, a wallet that enters the full set in a GM raffle has four entries. If a GM raffle is to have one entry and no more, its bonus has to be zero, which is `Config`'s to set for every raffle created under it: whether a create should state a bonus of its own is the spec's call.
  - Spec §5's worked examples count their transactions at about six NFTs each. With 8 Token Metadata NFTs or 12 Core assets in one, the six rows take 1, 1, 2, 2, 3 and 1 at the most (section 3).
- **If the Piggies become programmable NFTs.** A programmable NFT's token account is always frozen, so `admits_token` refuses every one. The holder check then has to read Token Metadata's token record, which says whether an NFT is locked or delegated, and each NFT brings that account too.
- **Everything else.** It doesn't read `Config.paused`. Once `Config` exists, only `update_config` writes a setting, and only `accept_authority` writes `Config.authority`.
- **A release that tightens a rule of section 4.** `update_config` checks every setting, the ones an update doesn't name too. A stored setting that no longer passed would fail every update, a pause included, until one update names it. So such a release leaves the stored `Config` valid, or keeps accepting what is already stored.
- **The Squads rehearsal and mainnet (PIG-129, PIG-67, PIG-175).**
  - The rehearsal runs section 7 on devnet with the DAO's own multisig. The tests here run the same steps in LiteSVM, against the Squads program that mainnet runs (section 10).
  - `init_config` on mainnet takes holder-proof §5's values. Whoever holds the upgrade authority at that point signs it.
  - The registries are seeded by whoever is the authority then: the deployer's key before the handover, or the vault after it (section 7). SOL Gang and Girl Gang can be listed as collections only once they are certified ones (section 8).
  - A DAO Drop of a pig needs the vault to own the pig: the DAO admin names the wallet that funds Core prizes (prize escrow §3). The devnet fixtures have a Core collection to rehearse one with, Test Core Prizes (`scripts/fixtures`).
- **The claim page and the eligible-entries endpoint (PIG-76).**
  - The endpoint returns, for each NFT, its rule index with its token account and its metadata (PIG-133 §7). For a Core asset it returns the rule index and the asset: no collection. The page appends those accounts to the claim that the client builds, in the order of the rule indexes.
  - After each NFT's own accounts comes its receipt, writable, which the page derives from the raffle and the NFT: a Token Metadata NFT's mint, or the asset. The mint is no account of the claim, and the page needs it for the receipt's address.
  - The page reads the wallet's allowance from its position, or the raffle's `entry_cap` where the wallet has none, and builds no claim past it but the one that completes the Full Gang set, which the next item has (spec E-E1). Any other claim past it fails whole, with `EntryCapExceeded`.
  - Past the allowance it sends the completing NFTs and nothing else: one NFT of each collection that the position's `collections_seen` and the claim's other NFTs leave out, and only where they complete the set (spec §6, E-E16). One of two missing collections alone fails whole, and so does any NFT more.
  - A completing NFT that leaves the set short fails the claim it is in, the NFTs within the allowance with it. So the page appends completing NFTs only once it has one for every collection that is still missing, and sends the NFTs of the allowance without them until then.
  - The completing NFTs go in the wallet's last transaction, once the others have landed. A claim that lands ahead of the ones before it takes its entries from the allowance, completing NFTs included, and the NFTs that were to follow are then past the cap.
  - A wallet's entries are its position's `entries_claimed`, and the raffle's `full_gang_bonus` on top once `bonus_awarded` is set. The nudge to complete the set reads `collections_seen` (spec E-E15).
  - It offers no NFT whose receipt exists (spec E-E2). After `NftAlreadyEntered` it reads each NFT's receipt from the chain, and never the index alone (spec §6, E-E3).
  - It fills a transaction while `100 × Token Metadata + 67 × Core ≤ 832`: 8 Token Metadata NFTs, 12 Core assets, or a mix. The twelve NFTs that a wallet enters at the most take two transactions at the most.
  - The wallet needs the rent of what a claim creates, and nothing or an account's minimum on top: 2,504,440 lamports for its first NFT in a raffle and 1,183,640 for each further one, at today's rent. The page reads the two rents from the RPC, and says that they come back.
  - A raffle's creator isn't offered its own raffle (spec E-E12).
  - After `ConstraintRentExempt` for `entry_position` the page puts a transfer in front of the claim: what the position is short of today's rent for it, from the wallet to the position (section 3).
  - The checks of section 3 are worth making before a claim is signed: the wallet's token account holds the one token, it has no delegate with an allowance and isn't frozen, and the metadata meets the rule.
  - For a Core asset they are: the wallet owns it, its update authority is the rule's collection, no freeze delegate of its own has frozen it, its `TransferDelegate` isn't in a delegate's hands, it has no `PermanentTransferDelegate` that anybody holds, and the client knows each of its plugins.
  - A Piggy that is listed without an escrow is in the wallet and doesn't count. The page says so, and can put the Token program's `Revoke` in front of the claim.
  - For a Core pig that is mpl-core's `RevokePluginAuthorityV1` for its `TransferDelegate`. It helps only where the pig isn't frozen as well: a frozen one waits for whoever froze it.
  - A claim's compute-unit limit comes from simulating it, plus 10%, and is 150,000 without a simulation (PIG-133 §4.4).
  - An error doesn't say which NFT of a claim failed. The page rechecks the batch on the chain before it rebuilds it (spec §6).
- **The crank (PIG-75, PIG-160).**
  - It requests the draw of each raffle that is Active, has ended by the cluster's clock and has an entry. One without an entry is the reclaim's (below).
  - For a request it reads the SlotHashes sysvar at `processed`, names the newest slot there, makes the seed from that slot's hash, and passes ORAO's request account for the seed and the treasury that ORAO's network state names (section 3). It sends at once, with the blockhash of the same read: the slot is good for as long as that blockhash.
  - `InvalidTransition` says that somebody else requested the draw: it reads the raffle, and goes on. `SeedSlotNotRecent` says that the transaction landed too late, and `VrfRequestExists` that somebody asked ORAO for that seed: it builds the request again, with the newest slot.
  - A request that fails for want of lamports in the vault is no reason to retry. It reads the vault's balance, ORAO's fee and the two rents, and reports how much the vault is short of the fee, the request account's rent and its own minimum. The crank's key sends the vault nothing (section 3).
  - A request's compute-unit limit comes from simulating it, plus 10%, and is 100,000 without a simulation.
  - Once a raffle is Drawing it waits for ORAO's answer: it reads the request account, or follows ORAO's `Fulfill` event (PIG-114 §4).
  - It then works out the winning entry with `winner_index`, finds the raffle's position whose ranges hold it, and sends `fulfill_draw` with it (section 3).
  - `VrfRequestNotFulfilled` says that ORAO hasn't answered yet: it waits, and sends again. `InvalidTransition` says that somebody else recorded the winner, or that the raffle isn't Drawing any more: it reads the raffle, and goes on. `NotWinningPosition` is its own mistake: it finds the position again.
  - Where none of ORAO's authorities has answered once the raffle's `retry_slot` has come, `vrf_requested_slot` and `VRF_RETRY_TIMEOUT_SLOTS` later, it asks again: the raffle's `vrf_requests` plus 1 for the seed, the newest slot, and ORAO's request account for the raffle's `vrf_seed` as `vrf_previous_request` (spec E-D4). It may wait longer than that: the timeout is the least.
  - `VrfRequestTooRecent` says that somebody asked again within the timeout: it reads the raffle, and waits for the new request's answer. `VrfRequestFulfilled` says that ORAO answered meanwhile: it sends `fulfill_draw`. `VrfRequestPartlyAnswered` says that one or more of ORAO's authorities answered meanwhile, short of a quorum: it waits for the rest, and then sends `fulfill_draw`. A request with some answers is no reason to ask again, however long the rest take: the break-glass cancel is the way out of one whose quorum never completes.
  - It alerts after a few requests without an answer. Asking again doesn't help where one of ORAO's authorities is down (PIG-114 §2.5): the break-glass cancel is the authority's, seven days after the first request.
  - The draw fee pays for two later requests at the create's prices. For a third, the vault is short: the crank reports what is missing, and the creator sends it (section 3).
  - It returns every prize that has to go back, with `reclaim_prize` or `reclaim_core_prize` by the raffle's `escrow_kind` (prize escrow §2, PIG-158): a raffle that is Active with no entry from its `end_ts` on, one that is Drawn from its claim expiry on, and one that is Cancelled whose `prize_out` isn't set. For a Core prize it passes the collection that the asset names then, and the account of each oracle on the asset or its collection with a say in a transfer.
  - `PrizeOut` says that somebody else returned the prize, or the winner claimed it: it reads the raffle, and goes on. `RaffleHasEntries` and `ClaimWindowOpen` are its own mistake: it reads the raffle again.
  - It picks its raffles by `prize_out`, and doesn't count on `PrizeOut`: where the creator has closed its token account, a reclaim creates one before the program reads the flag. So the system program's error 1 says only that the crank's key can't pay for that account, whether the prize is out or not: it reads the raffle again, and reports its balance.
  - A reclaim that fails in the Token program or in mpl-core is a prize that can't move (spec E-S10). It tries again on its next pass, alerts after a few, and never lets it hold another raffle back. A Drawn raffle's entry accounts close at the backstop all the same (PIG-147).
  - Where the creator's token account for the prize is gone, its key pays the rent of a new one: 1,488,440 lamports at today's rent, from the ops budget (prize escrow §2).
  - It closes the entry accounts of every raffle that lets them close: one that is Settled or Cancelled, and one that is Drawn from its `backstop_at` on (PIG-123). It finds them by their discriminators with the raffle at offset 9, and each names its wallet at offset 41 ([account model](account-model.md), section 4).
  - It sends each entry account with its wallet after it, and fills a transaction while `244 + 34 × accounts + 32 × wallets ≤ 1,232`, or 1,180 behind a priority fee (section 3).
  - `AccountNotInitialized` for an entry account says that somebody closed it first, the wallet itself for one: it reads the raffle's entry accounts again, and closes the rest. `CloseTooEarly` is its own mistake: it reads the raffle again.
  - It closes every raffle that is over, last: the sweep's order is the reclaim, the closes of the entry accounts, then the raffle's (prize escrow §2). It picks the raffles that are Settled or Cancelled with `prize_out` set and `open_entry_accounts` at zero, and sends `close_raffle` or `close_core_raffle` by the raffle's `escrow_kind`: with the raffle and its `creator`, and for a token its `prize_mint`.
  - `PrizeInEscrow` says that the reclaim comes first, `EntryAccountsOpen` that entry accounts are still open, and `RaffleNotOver` that it read the raffle wrong. `AccountNotInitialized` for `raffle` says that somebody closed it first: it goes on. The Token program's error 17 is an escrow that its issuer froze with tokens in it: it tries again on its next pass, and alerts after a few.
  - A raffle that is Drawn and whose prize can't move never closes. It stays among the reclaims that the crank retries, and closes once a reclaim has settled it (spec E-S10).
- **The raffle's page (PIG-73).**
  - It offers the request to anyone, for a raffle that ended with an entry and is still Active (spec E-D2). The request is the crank's, built in the browser: `getDrawSeed` and `findVrfRequestPda` are in the TypeScript client.
  - A wallet takes its time to sign. The slot that the request names is good for as long as its blockhash, so the page takes both from one read.
  - A raffle that is Drawing shows its request: `DrawRequested.vrf_request` is the account that ORAO's answer will be in. Where none of ORAO's authorities has answered by the raffle's retry slot, it offers to ask again, like the first request: with the raffle's `vrf_requests` plus 1, and ORAO's account for the raffle's `vrf_seed` as the request it replaces.
  - Once ORAO has answered, it offers `fulfill_draw` to anyone, like the request (spec E-D2). It works out the winning entry with `getWinnerIndex`, and takes the position from the API's entries (architecture §5) or from the chain.
  - A raffle that is Drawn shows its winner and the request account, so that anyone can work out `winner_index` again from the randomness in it (spec §8).
  - A raffle that is Cancelled shows its reason, worded from `Raffle.cancel_reason` (spec §12, E-A1), and no claim, request or answer.
  - A raffle that is Drawn offers its winner `claim_prize`, or `claim_core_prize` for a Core prize, until its claim expiry: `drawn_at` and `CLAIM_WINDOW_SECS`, which the page counts down (spec §12). The winner's associated token account is the destination, and the page says that a winner without one pays its rent: 1,488,440 lamports at today's rent, the account's own.
  - It offers the reclaim to anyone where one is due: an ended raffle without an entry, a Drawn raffle past its claim expiry, and a cancelled raffle whose prize is still in escrow. The creator gets nothing by sending it itself, and the crank sends it anyway (spec D21).
  - `NotWinner` says that the wallet isn't the winner, `ClaimWindowClosed` that the window has closed, `ClaimWindowOpen` that it hasn't, and `PrizeOut` that the prize has left. The Token program's error 17 and mpl-core's 9 say that the prize can't move for now (spec E-S10).
  - Once a raffle lets its entry accounts close, it offers each wallet its rent back: the close of its position and its receipts, which fit one transaction (spec §12, `/me`). The crank may have closed them first, and then there is nothing left to offer.
  - Once a raffle is over, with its prize out and its entry accounts closed, it offers the close, which anyone can send and which pays the creator. The crank may have closed it first. A raffle that is closed has no account: the page shows it from its events, `RaffleCreated` first ([events](events.md), section 5).
- **The create page and `raffles-gm` (PIG-73, PIG-124, PIG-165, PIG-161).**
  - They pass the prize's `Mint` entry if the mint has one, and else the `Collection` entry of the collection that its metadata names, with the verified flag set.
  - The checks of section 3 are worth making before a create is signed: the wallet is the authority or has an entry, the entry exists, and the wallet holds the prize in the token account it names.
  - A programmable NFT isn't offered as a prize.
  - A Core asset is `create_core_raffle`'s: they pass the asset, its collection and the collection's `CoreCollection` entry.
  - Before that create is signed, the checks worth making are the wallet owning the asset, the asset not being frozen, and neither it nor its collection having a permanent delegate, an external plugin or a plugin the client doesn't know.
  - A DAO Drop's proposal holds the `allowlist_add` for its prize, if the prize isn't listed, and the `create_raffle`.
  - They read `Config` before they write the rules document, and pass in `terms` what the document states: its `ends_at` as `end_ts`, its cap, its bonus and its title, with the document's hash and URI.
  - `InvalidDuration`, `InvalidRaffleCap` or `FullGangBonusMismatch` says that `Config` changed, or that the create came too late: read `Config` again, and publish the rules again.
  - A proposal's `end_ts` leaves room for its approvals. The create fails once the end is less than `min_duration` away.
  - The creator needs the rent, the draw fee and an account's own minimum on top, or nothing (section 3). The fee is the three constants of the IDL and two rent figures from the RPC.
  - The description is at most 100 bytes of UTF-8, and the title 64: count bytes, not characters.
  - `raffles-gm` takes the period as the nonce and 1 as the cap.
  - A vault transaction for the largest create fills a transaction: its proposal goes in the next one (section 3).
- **The admin page (PIG-71, PIG-169).**
  - An `update_config` proposal names only what the admin changed.
  - It offers `cancel_raffle` for a raffle that is Active, with one of the four reasons for that, and the break-glass cancel for one that is Drawing from `draw_requested_at` plus `BREAK_GLASS_DELAY_SECS` on, with `DrawStuck` and ORAO's request account for the raffle's `vrf_seed`. Before it raises the break-glass proposal it reads that account: a raffle whose answer is out isn't cancelled, and its winner is for `fulfill_draw` to record.
  - A break-glass proposal goes stale when a later request lands before it executes (section 7): the page proposes again, with the new seed's account.
  - It offers no cancel of a raffle whose creator's key leaked: the prize would be reclaimable to that key (registries §7e).
  - It shows the current settings from the `Config` account, the registries from their entry accounts, and the change log from the events.
  - The rules of sections 3 and 4 are worth checking before a proposal is raised: a vault transaction that fails stays approved and unexecuted. For an add that means the entry doesn't exist yet, the label is one `creator_add` takes, and the account at the address fits its kind.
  - A label is padded with zero bytes to 32, and shown without them. The TypeScript client cuts a longer one to 32 bytes without an error, so the page checks the length itself.
  - A wallet that isn't the authority gets `Unauthorized` from an add only if it could pay the entry's rent. Otherwise the system program's error 1 comes first.
  - Before a Core collection is listed, registries §7c's vetting: who its update authority is, and that the collection has neither a permanent delegate nor an external plugin. `allowlist_add` checks neither, and `create_core_raffle` then refuses every asset of the collection.
  - Before a Core collection is named in a membership rule: who its update authority is, since that key makes Piggies, whether it has an `UpdateDelegate`, whose delegates make Piggies too, and that it has no permanent freeze or transfer delegate. `update_config` reads no collection, and neither does a claim (section 3).
- **The indexer (PIG-119).** Config, authority and registry events mark a mirror stale, and the values come from the accounts: `Config`, and a scan for the two entry types by their discriminators ([events](events.md), section 5). An `EntriesClaimed` gives a claim's receipts and its range, and the wallet's allowance is the raffle's cap less the event's `entries_claimed`. A range's count less the event's `bonus_entries` is how many of its `nfts` are entries: the claim that completes the set past the cap has more NFTs than that. `RaffleCreated` has a raffle's title and description, which the index shows without the rules document. It is one event for both creates: `escrow_kind` says which, and `prize_mint` is the asset's address for a Core prize. A `DrawRequested` says that a raffle is Drawing, with its entries final at `total_entries`, and names the account that the winners page links as the draw's proof: `vrf_request`. One with `vrf_requests` above 1 asked again: its `vrf_seed` and `vrf_request` replace the earlier ones, and its `draw_requested_at` is the first's. A `WinnerDrawn` says that it is Drawn, with its winner, the winning entry and the randomness, and `drawn_at`, which the claim window counts from. A `RaffleCancelled` says that it is Cancelled, with the reason: the break-glass cancel is the one whose raffle had a `DrawRequested`, and its reason is `DrawStuck`. A `PrizeClaimed` says that it is Settled, with its prize at the winner's. A `PrizeReclaimed` says that its prize went back to the creator, and its `state` what the raffle is then: Settled, or still Cancelled. An `EntryAccountsClosed` says which of a raffle's positions and receipts are gone, a position by its wallet and a receipt by its NFT, and what the raffle then has open. A `RaffleClosed` says that the raffle's account is gone, with its vault and its escrow, and that every lamport of them went to its `creator`: its address is free, and a later `RaffleCreated` there is another raffle ([events](events.md), section 5).
- **The clients and a claim.** For `claim_entries` a caller passes the wallet and the raffle, and a builder places the wallet's position. The caller appends each NFT's accounts to the instruction that the builder returns, its receipt last and writable. Neither client knows of them: the IDL doesn't list what follows an instruction's own accounts. Both derive a receipt's address ([releases](releases.md), section 2).
- **The clients and a request.** For `request_draw` a caller passes the raffle, ORAO's treasury and the request account, with the slot, and for a later request ORAO's request account for the raffle's `vrf_seed` as `vrf_previous_request`. Both clients make the seed and derive the request accounts from it, and a builder places the rest ([releases](releases.md), section 2).
- **The clients and a cancel.** For `cancel_raffle` a caller passes the authority and the raffle, with the reason, and for the break-glass cancel ORAO's request account for the raffle's `vrf_seed`. A builder places `Config`, the event authority and the program ([releases](releases.md), section 2).
- **The clients and a prize.** For `claim_prize` a caller passes the winner, the raffle and its `prize_mint`, and for `reclaim_prize` itself, the raffle, its `creator` and its `prize_mint`. The IDL derives the escrow and the token account the prize goes to. For the Core ones a caller passes the asset, which is the raffle's `prize_mint`, and the collection that the asset names, or none, and appends an oracle's account ([releases](releases.md), section 2).
- **The clients and a close.** For `close_entry_accounts` a caller passes the raffle, and appends each entry account with its wallet after it, both writable. Both clients derive a position's and a receipt's address ([releases](releases.md), section 2).
- **The clients and the close of a raffle.** For `close_raffle` a caller passes the raffle, its `creator` and its `prize_mint`, and the IDL derives the vault and the escrow. For `close_core_raffle` it passes the raffle and its `creator`, and the IDL derives the vault ([releases](releases.md), section 2).
- **The clients and the draw's answer.** For `fulfill_draw` a caller passes the raffle, the request account and the winner's position. Both clients work out the winning entry from the randomness and `total_entries`: `winner_index` in Rust, `getWinnerIndex` in TypeScript ([releases](releases.md), section 2).
- **The clients.** The TypeScript generator keeps an instruction's arguments as the IDL has them: `settings` and `update`, not their fields ([releases](releases.md)). The TypeScript builders derive an entry's address from the instruction's arguments, and the Rust client has it in `pda`. For `create_raffle` a TypeScript caller passes the creator, the prize's mint, its entry and the token account it comes from, and the builder places the rest, the vault included. For `create_core_raffle` it passes the creator, the asset, its collection and the collection's entry. `terms` stays one argument, a `RaffleTerms`.
- **The runbooks (PIG-136).** An upgrade of mpl-core on mainnet is a reason to dump the fixtures again and run the tests, before the next Core collection is listed or named in a rule, or the next pig raffled (above). So is an upgrade of ORAO VRF: `scripts/dump-orao-fixtures.sh`, and the `draw` tests. A request rests on three things that ORAO does today: it takes a seed once, it closes no request, and it names whoever pays as the request's client. Either upgrade also shows itself: `programs/raffles/tests/fixtures/programs.json` pins the build of each program that the tests run, and `scripts/fetch-programs.sh` fails once the cluster no longer serves it, on a fresh checkout or a cold CI cache.
- **The draw and the design documents.** Spec §8, D3 and R14, architecture §3c, §7 and §8, and the PIG-114 write-up's section 5 belong to piggygang/raffles or describe it, so these are proposals:
  - ADR-1 flips to ORAO, as PIG-114 §5 has it. Its "revisit if" gains what a request rests on (above).
  - Spec §8's "Request" names ORAO, and says what binds a request to the raffle: a seed of the raffle's own, with the hash of a recent slot in it, and a request account that has to be new. Its "Verifiability" links ORAO's request account, which `DrawRequested` names.
  - The fairness statement that PIG-114 §3 asks the ADR-1 revision for is one assumption and one rule now, and no longer three assumptions (section 8).
  - Architecture §3c step 4 becomes: read the newest slot's hash, send `request_draw`, wait for ORAO. Its §8 runs program tests against ORAO's own program, and mocks nothing.
  - Spec E-D3's "re-request only after the retry timeout" holds (PIG-152). Spec E-D4's retry timeout is 750 slots from the latest request, and a re-request needs that request without an answer from any of ORAO's authorities: that is worth saying there, with PIG-114 §3's reason and security finding F-3's.
  - Spec E-D5 and the transition table of spec §7 gain what the break-glass cancel also asks: the latest request unanswered by a quorum, and `DrawStuck` as the reason. Spec E-A1's "reason recorded" is a `CancelReason` code.
  - Spec §3's VRF row has a `fulfill_draw` callback, and spec §7 and §8 have a fulfil and a finalize. With ORAO they are one instruction, `fulfill_draw`, which anyone sends once ORAO has answered (section 8).
  - Spec §10's pause matrix gains a row: `fulfill_draw`, open, for the reason of section 5. `cancel_raffle` is among its admin instructions, open.
  - Architecture §3c step 4 ends with `fulfill_draw` and the winner's position, once ORAO has answered.
- **The prize's way out and the design documents.** Spec §7, §9 and §11 and prize escrow §2, §4, §5 and §7 belong to piggygang/raffles, so these are proposals:
  - Spec §9 and prize escrow §4 have one `claim_prize` and one `reclaim_prize` for both kinds of prize. For a Core prize they are `claim_core_prize` and `reclaim_core_prize`, as the create is `create_core_raffle` (section 8). Prize escrow §4's table and §7's hand-offs can say so.
  - Spec E-S5's "an ATA of the winning wallet" is its associated token account, which the claim creates at the winner's cost where it has none: spec §9's table of who pays what can gain that row, next to the creator's for a reclaim.
  - Prize escrow §5 and spec E-S10: an oracle that the update authority adds blocks the prize while it refuses, and not while it lets it go. The claim and the reclaim pass its account on to mpl-core, which refuses a transfer whose oracle's account it isn't given.
  - Spec §7's transition table and E-S1 have the claim "within 30 d" and the reclaim "after 30 d". The edge is the claim expiry, to the second: the claim before it, and the reclaim from it on.
  - Spec E-S3's state gate refuses a second claim with `InvalidTransition`. A reclaim of a prize that is out fails with `PrizeOut`, whatever the raffle's state, which is what stops a cancelled raffle's second reclaim (prize escrow §6).

- **The closes and the design documents.** Spec §7, §9 and §11 belong to piggygang/raffles, so these are proposals:
  - Spec §9's "early or redirected closes fail" and E-S6 hold, with the errors of section 3: `CloseTooEarly`, and Anchor's `ConstraintAddress` for an account in a wallet's place that isn't the wallet the entry account names.
  - Spec §9's "each account records its payer" is the account's `wallet`, the wallet that claimed: spec D12 defers any other payer ([account model](account-model.md), section 8).
  - Spec §7's transition table has the backstop close as an edge from Drawn to Drawn, and the closes of a terminal raffle as a row of their own. They are one instruction, which leaves the state alone either way.
- **The close of a raffle and the design documents.** Spec §7, §9 and §11 and prize escrow §4 and §7 belong to piggygang/raffles, so these are proposals:
  - Spec §9's `close_raffle` is two instructions, `close_raffle` and `close_core_raffle`, as the claim and the reclaim are (section 8). Prize escrow §4's table and §7's hand-off to PIG-153 can name both.
  - Spec E-S9 holds, and can say what the close does with tokens that somebody sent the escrow after the payout: it burns them (section 8).
  - Spec §9's table of who pays what can say that an answer of ORAO's after the close returns its rent to the vault's address, where nothing takes it back but a raffle of the same creator and nonce (section 8).
  - Spec §7's transition table has `close_raffle`'s caller as "creator/anyone". Anyone sends it, and it pays the creator.

## 10. Tests

```sh
cargo test -p raffles                       # after anchor build
```

- **The settings and the terms.** Unit tests in `src/state` take each rule of section 4 to both sides of its limit. They check that an update is judged by what it leaves, and that terms are checked in the order of their fields.
- **The entries.** Unit tests in `src/state` take a wallet, a label and the account of each prize kind to both sides of each check of section 3. They take a prize to both sides of what each kind of entry admits. For a Core prize that is an asset and a collection as mpl-core writes them, with each plugin type there is, and with plugins that don't read.
- **A raffle and its fee.** Unit tests in `src/state` hold a new raffle to its fields, one by one, and to the settings it is created under. They recompute the draw fee at today's rent, which sections 3 and 8 give.
- **The draw's request.** Unit tests in `src/state` take a raffle through a request: what it writes, the end to the second, a raffle without an entry, every state but Active, a slot without a recent hash, and the order of the four. They take a raffle that is Drawing through a later request: the retry timeout to the slot, counted from the latest request, a request answered by a quorum or by fewer of ORAO's authorities, and the order of its four. They hold the seed to the sha256 of its four parts, with values that the Rust client's tests repeat. The ones in `src/vrf.rs` hold the request's size and ORAO's two addresses to ORAO's own crate, read how far a request account is answered: pending without an answer, with each count of answers up to as many as it has room for, fulfilled, under another owner, of another kind, and cut short at every byte, and hold the reading of the SlotHashes sysvar to what the SDK's own type writes: each place in the window, a slot without a block, a sysvar with few entries, and data cut short at every byte. They hold the window to the age of a read's blockhash, block by block, on chains that miss slots too.
- **The draw's answer.** Unit tests in `src/state` take a raffle through `Raffle::draw_winner`: what it writes, the winning entry of fixed randomness that the clients' tests repeat, the bias counted for every value of a byte and worked out for the 2⁶⁴ of 8 bytes, the first entry and the last, an entry in each range of three positions, a position of another raffle or with a range past its count, the largest raffle's last entry, a raffle without an answer, every state but Drawing, a second answer, and the order of the three. The ones in `src/vrf.rs` read a request account as ORAO writes one: fulfilled, pending with each count of answers up to as many as it has room for, under another owner, of another kind, and cut short at every byte.
- **The prize's way out.** Unit tests in `src/state` take a raffle through `Raffle::claim_prize` and `Raffle::reclaim_prize`. For the claim: the winner within its window to the last second and nobody else, the window closed at claim expiry and counted from `drawn_at`, every state but Drawn, a second claim, and the order of its checks. For the reclaim: a raffle without an entry from its end on, one with an entry, an unclaimed prize from claim expiry on, a cancelled raffle's prize at any time, a raffle that is Drawing, and the order of its checks. For both: the second around claim expiry, where exactly one of the two goes through, a prize that leaves once, and each escrow kind against each instruction's.
- **The closes.** Unit tests in `src/state` take a raffle through `Raffle::require_closable` and `Raffle::close_entry_accounts`: each terminal state, by each way there, at any time; a Drawn raffle to the second of its backstop, and one drawn a week late; every state that keeps its entry accounts, also past the break-glass delay; a state byte that is no state; and the count, which comes down to zero and no further.
- **The close of a raffle.** Unit tests in `src/state` take a raffle through `Raffle::close_raffle`: each terminal state, by each way there, once its prize is out and its entry accounts are closed, for both kinds of escrow; every state that isn't over, also with its prize out and no entry account open, and a Drawn raffle past its backstop until its reclaim; a cancelled raffle before its reclaim, and a Settled one without its prize out; counts of open entry accounts up to the last; each escrow kind against the other's instruction, and a byte that is no escrow kind; a state byte that is no state; and the order of the checks.
- **The cancels.** Unit tests in `src/state` hold each `CancelReason` to the states it cancels, and take a raffle through `Raffle::cancel`: before the request at any time, the break-glass delay to the second and counted from the first request after a later one, an answered request, a reason of the other edge, a byte that is no reason, a raffle past its draw, and the order of the checks.
- **A membership rule.** Unit tests in `src/state` take a Token Metadata NFT to both sides of each thing a rule asks of it: the token account, who holds it, a delegate and a freeze, the metadata's program, key and mint, the update authority, the symbol with and without its padding, the creator at every place, verified and not, and each token standard, a print's among them. They read metadata that stops short, or whose lengths point past its end, and hold what the rule reads to what Token Metadata's own type reads. They take a Core asset through the same: the account's program and its key, a base record cut short at every byte, the owner, an update authority of each kind, each freeze and each transfer delegate in each kind of hands, every other plugin type, a plugin or an authority of a kind mpl-core doesn't have, plugins that don't read, and a registry or a freeze delegate's data out of its place, held to what mpl-core's own types read.
- **A position and a raffle's counts.** Unit tests in `src/state` enter claims into a position: a range for each, which other wallets' entries lie between, the bit of each rule, every allowance under every cap up to the highest, a claim past it, which leaves the position as it was, and a position that has used its ranges. They take a raffle's two counts to the last value each can hold, and one past it.
- **The bonus.** Unit tests in `src/state` complete the set in one claim and across claims, in every order of the collections, and hold the bonus to once. They complete it at the cap and past an allowance, in every order of a claim's NFTs, and refuse the claims that leave it short or have an NFT to spare. They add up the spec's worked examples, and take the bonus from zero to the most a range counts. One test runs every claim of up to four NFTs more than the cap, in every mix of the collections, on every position that claims can reach, under every cap `Config` may hold: a claim fits exactly when the spike's rule takes it in the order that suits it best and it leaves no set short, the bonus comes exactly once, and no position runs out of ranges.
- **The tables.** Unit tests hold the three argument tables of section 4 to the bytes, section 2 to the discriminators, and section 6 to the error numbers and messages. The integration tests hold section 2, each accounts table of section 3 and section 6 to the IDL of record. So the document lists every instruction, every account and every error a client has, the accounts in the order and with the flags a client sends, and no other.
- **The instructions.** The `config`, `authority`, `registry`, `create`, `create_core`, `claim`, `draw`, `cancel`, `prize`, `close` and `close_raffle` modules of the integration tests run each one in LiteSVM: who can call it, what `Config`, the entry or the raffle holds afterwards, each way it fails, and its event read from the inner instructions, field by field.
- **A raffle's whole life.** The `lifecycle` module runs the instructions in turn, from a create to the close of its raffle, and through the edge cases that span them. [Edge cases](edge-cases.md) names the tests of every row of spec §11.
- **The registries.** The `registry` module also covers:
  - an entry byte for byte, its rent, and where the rent goes when the authority has moved in between
  - an entry that exists from its add to its remove and at no other time, found at its seeds and by a scan of the program's accounts. That is what a create reads, and the creates have their own tests.
  - a prize of each kind, made by the Token Metadata and mpl-core programs among the fixtures the way the fixture set makes them (`scripts/fixtures`), and every account a kind doesn't fit
  - several changes in one transaction, with an event for each, in order
- **`create_raffle`.** The `create` module also covers:
  - a raffle byte for byte, its escrow as the Token program holds it, its vault as the system program holds it, and who paid which rent and the fee
  - each kind of prize, made by the Token Metadata program among the fixtures: a 1/1, a fungible token, a token without metadata, wrapped SOL, a collection's NFT and a print of one, a look-alike that the collection hasn't verified, a fungible asset that it has, and a programmable NFT
  - another account in the place of each of the create's accounts, the vault's among them, with the error and the account that Anchor names for it
  - the three things that make an account a prize's metadata, and the two that make one a creator's entry, each on its own
  - the order of section 3, for a create with several things wrong, and data that isn't the arguments
  - an escrow that exists, holds tokens or was frozen before the create, and lamports sent to the raffle's three addresses
  - a creator that can't pay the rent or the draw fee, and one that they would leave with too little (spec E-C9)
  - each rule of the terms on-chain: an end at both edges of the bounds and after a wait (spec E-C3), a cap of 1, of the config's and above it (spec E-A4), a bonus that isn't the config's, and rules, a title and a description at both ends of their lengths (spec E-C8)
  - a config whose every setting changes after a create: the raffle, its escrow and its vault stay byte for byte, and the next raffle gets the new settings (spec E-A2)
  - the Rent sysvar at today's rate, where a create fronts the lamports that section 3 gives
  - a creator removed and a prize delisted after a create, and in one transaction with it: the raffle and its escrow stay byte for byte
  - the largest create's size on the wire, alone and with a priority fee, which section 3 gives, and its compute, with the further tries for its five addresses taken out by their bumps
- **`create_core_raffle`.** The `create_core` module runs it against the mpl-core that mainnet runs, which is among the fixtures. It covers:
  - a raffle byte for byte, the asset with the Raffle as its owner and nothing else about it changed, the vault, and who paid what
  - a pig and its collection as mainnet has them, cloned from the fixtures: the collection's one plugin is its royalties, the pig has none, and the pig is escrowed at mainnet's rent
  - that a raffle of an asset is a raffle of a token in everything but the prize, its event included, and that the two share a creator's nonces
  - another account in the place of each of the create's accounts, with the error and the account that Anchor names for it
  - what a `CoreCollection` entry admits: an asset of another collection, of none, a look-alike under the collection's address, and each thing in the asset's place or the collection's that isn't one of mpl-core's
  - each permanent delegate, and an external plugin of each kind that mpl-core takes there, on the asset and on the collection; a plugin type that mpl-core doesn't have; the plugins that pass; and an asset with what removed plugins and a transfer leave in its account
  - what mpl-core refuses itself: an asset that isn't the creator's, a frozen one, and royalties whose rule set names the wrong programs
  - prize escrow §5 on an asset that a Raffle owns: who can't move or burn it, the delegates that the transfer took back, the permanent delegates that can't be added, and the update authority of its collection, which can't take it with an oracle that passes in hand, and can block it with one that refuses or with a rule set
  - the order of section 3, the pause, the terms, and a creator that can't pay
  - the largest create's size on the wire, which section 3 gives, and its compute
- **`claim_entries`.** The `claim` module makes its Piggies with the Token Metadata program among the fixtures, the way the fixture set makes its stand-ins: an NFT without a collection, which its creator verifies with a signature of its own. Its Core pigs are assets that the mpl-core among the fixtures makes, of a collection with Piggy Gang's one plugin. It covers:
  - what a claim writes, byte for byte: each NFT's receipt, the wallet's position and the raffle's two counts, with the event that says the same, what the wallet paid, and the NFTs' own accounts as they were
  - claims of two wallets in turn: each position's ranges with their first and last indexes, every index below the raffle's `total_entries` in exactly one of them, and the position's rent paid once
  - an NFT that enters once (spec E-E3, E-E9): the same wallet's second claim, the NFT twice in one claim, and its buyer's claim, for a Token Metadata NFT and a Core asset, with the buyer entering both in another raffle (spec E-E11)
  - the cap across a wallet's claims (spec E-E1): one NFT past it in a first claim and in a later one, which leaves nothing behind, a claim that fits it to the last entry, and a wallet at the cap
  - the cap as the raffle's own: a raffle of two and a GM raffle of one under a config of ten, and the config's cap changed under all three (spec E-A4)
  - a wallet that holds NFTs their seller entered: they fail a claim, and take nothing off its allowance (spec E-E2)
  - a raffle's creator, which can't enter it, and enters another creator's (spec E-E12)
  - the rent at today's rate, where an entrant fronts the lamports that the [account model](account-model.md) gives, lamports sent to a receipt's address and to a position's before the claim, a wallet that can't pay, or would be left with too little, and a rent that rises and drops under a position that exists
  - the Full Gang bonus (spec D2): the set in one claim, with the position, the raffle's counts and the event byte for byte, what the wallet paid, and the next wallet's range behind the bonus
  - the set across claims (spec E-E7): days apart, with another wallet's claim in between, and in two claims of one transaction. The bonus comes once: not with more of a collection, and not with the set a second time
  - the set as what a wallet entered (spec E-E15): a wallet that holds the three collections and enters two, a collection that stays entered when its NFT is sold, and a bought NFT that its seller entered, which completes nothing
  - a wallet at its cap that completes the set (spec E-E16): with two NFTs and with one, for a receipt each, no entry and the bonus, and nothing after it; and a claim that fills the cap and completes the set past it, in four orders of its NFTs
  - what the cap still refuses there: a claim that leaves the set short, one with an NFT to spare, an index that names no rule past the allowance or in an entry's place, a look-alike and an entered NFT in a completing one's place, and the check before any NFT is read
  - the spec's six worked examples (§5), row for row with the table of section 3, in one raffle whose every index then has one holder
  - the bonus as the raffle's own (spec E-A2): raffles of three, of five and of none under a config that changes, a GM raffle's one entry with the bonus on top, and a set completed at the cap of a raffle without a bonus, for no entry at all
  - a raffle whose counts are written to the last index and the last account there is: the claim that fits, and the one that doesn't, by an entry, by an account and by the bonus (spec E-D9)
  - each look-alike of holder-proof §7 that Token Metadata can make: another symbol, another update authority, the creator as its own update authority, another verified creator, and the creator named and not verified, which passes once the creator signs
  - a print of a Piggy that can be printed, under the rule's update authority, which has all three of the rule's fields: refused, and unable to become anything but an edition, by the Token Metadata program that mainnet runs
  - a Piggy under the other collection's rule, another mint's metadata, a copy of the metadata under another program, and another account of Token Metadata's in its place
  - a Piggy in another wallet, one that was sold, one in a token account that isn't the associated one, one with a delegate, revoked in the claim's own transaction, one that Token Metadata froze for its delegate, and a programmable NFT
  - a Core pig, alone and next to Token Metadata NFTs, with its receipt at the address of the raffle and the asset
  - each Core look-alike of holder-proof §7: an asset of another collection, one under an address, the collection's own among them, and a pig that its collection's update authority moved into another collection and out of any
  - a pig that an update delegate of its collection signed in, without the collection's update authority, and a stranger who signs none in
  - a copy of a pig under another program, the collection in the asset's place, and a burned pig
  - a pig in another wallet, one that was sold, one with a transfer delegate, which sells it without its owner and which its owner revokes in the claim's own transaction, the buyer's claim with the pig it sold, one that a staking program froze, a listed one, and one that its owner froze
  - an asset's permanent delegates, a permanent transfer delegate in its owner's own hands, which the update authority takes back and moves the asset with, and one in nobody's
  - the plugins that are no obstacle, an external plugin among them, and a plugin type that mpl-core doesn't have
  - a pig whose name and URI its collection's update authority rewrote, shorter and longer, without a plugin and frozen
  - a collection with a permanent freeze and a permanent transfer delegate of its own, which a claim doesn't read, and what the proof takes mpl-core's word for (section 9)
  - the batch: no NFT, a rule index past the raffle's rules, an NFT under a rule of the other kind, a claim short of each account an NFT brings, its receipt included, accounts left over, and one NFT that fails among others that pass, with nothing of the claim left
  - an NFT's receipt: another NFT's in its place, its own in another raffle, the address with the next bump, the wallet's position, and its own passed read-only
  - the pause, the raffle's end to the second, every state but Active, and the order of section 3 for a claim with several things wrong, in the program's checks and in Anchor's before them, with a count that announces more indexes than the program has memory for
  - two claims in one transaction, and a claim that a Squads vault signs for an NFT it holds
  - another account in the place of each of the instruction's own, with the error and the account that Anchor names for it: another wallet's position and the wallet's own in another raffle among them, another program for the system program, and each account that a claim writes passed read-only
  - a config whose rules change after a raffle's create: the raffle keeps its own, of either kind (spec E-A2)
  - mainnet's rules against the metadata of two of mainnet's pigs, cloned from the fixtures: one without a token standard, both account sizes, and the three assets that name the creator and are no Piggy (holder-proof §3)
  - mainnet's Core rule against a pig of Piggy Gang's, cloned from the fixtures, and a claim that enters a mainnet pig of each of the three collections
  - the fixture set's stand-ins and look-alikes, as `scripts/fixtures/localnet.sh` dumped them from a local validator: each stand-in passes its rule, each look-alike fails, and an asset as dumped is its fixture wallet's to claim with
  - a claim's size on the wire, which section 3 gives, for every mix of Token Metadata NFTs and Core assets, PIG-133's three batches, and the twelve NFTs that a wallet enters at the most, in one transaction or two
  - a claim's compute with the receipts, for those batches and for the dearest claim that fits a transaction: what a claim costs before its first NFT, what each kind adds, and what opening the position costs. The tests take each search's further tries out of what a claim used, by the bumps of its addresses, so the same batch costs the same in every run, to within the 20 units of Anchor's duplicate check, which they allow for. They hold the limit without a simulation to the further tries it leaves room for, and count how rarely a claim needs them
- **`request_draw`.** The `draw` module runs it against the ORAO program that devnet runs, which is among the fixtures with ORAO's network state and its treasury. Keys of the tests' stand in for ORAO's fulfillment authorities, so ORAO's own request and fulfillment run. The harness makes the chain's blocks, each with a hash in the SlotHashes sysvar, as a cluster does and LiteSVM doesn't. It covers:
  - a request byte for byte: the raffle, which is Drawing with its request and otherwise as it was, ORAO's request account, pending, with the vault as its client, ORAO's count of requests, and the event
  - who pays what (spec R14, E-D2): the sender its transaction's fee, the vault ORAO's fee and the request account's rent, and nobody else anything, with no account signing
  - the raffle's end to the second, against a claim at the same clock (spec E-D3, E-E6), a request long after the end, and a raffle without an entry next to one with one (spec E-D1)
  - a second request before the retry timeout, with the same slot, with a newer one and in the last slot before the timeout, every state past the draw, and a claim after the request (spec E-D3)
  - the pause, which moves no time (spec E-D10)
  - the seed: the sha256 of its four parts, two raffles that name one slot, and the slot that the raffle records, which is the one the request ran in
  - the window: a request sent 151 blocks after its read, when the read's blockhash is last taken, and one block later, the slots past the window, the slot that is running and later ones, and a chain whose leaders miss three slots in four
  - a request that a stranger asked ORAO for first, pending and answered, the next slot's seed after it, and ORAO's own refusal of a seed's second request
  - lamports sent to the request account's address
  - another account in the place of each of the instruction's own, with the error and the account that Anchor names for it: an account that reads as the SlotHashes sysvar, a copy of ORAO's network state, another raffle's vault, and seven accounts in the request account's place, the address of the next bump among them
  - each account that a request writes passed read-only, and data that isn't the argument
  - a vault short of the request account's rent, of ORAO's fee and of its own minimum, each failing in its own way and leaving nothing, and the same request once a stranger sent what was missing; a vault that pays out its last lamport
  - a rent that rose fourfold after the create, and a fee that ORAO raised
  - a fee that ORAO takes in a token of its own: a request with that token's treasury fails in ORAO, and one with the treasury of its lamports pays in lamports
  - today's rent and mainnet's fee: the lamports that section 3 gives, and a vault that holds two more requests and its own minimum after the first
  - ORAO's answer by a quorum of its authorities: the randomness as the XOR of their signatures, the request account shrunk, the spare rent back in the vault, and the raffle untouched
  - the order of section 3, for a request with everything wrong
  - a request's size on the wire, alone and with a priority fee, which section 3 gives, and its compute, with the further tries for the request account's bump taken out twice over
  - a later request (spec E-D4): byte for byte once the retry timeout has passed, with the event, both of ORAO's requests pending without an answer and the vault paying again, and a third after the second's timeout
  - the answer to a replaced request, which ORAO gives late: its rent comes back, its account is no answer for any position, and the winner is the latest answer's
  - a latest request that ORAO answered, which isn't asked for again, however late, and whose winner is then recorded
  - a latest request with each count of answers short of a quorum, which isn't asked for again either, however late, and whose winner is recorded once the quorum's last answer is in (security finding F-3)
  - the latest request's account: missing, and six accounts in its place, an answered request among them; and an account in that place of a first request, which isn't read
  - the pause, under which a later request waits and the timeout runs on (spec E-D10)
  - today's rent and mainnet's fee: three pending requests to the vault's minimum, a fourth that fails, and the creator's top-up that pays for it
  - the order of section 3 for a later request with everything wrong, and its size and compute, with the further tries of both addresses taken out
- **`fulfill_draw`.** The `draw` module runs it on ORAO's own answer, by a quorum of the test's keys. A test that needs a given entry to win picks the first authority's key so that the quorum's answer draws it (`Orao::steer`). It covers:
  - an answer byte for byte: the raffle, which is Drawn with its winner and otherwise as it was, the event, the winning entry worked out by hand from the randomness, the claim window from `drawn_at`, and a stranger who sends it and pays its fee and nothing else
  - the issue's acceptance: the raffle's first entry and its last, each won by the position that holds it while the others fail; entries of a wallet's second and third ranges, around another wallet's; a position of another raffle, a copy of the winner's, and accounts that are no position; and a second `fulfill_draw`, with each position
  - ORAO's answer before any of its authorities has answered, and with every answer short of the quorum
  - every state but Drawing: live, ended without a request, settled, cancelled, and a state byte that no instruction writes
  - another account in the request account's place: another raffle's answered request, a stranger's, the address of the next bump and four more; and the answer's bytes at its address in an account that isn't ORAO's
  - the pause, under which the winner is recorded and a request isn't
  - another account in the place of each of the instruction's own, with the error and the account that Anchor names for it, and the raffle passed read-only
  - the order of section 3, for an answer with everything wrong
  - its size on the wire, alone and with a priority fee, which section 3 gives, and its compute, with the further tries for the request account's bump taken out
- **`cancel_raffle`.** The `cancel` module runs it on `draw`'s raffles, with ORAO's own program and answers. It covers:
  - a cancel before the request (spec E-A1), of a live raffle with three wallets' entries, byte for byte: the raffle, the event, the prize in escrow, the vault, the positions, and what the authority paid. Then no claim, no request, no answer and no second cancel
  - a cancel at any time before the request, live, at the end to the second and a year after, for each of the four reasons
  - who cancels: a stranger, the raffle's creator, a proposed authority, an unsigned cancel, and an authority that has handed on, against its heir
  - the pause, under which both kinds of cancel go through
  - the break-glass cancel (spec E-D7, E-D5): refused from the request to a second before the delay, then byte for byte, with ORAO's request still pending, and an answer after the cancel that is never read
  - a later request a day before the delay, which doesn't move it
  - an answer that is out, which no cancel takes, and whose winner is then recorded; and answers short of a quorum, which stop no cancel
  - ORAO's account for the latest request: missing, and five accounts in its place, an earlier request's late answer among them; and an account in that place of a cancel before the request, which isn't read
  - each reason against each edge, and bytes that are no reason
  - a raffle that is Drawn, Settled, and in a state that no instruction writes
  - another account in the place of each of the instruction's own, with the error and the account that Anchor names, the raffle passed read-only, and the program missing
  - the order of section 3, for a cancel with everything wrong, data that isn't the reason, and its size on the wire
- **The prize's way out.** The `prize` module runs the claims and the reclaims on `draw`'s raffles, with ORAO's own answers. It covers:
  - the winner's claim of a token, byte for byte: the raffle, the event, the winner's token account, created at its cost with everything the escrow held, the escrow left empty, and nothing else moved
  - each kind of token prize: a 1/1, a fungible token and wrapped SOL, and a winner that holds the token already, which pays nothing but its fee
  - a wrapped SOL escrow that somebody sent lamports to past the Token program, and wrapped SOL through it, which the claim and the reclaim pay out whole
  - who claims (spec E-S4): another entrant, a stranger, the creator and the authority, and a claim that the winner didn't sign
  - the claim window (spec D5, E-S1): to the last second, closed at claim expiry, and counted from a draw that came a week after the end
  - a prize claimed once (spec E-S3), also twice in one transaction, which leaves nothing of the first behind, and a reclaim after it
  - every state but Drawn, a raffle cancelled as stuck among them, and a state byte that no instruction writes
  - the pause, under which a claim and a reclaim go through (spec D13)
  - an escrow and a creator's token account that the issuer froze, which hold the prize back until it thaws them (spec E-S10)
  - the return of a token to its creator: a raffle without an entry, from its end on, to the second, which a stranger asks for (spec E-D1, E-S11); one with an entry, which keeps its prize for its draw (spec R17); an unclaimed prize from claim expiry on, and not before, whoever asks (spec E-S1); a cancelled raffle's, which stays Cancelled (spec E-A1); and a raffle that is Drawing
  - a creator whose token account is gone, which the caller pays for, and whom the registry removed (spec E-C6)
  - a prize that goes to its creator and to nobody else (spec D21): another wallet as the creator, and the caller's token account or another of the creator's as the destination
  - every way out of escrow, for a token and for an asset: the claim, the reclaim at claim expiry, the reclaim without an entry, and the reclaim after each cancel, each of which moves the prize once and sets `prize_out`
  - a pig from create to claim and from create to reclaim, on the clone of Piggy Gang's mainnet pig and its collection, at mainnet's rent (prize escrow §7)
  - the collection of an asset that its update authority moved into another collection, and out of any
  - an oracle on an escrowed asset, which holds it back while it refuses, and lets it go once it passes, with its account passed on
  - an asset that the Raffle owns besides its prize, which stays there
  - each instruction on the other escrow's raffle
  - another account in the place of each of the four's own, with the error and the account that Anchor names for it, the ones the runtime refuses, the accounts each writes passed read-only, and the program missing
  - the order of section 3 for each, with several things wrong
  - each one's size on the wire, alone and with a priority fee, which section 3 gives, and its compute, with the further tries of its searches taken out by their bumps
- **`close_entry_accounts`.** The `close` module runs it on `draw.rs`'s raffles, with ORAO's own answers. It covers:
  - a stranger's close of a settled raffle's twelve entry accounts, byte for byte: the raffle, the event, every account gone, and each wallet with what its accounts held, while the stranger pays its fee and nothing else
  - today's rent, at which a wallet fronts what the [account model](account-model.md) gives, and has every lamport of it back
  - every way a raffle with entries ends: the winner's claim, the reclaim at claim expiry, the cancel before the draw and the break-glass cancel, each of which lets its entry accounts close at once
  - an early close (spec E-S6): a raffle that is live, ended, Drawing, also past the break-glass delay, and Drawn, up to the last second before its backstop
  - a raffle whose prize its issuer froze (spec E-S8, E-S10): no claim and no reclaim, the close refused a second before the backstop and through at it, the raffle still Drawn, and the reclaim that settles it once the issuer thaws the escrow
  - a raffle drawn five days after its end, whose backstop is five days later too
  - the pause, under which a settled raffle's entry accounts close, and a Drawn one's past its backstop (spec D13)
  - closes in several transactions and in any order, by a wallet and by anyone, with a cancelled raffle's prize returned in between
  - the rent to its wallet and to no other (spec E-S6): six other accounts in a wallet's place, and one wrong wallet in a batch
  - lamports that somebody sent to a receipt's address before the claim and to a position after it, which go to the wallet too
  - a wallet that emptied its account, which is there again with its rent
  - a close followed in its transaction by lamports sent to the closed accounts' addresses, which leaves plain system accounts
  - each kind of account in an entry account's place: another raffle's position and receipt, the raffle, `Config`, an account too short for a discriminator, the vault, the escrow, a copy under another program, nothing, an account closed already, and the same account twice
  - an entry account and a wallet passed read-only, an entry account without its wallet, and a close of none
  - another account in the place of each of the instruction's own, with the error and the account that Anchor names, another raffle that lets its own entry accounts close among them, and the program missing
  - the order of section 3, for a close with everything wrong
  - its size on the wire, which section 3 gives, by entry accounts and wallets, and its compute
- **`close_raffle` and `close_core_raffle`.** The `close_raffle` module runs them on `draw.rs`'s raffles, entered, drawn and settled as the `close` module does it, with ORAO's own answers. It covers:
  - a stranger's close of a settled raffle: the event, the Raffle, the escrow and the vault gone, the creator with every lamport that they held, and the stranger with its fee paid and nothing else
  - today's rent and mainnet's ORAO fee, at which a creator fronts what the [account model](account-model.md) gives, and has all of it back but what its draw cost (spec E-S9)
  - every way a raffle ends, without an entry among them, with each check that stands in its way in turn: the state, the prize, the entry accounts, and then the close
  - a raffle that isn't over: live, ended, Drawing also past the break-glass delay, Drawn through its claim window and past its backstop with its entry accounts closed, and ended without an entry
  - a raffle whose prize its issuer froze, which never closes until a reclaim has settled it (spec E-S10)
  - the pause, under which both closes go through (spec D13)
  - tokens sent to the escrow after the payout, which are burned; wrapped SOL sent to its escrow, which goes to the creator as lamports; and an escrow that its issuer froze, empty and with tokens in it
  - lamports sent to the vault, the Raffle and the escrow, and the rent that the late answer to a replaced request returned to the vault, all of which go to the creator
  - an answer of ORAO's after the close, whose rent lands at the vault's address, and the raffle of the same nonce that takes it in
  - a second close, also in the first's transaction, and a create at the same address in the close's own
  - a raffle of a Core asset, closed once its winner has the asset, and a cancelled one only once its asset is back
  - an asset and a token account that the Raffle owns besides its own accounts, which stay at its address
  - each close on the other escrow's raffle
  - another account in the creator's place, and in the place of each of the two's own, with the error and the account that Anchor names, the accounts each writes passed read-only, and the program missing
  - the order of section 3, for a close with everything wrong
  - each one's size on the wire, alone and with a priority fee, which section 3 gives, and its compute, with the further tries of the escrow's address taken out by its bump
- **A transaction's size.** LiteSVM takes a transaction of any size. The harness refuses one over 1,232 bytes, the most a cluster takes, so no test passes on a transaction that couldn't be sent.
- **The upgrade authority.** The harness makes its deployer the program's upgrade authority, as a deploy does. The tests cover a stranger, a program without an upgrade authority, a deployer that gave the upgrade authority away, the ProgramData account of another program, and a missing signature when `Config`'s address already holds its rent.
- **A Squads vault.** The `vault` module runs the authority's nine instructions and the two creates as vault transactions of the Squads v4 program, whose mainnet bytecode is among the fixtures: a multisig of two out of three without a time lock, a transaction for its vault, two approvals and the execution.
  - It covers the bootstrap of section 7 in both orders, a move from one vault to another, and the largest update in one vault transaction.
  - It covers the registries a vault inherits from the deployer's key, a partner onboarded in one vault transaction of three instructions, and a creator's key rotated in one.
  - It covers a cancel of a partner's raffle, which the partner itself can't make, and a DAO Drop's prize, of a token and of a Core asset, which comes back to the vault without a proposal (spec D21). So does every lamport of the two raffles once anyone closes them (spec E-S9).
  - It covers a DAO Drop, whose vault transaction lists the prize and creates the raffle, and a partner's own vault that creates with its entry: each for a token and for a Core asset, with every string at its longest, in a `vault_transaction_create` of the size that section 3 gives. The DAO Drop of a Core asset raffles the clone of a mainnet pig.
  - Each event is found at stack height 3.
  - One approval is below the threshold, and Squads doesn't execute.
  - The multisig account, proposed in place of its vault, never becomes the authority: Squads refuses a transaction that needs its signature, and the program refuses it without one.

A tested table is compared row for row, up to the columns the code gives: an instruction's name and discriminator, an account's place, name and flags, a field's name, type and size, an error's number, name and message. The columns after those are prose, which no test reads, and so are the rules table of section 4, the tables of sections 5 and 8, and the text.

A change to an instruction fails these tests until this document says the same.
