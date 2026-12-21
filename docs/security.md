# Security checklist

|  |  |
| --- | --- |
| Date | 2026-12-11 |
| Code | `programs/raffles`: about 3,500 lines of Rust without its comments and tests |
| Status | Every item holds, with the tests that show it, or is a risk that section 12 accepts with its reason. Signed off with the merge of this document: the merge commit says who and when. |
| Built on | Spec 1.6 §7, §9, §10 and §11, the [instructions](instructions.md), the [account model](account-model.md), the [events](events.md) and the [edge cases](edge-cases.md) |

## Summary

- **What is at risk is the escrowed prizes.** A raffle's prize is a token or a Core asset that the Raffle PDA holds, its draw fee a few hundredths of a SOL in its vault, and each entry account a refundable rent. Nobody deposits funds to enter, and no price, oracle or pool is involved. The fairness of the draw is the other thing to protect (section 2).
- **The checklist is six core areas and the usual others.** Signers and authorities (section 3), owners and account types (section 4), PDA seeds (section 5), closes and revival (section 6), arithmetic (section 7), CPIs (section 8), a claim's remaining accounts (section 9), and type cosplay, sysvars, reentrancy, panics, pre-funding and Anchor's own instructions (section 10). Each item names the tests that show it.
- **The `security` tests hold this document to the code.** Every test named here exists. Section 3 has every instruction of the IDL of record, section 4 every untyped account of the program's source, and section 11 every advisory that the audit configuration ignores, each once. The lints and the CI jobs that items rest on are in place (section 16).
- **Tooling runs in CI.** Clippy with the pedantic group and the restriction lints that keep arithmetic, indexing and other crates' enums honest, `unsafe_code` denied, `cargo audit` on all three lockfiles, CodeQL, and fuzz tests of a claim's batch, from the proofs' parsers to whole claims on the program's binary. Four Solana analysers were tried or read about, and section 11 says why none of them gates CI.
- **The review changed three things.** Every match on mpl-core's plugin types names each type, so a newer crate fails the build until its new plugins are classified. Four dependency advisories and five yanked crates are gone from the lockfiles. And one finding, a retry that could race ORAO's last answer, is fixed: a later request now waits once any of ORAO's authorities has answered (section 14).
- **An external audit gates the mainnet deploy** (section 13).

## 1. Reading the checklist

- **Item** is the checklist's ID: its area's prefix and a number. **What has to hold** is the property, **How the program holds it** the code that makes it so, and **Tests** the tests that show it.
- An error in backticks is a `RaffleError`, unless Anchor's or another program's is named.
- **Tests** are named as `cargo test` names them: `<module>::<test>` for a module of `programs/raffles/tests/integration`, `claim::fuzz::<test>` for the claim module's fuzz test, and `<path>::tests::<test>` for a unit test of `programs/raffles/src/<path>.rs`.
- **Running one:** `cargo test -p raffles --test integration close::an_early_close_is_refused`, after `anchor build --ignore-keys`. `cargo test` runs them all.
- The spec's rows (E-C1 and the others) are in `docs/piggygang-raffles-v1-spec.md` in piggygang/raffles, and [edge cases](edge-cases.md) has the tests of each.

## 2. What is at risk

| Asset | Where it is | Who could move it, by design | Section |
| --- | --- | --- | --- |
| A token prize | The Raffle's associated token account for its mint, under the classic Token program | The Raffle PDA, which only the program signs for: to the winner's associated token account, to the creator's, or burned once it is out (what anyone sent after the payout) | 8 |
| A Core prize | A Core asset that the Raffle PDA owns | The Raffle PDA: to the winner or to the creator | 8 |
| The draw fee | The raffle's vault, a system account at `[b"vault", raffle]` | The vault PDA: to ORAO for a request, and to the creator at the close | 8 |
| Entry rent | Each position and receipt | Its own wallet, at the close | 6 |
| The draw's fairness | ORAO's answer to the raffle's latest seed, and the ranges of the positions | Nobody: the winner is the randomness's, and the position that holds the winning entry the only one that passes | 9, 12 |

Who is trusted, and with what, is section 12: the upgrade authority and `Config.authority` (a Squads vault on mainnet), ORAO's authorities, and the programs whose accounts the program reads.

## 3. Signers and authorities

Every instruction, with who signs it and how the program checks that signer. An instruction without a signer moves value only to an address the program fixes.

