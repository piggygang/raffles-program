# Edge cases

|  |  |
| --- | --- |
| Date | 2026-12-08 |
| Code | `programs/raffles/tests/integration`, and one unit test in `programs/raffles/src/state/raffle.rs` |
| Status | Every row of spec §11 that the program has a part in has the tests that show it: 59 of the 60 rows. E-I5 is ops' alone. So have the original plan's adversarial cases, and a raffle's whole life (section 8). |
| Built on | Spec 1.6 §2, §7, §9, §10 and §11, the [instructions](instructions.md) and the [events](events.md) |

## Summary

- **Spec §11 is the program's test plan.** Sections 2 to 7 take its 60 rows in the spec's order, each with what the program does and the tests that show it. Every row has a test but E-I5, a missed GM raffle, which is ops' alone.
- **A test names the rows it shows.** Its doc comment cites them: "Spec E-C1: …". The `edge_cases` tests hold this document to the code. Every row of the spec is here once, and every test named here exists and cites its row (section 11).
- **Where the app, the service or ops act, the program's part is tested,** where it has one: the error that a lost race gets (E-I1), the backstop to the service's filter (E-I2), and the cluster's clock (E-I4).
- **Nothing is mocked.** The tests run the program that `anchor build` writes, on LiteSVM, next to Token Metadata, mpl-core and Squads v4 from mainnet and ORAO VRF from devnet, whose own fulfillment answers with keys of the tests'. The look-alikes are the devnet fixture set's, and the ones that the Metaplex programs make.
- **The adversarial cases of the suite's original plan each fall under a row,** and a raffle's whole life, from its create to its close, has a test of its own (section 8).
- **Where the program meets a row in its own way,** [instructions](instructions.md) section 8 records it, and section 9 here lists where this suite differs from its original plan.

## 1. Reading the tables

- **Row** is the spec's ID, and **Scenario** the spec's case in brief. The spec has each row's full wording: `docs/piggygang-raffles-v1-spec.md` in piggygang/raffles.
- **What the program does** is the outcome, with the error that a client sees. An error in backticks is a `RaffleError` unless Anchor's or another program's is named.
- **Tests** are named as `cargo test` names them: `<module>::<test>` for a module of `programs/raffles/tests/integration`, and `state::raffle::tests::<test>` for a unit test of `programs/raffles/src/state/raffle.rs`. Where two instructions, or two kinds of prize, meet a row each in its own way, each has its test. Where they share the check, as a claim of a token and of a Core asset share `Raffle::claim_prize`, the row names the tests that run it.
- **Running one:** `cargo test -p raffles --test integration claim::the_cap_holds_across_a_wallets_claims`, after `anchor build --ignore-keys`. `cargo test` runs them all.

## 2. Creation

