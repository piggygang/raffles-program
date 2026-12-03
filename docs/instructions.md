# Instructions

|  |  |
| --- | --- |
| Issue | PIG-81 for the config and its authority, PIG-140 for the registries, PIG-85 and PIG-141 for `create_raffle`, PIG-142 for `create_core_raffle` |
| Date | 2026-11-17, 2026-11-28 for the registries, 2026-11-30 for `create_raffle`, and 2026-12-02 for `create_core_raffle` |
| Code | `programs/raffles/src/instructions`, `state/config.rs`, `state/membership_rule.rs`, `state/creator_entry.rs`, `state/prize_entry.rs`, `state/raffle.rs` and `error.rs` |
| Status | The config and its authority: `init_config`, `update_config`, `set_authority` and `accept_authority`. The two registries: `creator_add`, `creator_remove`, `allowlist_add` and `allowlist_remove`. `create_raffle`, for a token prize: who may create, what admits the prize, the raffle's terms and its copy of `Config`, the prize's escrow and the draw fee. `create_core_raffle`, the same for a Metaplex Core asset, which the Raffle comes to own. Every other instruction lands with its own issue, and gets its section here. |
| Built on | Spec 1.6 §7, §8, §10 and §11, registries §3 to §7, holder-proof §5, prize escrow §3 to §5, rules §2 to §7, the PIG-114 spike, the [account model](account-model.md) and the [events](events.md) |

## Summary

- **Ten instructions.** `init_config` creates `Config`, `update_config` changes its settings, and `set_authority` with `accept_authority` hands the authority on. `creator_add` and `creator_remove` keep the Creator Registry, and `allowlist_add` and `allowlist_remove` the Prize Allowlist. `create_raffle` creates a raffle and escrows its prize, a token, and `create_core_raffle` does the same for a Metaplex Core asset (section 2).
- **Only the program's upgrade authority can run `init_config`.** It is the one key known to be ours when the program is deployed, so nobody can create the config ahead of us (section 3).
- **`update_config` changes the settings it names and no other.** A pause is 7 bytes of arguments, and can't undo a change that landed while it waited for its signatures (section 4).
- **The authority moves in two steps.** The successor has to sign before it is the authority, so an address that can't sign never becomes one (section 7).
- **A registry is a set of accounts.** An add creates the entry of a wallet or of a prize, and a remove closes it and returns its rent to the authority. The entry existing is the permission, and only a create reads it (section 3).
- **A create is where the registries are read.** The creator is the authority or has a `CreatorEntry`, a `PrizeEntry` admits the prize, and the raffle exists only with its prize in escrow: a token in the Raffle's own token account, or a Core asset that the Raffle owns (section 3).
- **Nobody else reaches a Core prize in escrow.** `create_core_raffle` refuses an asset when it or its collection has a permanent transfer, burn or freeze delegate, an external plugin, or a plugin the program doesn't know. The update authority of the asset's collection can still block the prize, and can't take it (section 3).
- **A raffle is created on its terms.** The creator sets when it ends and its entry cap, within what `Config` allows, and gives its rules document's hash and URI, its title and a description (sections 3 and 4).
- **A raffle has the end, the cap and the Full Gang bonus that its create states.** The create states them as the rules document gives them, and fails when `Config` doesn't allow them. A change of `Config` after the document was written fails only a create whose terms it no longer allows, and gives no raffle another end, cap or bonus. The program checks the terms against `Config`, and not against the document, which it can't read (section 3).
- **The creator pays for the draw at create.** The program moves the draw fee into the raffle's vault: 15,515,720 lamports at today's rent, for three randomness requests. No argument sets it, so no raffle exists that paid less (section 3).
- **Nothing follows a create yet.** No instruction enters a raffle, draws it or returns its prize. Until they land, this build isn't one to deploy (section 3).
- **A config edit reaches later raffles only,** and so does a registry change. A raffle copies the rules, the bonus and the bounds when it is created, with the cap its creator set, and keeps no reference to an entry. The pause flag and the authority are read live (section 5).
- **Each instruction emits one event,** as an inner instruction ([events](events.md)).
- **The authority's eight stay open while the program is paused,** and the two creates are blocked (section 5).
- **The tests hold the tables here to the code.** An instruction, an account, an argument or an error can't differ between the two (section 10).
- **Where the design documents left a choice, section 8 records it,** and section 9 lists what each later issue has to keep true.