| Instruction | Who signs | How the program checks it | Tests |
| --- | --- | --- | --- |
| `init_config` | The program's upgrade authority | The handler compares the signer with the upgrade authority in the account at `PROGRAM_DATA`, which Anchor reads as the upgradeable loader's `ProgramData`. `init` refuses a second config. | `config::only_the_upgrade_authority_initializes`, `config::nobody_initializes_a_program_without_an_upgrade_authority`, `config::init_config_reads_only_this_programs_program_data`, `config::init_config_needs_the_upgrade_authoritys_signature`, `config::init_config_runs_once` |
| `update_config` | `Config.authority` | `has_one = authority @ Unauthorized` on the config at its seed | `config::only_the_authority_updates_the_config`, `config::update_config_needs_the_authoritys_signature` |
| `set_authority` | `Config.authority` | `has_one`, as above | `authority::only_the_authority_proposes_a_successor` |
| `accept_authority` | The pending authority | The config has a pending authority, and it is the signer: an address that can't sign never becomes the authority | `authority::only_the_proposed_authority_accepts`, `authority::accept_authority_needs_a_pending_transfer`, `vault::the_multisig_account_never_becomes_the_authority` |
| `creator_add` | `Config.authority` | `has_one` | `registry::only_the_authority_adds_a_creator`, `registry::creator_add_needs_the_authoritys_signature` |
| `creator_remove` | `Config.authority` | `has_one` | `registry::only_the_authority_removes_a_creator` |
| `allowlist_add` | `Config.authority` | `has_one` | `registry::only_the_authority_allowlists_a_prize` |
| `allowlist_remove` | `Config.authority` | `has_one` | `registry::only_the_authority_delists_a_prize` |
| `create_raffle` | The creator: the authority, or a wallet of the Creator Registry | `is_creator_entry` finds the program's `CreatorEntry` at the creator's own entry address, unless the creator is the authority of the day. The creator signs the prize's transfer into escrow. | `create::a_wallet_outside_the_registry_creates_nothing`, `create::an_entry_admits_only_its_own_wallet`, `create::create_raffle_needs_the_creators_signature`, `create::creating_without_an_entry_moves_with_the_authority` |
| `create_core_raffle` | The creator, as above | As above, and mpl-core moves the asset only on the signature of the one that may move it | `create_core::a_wallet_outside_the_registry_raffles_no_asset`, `create_core::an_entry_admits_only_its_own_wallet_to_a_core_create`, `create_core::create_core_raffle_needs_the_creators_signature`, `create_core::a_creator_escrows_only_an_asset_it_owns` |
| `claim_entries` | The wallet that holds the NFTs | Each NFT's proof requires the signer as its token account's owner, or its asset's. The raffle's creator is refused (spec E-E12). | `claim::claim_entries_needs_the_wallets_signature`, `claim::a_wallet_claims_with_the_nfts_it_holds_and_no_other`, `claim::a_wallet_claims_with_the_assets_it_owns_and_no_other`, `claim::a_raffles_creator_cannot_enter_it` |
| `request_draw` | Nobody: anyone sends it | The vault pays ORAO's fee and the request's rent, to ORAO's treasury, which ORAO checks against its network state, and nowhere else | `draw::anyone_requests_a_draw_and_pays_only_the_transactions_fee`, `draw::a_request_writes_the_raffle_the_vault_and_oraos_three_accounts` |
| `fulfill_draw` | Nobody | It moves no value, and the winner is the randomness's | `draw::an_answer_records_the_winner_and_moves_the_raffle_to_drawn`, `draw::a_position_that_is_not_the_raffles_is_refused` |
| `cancel_raffle` | `Config.authority` | `has_one` | `cancel::only_the_authority_cancels_a_raffle` |
| `claim_prize` | The winner | `Raffle::claim_prize`: the signer is `Raffle.winner` | `prize::only_the_winner_claims_the_prize` |
| `claim_core_prize` | The winner | As above | `prize::the_core_instructions_checks_come_in_the_documented_order`, `prize::the_winner_claims_a_mainnet_pig` |
| `reclaim_prize` | Anyone | The prize goes to `Raffle.creator`'s associated token account, and nowhere else (spec D21, E-S11) | `prize::the_prize_goes_to_its_creator_and_to_nobody_else` |
| `reclaim_core_prize` | Anyone | The asset goes to `Raffle.creator`, and nowhere else | `prize::a_mainnet_pig_returns_to_its_creator`, `prize::the_core_instructions_checks_come_in_the_documented_order` |
| `close_entry_accounts` | Nobody | Each account's lamports go to the wallet it names, and nowhere else (spec E-S6) | `close::the_rent_goes_to_the_wallet_that_paid_it_and_to_no_other` |
| `close_raffle` | Nobody | Every lamport goes to `Raffle.creator`, at Anchor's `address` constraint | `close_raffle::the_lamports_go_to_the_creator_and_to_no_other` |
| `close_core_raffle` | Nobody | As above | `close_raffle::the_lamports_go_to_the_creator_and_to_no_other`, `close_raffle::anyone_closes_a_settled_core_raffle_and_its_creator_has_every_lamport_back` |

| Item | What has to hold | How the program holds it | Tests |
| --- | --- | --- | --- |
| SIG-1 | The authority can't take a prize, pick a winner, or hold a prize or a refund back | Its instructions are the config, the registries and the cancel. None moves a prize or writes a winner, and nothing that pays out reads the pause (spec §10). | `lifecycle::a_pause_mid_raffle_freezes_its_progression_and_holds_nothing_back`, `prize::a_pause_holds_no_prize_back`, `close::a_pause_holds_no_rent_back`, `close_raffle::a_pause_holds_no_close_back`, `draw::a_pause_does_not_hold_the_winner_back` |
| SIG-2 | The authority never drops a winner that is out | The break-glass cancel reads ORAO's account for the raffle's latest seed, and refuses an answered request (`VrfRequestFulfilled`). A raffle that is Drawn can't be cancelled at all. | `cancel::a_raffle_whose_answer_is_out_is_not_cancelled`, `cancel::a_raffle_past_its_draw_is_not_cancelled`, `cancel::the_break_glass_cancel_reads_the_latest_request_and_no_other` |
| SIG-3 | The authority is the config's of the moment, wherever it is read | Each instruction takes the config at `[b"config"]`, and the creates compare the creator with its authority when they run | `config::the_config_is_the_account_at_its_seed`, `registry::the_registries_take_the_authority_from_the_config_at_its_seed`, `create::create_raffle_takes_the_authority_from_the_config_at_its_seed` |
| SIG-4 | A Squads vault signs only what its members approved | The program takes the vault's signature like any other. Squads holds it to its threshold. | `vault::a_vault_signs_nothing_below_the_threshold`, `vault::a_vault_signs_only_through_squads` |

## 4. Owners and account types

| Item | What has to hold | How the program holds it | Tests |
| --- | --- | --- | --- |
| OWN-1 | An account of the program's is read as the type it is, at its own address | Anchor's `Account<T>` checks the owner and the 8-byte discriminator of `Config`, `CreatorEntry`, `PrizeEntry`, `Raffle` and `EntryPosition`, and each has its seeds and its stored bump | `config::the_config_is_the_account_at_its_seed`, `claim::the_raffle_is_one_that_a_create_made`, `claim::the_position_is_the_wallets_own_in_the_raffle`, `draw::a_position_that_is_not_the_raffles_is_refused`, `prize::another_account_in_the_place_of_one_of_the_claims_own_is_refused` |
| OWN-2 | An account of another program's is read only under that program | `Account<Mint>` and `Account<TokenAccount>` are the classic Token program's, `Account<ProgramData>` the upgradeable loader's, `SystemAccount` the system program's, and `Program<T>` checks the program's address | `create::the_prize_is_a_mint_of_the_classic_token_program`, `create::the_programs_of_a_create_are_the_ones_it_names`, `create_core::the_programs_of_a_core_create_are_the_ones_it_names`, `config::init_config_reads_only_this_programs_program_data` |
| OWN-3 | Every untyped account has a check of its own | The table below: an address constraint, a check in the handler, or the program that the account goes to, which checks it | `security::the_document_has_every_untyped_account_of_the_source_once` |

The untyped accounts, each an `UncheckedAccount` of an instruction's accounts struct. The remaining accounts are section 9's.