| Row | Scenario | What the program does | Tests |
| --- | --- | --- | --- |
| E-C1 | The creator is neither the authority nor in the Creator Registry | Both creates fail with `CreatorNotApproved` for a wallet without an entry, and nothing is created | `create::a_wallet_outside_the_registry_creates_nothing`, `create_core::a_wallet_outside_the_registry_raffles_no_asset` |
| E-C2 | The Prize Allowlist doesn't admit the prize | `PrizeNotAllowlisted` for a prize that the entry passed doesn't admit, an asset of another Core collection among them, and Anchor's `AccountNotInitialized`, naming `prize_entry`, where no entry exists. An NFT that names a collection which hasn't verified it gets `PrizeCollectionUnverified`. | `create::a_prize_that_no_entry_admits_is_refused`, `create::a_collection_entry_refuses_what_its_collection_has_not_verified`, `create_core::a_core_collection_entry_refuses_an_asset_that_is_not_of_its_collection` |
| E-C3 | The end is outside the config's duration bounds | `InvalidDuration`, unless the end is between the shortest and the longest duration from the create's cluster time, both included. The raffle keeps the bounds it was checked against. | `create::a_raffle_ends_within_the_configs_duration_bounds` |
| E-C4 | The escrow deposit fails, or the prize amount is zero | A create is one transaction. When the Token program refuses the transfer, nothing of it stays, the Raffle and the escrow that Anchor created first included. A zero amount fails with `InvalidPrizeAmount`. | `create::a_creator_escrows_only_what_it_holds`, `create::a_prize_of_zero_is_refused` |
| E-C5 | The program is paused | Both creates fail with `Paused`, the authority's included, until the pause lifts | `create::create_raffle_is_blocked_while_the_program_is_paused`, `create_core::create_core_raffle_is_blocked_while_the_program_is_paused` |
| E-C6 | The creator is removed from the registry mid-raffle | Its raffle stays as it is, byte for byte: it keeps no reference to the entry. The creator's next create fails with `CreatorNotApproved`, and a reclaim still pays `Raffle.creator`. | `create::a_removed_creator_keeps_its_raffle_and_creates_no_other`, `prize::the_caller_pays_for_a_creators_token_account_that_is_gone` |
| E-C7 | The prize is delisted mid-raffle | The raffle and its escrow stay as they are. The next create with that prize fails with Anchor's `AccountNotInitialized`: its entry is gone. | `create::a_delisted_prize_stays_in_its_raffle_and_enters_no_other`, `create_core::a_delisted_collection_keeps_its_raffle_and_enters_no_other` |
| E-C8 | The rules URI is missing or empty, or the rules hash is all zero | `InvalidRulesUri` for a URI that is empty or longer than 96 bytes, and `InvalidRulesHash` for a hash of zero bytes | `create::a_raffle_without_published_rules_is_refused` |
| E-C9 | The draw fee isn't funded | The program moves the whole fee into the raffle's vault, last. A creator that can't pay it fails with the system program's error 1, and nothing is created. No argument sets the fee, so no create funds less. | `create::a_creator_without_the_rent_and_the_draw_fee_creates_nothing`, `create_core::a_creator_without_the_rent_and_the_draw_fee_escrows_nothing` |
| E-C10 | A Core prize whose asset or collection has a permanent transfer, burn or freeze delegate, or an external plugin | `create_core_raffle` fails with `PrizePermanentDelegate` or `PrizeExternalPlugin`, and with `PrizeUnknownPlugin` for a plugin that this build of the program doesn't know | `create_core::a_permanent_delegate_on_the_asset_refuses_the_prize`, `create_core::a_permanent_delegate_on_the_collection_refuses_its_assets`, `create_core::an_external_plugin_refuses_the_prize`, `create_core::a_plugin_the_program_does_not_know_refuses_the_prize` |

## 3. Entry and claiming