## 1. How an instruction is called

- **The data** is the instruction's 8-byte discriminator, then its arguments in Borsh, little-endian. A discriminator is the first 8 bytes of `sha256("global:<name>")`.
- **The accounts** come in the order of the instruction's table in section 3. The IDL has the same order, and both released clients build from it ([releases](releases.md)).
- **An instruction that emits ends with two accounts:** the event authority and the program itself ([events](events.md), section 1). The TypeScript client fills both in, and the Rust client has `pda::event_authority`.
- **"Signer" means a signature the runtime vouches for.** A wallet signs the transaction. A program's address, such as a Squads vault, signs when its program calls the instruction for it (section 7).
- **Addresses are checked.** `Config`, `program_data` and the event authority each have one address, and another account in its place fails the instruction. A registry entry's address derives from the instruction's arguments ([account model](account-model.md), section 2), and `allowlist_add`'s `prize` is the account at its `address` argument. `create_raffle` derives the raffle from its creator and its `nonce`, the vault from the raffle, and the creator's entry, the prize's metadata and the escrow from its other accounts. `create_core_raffle` derives the raffle, the vault and the creator's entry the same way, and takes `prize_collection` at the address its `prize_entry` names. The program itself only has to be among the instruction's accounts: the runtime needs it there for the event.
- **An optional account that isn't passed** is the program's own address in its place: Anchor's convention, which both clients follow. `create_raffle` has two, and `create_core_raffle` one.
- **Errors.** The program's own start at 6000 (section 6). Anchor's account checks keep Anchor's numbers:

  - 102 `InstructionDidNotDeserialize`: the data doesn't read as the instruction's arguments. For a create, a string that isn't UTF-8, or data that stops short.
  - 3010 `AccountNotSigner`: an account that has to sign didn't.
  - 3012 `AccountNotInitialized`: `Config` doesn't exist yet, or a remove names an entry that doesn't exist. For a create, there is no `PrizeEntry` at `prize_entry`.
  - 3007 `AccountOwnedByWrongProgram`: the account in `Config`'s place isn't the program's, or the one in `program_data`'s isn't the loader's. For a remove, the entry's address holds lamports that someone sent there, and no entry. For a create, `prize_entry` isn't the program's. For `create_raffle`, `prize_mint` or `creator_token` isn't the classic Token program's: a Token-2022 mint, for one.
  - 3002 `AccountDiscriminatorMismatch`: the account in `Config`'s place, or in an entry's for a remove, is the program's but of another type. So is the one in `prize_entry`'s place for a create.
  - 3011 `AccountNotSystemOwned`: the account in `vault`'s place for a create isn't the system program's.
  - 2000 `ConstraintMut`: an account that the instruction writes without creating it isn't passed as writable. For a create that is the creator and the vault, with the creator's token account for `create_raffle` and the asset for `create_core_raffle`.
  - 2006 `ConstraintSeeds`: the account in `Config`'s place is a config at another address, or the one in an entry's place isn't at the address the arguments derive. For `init_config`, any other address. For a create, an account that isn't at the address its row derives.
  - 2012 `ConstraintAddress`: `program_data` isn't this program's ProgramData account, the event authority isn't the program's, `allowlist_add`'s `prize` isn't the account at `address`, or `create_core_raffle`'s `prize_collection` isn't the account at its entry's `address`.
  - 2014 `ConstraintTokenMint` and 2015 `ConstraintTokenOwner`: a token account that `create_raffle` takes isn't of the prize's mint, or isn't its owner's.
  - 3014 `AccountNotAssociatedTokenAccount`: the token account in `escrow`'s place is the Raffle's, and not its associated one.
  - 2020 `ConstraintAccountIsNone`: `create_raffle` needs an optional account that wasn't passed.
  - 3008 `InvalidProgramId`: the account in the place of a program that a create calls is another program: Token-2022, for one.

  Another program's error keeps that program's number: the system program's and the Token program's, where `create_raffle` calls them, and mpl-core's, where `create_core_raffle` does (section 3).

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