| Instruction | Account | Who checks it, and how | Tests |
| --- | --- | --- | --- |
| `allowlist_add` | `prize` | Its address is the entry's `address`, and `PrizeKind::fits` checks its owner and its data against the kind: a classic Token mint, or an mpl-core collection | `registry::allowlist_add_checks_the_account_at_the_address_it_names`, `registry::allowlist_add_refuses_an_address_that_does_not_fit_its_kind` |
| `create_raffle` | `creator_entry` | Its seeds are the creator's entry address. `is_creator_entry` counts it only when the program owns it and it reads as a `CreatorEntry`. | `create::only_an_entry_of_the_registry_admits_a_creator`, `create::an_entry_admits_only_its_own_wallet` |
| `create_raffle` | `prize_metadata` | Its seeds are the mint's metadata address under Token Metadata. `collection_of` reads it only when Token Metadata owns it, it reads as metadata, and it names the mint. | `create::the_prizes_metadata_is_the_account_at_its_address`, `create::a_collection_entry_refuses_a_prize_whose_metadata_is_no_metadata` |
| `create_core_raffle` | `creator_entry` | As for `create_raffle` | `create_core::an_entry_admits_only_its_own_wallet_to_a_core_create` |
| `create_core_raffle` | `prize_asset` | `PrizeEntry::admits_asset` reads it only as an asset of mpl-core's, and mpl-core then moves it or fails | `create_core::the_prize_is_an_asset_of_mpl_core`, `create_core::a_core_collection_entry_refuses_an_asset_that_is_not_of_its_collection` |
| `create_core_raffle` | `prize_collection` | Its address is the entry's, and `admits_asset` reads it only as a collection of mpl-core's | `create_core::the_collection_is_the_account_the_entry_names`, `create_core::an_entry_whose_collection_is_no_collection_admits_nothing` |
| `request_draw` | `slot_hashes` | Its address is the SlotHashes sysvar's, read in place | `draw::another_account_in_the_place_of_one_of_the_requests_own_is_refused`, `vrf::tests::data_that_stops_short_has_no_hash` |
| `request_draw` | `vrf_network_state` | Its address is ORAO's one network state, which ORAO reads as its own | `draw::another_account_in_the_place_of_one_of_the_requests_own_is_refused` |
| `request_draw` | `vrf_treasury` | ORAO checks it against its network state | `draw::another_account_in_the_place_of_one_of_the_requests_own_is_refused` |
| `request_draw` | `vrf_previous_request` | `check_request_address` derives the latest seed's address, and `answered` reads answers only from an account of ORAO's that reads as a request, fulfilled or pending | `draw::a_later_request_reads_the_latest_requests_account_and_no_other`, `vrf::tests::a_request_is_only_oraos`, `vrf::tests::a_request_is_partly_answered_from_its_first_answer_on` |
| `request_draw` | `vrf_request` | `check_request_address` derives the new seed's address, and the account has to be the system program's: a request that exists is refused | `draw::the_request_account_is_the_one_of_the_raffles_seed`, `draw::a_request_account_that_exists_is_refused` |
| `fulfill_draw` | `vrf_request` | `check_request_address` derives the latest seed's address, and `fulfilled_randomness` reads an answer only from an account of ORAO's that reads as a fulfilled request | `draw::the_answer_is_read_from_the_request_of_the_raffles_latest_seed`, `vrf::tests::an_account_of_oraos_that_is_no_request_has_no_randomness` |
| `cancel_raffle` | `vrf_request` | As for `fulfill_draw` | `cancel::the_break_glass_cancel_reads_the_latest_request_and_no_other` |
| `claim_core_prize` | `prize_asset` | Its address is the raffle's `prize_mint`, and mpl-core moves it or fails | `prize::another_account_in_the_place_of_one_of_the_core_instructions_own_is_refused` |
| `claim_core_prize` | `prize_collection` | mpl-core checks it against the asset | `prize::the_collection_is_the_one_the_asset_names_when_it_moves` |
| `reclaim_prize` | `creator` | Its address is the raffle's `creator`, which only owns the token account the prize goes to | `prize::the_prize_goes_to_its_creator_and_to_nobody_else` |
| `reclaim_core_prize` | `creator` | Its address is the raffle's `creator`, which mpl-core only names as the new owner | `prize::another_account_in_the_place_of_one_of_the_core_instructions_own_is_refused` |
| `reclaim_core_prize` | `prize_asset` | As for `claim_core_prize` | `prize::another_account_in_the_place_of_one_of_the_core_instructions_own_is_refused` |
| `reclaim_core_prize` | `prize_collection` | As for `claim_core_prize` | `prize::the_collection_is_the_one_the_asset_names_when_it_moves` |
| `close_raffle` | `creator` | Its address is the raffle's `creator`, which only receives lamports | `close_raffle::the_lamports_go_to_the_creator_and_to_no_other` |
| `close_core_raffle` | `creator` | As for `close_raffle` | `close_raffle::the_lamports_go_to_the_creator_and_to_no_other` |

## 5. PDA seeds

| Item | What has to hold | How the program holds it | Tests |
| --- | --- | --- | --- |
| PDA-1 | No two kinds of address derive the same address | Seven prefixes, none of which begins another, and within a kind seeds of fixed lengths: a key, a little-endian `u64` nonce, a kind's byte. Seeds hash end to end, so neither collides. | `constants::tests::no_seed_prefix_begins_another` |
| PDA-2 | Every address of the program's is where its seeds put it, with the bump that the program found | `seeds` and `bump` constraints with the canonical bump that `init` stored. A receipt's bump comes from `find_program_address` and never from the caller, and ORAO's request account from `vrf::find_request_address`. | `config::init_config_creates_the_config_only_at_its_seed`, `registry::creator_add_creates_the_entry_only_at_the_wallets_seed`, `registry::allowlist_add_creates_the_entry_only_at_its_seeds`, `create::create_raffle_creates_the_raffle_only_at_its_seeds`, `claim::an_nft_brings_its_own_receipt`, `draw::the_request_account_is_the_one_of_the_raffles_seed` |
| PDA-3 | A raffle's addresses are its creator's and its nonce's alone | The Raffle's seeds are its creator and its nonce, and its vault's and its escrow's derive from the Raffle | `create::a_creator_uses_a_nonce_once_at_a_time`, `create::each_creator_and_nonce_is_a_raffle_of_its_own` |
| PDA-4 | Nobody blocks an address by funding it, or by creating what belongs there first | The vault is a system account that the create tops up, the escrow and a position are `init_if_needed`, a receipt is `CreateAccountAllowPrefund`, and a request account that only holds lamports is still new | `create::lamports_sent_to_the_raffles_addresses_are_no_obstacle`, `create::an_escrow_that_exists_already_is_no_obstacle`, `claim::lamports_at_a_receipts_or_a_positions_address_are_no_obstacle`, `draw::lamports_at_the_request_accounts_address_are_no_obstacle`, `config::lamports_sent_to_the_configs_address_are_no_obstacle`, `registry::lamports_sent_to_an_entrys_address_are_no_obstacle` |
| PDA-5 | A raffle at an address that a closed one had starts clean | `close_raffle` waits for every entry account to close, and closes the escrow and the vault. The new raffle's seeds for its draw are its own (account model, section 2). | `close_raffle::a_raffles_address_is_free_again_once_it_closes`, `close_raffle::an_answer_after_the_close_returns_its_rent_to_the_vaults_address` |