| Row | Scenario | What the program does | Tests |
| --- | --- | --- | --- |
| E-E1 | A wallet at its cap claims more | A claim past the wallet's allowance fails whole with `EntryCapExceeded`, and leaves nothing behind. The same NFTs enter in a claim that fits. The one claim taken past the allowance is the one that completes the Full Gang set (E-E16). | `claim::the_cap_holds_across_a_wallets_claims`, `claim::past_the_cap_a_claim_has_to_complete_the_set_and_no_more` |
| E-E2 | A wallet holds NFTs that an earlier holder entered | Those fail with `NftAlreadyEntered`, and take nothing off the wallet's own allowance: the cap counts what the wallet entered | `claim::nfts_that_an_earlier_holder_entered_take_nothing_off_the_allowance` |
| E-E3 | One NFT in two claims that race | The first claim creates the NFT's receipt, and the second fails with `NftAlreadyEntered`, in two transactions or within one claim | `claim::an_nft_enters_a_raffle_once` |
| E-E4 | The NFT is listed, escrowed, delegated or frozen | `NftNotHeld` for an NFT that isn't the signer's or isn't exactly one token, one in a marketplace's escrow among them. `NftDelegatedOrFrozen` for one that a delegate can move or that is frozen. A Core asset is judged by its owner and its own plugins. | `claim::a_wallet_claims_with_the_nfts_it_holds_and_no_other`, `claim::a_wallet_claims_with_the_assets_it_owns_and_no_other`, `claim::a_delegated_nft_does_not_count_until_its_owner_revokes`, `claim::a_frozen_nft_does_not_count`, `claim::a_delegated_asset_does_not_count_until_its_owner_takes_the_delegate_away`, `claim::a_frozen_asset_does_not_count` |
| E-E5 | A look-alike: a pig's name or symbol, an unverified creator, the wrong update authority, or a Core asset outside the collection | `MembershipRuleNotMet`: the whole rule holds or nothing does. For a Token Metadata NFT that is the rule's verified creator, update authority and symbol, on an NFT that is no print. For a Core asset it is the rule's collection. Every look-alike of the devnet fixture set fails, and every stand-in passes. | `claim::a_look_alike_fails_its_rule`, `claim::a_print_of_a_piggy_is_no_piggy`, `claim::a_core_look_alike_fails_its_rule`, `claim::the_fixture_sets_stand_ins_pass_and_its_look_alikes_fail` |
| E-E6 | The claim lands at or after `end_ts` | `RaffleNotLive`: a raffle takes claims while the cluster's time is before `end_ts`. From `end_ts` on its draw can be requested. | `claim::a_claim_lands_before_the_raffles_end`, `draw::a_draw_opens_at_the_raffles_end_to_the_second` |
| E-E7 | The Full Gang set comes together across claims or days | Each claim sets its collections' bits in the wallet's position. The claim that completes the set adds the raffle's bonus and sets the flag, once, however many claims it took. | `claim::the_set_completes_across_claims_and_the_bonus_is_added_once` |
| E-E8 | A wallet sells its pigs after entering | Its entries stand, in its name. It wins with them though it holds no pig at the draw, and claims the prize. Its buyer can't. | `lifecycle::a_wallet_that_sold_its_pigs_wins_with_the_entries_it_claimed` |
| E-E9 | A buyer brings a pig that its seller entered | `NftAlreadyEntered` in that raffle. The buyer enters it in another. | `claim::an_nft_enters_a_raffle_once` |
| E-E10 | A pig is entered, burned and minted again as a Core asset | The re-skin is another NFT, with a receipt of its own: it enters again, within the wallet's cap. Nothing on the chain ties the two together, and the spec accepts that. | `claim::a_migrated_pig_enters_again_within_the_cap` |
| E-E11 | The same pigs enter several raffles | Receipts and positions are each raffle's own: the same NFTs enter every live raffle, each against its own cap | `claim::the_same_nfts_enter_every_raffle_on_their_own` |
| E-E12 | The creator enters its own raffle | `CreatorCannotEnter` for the signer that is `Raffle.creator`, and for no other key. The creator enters other raffles, and the members of a multisig enter their vault's. | `claim::a_raffles_creator_cannot_enter_it`, `vault::the_vaults_members_enter_its_raffle_and_the_vault_does_not` |
| E-E13 | A claim while the program is paused | `Paused`. What was entered stands, and the end doesn't move. | `claim::claim_entries_is_blocked_while_the_program_is_paused` |
| E-E14 | A whale with far more pigs than the cap | Ten entries, in two claims: the eight Token Metadata NFTs that a transaction fits, then two more. Nothing more after them, though the set still completes past the cap. Which ten is the service's choice (D18). | `claim::a_whale_enters_ten_of_its_pigs_in_two_claims_and_no_more` |
| E-E15 | A wallet holds the three collections and entered two | No bonus: the set is what the wallet entered in the raffle, not what it holds | `claim::the_set_is_what_a_wallet_entered_and_not_what_it_holds` |
| E-E16 | A wallet at its cap completes the Full Gang set | The claim is taken: a receipt for each NFT it needs, no entry for them, and the bonus. Any other claim past the cap fails. | `claim::a_wallet_at_the_cap_completes_the_set_for_the_bonus_alone` |