No instruction closes `Config`. Only the two creates touch a raffle, and they read the registries and `Config` without writing them.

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

- **Nothing follows a create yet** (PIG-84, PIG-83, PIG-82).
  - No instruction enters a raffle, draws it or moves its prize. `claim_entries` is PIG-84 and the draw PIG-83. `reclaim_prize`, which returns the prize of a raffle that ended without an entry, is PIG-82.
  - So this build isn't one to deploy. A prize escrowed with it stays in escrow, and its draw fee in the vault, until a program that has those instructions is deployed in its place. That holds for a token and for a Core asset.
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
  - In the tests that create stays under 100,000 compute units, half of what an instruction has by default. How much one uses varies with what its addresses cost to derive.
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
- **Nothing follows a create yet** (PIG-82). `claim_prize` and `reclaim_prize` are what moves an asset out of escrow, and neither is built. Until they are, this build isn't one to deploy: an asset escrowed with it stays the Raffle's.
- **The Raffle is the escrow.**
  - A Core asset has no token account. mpl-core keeps an asset's owner in the asset's own account, and the create has it write the Raffle's address there: mpl-core's `TransferV1`, signed by the creator (prize escrow §4).
  - Only the program signs for a Raffle. So nobody moves or burns the asset from then on: not the creator, and not the update authority of its collection.
  - Nothing is created for the prize, and mpl-core takes no fee for the transfer.
- **The client passes the asset, its collection and the collection's entry.** The entry is at `[b"prize", [2], collection]`. The IDL places neither the asset nor the collection, so a builder takes both from its caller.
- **What a `CoreCollection` entry admits.**
  - An asset whose update authority is `Collection(address)`: the collection the entry names. mpl-core writes that only with the signature of the collection's own update authority. So it is mpl-core's word that the asset is of the collection, as the verified flag is Token Metadata's.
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
  - It can block the prize, as a token's issuer can freeze an escrow. It can add an oracle that refuses a transfer, change the royalties' rule set, and move the asset into another collection of its own or out of any.
  - It can't take the prize. It moves and burns nothing, before or after any of that, and it gets no permanent delegate onto the asset or its collection.
  - That is what the mpl-core that mainnet runs today does, which the tests run: it takes an oracle only to refuse, and no lifecycle hook at all. An mpl-core that took a plugin which approves a transfer would let whoever adds one take an escrowed asset (section 9).
  - So the authority vouches for a Core collection's update authority when it lists the collection, as it does for a token's issuer (registries §7c). For Piggy Gang that is the team's own key.
- **A collection is read at every create,** and not when it is listed. One that gains an external plugin admits no further prize, and the raffles that hold its assets run on.
- **An asset sent to a Raffle's address isn't its prize.** A Raffle's address is known before the raffle exists, and anyone can make it an asset's owner. The prize is the asset the create names, which its creator signs over. Nothing moves any other asset out again (section 9).
- **The creator pays 19,991,200 lamports** at today's rate: 4,475,480 for the Raffle, and the draw fee ([account model](account-model.md), section 3). That is a token prize's cost less the escrow's rent. What it pays must leave the creator empty or with an account's own minimum, as for `create_raffle`.
- **It fits one transaction.**
  - `create_core_raffle`'s data is 72 to 330 bytes: `create_raffle`'s without the amount.
  - The largest create, with the creator's entry, every string at its longest and the creator paying its own fee, is 832 bytes of the 1,232 a transaction has, and 884 with a priority fee.
  - In the tests it used about 45,000 to 50,000 compute units, mpl-core's transfer included.
