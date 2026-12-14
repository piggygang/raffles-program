//! Where a draw's randomness comes from. The provider is ORAO VRF (PIG-114),
//! and this is the one module that names it: an instruction asks here for a
//! request, and another provider would replace what is here.
//!
//! A request has a 32-byte seed, which the raffle makes (`Raffle::draw_seed`).
//! ORAO keeps a request in an account of its own at the seed's address, and
//! its authorities answer it there. The randomness is theirs: the seed only
//! says which request it is for.
//!
//! The seed mixes in the hash of a recent slot, which `recent_slot_hash` reads
//! from the SlotHashes sysvar. That hash is no randomness, and nothing draws a
//! winner from it. It is what keeps a seed from being known ahead: with a seed
//! that anyone could compute long before, anyone could ask ORAO for it first.
//!
//! Once enough of ORAO's authorities have answered, the request account holds
//! the randomness, which `fulfilled_randomness` reads. Until then it holds the
//! answers so far, and `answered` reads how far they go.
//!
//! docs/instructions.md has what `request_draw` and `fulfill_draw` make of
//! them, and why.

use {
    crate::{constants::VRF_SEED_SLOT_WINDOW, state::Answered},
    anchor_lang::prelude::*,
    core::cmp::Ordering,
    orao_solana_vrf::{
        state::{RandomnessV2, RequestAccount},
        CONFIG_ACCOUNT_SEED, RANDOMNESS_ACCOUNT_SEED,
    },
};

/// The provider's program, as an accounts struct takes it.
pub use orao_solana_vrf::program::OraoVrf as VrfProgram;

/// The accounts of a request, as the provider takes them:
///
/// - `payer` pays the provider's fee and the rent of the request account, and
///   is where the rent that a fulfilled request no longer needs returns to.
/// - `network_state` is the provider's settings, at [`NETWORK_STATE`]: its fee
///   and its treasury.
/// - `treasury` is where the fee goes: the one that `network_state` names.
/// - `request` is the request account, at [`find_request_address`] of the
///   seed. The provider creates it.
/// - `system_program` moves the fee and creates the account.
pub use orao_solana_vrf::cpi::accounts::RequestV2 as RequestAccounts;

/// The provider's network state: ORAO's one account of settings, at
/// `[b"orao-vrf-network-configuration"]` under its own program. It is known
/// here without a derivation at run time, like `constants::PROGRAM_DATA`.
pub const NETWORK_STATE: Pubkey = {
    let (address, _bump) = anchor_lang::derive_program_address(
        &[CONFIG_ACCOUNT_SEED],
        &orao_solana_vrf::ID_CONST.to_bytes(),
    );
    Pubkey::new_from_array(address)
};

/// The address of the provider's request account for `seed`, with its bump:
/// `[b"orao-vrf-randomness-request", seed]` under ORAO's program. A seed has
/// one request, for good: ORAO closes none.
pub fn find_request_address(seed: &[u8; 32]) -> (Pubkey, u8) {
    Pubkey::find_program_address(&[RANDOMNESS_ACCOUNT_SEED, seed], &orao_solana_vrf::ID)
}

/// Asks the provider for the randomness of `seed`. `payer_seeds` sign for
/// `accounts.payer`, an address of this program's without data.
///
/// ORAO creates the request account, takes its fee from the payer into its
/// treasury, and names the payer as the request's client. It refuses a seed
/// that is all zero, a seed that has a request, another treasury than its
/// own, and a payer that can't pay: each fails the instruction that asked.
pub fn request(accounts: RequestAccounts, payer_seeds: &[&[u8]], seed: [u8; 32]) -> Result<()> {
    orao_solana_vrf::cpi::request_v2(
        CpiContext::new_with_signer(orao_solana_vrf::ID, accounts, &[payer_seeds]),
        seed,
    )
}