## 4. End and draw

| Row | Scenario | What the program does | Tests |
| --- | --- | --- | --- |
| E-D1 | The raffle ends with zero entries | `request_draw` fails with `RaffleHasNoEntries`. From the end on, anyone's `reclaim_prize` returns the prize to the creator, and the raffle is Settled without a winner and closes. | `draw::a_raffle_without_an_entry_has_no_draw`, `prize::a_raffle_without_an_entry_returns_its_prize_to_its_creator`, `prize::every_way_out_of_escrow_moves_the_prize_once`, `close_raffle::every_way_a_raffle_ends_lets_it_close_once_its_prize_and_entry_accounts_are_out` |
| E-D2 | The crank never fires | The draw's request, recording the winner and both closes are anyone's. None of them takes a signature, and whoever sends one pays its fee and nothing more. | `draw::anyone_requests_a_draw_and_pays_only_the_transactions_fee`, `draw::an_answer_records_the_winner_and_moves_the_raffle_to_drawn`, `lifecycle::a_raffle_lives_from_its_create_to_its_close` |
| E-D3 | `request_draw` early, or twice | `RaffleNotEnded` before `end_ts`, to the second. A second request finds the raffle Drawing, and fails with `VrfRequestTooRecent` until the retry timeout. | `draw::a_draw_opens_at_the_raffles_end_to_the_second`, `draw::a_draw_is_requested_once_until_the_retry_timeout` |
| E-D4 | ORAO doesn't answer | Once 750 slots (`VRF_RETRY_TIMEOUT_SLOTS`) have passed since the latest request, anyone asks again: a new seed and a new request account, which the vault pays for. Each attempt has its event and its account. A request whose answer is out isn't replaced (`VrfRequestFulfilled`), nor one that any of ORAO's authorities has answered, short of a quorum (`VrfRequestPartlyAnswered`, security finding F-3). | `draw::an_unanswered_request_is_asked_for_again_after_the_retry_timeout`, `draw::a_request_that_orao_answered_is_not_asked_for_again`, `draw::a_request_that_an_authority_answered_is_not_asked_for_again` |
| E-D5 | ORAO is down for days | Seven days (`BREAK_GLASS_DELAY_SECS`) after the first request, the authority cancels the raffle as `DrawStuck`, unless ORAO has answered. The prize then returns to the creator, and the entry accounts and the raffle close. | `cancel::a_drawing_raffle_is_cancelled_only_once_its_draw_has_been_stuck_for_seven_days`, `cancel::asking_again_does_not_move_the_break_glass_delay`, `cancel::a_raffle_whose_answer_is_out_is_not_cancelled`, `prize::every_way_out_of_escrow_moves_the_prize_once`, `close::every_way_a_raffle_with_entries_ends_lets_its_entry_accounts_close_at_once`, `close_raffle::every_way_a_raffle_ends_lets_it_close_once_its_prize_and_entry_accounts_are_out` |
| E-D6 | The wrong `EntryPosition` is passed to `fulfill_draw` | Another raffle's position fails with Anchor's `ConstraintSeeds`, naming `entry_position`. This raffle's position fails with `NotWinningPosition` unless one of its ranges holds the winning entry, so one position passes. | `draw::a_position_that_is_not_the_raffles_is_refused`, `draw::the_first_entry_and_the_last_can_win`, `state::raffle::tests::only_the_position_that_holds_the_winning_entry_wins` |
| E-D7 | The authority cancels once the draw is requested | A raffle that is Drawing fails with `DrawNotStuck` until the break-glass delay has passed, and a raffle past its draw with `InvalidTransition` | `cancel::a_drawing_raffle_is_cancelled_only_once_its_draw_has_been_stuck_for_seven_days`, `cancel::a_raffle_past_its_draw_is_not_cancelled` |
| E-D8 | The modulo is biased | The winning entry is the first 8 bytes of ORAO's randomness as a little-endian `u64`, modulo the entries. No entry is likelier than another by more than one part in ⌊2⁶⁴ / entries⌋, below 2⁻⁴⁹ for 25,000 entries. | `state::raffle::tests::the_modulo_bias_is_one_value_in_each_count` |
| E-D9 | `total_entries` overflows | Checked: a claim that would pass the last index or the last entry account fails with `RaffleFull`, and leaves the raffle as it was | `claim::a_raffle_whose_counts_are_full_takes_no_further_claim` |
| E-D10 | The program is paused when a draw is due | A request fails with `Paused`, the first and a later one. The end, the first request's time and the retry timeout don't move, and once the pause lifts the draw is requested at once. A winner whose answer is out is recorded under the pause, and the claim window counts from then. | `draw::a_pause_blocks_a_request_and_moves_no_time`, `draw::a_pause_blocks_a_later_request_and_moves_no_clock`, `draw::a_pause_does_not_hold_the_winner_back` |