- **A Squads vault raffles an asset it owns.**
  - A DAO Drop of a pig is one vault transaction: the `allowlist_add` for the pig's collection, unless it is listed, and the `create_core_raffle` (registries RD5). The vault owns the asset itself, and signs it over inside the vault transaction.
  - With every string at its longest, a partner's largest create makes a `vault_transaction_create` of 1,118 bytes, and a DAO Drop's two instructions one of 1,138: about a hundred bytes less than a token prize takes.
  - In the tests the transaction that executes one used about 85,000 to 110,000 compute units.

## 4. Arguments

Borsh, little-endian, like the accounts. An instruction's data is its discriminator, then its arguments in the order its section gives them (section 3). The three below are the arguments that are structs. `create_raffle` takes two numbers in front of its `terms`, and `create_core_raffle` one.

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

**The pause flag blocks creating, entering and drawing: four instructions,** and nothing that pays out a prize or returns rent (spec §10, D13):

| Instruction | While paused | Lands with |
| --- | --- | --- |
| `create_raffle`, `create_core_raffle` | Blocked | PIG-85, PIG-142 |
| `claim_entries` | Blocked | PIG-84 |
| `request_draw`, a re-request included | Blocked | PIG-83, PIG-152 |
| `claim_prize`, `reclaim_prize` | Open | PIG-82 |
| `close_entry_accounts`, `close_raffle` | Open | PIG-147, PIG-153 |
| The authority's instructions, these eight among them | Open | |

- **One guard.** A blocked instruction calls `Config::require_not_paused`, which fails with `Paused`. Nothing else reads the flag.
- **Pausing is `update_config` with `paused` alone,** and unpausing the same. The flag has no instruction of its own.
- **A pause moves no time.** `end_ts` keeps running, and the claim window starts when a raffle is Drawn ([account model](account-model.md), section 7).
- **The authority keeps working under a pause.** It lifts the pause, changes a setting, adds to a registry or removes from one, and can hand the authority on. Mainnet can start paused, and open once the registries are seeded (PIG-175).

**What a change reaches:**

| What changes | Read by | A change reaches |
| --- | --- | --- |
| `Config`'s `membership_rules`, `entry_cap`, `full_gang_bonus`, `min_duration`, `max_duration` | The two creates, which check the terms against them and copy them onto the raffle, the cap as its creator set it | Raffles created from then on (spec D14, E-A2) |
| `Config.paused` | The four blocked instructions | Every raffle, at once |
| `Config.authority` | Every instruction of the authority, and the two creates, where it needs no `CreatorEntry` | Everything, at once |
| A `CreatorEntry` | The two creates, for a creator that isn't the authority | Raffles created from then on (spec E-C6) |
| A `PrizeEntry` | `create_raffle` for a token, and `create_core_raffle` for a Core asset | Raffles created from then on (spec E-C7) |

A raffle that exists is checked against its own copy and never against `Config`, so no update can change the rules of a raffle that is running. Nor does a raffle keep a reference to the entries that admitted its creator and its prize: removing either changes nothing for it.

## 6. Errors

| Number | Error | Message | Returned by |
| ---: | --- | --- | --- |
| 6000 | `InvalidRuleKind` | not a membership rule kind the program knows | `init_config`, `update_config` |
| 6001 | `InvalidPrizeKind` | not a prize kind the program knows | `allowlist_add` |
| 6002 | `InvalidEscrowKind` | not an escrow kind the program knows | No instruction yet |
| 6003 | `InvalidRaffleState` | not a raffle state the program knows | No instruction yet |
| 6004 | `InvalidCancelReason` | not a cancel reason the program knows | No instruction yet |
| 6005 | `InvalidTransition` | the raffle can't move to that state from the one it is in | No instruction yet |
| 6006 | `Unauthorized` | the signer isn't the authority this instruction takes | `update_config`, `set_authority`, `accept_authority`, and the four registry instructions |
| 6007 | `InvalidInitializer` | the signer isn't the program's upgrade authority | `init_config` |
| 6008 | `NoPendingAuthority` | no authority transfer is pending | `accept_authority` |
| 6009 | `Paused` | the program is paused | `create_raffle`, `create_core_raffle`. The other two that a pause blocks aren't built: section 5 |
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