## 6. Closing accounts, and revival

| Item | What has to hold | How the program holds it | Tests |
| --- | --- | --- | --- |
| CLS-1 | An entry account closes only once its raffle is over, and pays only the wallet that paid for it | `Raffle::require_closable`, before any account is read. `read_entry_account` checks the owner and the discriminator, then the raffle, and the wallet that the account names (spec E-S6, E-S8). | `close::an_early_close_is_refused`, `close::the_rent_goes_to_the_wallet_that_paid_it_and_to_no_other`, `close::an_account_that_is_no_open_entry_account_of_the_raffle_is_refused`, `close::an_entry_account_or_a_wallet_passed_read_only_is_refused` |
| CLS-2 | A closed account is gone, also where something funds it again in the same transaction | Every lamport out, the system program its owner, and its data resized to nothing: by hand for entry accounts, and by Anchor's `close` for registry entries and the Raffle | `close::a_closed_account_is_gone_also_where_it_is_funded_again` |
| CLS-3 | Nothing brings a closed entry account back into use | Closes need a raffle that is Settled or Cancelled, or Drawn from its backstop on, and a claim one that is live. The state only moves forward. | `close::every_way_a_raffle_with_entries_ends_lets_its_entry_accounts_close_at_once`, `claim::only_an_active_raffle_takes_a_claim`, `state::raffle::tests::the_state_machine_has_exactly_the_edges_of_the_spec`, `state::raffle::tests::terminal_states_have_no_way_out` |
| CLS-4 | A close counts each account once, and nothing about the count holds a refund back | An account passed twice reads as closed the second time, which fails the close whole. The count comes down saturating, never below zero (spec §2, Invariant 1). | `close::an_account_that_is_no_open_entry_account_of_the_raffle_is_refused`, `close::entry_accounts_close_in_as_many_closes_as_it_takes` |
| CLS-5 | A raffle closes only over, with its prize out and its entry accounts closed, and only to its creator | `Raffle::close_raffle`: the escrow's kind, the state, `prize_out`, `open_entry_accounts` (spec E-S9) | `close_raffle::a_raffle_that_is_not_over_does_not_close`, `close_raffle::a_raffle_whose_prize_cannot_move_never_closes`, `close_raffle::a_raffle_closes_once`, `close_raffle::each_close_takes_the_raffles_of_its_own_escrow`, `close_raffle::the_lamports_go_to_the_creator_and_to_no_other` |
| CLS-6 | A removed registry entry admits nobody, until the authority adds it again | The remove closes it, and the creates read only an account of the program's at the entry's address | `registry::a_removed_creator_can_be_added_again`, `create::a_removed_creator_keeps_its_raffle_and_creates_no_other`, `create::a_delisted_prize_stays_in_its_raffle_and_enters_no_other` |

## 7. Arithmetic

| Item | What has to hold | How the program holds it | Tests |
| --- | --- | --- | --- |
| ARI-1 | The counts that the draw and the close rely on never wrap | `Raffle::count_claim` adds with `checked_add`, and a raffle whose counts are full takes no further claim (`RaffleFull`, spec E-D9) | `claim::a_raffle_whose_counts_are_full_takes_no_further_claim`, `state::raffle::tests::a_count_that_would_not_fit_refuses_the_claim` |
| ARI-2 | An entry range and the draw's index stay in range | A range's `contains` subtracts with `checked_sub`, and the winning index is `checked_rem` of the entries, of a raffle that has one | `state::entry_position::tests::a_range_at_the_top_of_the_index_space_does_not_overflow`, `state::raffle::tests::the_last_entry_of_the_largest_raffle_can_win` |
| ARI-3 | Every other operation that could overflow saturates, on purpose | The timers and the draw fee saturate at values no cluster reaches, and so do a position's counts, which the cap bounds. The request count stops at its last value, past four billion requests 750 slots apart. | `state::raffle::tests::the_draw_fee_saturates_instead_of_overflowing`, `state::raffle::tests::the_retry_slot_and_the_break_glass_time_saturate_instead_of_overflowing`, `state::raffle::tests::the_request_count_stops_at_its_last_value` |
| ARI-4 | No arithmetic, index or cast in program code can panic or lose a value unseen | Clippy's `arithmetic_side_effects`, `indexing_slicing`, `cast_possible_truncation`, `cast_possible_wrap`, `cast_sign_loss` and `float_arithmetic`, denied in CI, and `overflow-checks` in the release build | `security::the_lints_and_the_jobs_that_the_checklist_rests_on_are_on` |
| ARI-5 | Lamports move with checks | Anchor's `init` and `close`, the system program's transfers, and `add_lamports` and `sub_lamports`, which fail on an overflow | `lifecycle::a_raffle_lives_from_its_create_to_its_close`, `close::at_todays_rent_an_entrant_has_back_every_lamport_it_fronted` |

## 8. CPIs

Every program that the program calls is pinned: a `Program<T>` checks its address, and ORAO's request goes to `orao_solana_vrf::ID`. No call's target comes from an instruction's accounts or data. Each PDA signs with its stored canonical bump, and only for what it holds:

- **The Raffle** signs the Token program's transfer, burn and close of its own escrow, and mpl-core's transfer of the asset at its `prize_mint`.
- **The vault** signs ORAO's request, as its payer, and its own transfer to the creator at the close.
- **A receipt** signs its own creation.
- **The event authority** signs the program's call to itself, which carries its events.

Switchboard is called by nothing: On-Demand shut down in September 2026, and ADR-1's fallback, ORAO VRF, is the provider. `src/vrf.rs` is the one module that names it.