## 5. Settlement

| Row | Scenario | What the program does | Tests |
| --- | --- | --- | --- |
| E-S1 | The winner never claims | The claim window is 30 days (`CLAIM_WINDOW_SECS`) from `drawn_at`, to the second. After it the claim fails with `ClaimWindowClosed`, and anyone's reclaim returns the prize to the creator, not a second earlier (`ClaimWindowOpen`). The raffle is Settled either way. | `prize::the_winner_claims_within_30_days_of_the_draw`, `prize::an_unclaimed_prize_returns_once_the_claim_window_has_closed`, `prize::every_way_out_of_escrow_moves_the_prize_once` |
| E-S2 | The winning wallet can't sign | As E-S1. Nobody claims for the winner, the authority included, and the prize returns to the creator after expiry. | `prize::an_unclaimed_prize_returns_once_the_claim_window_has_closed`, `prize::only_the_winner_claims_the_prize` |
| E-S3 | The winner claims twice | The claim moves the prize and settles the raffle in one instruction. A second claim fails with `InvalidTransition`, also in the same transaction, and a reclaim with `PrizeOut`. | `prize::a_prize_is_claimed_once` |
| E-S4 | A non-winner calls `claim_prize` | `NotWinner`, for another entrant, a stranger, the creator and the authority | `prize::only_the_winner_claims_the_prize` |
| E-S5 | The winner wants the prize sent elsewhere | A token goes to the winner's associated token account, which the claim creates, and nowhere else: another account in its place fails, another wallet's with Anchor's `ConstraintTokenOwner`. A Core asset gets the winner as its owner. | `prize::the_winner_claims_the_prize_and_the_raffle_is_settled`, `prize::another_account_in_the_place_of_one_of_the_claims_own_is_refused`, `prize::the_winner_claims_a_mainnet_pig` |
| E-S6 | A stranger closes entry accounts early, or redirects their rent | A close before the raffle allows it fails with `CloseTooEarly`. One that names another account in a wallet's place fails with Anchor's `ConstraintAddress`, naming `wallet`. Every lamport goes to the wallet that the account names. | `close::an_early_close_is_refused`, `close::the_rent_goes_to_the_wallet_that_paid_it_and_to_no_other`, `close::anyone_closes_a_settled_raffles_entry_accounts_and_each_wallet_has_its_rent_back` |
| E-S7 | An entrant never closes its accounts | Anyone closes them, in batches, and each account's rent goes to its wallet | `close::anyone_closes_a_settled_raffles_entry_accounts_and_each_wallet_has_its_rent_back`, `close::entry_accounts_close_in_as_many_closes_as_it_takes` |
| E-S8 | The winner never claims, and no reclaim succeeds | The raffle stays Drawn, and its entry accounts close from its backstop on: 30 days (`CLOSE_GRACE_SECS`) after claim expiry, to the second. A reclaim that succeeds later settles it. | `close::a_raffle_whose_prize_cannot_move_closes_its_entry_accounts_at_the_backstop` |
| E-S9 | The raffle's own rent and the unused draw fee | `close_raffle` and `close_core_raffle` close a raffle that is Settled or Cancelled, once its prize is out and every entry account is closed, and send every lamport to `Raffle.creator`. Before then they fail with `RaffleNotOver`, `PrizeInEscrow` or `EntryAccountsOpen`. | `close_raffle::anyone_closes_a_settled_raffle_and_its_creator_has_every_lamport_back`, `close_raffle::at_todays_rent_a_creator_has_back_all_but_what_its_draw_cost`, `close_raffle::anyone_closes_a_settled_core_raffle_and_its_creator_has_every_lamport_back`, `close_raffle::a_raffle_that_is_not_over_does_not_close`, `close_raffle::every_way_a_raffle_ends_lets_it_close_once_its_prize_and_entry_accounts_are_out` |
| E-S10 | The prize can't move | An escrow that its issuer froze, or an oracle that refuses, fails the claim and the reclaim in the Token program or in mpl-core. The window runs on, and the same instruction goes through once the block lifts. Meanwhile the raffle doesn't close. | `prize::a_frozen_account_holds_the_prize_back_until_it_is_thawed`, `prize::an_oracle_holds_a_core_prize_back_while_it_refuses`, `prize::an_oracle_holds_a_core_reclaim_back_while_the_window_runs_on`, `close::a_raffle_whose_prize_cannot_move_closes_its_entry_accounts_at_the_backstop`, `close_raffle::a_raffle_whose_prize_cannot_move_never_closes` |
| E-S11 | A stranger calls `reclaim_prize` | Allowed once the raffle allows a reclaim. The prize goes to `Raffle.creator` and nowhere else, and the caller pays to recreate the creator's token account where it was closed. | `prize::a_raffle_without_an_entry_returns_its_prize_to_its_creator`, `prize::a_mainnet_pig_returns_to_its_creator`, `prize::every_way_out_of_escrow_moves_the_prize_once`, `prize::the_prize_goes_to_its_creator_and_to_nobody_else`, `prize::the_caller_pays_for_a_creators_token_account_that_is_gone` |