## 9. What the later issues have to keep true

- **Every instruction.**
  - It has a module in `src/instructions`, a row in section 2 and a section in section 3, with its accounts in a table. The tests fail until it does.
  - Its accounts struct has `#[event_cpi]`, and it emits once, after its last change ([events](events.md), section 7).
  - A new error goes at the end of `RaffleError`, with a row in section 6.
- **The authority's instructions (PIG-152).** `Config` with `has_one = authority @ RaffleError::Unauthorized`, and no pause guard.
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
- **The draw (PIG-83, PIG-152).**
  - `request_draw` pays the provider from the vault, which the program signs for with `[b"vault", raffle]` and `Raffle.vault_bump`.
  - The fee covers `DRAW_FEE_REQUESTS` requests that are pending at once: for each, `VRF_REQUEST_FEE_LAMPORTS` and the rent of `VRF_REQUEST_SPACE` bytes. A unit test holds the space to ORAO's crate. The fee is ORAO's on mainnet as PIG-114 read it, and devnet's is lower.
  - PIG-83 checks both against the provider when it brings the dependency.
  - The fee is counted once, at the create's rent and at that constant. A request is paid at the rent and at the provider's fee of its own moment. So the vault pays for fewer than three pending requests once either has risen, and never for a fourth (section 3). The program can't rule out a rise between a create and its draw.
  - So `request_draw` never assumes that the vault can pay. A request it can't pay for fails whole and leaves the raffle as it was, and a later one can succeed. Before the draw ships, PIG-83 and PIG-152 settle who funds a shortfall: anyone can send the vault lamports, and the crank retries (PIG-160).
  - Whatever the vault holds at the end, `close_raffle` (PIG-153) returns to the creator: what is left of the fee, the rent that fulfilled requests returned, and what anyone sent.
- **A Core prize's check, what landed (PIG-142) and has to stay.**
  - `PrizeEntry::admits_asset` is the whole of it. It reads the asset and the collection with mpl-core's own types, before mpl-core is called, and refuses what it can't read.
  - A release that moves to a later `mpl-core` crate goes through the plugins the crate gained. One that reaches an asset whoever owns it joins the three that `admits_asset` refuses. The unit tests put every plugin type on one side or the other, and fail on a new one.
  - `scripts/dump-fixtures.sh` brings mainnet's mpl-core, which is upgradeable, and Piggy Gang's collection with one of its pigs. The `create_core` tests run prize escrow §3 and §5 against that mpl-core: an owner's plugins pass to the new owner, a permanent delegate is taken only where an asset or a collection is created, and no external plugin approves a transfer. A test that fails after a new dump says which of them no longer holds. Section 3's "can block, can't take" has to be read again before that mpl-core is trusted with a prize.