/// The randomness in a request account that the provider has answered: the
/// XOR of its authorities' signatures of the seed, once enough of them have
/// signed. `owner` and `data` are the account's.
///
/// `None` unless the account is ORAO's request, fulfilled: for a request
/// that is still pending, and for an account that is no request of ORAO's.
/// The caller has checked the address, which is the seed's
/// (`find_request_address`): ORAO creates a seed's request there and nowhere
/// else, and closes none, so the account is that seed's request for good.
///
/// The data is read with ORAO's own type, behind its discriminator: it is
/// ORAO's account, and only ORAO writes it.
pub fn fulfilled_randomness(owner: &Pubkey, data: &[u8]) -> Option<[u8; 64]> {
    if *owner != orao_solana_vrf::ID {
        return None;
    }
    let request = RandomnessV2::try_deserialize(&mut &*data).ok()?;
    request.fulfilled().map(|fulfilled| fulfilled.randomness)
}

/// How far the provider's authorities have answered a request account: not
/// at all, in part, or by a quorum, whose randomness `fulfilled_randomness`
/// then reads. `owner` and `data` are the account's.
///
/// A request is pending until a quorum has answered, and holds the answers
/// so far: each one an authority's signature of the seed. One of them makes
/// it `Answered::Partly`, and the quorum's last makes it `Answered::Fully`.
///
/// `Answered::No` for an account that is no request of ORAO's, as
/// `fulfilled_randomness` finds no randomness in one. The caller has checked
/// the address, which is the seed's (`find_request_address`), so the account
/// is that seed's request: ORAO creates it there and nowhere else, and closes
/// none.
///
/// The data is read with ORAO's own type, behind its discriminator, as
/// `fulfilled_randomness` reads it.
pub fn answered(owner: &Pubkey, data: &[u8]) -> Answered {
    if *owner != orao_solana_vrf::ID {
        return Answered::No;
    }
    let Ok(account) = RandomnessV2::try_deserialize(&mut &*data) else {
        return Answered::No;
    };
    match account.request {
        RequestAccount::Fulfilled(_) => Answered::Fully,
        RequestAccount::Pending(pending) if pending.responses.is_empty() => Answered::No,
        RequestAccount::Pending(_) => Answered::Partly,
    }
}

/// One entry of the SlotHashes sysvar: a slot, then the hash of its block.
const SLOT_HASH_LEN: usize = 8 + 32;