## 6. Cancel, admin and config

| Row | Scenario | What the program does | Tests |
| --- | --- | --- | --- |
| E-A1 | The authority cancels a raffle with entries | Allowed until the draw is requested, for one of four reasons. The raffle is Cancelled with its reason, and its entries are void. Anyone's reclaim returns the prize to the creator, and the entry accounts close at once. | `cancel::the_authority_cancels_a_raffle_with_entries_before_its_draw`, `cancel::a_raffle_is_cancelled_any_time_before_its_draw_for_any_of_four_reasons`, `prize::a_cancelled_raffles_prize_returns_and_the_raffle_stays_cancelled`, `prize::every_way_out_of_escrow_moves_the_prize_once`, `close::every_way_a_raffle_with_entries_ends_lets_its_entry_accounts_close_at_once` |
| E-A2 | The config changes mid-raffle | A raffle keeps the rules, the cap, the bonus and the bounds of its create. The next raffle gets the new ones. | `create::a_config_change_reaches_no_raffle_that_exists`, `claim::the_cap_is_the_raffles_own`, `claim::the_bonus_is_the_raffles_own` |
| E-A3 | The program is paused mid-raffle | Progression freezes: no claim and no request. The end comes all the same. Recording the winner stays open, and so does funds-out: the claim, the reclaim and both closes. | `lifecycle::a_pause_mid_raffle_freezes_its_progression_and_holds_nothing_back` |
| E-A4 | A raffle's own cap | The create states the cap, from 1 to the config's, or fails with `InvalidRaffleCap`. A claim reads only the raffle's. | `create::a_raffle_applies_the_cap_its_creator_sets_under_the_configs`, `claim::the_cap_is_the_raffles_own` |
| E-A5 | The authority is rotated | The authority's `set_authority` proposes a successor, and the successor's `accept_authority` completes the move. Until then the successor has no say. A Squads vault hands the authority to another vault the same way. | `authority::set_authority_proposes_and_leaves_the_authority_in_charge`, `authority::accept_authority_completes_the_transfer`, `vault::a_vault_hands_the_authority_to_another_vault` |
| E-A6 | A membership rule has to change | A change of the config's rules reaches the raffles created after it. A live raffle keeps its own copy, and no instruction changes it. | `claim::a_claim_is_checked_against_the_raffles_own_rules` |