- **`claim_prize` and `reclaim_prize` for a Core prize (PIG-82).**
  - `Raffle.escrow_kind` says which way a raffle's prize moves. A Core prize needs accounts of its own there too, as its create did.
  - The asset moves by mpl-core's `TransferV1`, which the program signs as the Raffle, with `[b"raffle", creator, nonce]` and the Raffle's `bump`: to the winner, or to `Raffle.creator`, and to nobody else.
  - The asset is `Raffle.prize_mint`. A Raffle can own other assets, which anyone sent to its address, and none of them is the prize.
  - The collection is the one the asset names when the instruction runs, or none: the update authority can have moved the asset since the create (section 3). The Raffle doesn't store it, and mpl-core checks it (prize escrow §4).
  - `TransferV1` takes a payer that signs. A Raffle holds data and can't be one, so the caller pays.
  - The transfer out can fail where the transfer in didn't: an oracle was added, or the rule set changed (spec E-S10). The instruction then fails whole, and can run again once the block lifts.
  - Both set `prize_out`, and the `amount` in their events is 1.
  - With them the issue's acceptance can run: a pig from create to claim and from create to reclaim, on the clone of a mainnet pig and its collection that the create's tests escrow (prize escrow §7).
- **`close_raffle` for a Core prize (PIG-153).** There is no escrow account to close. It requires `prize_out`: a Raffle closed while it owns its prize would lose it for good (prize escrow §6). An asset that isn't the prize has no way out of a Raffle's address either. PIG-82 and PIG-153 decide whether anything returns one.
- **Programmable NFTs.** If they become prizes, the create moves them with Token Metadata's `TransferV1`, and `claim_prize` and `reclaim_prize` do the same (registries §11, Q1).
- **`claim_entries` and `request_draw` (PIG-84, PIG-83, PIG-152).** Both call `Config::require_not_paused`, and read nothing else of `Config`. A claim is checked against the raffle's own `membership_rules`, `entry_cap` and `full_gang_bonus`, and against its `end_ts`: `Raffle::is_live`.
- **Everything else.** It doesn't read `Config.paused`. Once `Config` exists, only `update_config` writes a setting, and only `accept_authority` writes `Config.authority`.
- **A release that tightens a rule of section 4.** `update_config` checks every setting, the ones an update doesn't name too. A stored setting that no longer passed would fail every update, a pause included, until one update names it. So such a release leaves the stored `Config` valid, or keeps accepting what is already stored.
- **The Squads rehearsal and mainnet (PIG-129, PIG-67, PIG-175).**
  - The rehearsal runs section 7 on devnet with the DAO's own multisig. The tests here run the same steps in LiteSVM, against the Squads program that mainnet runs (section 10).
  - `init_config` on mainnet takes holder-proof §5's values. Whoever holds the upgrade authority at that point signs it.
  - The registries are seeded by whoever is the authority then: the deployer's key before the handover, or the vault after it (section 7). SOL Gang and Girl Gang can be listed as collections only once they are certified ones (section 8).
  - A DAO Drop of a pig needs the vault to own the pig: the DAO admin names the wallet that funds Core prizes (prize escrow §3). The devnet fixtures have a Core collection to rehearse one with, Test Core Prizes (`scripts/fixtures`).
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
  - It shows the current settings from the `Config` account, the registries from their entry accounts, and the change log from the events.
  - The rules of sections 3 and 4 are worth checking before a proposal is raised: a vault transaction that fails stays approved and unexecuted. For an add that means the entry doesn't exist yet, the label is one `creator_add` takes, and the account at the address fits its kind.
  - A label is padded with zero bytes to 32, and shown without them. The TypeScript client cuts a longer one to 32 bytes without an error, so the page checks the length itself.
  - A wallet that isn't the authority gets `Unauthorized` from an add only if it could pay the entry's rent. Otherwise the system program's error 1 comes first.
  - Before a Core collection is listed, registries §7c's vetting: who its update authority is, and that the collection has neither a permanent delegate nor an external plugin. `allowlist_add` checks neither, and `create_core_raffle` then refuses every asset of the collection.