| Item | What has to hold | How the program holds it | Tests |
| --- | --- | --- | --- |
| CPI-1 | Every program called is the one the program means | `Program<'info, Token>`, `AssociatedToken`, `System`, `MplCore` and `VrfProgram` check each address | `create::the_programs_of_a_create_are_the_ones_it_names`, `create_core::the_programs_of_a_core_create_are_the_ones_it_names`, `draw::another_account_in_the_place_of_one_of_the_requests_own_is_refused`, `prize::another_account_in_the_place_of_one_of_the_core_instructions_own_is_refused` |
| CPI-2 | SPL Token: the classic program alone, and the escrow moves only on the Raffle's signature, to an address the program fixes | The mint and the token accounts are the classic program's, so a Token-2022 mint, with its hooks and its permanent delegate, never enters. `transfer_checked` with the mint's decimals. The escrow is the Raffle's associated token account, and the payout's destination the winner's or the creator's. | `create::the_prize_is_a_mint_of_the_classic_token_program`, `create::the_escrow_is_the_raffles_associated_token_account`, `prize::each_kind_of_token_prize_reaches_its_winner`, `prize::the_prize_goes_to_its_creator_and_to_nobody_else`, `close_raffle::tokens_sent_to_the_escrow_after_the_payout_are_burned` |
| CPI-3 | Token Metadata: read, never called | Its accounts are read under their owner, in place (section 9) | `claim::the_metadata_is_the_nfts_own`, `create::the_prizes_metadata_is_the_account_at_its_address` |
| CPI-4 | mpl-core: the Raffle signs one transfer of its own prize, and the accounts passed on to mpl-core sign nothing | `TransferV1` of the asset at `prize_mint`, the accounts after the instruction's own passed on with their writable flag and never as signers. The create refuses an asset or a collection with a permanent delegate or an external plugin (spec E-C10). | `prize::only_the_prize_leaves_the_raffle`, `create_core::nobody_but_the_raffle_moves_or_burns_an_escrowed_asset`, `create_core::an_asset_sent_to_a_raffles_address_is_not_its_prize`, `create_core::a_permanent_delegate_on_the_collection_refuses_its_assets` |
| CPI-5 | ORAO VRF: the vault pays one request at a time, and never more than it holds | `request_v2`, signed by the vault, which holds the draw fee and nothing else. The network state is at its one address, ORAO checks the treasury, and the request account is the one that the program derives, and new. | `draw::a_request_writes_the_raffle_the_vault_and_oraos_three_accounts`, `draw::a_vault_that_cannot_pay_fails_the_request_whole`, `draw::a_request_account_that_exists_is_refused`, `draw::a_draw_is_requested_once_until_the_retry_timeout` |
| CPI-6 | The system program: whoever asks for an account pays for it | Anchor's `init` names the signer as the payer, a receipt's create takes the wallet's lamports and the receipt's own signature, and the vault pays only on its own | `claim::claim_entries_creates_its_accounts_through_the_system_program`, `claim::a_wallet_that_cannot_pay_the_rent_enters_nothing`, `create::a_creator_without_the_rent_and_the_draw_fee_creates_nothing` |
| CPI-7 | No program it calls can call back into it | The runtime refuses a call back into a program that is already running, but for a program that calls itself. The program calls itself only for its events, which Anchor accepts only signed by the event authority. | `interface::the_program_refuses_an_event_instruction_it_did_not_send`, `config::an_instruction_cannot_emit_without_its_event_accounts` |

## 9. A claim's remaining accounts, and fuzzing

`claim_entries` reads its NFTs from the accounts after its own: for a Token Metadata rule the wallet's token account, the NFT's metadata and its receipt, and for a Core rule the asset and its receipt. `close_entry_accounts` reads pairs of an entry account and its wallet, section 6's CLS-1. `claim_core_prize` and `reclaim_core_prize` pass theirs on to mpl-core, section 8's CPI-4.

| Item | What has to hold | How the program holds it | Tests |
| --- | --- | --- | --- |
| REM-1 | Each NFT is read as its rule says, from accounts that come out even with the rule indexes | One byte per NFT names one of the raffle's three rules. The rule's kind says which accounts the NFT brings, and too few fail with Anchor's `AccountNotEnoughKeys`, too many with `ClaimAccountsLeftOver`. | `claim::a_rule_index_names_one_of_the_raffles_rules`, `claim::an_nft_is_proved_as_the_kind_of_its_rule_says`, `claim::a_claim_brings_the_accounts_of_each_of_its_nfts`, `claim::accounts_left_over_after_the_last_nft_are_refused` |
| REM-2 | A token account is the wallet's, holds the one token, and only the wallet can move it | `MembershipRule::admits_token`: the classic Token program's account, the signer's, an amount of one, neither frozen nor delegated (spec E-E4) | `claim::an_nft_is_held_in_a_token_account_of_the_classic_token_program`, `claim::a_delegated_nft_does_not_count_until_its_owner_revokes`, `claim::a_frozen_nft_does_not_count`, `state::membership_rule::tests::a_token_is_admitted_exactly_when_its_accounts_meet_the_rule` |
| REM-3 | The metadata is the NFT's, and a Piggy's by the rule | Token Metadata's account with a metadata key that names the token account's mint, the rule's update authority, symbol and creator, verified, and no edition's token standard (spec E-E5) | `claim::the_metadata_is_the_nfts_own`, `claim::a_look_alike_fails_its_rule`, `claim::a_print_of_a_piggy_is_no_piggy`, `state::membership_rule::tests::the_rule_reads_what_token_metadatas_own_type_reads` |
| REM-4 | An asset is mpl-core's, the wallet's, free of anyone else's control, and of the rule's collection | `MembershipRule::admits_asset` reads the base record and each plugin record in place. A plugin or an authority that the crate doesn't know refuses the asset (`NftUnknownPlugin`). | `claim::a_core_nft_is_an_asset_of_mpl_core`, `claim::a_core_look_alike_fails_its_rule`, `claim::a_plugin_the_program_does_not_know_refuses_the_asset`, `state::membership_rule::tests::an_asset_is_admitted_exactly_when_its_account_meets_the_rule` |
| REM-5 | No length or offset in an account can make the proof read out of bounds, or allocate | Every field is a slice of the account's data, taken with `split_at_checked` and `get`. A length or an offset that the data doesn't back fails the read. | `state::membership_rule::tests::a_length_that_the_data_does_not_back_is_no_metadata`, `state::membership_rule::tests::spoiled_metadata_reads_as_borsh_reads_it`, `state::membership_rule::tests::a_spoiled_asset_reads_as_borsh_and_mpl_core_read_it` |
| REM-6 | An NFT enters a raffle once, and its receipt is where the program puts it | A receipt at `find_program_address` of the raffle and the NFT, written by the claim; one that exists refuses the NFT, in the same claim too (spec E-E3, E-E9) | `claim::an_nft_brings_its_own_receipt`, `claim::an_nft_enters_a_raffle_once` |
| REM-7 | A claim enters whole or not at all, within the cap, the bonus once | `EntryPosition::admits` before any NFT is read, `enter` and `count_claim` after (spec E-E1, E-E7, E-E16) | `claim::one_nft_that_fails_fails_the_whole_claim`, `claim::the_cap_holds_across_a_wallets_claims`, `claim::the_set_completes_across_claims_and_the_bonus_is_added_once`, `state::entry_position::tests::any_claims_keep_the_cap_the_bonus_and_the_draws_partition` |
| REM-8 | Any batch at all enters exactly as the documents read it | The fuzz tests below | `claim::fuzz::any_batch_enters_exactly_as_the_documents_read_it` |