## 7. Infrastructure and app

These rows are the app's, the service's or ops'. The program's part is what a row names a test for.

| Row | Scenario | What the program does | Tests |
| --- | --- | --- | --- |
| E-I1 | The index lags behind the chain | A claim that lost a race fails with `NftAlreadyEntered`, an error of its own: the app's cue to recheck the batch on-chain | `claim::an_nft_enters_a_raffle_once` |
| E-I2 | DAS returns spam or look-alikes | The service filters them. The program's membership rule is the backstop (E-E5). | `claim::the_fixture_sets_stand_ins_pass_and_its_look_alikes_fail` |
| E-I3 | The second of two claims fails | A failed claim leaves nothing behind, and the claims before it stand: the app claims the rest | `claim::the_cap_holds_across_a_wallets_claims` |
| E-I4 | The clock drifts from the countdown | The program goes by the cluster's clock (E-E6) | `claim::a_claim_lands_before_the_raffles_end` |
| E-I5 | The GM scheduler misses a day | Nothing: the scheduler is ops'. A raffle exists once a create lands. | None |
| E-I6 | The rules URI isn't `ar://`, or its bytes don't match the hash | The program takes any URI of 1 to 96 bytes, with a hash that isn't zero. What the URI says is the app's to check. | `create::a_raffle_without_published_rules_is_refused` |
| E-I7 | The rules document misstates the raffle | The authority can cancel it for `RulesDefect` until its draw is requested | `cancel::a_raffle_is_cancelled_any_time_before_its_draw_for_any_of_four_reasons` |

## 8. The original plan's cases

The happy path, and the adversarial cases that the original plan lists. Each case names the rows it falls under, or for the happy path the sections of the spec, and its tests cite one of them.

| Case | Rows | Tests |
| --- | --- | --- |
| A raffle's whole life: create, claims, draw, the winner's claim and both closes, and every lamport accounted for | §7, §9 | `lifecycle::a_raffle_lives_from_its_create_to_its_close` |
| A Core asset's way from escrow to its winner, and the close of its raffle | E-S5, E-S9 | `prize::the_winner_claims_a_mainnet_pig`, `close_raffle::anyone_closes_a_settled_core_raffle_and_its_creator_has_every_lamport_back` |
| Fake or unverified collection metadata | E-E5 | `claim::a_look_alike_fails_its_rule`, `claim::a_core_look_alike_fails_its_rule`, `claim::the_fixture_sets_stand_ins_pass_and_its_look_alikes_fail` |
| A receipt reused, by the same wallet and after the NFT moves | E-E3, E-E9 | `claim::an_nft_enters_a_raffle_once` |
| The cap bypassed across transactions | E-E1 | `claim::the_cap_holds_across_a_wallets_claims` |
| The Full Gang bonus awarded twice | E-E7 | `claim::the_set_completes_across_claims_and_the_bonus_is_added_once` |
| A draw before the end | E-D3 | `draw::a_draw_opens_at_the_raffles_end_to_the_second` |
| The prize claimed twice | E-S3 | `prize::a_prize_is_claimed_once` |
| The wrong `EntryPosition` passed to `fulfill_draw` | E-D6 | `draw::a_position_that_is_not_the_raffles_is_refused`, `draw::the_first_entry_and_the_last_can_win` |
| Account-close griefing and rent theft | E-S6 | `close::an_early_close_is_refused`, `close::the_rent_goes_to_the_wallet_that_paid_it_and_to_no_other` |