- **The indexer (PIG-119).** Config, authority and registry events mark a mirror stale, and the values come from the accounts: `Config`, and a scan for the two entry types by their discriminators ([events](events.md), section 5). `RaffleCreated` has a raffle's title and description, which the index shows without the rules document. It is one event for both creates: `escrow_kind` says which, and `prize_mint` is the asset's address for a Core prize.
- **The clients.** The TypeScript generator keeps an instruction's arguments as the IDL has them: `settings` and `update`, not their fields ([releases](releases.md)). The TypeScript builders derive an entry's address from the instruction's arguments, and the Rust client has it in `pda`. For `create_raffle` a TypeScript caller passes the creator, the prize's mint, its entry and the token account it comes from, and the builder places the rest, the vault included. For `create_core_raffle` it passes the creator, the asset, its collection and the collection's entry. `terms` stays one argument, a `RaffleTerms`.
- **The runbooks (PIG-136).** An upgrade of mpl-core on mainnet is a reason to dump the fixtures again and run the tests, before the next Core collection is listed or the next pig raffled (above).

## 10. Tests

```sh
cargo test -p raffles                       # after anchor build
```

- **The settings and the terms.** Unit tests in `src/state` take each rule of section 4 to both sides of its limit. They check that an update is judged by what it leaves, and that terms are checked in the order of their fields.
- **The entries.** Unit tests in `src/state` take a wallet, a label and the account of each prize kind to both sides of each check of section 3. They take a prize to both sides of what each kind of entry admits. For a Core prize that is an asset and a collection as mpl-core writes them, with each plugin type there is, and with plugins that don't read.
- **A raffle and its fee.** Unit tests in `src/state` hold a new raffle to its fields, one by one, and to the settings it is created under. They recompute the draw fee at today's rent, which sections 3 and 8 give, and hold the request's size to ORAO's own crate.
- **The tables.** Unit tests hold the three argument tables of section 4 to the bytes, section 2 to the discriminators, and section 6 to the error numbers and messages. The integration tests hold section 2, each accounts table of section 3 and section 6 to the IDL of record. So the document lists every instruction, every account and every error a client has, the accounts in the order and with the flags a client sends, and no other.
- **The instructions.** The `config`, `authority`, `registry` and `create` modules of the integration tests run each one in LiteSVM: who can call it, what `Config`, the entry or the raffle holds afterwards, each way it fails, and its event read from the inner instructions, field by field.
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
  - the largest create's size on the wire, alone and with a priority fee, which section 3 gives, and its compute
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
- **A transaction's size.** LiteSVM takes a transaction of any size. The harness refuses one over 1,232 bytes, the most a cluster takes, so no test passes on a transaction that couldn't be sent.
- **The upgrade authority.** The harness makes its deployer the program's upgrade authority, as a deploy does. The tests cover a stranger, a program without an upgrade authority, a deployer that gave the upgrade authority away, the ProgramData account of another program, and a missing signature when `Config`'s address already holds its rent.
- **A Squads vault.** The `vault` module runs the authority's eight instructions and the two creates as vault transactions of the Squads v4 program, whose mainnet bytecode is among the fixtures: a multisig of two out of three without a time lock, a transaction for its vault, two approvals and the execution.
  - It covers the bootstrap of section 7 in both orders, a move from one vault to another, and the largest update in one vault transaction.
  - It covers the registries a vault inherits from the deployer's key, a partner onboarded in one vault transaction of three instructions, and a creator's key rotated in one.
  - It covers a DAO Drop, whose vault transaction lists the prize and creates the raffle, and a partner's own vault that creates with its entry: each for a token and for a Core asset, with every string at its longest, in a `vault_transaction_create` of the size that section 3 gives. The DAO Drop of a Core asset raffles the clone of a mainnet pig.
  - Each event is found at stack height 3.
  - One approval is below the threshold, and Squads doesn't execute.
  - The multisig account, proposed in place of its vault, never becomes the authority: Squads refuses a transaction that needs its signature, and the program refuses it without one.

A tested table is compared row for row, up to the columns the code gives: an instruction's name and discriminator, an account's place, name and flags, a field's name, type and size, an error's number, name and message. The columns after those are prose, which no test reads, and so are the rules table of section 4, the tables of sections 5 and 8, and the text.

A change to an instruction fails these tests until this document says the same.