/// The hash of `slot`, if `slot` is one of the `VRF_SEED_SLOT_WINDOW` newest
/// that the SlotHashes sysvar has an entry for. `slot_hashes` is the sysvar's
/// data: how many entries it holds, then the entries from the newest slot
/// down, each a slot and the hash of its block.
///
/// `None` for a slot that is older than that, for the slot the instruction
/// itself runs in and the ones after it, and for a slot that no block was
/// made in, which has no hash.
///
/// The data is read in place. The sysvar is 20 KiB, and a request needs one
/// of its first entries.
pub fn recent_slot_hash(slot_hashes: &[u8], slot: u64) -> Option<[u8; 32]> {
    let (count, entries) = slot_hashes.split_first_chunk::<8>()?;
    let count = usize::try_from(u64::from_le_bytes(*count)).ok()?;
    let recent = entries
        .chunks_exact(SLOT_HASH_LEN)
        .take(count.min(usize::from(VRF_SEED_SLOT_WINDOW)));
    for entry in recent {
        let (entry_slot, hash) = entry.split_first_chunk::<8>()?;
        match u64::from_le_bytes(*entry_slot).cmp(&slot) {
            Ordering::Equal => return hash.try_into().ok(),
            // The entries run from the newest slot down: `slot` has none.
            Ordering::Less => return None,
            Ordering::Greater => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use {
        super::*,
        crate::{constants::VRF_REQUEST_SPACE, state::testing::INSTRUCTIONS},
        anchor_lang::solana_program::clock::MAX_PROCESSING_AGE,
        orao_solana_vrf::state::{
            FulfilledRequest, PendingRequest, Randomness, RandomnessResponse, RequestAccount,
        },
        solana_sha256_hasher::hashv,
        solana_slot_hashes::MAX_ENTRIES,
    };

    /// The hash that these tests give `slot`: no two slots share one.
    fn hash_of(slot: u64) -> [u8; 32] {
        hashv(&[b"block", &slot.to_le_bytes()]).to_bytes()
    }

    /// The sysvar's data with an entry for each of `slots`, as the SDK's own
    /// type writes it: it orders the entries from the newest slot down.
    fn sysvar(slots: impl IntoIterator<Item = u64>) -> Vec<u8> {
        let entries: Vec<_> = slots
            .into_iter()
            .map(|slot| (slot, hashv(&[b"block", &slot.to_le_bytes()])))
            .collect();
        bincode::serialize(&SlotHashes::new(&entries)).unwrap()
    }

    const WINDOW: u64 = VRF_SEED_SLOT_WINDOW as u64;

    /// The network state is where ORAO's own crate derives it, and where
    /// docs/instructions.md says `request_draw` takes it.
    #[test]
    fn the_network_state_address_is_oraos() {
        assert_eq!(
            NETWORK_STATE,
            orao_solana_vrf::network_state_account_address(&orao_solana_vrf::ID)
        );
        assert!(
            INSTRUCTIONS.says(&format!("`{NETWORK_STATE}`")),
            "{NETWORK_STATE}"
        );
    }

    #[test]
    fn a_requests_address_is_oraos_for_its_seed() {
        for seed in [[1; 32], [0xfe; 32], hash_of(7)] {
            let (address, bump) = find_request_address(&seed);

            assert_eq!(
                address,
                orao_solana_vrf::randomness_account_address(&orao_solana_vrf::ID, &seed)
            );
            assert_eq!(
                Pubkey::create_program_address(
                    &[b"orao-vrf-randomness-request", &seed, &[bump]],
                    &orao_solana_vrf::ID
                )
                .unwrap(),
                address
            );
        }
        assert_ne!(
            find_request_address(&[1; 32]).0,
            find_request_address(&[2; 32]).0
        );
    }

    /// The rent in the draw fee is of the account ORAO allocates for a
    /// request before it is fulfilled, its discriminator included: ORAO's own
    /// figure, which this build is held to. ORAO's fee is in its network
    /// state, a cluster's account: 500,000 lamports on mainnet when PIG-114
    /// read it.
    #[test]
    fn a_requests_space_is_what_orao_allocates_for_a_pending_request() {
        assert_eq!(
            usize::from(VRF_REQUEST_SPACE),
            8 + orao_solana_vrf::state::RandomnessV2::PENDING_SIZE
        );
    }

    // The answer.

    /// A request account as ORAO writes one: its discriminator, then the
    /// request, in an account of `space` bytes.
    fn request_account(request: RequestAccount, space: usize) -> Vec<u8> {
        let mut data = Vec::new();
        RandomnessV2 { request }.try_serialize(&mut data).unwrap();
        assert!(data.len() <= space, "{} bytes", data.len());
        data.resize(space, 0);
        data
    }

    /// A request that ORAO's authorities have answered with `randomness`, as
    /// ORAO leaves its account: shrunk to the size of a fulfilled one.
    fn fulfilled(randomness: [u8; 64]) -> Vec<u8> {
        request_account(
            RequestAccount::Fulfilled(FulfilledRequest {
                client: Pubkey::new_from_array([1; 32]),
                seed: [2; 32],
                randomness,
            }),
            8 + RandomnessV2::FULFILLED_SIZE,
        )
    }

    /// A request that `answers` of ORAO's authorities have answered, short
    /// of the quorum, as ORAO leaves its account: pending, at the size it
    /// allocated, with each authority's signature of the seed.
    fn pending(answers: u8) -> Vec<u8> {
        let responses = (0..answers)
            .map(|answer| RandomnessResponse {
                pubkey: Pubkey::new_from_array([answer; 32]),
                randomness: [answer + 1; 64],
            })
            .collect();
        request_account(
            RequestAccount::Pending(PendingRequest {
                client: Pubkey::new_from_array([1; 32]),
                seed: [2; 32],
                responses,
            }),
            usize::from(VRF_REQUEST_SPACE),
        )
    }

    /// The most answers that a pending request has room for: a quorum of
    /// the most authorities that ORAO's network state takes.
    fn most_answers() -> u8 {
        u8::try_from(orao_solana_vrf::majority(
            orao_solana_vrf::MAX_FULFILLMENT_AUTHORITIES_COUNT,
        ))
        .unwrap()
    }

    /// 64 bytes that differ from one place to the next: 1 to 64.
    fn sample_randomness() -> [u8; 64] {
        core::array::from_fn(|place| u8::try_from(place + 1).unwrap())
    }

    /// A fulfilled request has its randomness. A client reads it from the
    /// account in place, where docs/instructions.md says: the byte after the
    /// discriminator says that the request is fulfilled, and the randomness
    /// follows the client and the seed.
    #[test]
    fn a_fulfilled_request_has_its_randomness() {
        let randomness = sample_randomness();
        let data = fulfilled(randomness);

        assert_eq!(
            fulfilled_randomness(&orao_solana_vrf::ID, &data),
            Some(randomness)
        );
        assert_eq!(data.len(), 137);
        assert_eq!((data[8], &data[73..]), (1, &randomness[..]));
        assert!(INSTRUCTIONS.says("byte 8 is 1, and the randomness is the 64 bytes from offset 73"));
    }

    /// A request is pending until enough authorities have answered, and has
    /// no randomness until then: also with answers in it, each of which is
    /// one authority's signature.
    #[test]
    fn a_pending_request_has_no_randomness() {
        for answers in 0..3_u8 {
            assert_eq!(
                fulfilled_randomness(&orao_solana_vrf::ID, &pending(answers)),
                None,
                "{answers}"
            );
        }
    }

    /// A request is partly answered from its first answer on: whether one
    /// authority has answered or all but the quorum's last, up to as many
    /// answers as ORAO makes room for. A quorum's answer fulfils it, and then
    /// it is fully answered and holds its randomness. Without an answer it is
    /// unanswered. So `answered` and `fulfilled_randomness` agree on every
    /// request: fully answered exactly when there is randomness.
    #[test]
    fn a_request_is_partly_answered_from_its_first_answer_on() {
        assert_eq!(
            pending(most_answers()).len(),
            usize::from(VRF_REQUEST_SPACE)
        );
        for answers in 0..=most_answers() {
            let data = pending(answers);
            let expected = if answers == 0 {
                Answered::No
            } else {
                Answered::Partly
            };

            assert_eq!(answered(&orao_solana_vrf::ID, &data), expected, "{answers}");
            assert_eq!(
                fulfilled_randomness(&orao_solana_vrf::ID, &data),
                None,
                "{answers}"
            );
        }
        let data = fulfilled(sample_randomness());
        assert_eq!(answered(&orao_solana_vrf::ID, &data), Answered::Fully);
        assert!(fulfilled_randomness(&orao_solana_vrf::ID, &data).is_some());
    }

    /// The bytes of a request are no answer in an account of another
    /// program's: anyone can write them into an account of its own. Nor are
    /// they answers short of a quorum there.
    #[test]
    fn a_request_is_only_oraos() {
        let data = fulfilled(sample_randomness());
        let partly = pending(1);

        for owner in [
            anchor_lang::system_program::ID,
            crate::ID,
            Pubkey::new_from_array([9; 32]),
        ] {
            assert_eq!(fulfilled_randomness(&owner, &data), None, "{owner}");
            assert_eq!(answered(&owner, &data), Answered::No, "{owner}");
            assert_eq!(answered(&owner, &partly), Answered::No, "{owner}");
        }
    }

    /// An account of ORAO's that is no request of the kind a request makes
    /// has no answer, and no answers short of one: a request of ORAO's
    /// earlier kind, answered, and with an authority's answer, its network
    /// state's first bytes, and data of no kind.
    #[test]
    fn an_account_of_oraos_that_is_no_request_has_no_randomness() {
        let legacy = |responses: Vec<RandomnessResponse>| {
            let mut data = Vec::new();
            Randomness {
                seed: [2; 32],
                randomness: sample_randomness(),
                responses,
            }
            .try_serialize(&mut data)
            .unwrap();
            data
        };
        let answer = RandomnessResponse {
            pubkey: Pubkey::new_from_array([3; 32]),
            randomness: [4; 64],
        };
        let mut network_state = orao_solana_vrf::state::NetworkState::DISCRIMINATOR.to_vec();
        network_state.resize(137, 0);

        for data in [
            legacy(Vec::new()),
            legacy(vec![answer]),
            network_state,
            vec![0; 137],
            Vec::new(),
        ] {
            assert_eq!(fulfilled_randomness(&orao_solana_vrf::ID, &data), None);
            assert_eq!(answered(&orao_solana_vrf::ID, &data), Answered::No);
        }
    }

    /// Data that stops short has no randomness, and is never read past its
    /// end. Nor has it answers: a request cut before the end of its last
    /// answer reads as unanswered, and from there on as ORAO wrote it.
    #[test]
    fn a_request_cut_short_has_no_randomness() {
        let data = fulfilled(sample_randomness());

        for length in 0..data.len() {
            assert_eq!(
                fulfilled_randomness(&orao_solana_vrf::ID, &data[..length]),
                None,
                "{length}"
            );
            assert_eq!(
                answered(&orao_solana_vrf::ID, &data[..length]),
                Answered::No,
                "{length}"
            );
        }

        // The discriminator, the kind, the client, the seed, the count, and
        // two answers.
        let partly = pending(2);
        let end = 8 + 1 + 32 + 32 + 4 + 2 * (32 + 64);
        for length in 0..=partly.len() {
            let expected = if length < end {
                Answered::No
            } else {
                Answered::Partly
            };
            assert_eq!(
                answered(&orao_solana_vrf::ID, &partly[..length]),
                expected,
                "{length}"
            );
        }
    }

    /// The newest entries each have their hash, down to the last of the
    /// window, and the one after it has none: a full sysvar holds 512.
    #[test]
    fn a_slot_of_the_window_has_its_hash() {
        let newest = 400_000_000;
        let data = sysvar(newest - 511..=newest);
        assert_eq!(data.len(), 8 + MAX_ENTRIES * SLOT_HASH_LEN);

        for age in [0, 1, 2, WINDOW / 2, WINDOW - 2, WINDOW - 1] {
            let slot = newest - age;
            assert_eq!(recent_slot_hash(&data, slot), Some(hash_of(slot)), "{age}");
        }
        // Past the window, the sysvar's own entries included.
        for age in [WINDOW, WINDOW + 1, 511, 512, 1_000] {
            assert_eq!(recent_slot_hash(&data, newest - age), None, "{age}");
        }
    }

    /// The sysvar has the slots before the one an instruction runs in, so
    /// its own slot has no entry, nor has a later one.
    #[test]
    fn a_slot_that_has_not_ended_has_no_hash() {
        let newest = 400_000_000;
        let data = sysvar(newest - 511..=newest);

        for slot in [newest + 1, newest + 2, u64::MAX] {
            assert_eq!(recent_slot_hash(&data, slot), None, "{slot}");
        }
    }

    /// A slot that no block was made in has no entry. The window counts
    /// entries, which are blocks, and not slot numbers: after a run of
    /// skipped slots the newest hashes are still the newest.
    #[test]
    fn the_window_counts_entries_and_a_skipped_slot_has_none() {
        // Every other slot was skipped.
        let newest = 400_000_000;
        let data = sysvar((0..512).map(|block| newest - 2 * block));

        for block in [0, 1, WINDOW - 1] {
            let slot = newest - 2 * block;
            assert_eq!(
                recent_slot_hash(&data, slot),
                Some(hash_of(slot)),
                "{block}"
            );
            // The slot before it was skipped.
            assert_eq!(recent_slot_hash(&data, slot - 1), None, "{block}");
        }
        assert_eq!(recent_slot_hash(&data, newest - 2 * WINDOW), None);
    }

    /// The window against the age of a blockhash, block by block.
    ///
    /// A block takes a transaction while its blockhash is one of the 151
    /// newest: of ages 0 to `MAX_PROCESSING_AGE`, where 0 is the block before
    /// it. A read of the chain at a block gives that block's blockhash, and
    /// its SlotHashes, whose newest entry is the block before: the slot that
    /// a request names. In every block after the read, the request finds its
    /// slot's hash exactly while the block takes the read's blockhash, also
    /// on a chain that misses slots.
    ///
    /// The rule for a blockhash is Agave's, as a local validator of the
    /// pinned version showed: a blockhash read at `processed` at block height
    /// h was taken up to block height h + 151, one past the
    /// `lastValidBlockHeight` that the RPC gave with it.
    #[test]
    fn a_named_slot_lapses_with_the_blockhash_of_its_read() {
        let max_age = u64::try_from(MAX_PROCESSING_AGE).unwrap();
        for skipped in [0, 1, 3] {
            // The slot of the block at each height.
            let slot_of = |height: u64| height * (skipped + 1);
            let read = 600;
            let named = slot_of(read - 1);
            let mut last = None;
            for landing in read + 1..read + max_age + 10 {
                // The landing block's sysvar: an entry for each block before
                // it, the newest first.
                let data = sysvar((landing - 512..landing).map(slot_of));
                // The age of the read's blockhash in the landing block.
                let taken = landing - 1 - read <= max_age;
                assert_eq!(
                    recent_slot_hash(&data, named).is_some(),
                    taken,
                    "a block {} after the read, every {skipped} slots skipped",
                    landing - read
                );
                if taken {
                    last = Some(landing);
                }
            }
            // The last block to take the read's blockhash is 151 after it,
            // and there the named slot is the 152nd newest entry.
            assert_eq!(last, Some(read + max_age + 1));
        }
    }

    /// A young chain's sysvar has fewer entries than the window, and each of
    /// them counts. So does the first slot there is.
    #[test]
    fn a_sysvar_with_few_entries_has_them_all() {
        let data = sysvar(0..=2);

        for slot in 0..=2 {
            assert_eq!(recent_slot_hash(&data, slot), Some(hash_of(slot)), "{slot}");
        }
        assert_eq!(recent_slot_hash(&data, 3), None);
        assert_eq!(recent_slot_hash(&sysvar([]), 0), None);
    }

    /// LiteSVM, like a cluster, keeps the account at its full size whatever
    /// it holds: the bytes after the entries that the count announces are no
    /// entries, also where they are zero and would read as slot 0.
    #[test]
    fn the_bytes_after_the_last_entry_are_no_entries() {
        let mut data = sysvar(5..=7);
        data.resize(8 + MAX_ENTRIES * SLOT_HASH_LEN, 0);

        assert_eq!(recent_slot_hash(&data, 5), Some(hash_of(5)));
        assert_eq!(recent_slot_hash(&data, 0), None);
    }

    /// Data that isn't the sysvar's reads as no hash, and never past its
    /// end: no count, a count without its entries, an entry cut short.
    #[test]
    fn data_that_stops_short_has_no_hash() {
        let data = sysvar(5..=7);

        for length in 0..data.len() {
            let cut = &data[..length];
            // An entry that is whole still counts: the newest is the first.
            let whole = length.saturating_sub(8) / SLOT_HASH_LEN;
            for (place, slot) in [7, 6, 5].into_iter().enumerate() {
                let expected = (place < whole).then(|| hash_of(slot));
                assert_eq!(recent_slot_hash(cut, slot), expected, "{length}, {slot}");
            }
        }
        // A count that no data backs.
        let mut announced = sysvar([]);
        announced[..8].copy_from_slice(&u64::MAX.to_le_bytes());
        assert_eq!(recent_slot_hash(&announced, 0), None);
    }
}