## 9. Where this differs from the original plan

| Topic | The plan says | The suite has | Why |
| --- | --- | --- | --- |
| The rows | E-C1 to C9, E-E1 to E16, E-D1 to D10, E-S1 to S9, E-A1 to A6 | Every row of spec 1.6 §11: also E-C10, E-S10 and E-S11, and section F (E-I1 to E-I7) | The spec gained them after the plan was written. Section F's rows are the app's, and where the program has a part, it is tested. |
| One test per row | One test per row | One or more, each citing its row | Where two instructions or two kinds of prize meet a row each in its own way, each has its test. Most were written with their instruction. |
| Randomness on localnet | A mocked randomness account | No mock: ORAO's own program, with the tests' keys as its fulfillment authorities | `Orao::steer` picks the winning entry with ORAO's own fulfillment, so a test needs no account of its own making |
| The full loop on devnet | Real Switchboard | ORAO on devnet, with the first devnet deploy | Switchboard On-Demand shut down, so ADR-1's fallback applies ([VRF spike](spikes/pig-114-vrf-on-devnet.md)). `lifecycle::a_raffle_lives_from_its_create_to_its_close` is the same loop on LiteSVM. |
| The coverage report | A test coverage report | This document: each row, and the tests that show it | Since the plan's update of 2026-11-01, the spec's rows are the test plan. Which lines of the program the tests run isn't measured. |
| The checklist, the tooling and the audit | Part of the plan | The [security checklist](security.md), and an external audit of its own | Split off on 2026-11-01 |
| The devnet deploy | Part of the plan | Planned on its own | Split off on 2026-11-01 |

## 10. What the later issues have to keep true

- **A change to the program keeps its rows' tests.** A test that a row names can change, but not stop showing the row. One that is renamed or moved changes its line here, or the `edge_cases` tests fail.
- **A spec revision that adds a row** adds it to `ROWS` in `programs/raffles/tests/integration/edge_cases.rs`, and to this document with its tests. A row that the program has no part in goes in `NOT_THE_PROGRAMS` instead, with `None` for its tests.
- **The first devnet deploy's gate.** CI's `cargo test --workspace` runs this suite. The gate's devnet acceptance, a fixture raffle from create to close, is the loop of `lifecycle::a_raffle_lives_from_its_create_to_its_close`, on the cluster: `scripts/fixtures`'s `raffle` command runs it, with the fixture set's wallets ([scripts/fixtures/README.md](../scripts/fixtures/README.md)). A change to that loop changes the command too.
- **The security checklist** ([security](security.md)) cites these tests for its signer, owner, close and arithmetic checks, and its own `security` tests hold it to the code.
- **The end-to-end scenarios** script the rows that the app and the services act on against the devnet stack. This document has what the program alone shows.

## 11. Tests

```sh
cargo test -p raffles --test integration edge_cases   # after anchor build
```

- **The `edge_cases` module** holds this document to the code:
  - Sections 2 to 7 have the spec's rows, each once and in the spec's order, as `ROWS` lists them for spec 1.6.
  - Each row names at least one test. The rows of `NOT_THE_PROGRAMS` name none, and say `None`.
  - Each test named exists, as a `#[test]` function of its module, and its doc comment cites the row. A test of section 8 cites one of the rows or sections that its case names.
  - Every row that a test, the program or a document of this repository cites is a row of the spec.
  - The figures of the summary are the count of `ROWS`.
- **The `lifecycle` module** runs a raffle through its whole life, and through the rows that span its instructions: an entrant that sells what it entered (E-E8), and a pause in the middle of it all (E-A3).