**The fuzz tests.** proptest makes up their cases from a fixed seed, so that every run in CI tries the same ones and a failure shows again. Each failure is shrunk to its smallest case. `PROPTEST_CASES` and `PROPTEST_RNG_SEED` make a run longer, or another (section 16).

| Test | What it makes up | What has to hold | Cases a run |
| --- | --- | --- | --- |
| `state::membership_rule::tests::a_token_is_admitted_exactly_when_its_accounts_meet_the_rule` | A token account and a metadata account: their owners, the holder, the amount, freezes and delegates, every metadata field that a rule reads, the account's key, its size, and where it stops | The proof's answer is what the fields say, error for error in the documented order | 4,096 |
| `state::membership_rule::tests::spoiled_metadata_reads_as_borsh_reads_it` | Those accounts, with up to four bytes replaced and cut anywhere | The proof reads the bytes without a panic, and as Borsh's derive reads them, field for field | 4,096 |
| `state::membership_rule::tests::an_asset_is_admitted_exactly_when_its_account_meets_the_rule` | A Core asset: its owner, update authority, name and URI, up to six plugins of every type in every hands, oracles, the key and where it stops | As for a token | 4,096 |
| `state::membership_rule::tests::a_spoiled_asset_reads_as_borsh_and_mpl_core_read_it` | Those assets, spoiled | No panic, the base record as Borsh reads it, and an admitted asset free of control by mpl-core's own types | 4,096 |
| `state::membership_rule::tests::the_generators_reach_every_outcome_of_the_proofs` | 2,000 of each | Every outcome of each proof comes up, so no property holds for want of a case | 1 |
| `state::entry_position::tests::any_claims_keep_the_cap_the_bonus_and_the_draws_partition` | Up to sixteen claims of four wallets, any cap and bonus, any rule-index bytes | Whole or nothing, in any order, within the cap and the bonus once, and every entry index below the total held once (spec E-D6) | 2,048 |
| `claim::fuzz::any_batch_enters_exactly_as_the_documents_read_it` | A raffle of cap 1, 2, 3 or 10, and up to three claims of up to four NFTs from a pool of ten (passing, look-alike, someone else's), wrong rule indexes, and accounts left out, added, swapped or read-only | The program on LiteSVM takes a claim exactly when a model written from the documents does, and the raffle, the position and every receipt are the model's after each | 48 |

The batch test ran 8,000 cases with four seeds on 2026-12-11, about 16,000 claims, of which some 3,000 went through: the program and the model agreed on each.

## 10. Beyond the six areas

| Item | What has to hold | How the program holds it | Tests |
| --- | --- | --- | --- |
| OTH-1 | No account passes for another type (type cosplay) | Anchor's discriminators, and `read_entry_account` tells a position from a receipt by its discriminator before it reads either | `close::an_account_that_is_no_open_entry_account_of_the_raffle_is_refused`, `draw::a_position_that_is_not_the_raffles_is_refused` |
| OTH-2 | No sysvar is forged | `Clock` and `Rent` come from their syscalls. SlotHashes is the account at its address, and `ProgramData` the loader's at `PROGRAM_DATA`. | `draw::another_account_in_the_place_of_one_of_the_requests_own_is_refused`, `config::init_config_reads_only_this_programs_program_data` |
| OTH-3 | No first caller takes a role that isn't its own | `init_config` takes the upgrade authority only (registries §6). Everything else that is created first, the escrow, the vault, a position, a receipt, an address's lamports, is section 5's PDA-4. | `config::only_the_upgrade_authority_initializes`, `config::nobody_initializes_a_program_without_an_upgrade_authority` |
| OTH-4 | Program code doesn't panic | Clippy's `unwrap_used`, `expect_used` and `panic`, besides ARI-4's, denied in CI. A program error is a `RaffleError` or Anchor's. | `security::the_lints_and_the_jobs_that_the_checklist_rests_on_are_on` |
| OTH-5 | The program has no unsafe code | `unsafe_code = "deny"` for the workspace. Anchor's macros have their own, which the lint doesn't reach. | `security::the_lints_and_the_jobs_that_the_checklist_rests_on_are_on` |
| OTH-6 | Nobody else's instruction is among the program's | Anchor 1.2.2 adds its on-chain IDL instructions only to a `#[program(legacy_idl)]`, which this one isn't: nobody can be first to an IDL account's authority. An unknown discriminator fails. | `interface::the_idl_of_record_is_the_one_this_build_wrote`, `interface::the_program_refuses_an_event_instruction_it_did_not_send` |
| OTH-7 | Every event is the program's | `emit_cpi!` through the event authority. A reader takes events from inner instructions, which only the program can sign for (docs/events.md). | `interface::the_program_refuses_an_event_instruction_it_did_not_send`, `interface::the_client_reads_each_event_from_its_transaction` |
| OTH-8 | The draw draws from ORAO's randomness alone | The seed mixes in a slot's hash so that nobody knows it ahead, and a request account that exists is refused. The winning index is the first 8 bytes of the answer modulo the entries, and only the position that holds it passes. | `draw::a_requests_seed_is_the_raffles_own_for_the_slot_it_names`, `draw::a_request_account_that_exists_is_refused`, `draw::the_first_entry_and_the_last_can_win`, `state::raffle::tests::only_the_position_that_holds_the_winning_entry_wins` |
| OTH-9 | An answer that is out stands | A later request, and the break-glass cancel, read the latest request's account and refuse an answered one | `draw::a_request_that_orao_answered_is_not_asked_for_again`, `draw::the_answer_to_a_replaced_request_is_never_read`, `cancel::a_raffle_whose_answer_is_out_is_not_cancelled` |
| OTH-10 | A newer mpl-core crate can't add a plugin type that nobody classified | The claim's and the create's matches on `PluginType` name every variant, and Clippy's `wildcard_enum_match_arm` keeps it so | `security::the_lints_and_the_jobs_that_the_checklist_rests_on_are_on`, `state::membership_rule::tests::mpl_core_numbers_the_plugins_a_claim_reads` |
| OTH-11 | Every transaction fits a cluster, and the default compute budget | Each instruction's largest transaction is held to Solana's 1,232 bytes and 200,000 units, so no batch or string that the program takes can make one that a cluster refuses | `claim::a_claims_compute_is_its_receipts_and_stays_within_pig_133s_limit`, `create::the_largest_create_fits_a_transaction_and_the_default_compute_budget`, `prize::each_fits_a_transaction_and_the_default_compute_budget` |
| OTH-12 | No later request races the answer that completes a quorum | A later request reads the latest request's answers with `answered`, and fails with `VrfRequestPartlyAnswered` once any of ORAO's authorities has answered, short of a quorum (F-3) | `draw::a_request_that_an_authority_answered_is_not_asked_for_again`, `state::raffle::tests::a_partly_answered_request_is_not_asked_again`, `vrf::tests::a_request_is_partly_answered_from_its_first_answer_on` |

## 11. Tooling in CI

| Tool | What it checks | Where it runs | Configured in |
| --- | --- | --- | --- |
| Clippy, with the pedantic group and seven restriction lints | Program code: what the pedantic group finds, and arithmetic that could overflow, indexes that could panic, unwraps and panics, lossy casts, floats, and matches on an enum that don't name each variant. Five pedantic lints that don't fit an Anchor program are allowed, each with its reason, and the test code allows the group. | The `check` job: `cargo clippy --workspace --all-targets -- -D warnings` | `[workspace.lints]` in `Cargo.toml` |
| rustc's `unsafe_code` | No unsafe code in the program or its tests | Every build | `[workspace.lints.rust]` |
| `cargo audit` | RustSec's advisories against the three lockfiles: the program's, `clients/rust`'s and `scripts/fixtures`'. A vulnerability or unsound code fails the job. An unmaintained or a yanked crate is a warning. | The `audit` job, with the advisory database of the day | `.cargo/audit.toml` |
| The fuzz tests | Section 9 | The `check` job's `cargo test --workspace` | `fuzz_config` in `src/state/testing.rs` and `tests/integration/harness.rs` |
| CodeQL | GitHub's analysis of the Rust code | Every pull request, by the organisation's default setup | GitHub's settings, not the repository |
| `solana-verify` | That the binary of a commit is that commit's | The `verifiable` job | `ci.yml` |

**Where it runs.** CI's jobs run on the organization's own runners, each on a new instance that ends with it, and a fork's pull request and a release's tag on GitHub's (README, "Runners"). No workflow names a secret, and no job but the one that publishes a release has a token that can write. The `security` tests hold the workflows to this.

What `cargo audit` ignores, each read on 2026-12-11. None reaches what the program ships, and none has a fix that its dependencies' versions can take:

| Advisory | Crate | Why it is ignored |
| --- | --- | --- |
| RUSTSEC-2026-0620 | curve25519-dalek 3.2.0 and 4.1.3 | A wrong result in the AVX-512 backend, which these versions build only with a nightly compiler. Every build here is on stable, and the SBF build has no dalek. |
| RUSTSEC-2024-0344 | curve25519-dalek 3.2.0 | Timing, in the tests alone: LiteSVM's Ed25519 precompile, which holds no secret |
| RUSTSEC-2022-0093 | ed25519-dalek 1.0.1 | A signing oracle, in the tests alone: LiteSVM's precompiles verify, and sign nothing |
| RUSTSEC-2026-0387 | crypto-bigint 0.5.5 | Timing, in the tests alone: LiteSVM's secp256k1 precompile |
| RUSTSEC-2026-0097 | rand 0.7.3 | Unsound only with a custom logger that calls `thread_rng`, in the tests alone, under ed25519-dalek 1.0.1 |

Tried, or read about, and not adopted:

| Tool | Why not |
| --- | --- |
| Radar (Auditware) | Not run for this review: it runs only in Docker, as a Django and Postgres stack. It has a GitHub Action with SARIF output, a baseline file and a severity gate, so a report-only job could be added later. GPL-3.0. |
| X-Ray, open source (Sec3) | A Docker image or an x86-64 Linux binary, without an Action or SARIF. Its open-source build ships "several built-in common rules as examples". AGPL-3.0. |
| solana-lints (Trail of Bits) | Archived on 2026-10-21, and pinned to `nightly-2025-01-09` |
| solana_fender 0.5.4 | Ran against the program: 754 findings, and each kind looked at is a false positive. It flags arithmetic in test code, seeds whose prefix is a constant, an `AccountInfo` used after a CPI, and instructions whose signer Anchor's `Signer` and `has_one` check. It has no way to suppress one. |
| Trident (Ackee) | No support for Anchor 1.x found: its 0.12 runs with Anchor 0.32. The batch fuzz test runs the program's binary on the suite's own harness instead. |
| cargo-fuzz | Needs a nightly toolchain beside the pinned one. The proofs read accounts that Token Metadata and mpl-core wrote, whose field values the generators cover, and spoiled bytes besides, on stable, in every run of the gate. |

## 12. Risks accepted

| Risk | Why it is accepted | Where it is decided |
| --- | --- | --- |
| RISK-1: the upgrade authority can replace the program | It moves to the Squads multisig before mainnet, with a threshold of its members | The Squads rehearsal on devnet, and the mainnet deploy |
| RISK-2: `Config.authority` can pause creates, claims and requests, cancel a raffle before its draw is requested, and cancel a stuck draw after seven days | It is the Squads vault, and those are its duties. It can't move a prize, write a winner or hold a payout back (SIG-1, SIG-2). | Spec §10, E-A1, E-D5 |
| RISK-3: a draw is as fair as ORAO's authorities are honest | ORAO is ADR-1's fallback since Switchboard shut down. Each draw's proof is on the chain: its request account and the authorities' answers. | [VRF spike](spikes/pig-114-vrf-on-devnet.md) §2.5, docs/instructions.md section 3 |
| RISK-4: mpl-core and ORAO are upgradeable | A plugin or an authority that the crate doesn't know refuses the asset or the prize, the tests run what the program assumes of both against dumps, and a request pays no more than the vault holds | docs/instructions.md section 9 |
| RISK-5: a token's issuer, or a Core collection's update authority, can block a prize in escrow | The authority vets what it allowlists, the claim and the reclaim go through once the block lifts, and the entry accounts close at the backstop whatever the prize does | Spec E-S10, registries §7c |
| RISK-6: the draw's modulo leaves a bias | One part in `⌊2⁶⁴ / entries⌋` at the most: below 2⁻⁴⁹ for 25,000 entries | Spec E-D8 |
| RISK-7: a creator can enter its own raffle with another wallet | The program can't tell whose a wallet is | Spec D10, E-E12 |
| RISK-8: two membership rules could admit the same NFT | The config refuses two identical rules. That the three name three collections, and only them, the authority vouches. | Holder-proof §5 |
| RISK-9: a print made before Token Metadata gave prints a token standard would pass a rule | None met the rules on 2026-11-01. Each Piggy's master edition is read off the chain before mainnet's rules are set. | docs/instructions.md section 9, and mainnet's setup |
| RISK-10: an answer that ORAO gives after a raffle's close leaves its rent at the vault's address | Decided with the close | docs/instructions.md section 8 |
| RISK-11: the advisories that `cargo audit` ignores | Section 11 | `.cargo/audit.toml` |

## 13. The external audit

**Why it is the lighter case.** Nothing pools users' funds: an entrant fronts refundable rent, and a creator its own prize and draw fee. No price, oracle or loan is involved. What a bug could cost is a raffle's prize, or a draw's fairness. The program is about 3,500 lines of Anchor, every edge-case row of the spec has its tests, and the documents are held to the code.

**Why it is still worth it.** The prizes are worth what the allowlist lets in, and partners' prizes aren't the DAO's to risk. The claim proofs read two other programs' accounts in place, one of them upgradeable. The repository is public and the program upgradeable, under the community's name. An internal review, however thorough, is the builders' own reading.

**What an audit would take.** The scope is `programs/raffles` at a frozen commit, this document and [instructions](instructions.md) as its brief. The findings are fixed, or accepted in writing, and the verifiable build of the audited commit is the one that mainnet runs.

**Decision (2026-12-11): an external audit gates the mainnet deploy.** The audit is required, and the mainnet deploy waits for it. The audited commit is frozen once the fix of F-3 has landed, its findings are fixed or accepted in writing, and the verifiable build of that commit is the one that mainnet runs.

## 14. Findings of this review

| Finding | Severity | What it was | Status |
| --- | --- | --- | --- |
| F-1 | Low | The claim and the create judged an mpl-core plugin type that they didn't name as no obstacle, through a wildcard. A newer crate's new type would have passed unclassified, a delegate that moves the asset among them. | Fixed: both name every type, and the lint holds them to it (OTH-10) |
| F-2 | None in the program | serde_json 1.0.154 (RUSTSEC-2026-0649, -0650 and -0659) in all three lockfiles, url 2.5.8 (RUSTSEC-2026-0592) in `scripts/fixtures`', and yanked releases of serde, serde_core, serde_derive, pin-project-lite and ecdsa. The program parses no JSON or URL. | Fixed: the lockfiles take the patched releases |
| F-3 | Low | A later request was let through while ORAO's latest request had answers short of the quorum. Once ORAO had been slow for 750 slots, whoever saw the last authority's answer before it landed, a leader of a slot for one, knew the winner it drew, and could ask again ahead of it: one more draw, each time ORAO was that slow. | Fixed: a later request fails with `VrfRequestPartlyAnswered` once any authority has answered (OTH-12). That costs little, since a new request would need the same authorities. A raffle whose quorum never completes waits for the break-glass cancel, which answers short of a quorum don't stop. |

The review found nothing else that the code doesn't already hold, or that sections 12 and 13 don't accept.

## 15. What the later issues have to keep true

- **A new instruction** gets a row in section 3, and each of its untyped accounts one in section 4: the `security` tests fail until it has them. An item for what it adds to sections 5 to 10, with its tests.
- **A new call to another program** is pinned like CPI-1, and its PDA signs only for what it holds.
- **A new dependency** passes `cargo audit`. An advisory that reaches nothing the program ships is ignored in `.cargo/audit.toml` with its reason, and gets its row in section 11.
- **A newer mpl-core crate** fails the build where a plugin type is new: put it on one side or the other, in both the claim and the create, with a test.
- **The audit** gates the mainnet deploy, with this document and [instructions](instructions.md) as its brief, at a commit frozen after the fix of F-3. The first devnet deploy's gate takes this document as the checklist signed.
- **A SECURITY.md** can point here for what the program defends and trusts.

## 16. Tests

```sh
cargo test -p raffles --test integration security   # after anchor build
```

- **The `security` module** holds this document to the code:
  - Every test named here exists, as a `#[test]` function of its module, or of its file under `src`.
  - Section 3's first table names each instruction of the IDL of record once, in the order of [instructions](instructions.md), section 2.
  - Section 4's second table names each `UncheckedAccount` of an accounts struct under `src/instructions` once, and nothing else.
  - Each section's items are numbered from 1, in order, and no ID is used twice.
  - Section 11 lists each advisory that `.cargo/audit.toml` ignores, and no other.
  - The lints and the CI jobs that ARI-4, OTH-4, OTH-5 and OTH-10 rest on are on: the workspace's lints, the release build's overflow checks, Clippy with `-D warnings`, and the `audit` job on all three lockfiles.
  - Each job of `ci.yml` runs on GitHub's runner, or on the organization's behind the check that sends a fork's pull request and a release's tag to GitHub's, with a timeout. No workflow names a secret, and the job that publishes a release is on GitHub's runner.
- **The fuzz tests** run with the rest. A longer run, or other cases:

```sh
PROPTEST_CASES=2000 PROPTEST_RNG_SEED=7 cargo test -p raffles --test integration claim::fuzz
PROPTEST_CASES=100000 cargo test -p raffles --lib membership_rule
```

- **`cargo audit`** from the repository's root. Like CI's job, it stops at the first lockfile that fails, and fails with it:

```sh
cargo audit --file Cargo.lock &&
  cargo audit --file clients/rust/Cargo.lock &&
  cargo audit --file scripts/fixtures/Cargo.lock
```
