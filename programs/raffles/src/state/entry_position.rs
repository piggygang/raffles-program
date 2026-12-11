use {
    crate::{
        constants::{FULL_GANG, MAX_ENTRY_RANGES, MEMBERSHIP_RULE_COUNT, POSITION_SEED},
        error::RaffleError,
    },
    anchor_lang::prelude::*,
};

/// A run of consecutive entry indexes that one claim added.
#[derive(
    AnchorSerialize, AnchorDeserialize, Clone, Copy, Debug, Default, PartialEq, Eq, InitSpace,
)]
pub struct EntryRange {
    /// The first index: `Raffle::total_entries` when the claim ran.
    pub start: u32,
    /// How many entries: at most the cap plus the Full Gang bonus.
    pub count: u8,
}

impl EntryRange {
    pub fn contains(&self, index: u32) -> bool {
        index
            .checked_sub(self.start)
            .is_some_and(|offset| offset < u32::from(self.count))
    }
}

/// What one claim gained a position: the answer of [`EntryPosition::enter`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entered {
    /// The entries the claim added, the Full Gang bonus included: the range
    /// that the position gained. A `count` of zero says that it gained none.
    pub range: EntryRange,
    /// How many of the range's entries are the bonus: the raffle's, in the
    /// claim that completed the set, and zero in every other.
    pub bonus_entries: u8,
}

/// One wallet's entries in one raffle, at `[POSITION_SEED, raffle, wallet]`:
/// the cap counter, the collections it has entered, the Full Gang bonus flag
/// and the entry indexes it holds (spec R4).
///
/// The wallet's first claim in the raffle creates it and pays the rent, and
/// `close_entry_accounts` returns it there once the raffle allows closing.
#[account]
#[derive(Debug, PartialEq, Eq, InitSpace)]
pub struct EntryPosition {
    pub bump: u8,
    /// The raffle, also a seed.
    pub raffle: Pubkey,
    /// Holds the entries, so it wins the prize if one is drawn. Also a seed,
    /// and the payer of this account's rent: the only address the close may
    /// refund.
    pub wallet: Pubkey,
    /// Per-NFT entries claimed, which the raffle's cap limits. The bonus
    /// doesn't count, and neither does an NFT that was entered past the cap
    /// to complete the Full Gang set.
    pub entries_claimed: u8,
    /// Bit `i` is set once an NFT of membership rule `i` is entered. All of
    /// them is the Full Gang set.
    pub collections_seen: u8,
    /// The Full Gang bonus was added, by the claim that completed the set.
    /// It is added once.
    pub bonus_awarded: bool,
    /// How many of `ranges` are in use.
    pub range_count: u8,
    /// The entry indexes this wallet holds, in claim order. A wallet that
    /// claims in several transactions gets several ranges, because other
    /// wallets claim in between.
    pub ranges: [EntryRange; MAX_ENTRY_RANGES],
}

impl EntryPosition {
    pub const SPACE: usize = 8 + Self::INIT_SPACE;

    pub fn find_address(raffle: &Pubkey, wallet: &Pubkey) -> (Pubkey, u8) {
        Pubkey::find_program_address(
            &[POSITION_SEED, raffle.as_ref(), wallet.as_ref()],
            &crate::ID,
        )
    }

    /// The position that a wallet's first claim in a raffle opens: without
    /// an entry, a collection or a range. `bump` is its address's own.
    pub fn new(bump: u8, raffle: Pubkey, wallet: Pubkey) -> Self {
        Self {
            bump,
            raffle,
            wallet,
            entries_claimed: 0,
            collections_seen: 0,
            bonus_awarded: false,
            range_count: 0,
            ranges: [EntryRange::default(); MAX_ENTRY_RANGES],
        }
    }

    /// Whether no position has been written into the account yet: it is as
    /// Anchor hands it to the claim that creates it, with every byte zero. A
    /// position names its raffle, and no raffle is at the zero address,
    /// which is the system program's.
    pub fn is_blank(&self) -> bool {
        self.raffle == Pubkey::default()
    }

    /// How many entries the wallet can still claim under `entry_cap`, the
    /// raffle's own: its allowance, an NFT for each. The cap counts the
    /// entries this wallet claimed, and not the NFTs it holds (spec E-E2).
    pub fn allowance(&self, entry_cap: u8) -> u8 {
        entry_cap.saturating_sub(self.entries_claimed)
    }

    /// Whether the wallet can enter a claim of the NFTs under `rule_indexes`,
    /// one byte for each, under `entry_cap`, the raffle's own.
    ///
    /// A claim with no more NFTs than the allowance fits, and each of them
    /// is an entry (spec E-E1).
    ///
    /// A claim with more fits only as the one that completes the Full Gang
    /// set, for the bonus (spec E-E16). As many of its NFTs as the allowance
    /// has left are entries. Each of the others has to be a completing one:
    /// the claim's only NFT of a collection that the wallet hasn't entered.
    /// It is entered for the set, and is no entry. Which of a claim's NFTs
    /// are the entries makes no difference to what the claim adds, so their
    /// order makes none either.
    ///
    /// So no claim goes past the allowance and leaves the set short, and
    /// none takes an NFT that is neither an entry nor needed for the set. A
    /// wallet enters two NFTs more than its raffle's cap at the most: a
    /// claim of three completing ones has no NFT for an entry, and a wallet
    /// without allowance has entered a collection.
    ///
    /// An index past the raffle's rules names no collection, and no claim
    /// goes past the allowance with one. Within the allowance it is
    /// `claim_entries` and [`Self::enter`] that refuse it, afterwards.
    pub fn admits(&self, rule_indexes: &[u8], entry_cap: u8) -> bool {
        self.fit(rule_indexes, entry_cap).is_some()
    }

    /// What a claim that [`Self::admits`] lets in adds before the bonus: its
    /// per-NFT entries, and the collections it brings, as the bits of
    /// `collections_seen`. `None` for a claim that doesn't fit.
    fn fit(&self, rule_indexes: &[u8], entry_cap: u8) -> Option<(u8, u8)> {
        let allowance = self.allowance(entry_cap);
        let entries = rule_indexes.len().min(usize::from(allowance));
        let past = rule_indexes.len().saturating_sub(entries);
        // At most one NFT of each collection completes the set, so a longer
        // claim is refused by its length. What is read below, and what
        // `claim_entries` allocates for a claim, is bounded by it.
        if past > MEMBERSHIP_RULE_COUNT {
            return None;
        }
        let mut brought = [0_u8; MEMBERSHIP_RULE_COUNT];
        let mut all_name_a_rule = true;
        for &rule_index in rule_indexes {
            match brought.get_mut(usize::from(rule_index)) {
                Some(nfts) => *nfts = nfts.saturating_add(1),
                None => all_name_a_rule = false,
            }
        }
        let (mut collections, mut completing) = (0_u8, 0_usize);
        for (rule_index, &nfts) in brought.iter().enumerate() {
            let collection = 1_u8 << rule_index;
            if nfts > 0 {
                collections |= collection;
            }
            if nfts == 1 && self.collections_seen & collection == 0 {
                completing = completing.saturating_add(1);
            }
        }
        // Past the allowance every NFT has to be one that a claim can enter:
        // an index that names no rule is refused here, with the cap, and not
        // after the NFTs before it have been read.
        let completes_it = all_name_a_rule && self.completes(collections) && past <= completing;
        if past > 0 && !completes_it {
            return None;
        }
        // Within the allowance, which is a `u8`.
        Some((u8::try_from(entries).ok()?, collections))
    }

    /// Whether a claim that brings `collections` completes the Full Gang
    /// set, and so adds the bonus: with it the wallet has entered an NFT of
    /// every membership rule, and no claim before it added the bonus (spec
    /// D2, E-E7).
    fn completes(&self, collections: u8) -> bool {
        !self.bonus_awarded && self.collections_seen | collections == FULL_GANG
    }

    /// Enters the NFTs of one claim: one for each of `rule_indexes`, which
    /// is the place of the membership rule that the NFT was claimed under.
    /// `entry_cap` and `full_gang_bonus` are the raffle's own, and `start`
    /// its `total_entries`: the first index that nobody holds yet.
    ///
    /// Each NFT sets its rule's bit in `collections_seen`, and is an entry
    /// while the wallet's allowance lasts. The claim that completes the Full
    /// Gang set adds the bonus on top, once: in whichever claim the last
    /// collection comes, however many claims it took, and whether or not
    /// the wallet is at its cap by then (spec E-E7, E-E16). What the wallet
    /// holds and hasn't entered counts for nothing (spec E-E15).
    ///
    /// The entries are one range from `start`, the bonus at its end, which
    /// the position gains. A claim that adds no entry gains none.
    ///
    /// A claim enters whole or not at all (spec E-E1): one that
    /// [`Self::admits`] doesn't let in fails, and nothing of it is cut down
    /// to fit. The position is then as it was.
    pub fn enter(
        &mut self,
        rule_indexes: &[u8],
        entry_cap: u8,
        full_gang_bonus: u8,
        start: u32,
    ) -> Result<Entered> {
        let (entries, collections) = self
            .fit(rule_indexes, entry_cap)
            .ok_or(RaffleError::EntryCapExceeded)?;
        require!(
            rule_indexes
                .iter()
                .all(|&rule_index| usize::from(rule_index) < MEMBERSHIP_RULE_COUNT),
            RaffleError::InvalidRuleIndex
        );
        let completes = self.completes(collections);
        let bonus_entries = if completes { full_gang_bonus } else { 0 };
        // `Config` keeps a cap and a bonus within one range's count, and a
        // raffle's cap is at most its config's.
        let count = entries
            .checked_add(bonus_entries)
            .ok_or(RaffleError::InvalidFullGangBonus)?;

        let range = EntryRange { start, count };
        if count > 0 {
            // `MAX_ENTRY_CAP` keeps a position from running out of ranges:
            // each one holds an entry of the cap, but for the one that is
            // the bonus alone. A raffle with a higher cap would run out
            // here, with its wallets past what a position holds.
            let free = self
                .ranges
                .get_mut(usize::from(self.range_count))
                .ok_or(RaffleError::EntryCapExceeded)?;
            *free = range;
            self.range_count = self.range_count.saturating_add(1);
        }
        // At most the cap: the entries are within the allowance.
        self.entries_claimed = self.entries_claimed.saturating_add(entries);
        self.collections_seen |= collections;
        self.bonus_awarded |= completes;
        Ok(Entered {
            range,
            bonus_entries,
        })
    }

    /// The ranges in use.
    pub fn ranges(&self) -> &[EntryRange] {
        self.ranges
            .get(..usize::from(self.range_count))
            .unwrap_or(&self.ranges)
    }

    /// Whether this wallet holds entry `index`: the draw's test of the
    /// position passed as the winner's.
    pub fn holds_entry(&self, index: u32) -> bool {
        self.ranges().iter().any(|range| range.contains(index))
    }
}

#[cfg(test)]
mod tests {
    use {
        super::*,
        crate::{
            constants::{FULL_GANG, MAX_ENTRY_CAP},
            state::testing::{
                assert_error, assert_layout, assert_record, error_number, field, fuzz_config, key,
            },
        },
        proptest::{
            prelude::{any, prop, Just, Strategy},
            prop_assert, prop_assert_eq, prop_oneof, proptest,
        },
    };

    /// The places of the three membership rules.
    const SOL_GANG: u8 = 0;
    const GIRL_GANG: u8 = 1;
    const PIGGY_GANG: u8 = 2;

    /// The cap and the Full Gang bonus that the spec decides (D1, D2).
    const CAP: u8 = 10;
    const BONUS: u8 = 3;

    /// A wallet's position in a raffle, as its first claim opens it.
    fn opened() -> EntryPosition {
        EntryPosition::new(250, key(1), key(2))
    }

    fn position(ranges: &[(u32, u8)]) -> EntryPosition {
        let mut position = EntryPosition {
            bump: 250,
            raffle: Pubkey::new_from_array([1; 32]),
            wallet: Pubkey::new_from_array([2; 32]),
            entries_claimed: 0,
            collections_seen: 0,
            bonus_awarded: false,
            range_count: u8::try_from(ranges.len()).unwrap(),
            ranges: [EntryRange::default(); MAX_ENTRY_RANGES],
        };
        for (slot, &(start, count)) in position.ranges.iter_mut().zip(ranges) {
            *slot = EntryRange { start, count };
        }
        position
    }

    #[test]
    fn entry_position_serializes_to_its_documented_layout() {
        // Every range in use: ten single-entry claims, then the bonus alone.
        let ranges: Vec<(u32, u8)> = (0..10).map(|claim| (claim * 100, 1)).collect();
        let mut position = position(&[ranges, vec![(1_000, 3)]].concat());
        position.entries_claimed = 10;
        position.collections_seen = 0b111;
        position.bonus_awarded = true;

        assert_layout(
            "EntryPosition",
            &position,
            &[
                field!(position.bump: u8),
                field!(position.raffle: Pubkey),
                field!(position.wallet: Pubkey),
                field!(position.entries_claimed: u8),
                field!(position.collections_seen: u8),
                field!(position.bonus_awarded: bool),
                field!(position.range_count: u8),
                field!(position.ranges: [EntryRange; 11]),
            ],
            EntryPosition::SPACE,
        );
        // The size PIG-133 measured the claim with.
        assert_eq!(EntryPosition::SPACE, 132);
    }

    #[test]
    fn entry_range_serializes_to_its_documented_layout() {
        let range = EntryRange {
            start: 0x0403_0201,
            count: 13,
        };

        assert_record(
            "EntryRange",
            &range,
            &[field!(range.start: u32), field!(range.count: u8)],
            EntryRange::INIT_SPACE,
        );
    }

    #[test]
    fn entry_position_address_derives_from_the_raffle_and_the_wallet() {
        let raffle = Pubkey::new_from_array([7; 32]);
        let wallet = Pubkey::new_from_array([8; 32]);

        assert_eq!(
            EntryPosition::find_address(&raffle, &wallet),
            Pubkey::find_program_address(
                &[b"position", raffle.as_ref(), wallet.as_ref()],
                &crate::ID
            )
        );
    }

    #[test]
    fn a_range_holds_its_first_index_through_its_last() {
        let range = EntryRange {
            start: 10,
            count: 3,
        };

        assert!(!range.contains(9));
        assert!(range.contains(10));
        assert!(range.contains(12));
        assert!(!range.contains(13));
    }

    #[test]
    fn an_empty_range_holds_nothing() {
        let range = EntryRange {
            start: 10,
            count: 0,
        };

        assert!(!range.contains(10));
    }

    #[test]
    fn a_range_at_the_top_of_the_index_space_does_not_overflow() {
        let range = EntryRange {
            start: u32::MAX - 1,
            count: 13,
        };

        assert!(range.contains(u32::MAX));
        assert!(!range.contains(0));
    }

    #[test]
    fn a_position_holds_the_entries_of_all_its_ranges_and_no_others() {
        // Three claims; other wallets claimed 3..10 and 12..20 in between.
        let position = position(&[(0, 3), (10, 2), (20, 4)]);

        for index in [0, 2, 10, 11, 20, 23] {
            assert!(position.holds_entry(index), "{index}");
        }
        for index in [3, 9, 12, 19, 24, u32::MAX] {
            assert!(!position.holds_entry(index), "{index}");
        }
    }

    #[test]
    fn a_position_ignores_ranges_past_its_range_count() {
        let mut position = position(&[(0, 3), (10, 2)]);
        position.range_count = 1;

        assert_eq!(position.ranges(), [EntryRange { start: 0, count: 3 }]);
        assert!(!position.holds_entry(10));
    }

    #[test]
    fn a_new_position_holds_nothing() {
        let position = position(&[]);

        assert!(position.ranges().is_empty());
        assert!(!position.holds_entry(0));
    }

    #[test]
    fn a_range_count_past_the_array_reads_as_every_range() {
        let mut position = position(&[(0, 1); MAX_ENTRY_RANGES]);
        position.range_count = u8::MAX;

        assert_eq!(position.ranges().len(), MAX_ENTRY_RANGES);
    }

    // Opening a position.

    /// Every field, spelled out: a field that `EntryPosition` gains has to
    /// be given its value here too.
    #[test]
    fn a_new_position_is_its_wallets_in_its_raffle_without_an_entry() {
        assert_eq!(
            EntryPosition::new(250, key(1), key(2)),
            EntryPosition {
                bump: 250,
                raffle: key(1),
                wallet: key(2),
                entries_claimed: 0,
                collections_seen: 0,
                bonus_awarded: false,
                range_count: 0,
                ranges: [EntryRange { start: 0, count: 0 }; MAX_ENTRY_RANGES],
            }
        );
        assert!(opened().ranges().is_empty());
        assert_eq!(opened().allowance(MAX_ENTRY_CAP), MAX_ENTRY_CAP);
    }

    /// Anchor creates a wallet's position with every byte zero, and hands it
    /// to the claim as that: a position of no raffle. One that a claim has
    /// written names its raffle, whatever else it holds.
    #[test]
    fn only_an_account_without_a_position_in_it_is_blank() {
        let created = [0; EntryPosition::SPACE];
        let blank = EntryPosition::try_deserialize_unchecked(&mut &created[..]).unwrap();
        assert!(blank.is_blank());

        assert!(!opened().is_blank());
        // A bump of zero is a bump, and a position without an entry a
        // position.
        assert!(!EntryPosition::new(0, key(1), key(2)).is_blank());
        let mut entered = opened();
        entered.enter(&[SOL_GANG], CAP, BONUS, 0).unwrap();
        assert!(!entered.is_blank());
    }

    // Entering a claim's NFTs.

    /// A claim of `nfts` NFTs under each of the three rules, in rule order.
    fn claim_of(nfts: [usize; MEMBERSHIP_RULE_COUNT]) -> Vec<u8> {
        [SOL_GANG, GIRL_GANG, PIGGY_GANG]
            .into_iter()
            .zip(nfts)
            .flat_map(|(rule_index, nfts)| vec![rule_index; nfts])
            .collect()
    }

    /// Every order of `items`.
    fn orders(items: &[u8]) -> Vec<Vec<u8>> {
        if items.len() <= 1 {
            return vec![items.to_vec()];
        }
        let mut all = Vec::new();
        for first in 0..items.len() {
            let mut rest = items.to_vec();
            let head = rest.remove(first);
            for mut order in orders(&rest) {
                order.insert(0, head);
                all.push(order);
            }
        }
        all
    }

    /// A wallet's entries in all: what its ranges hold.
    fn entries_held(position: &EntryPosition) -> u32 {
        position
            .ranges()
            .iter()
            .map(|range| u32::from(range.count))
            .sum()
    }

    #[test]
    fn a_claim_gains_one_range_with_an_entry_for_each_nft() {
        let mut position = opened();

        // The raffle had 40 entries: the wallet gains 40, 41 and 42.
        let entered = position
            .enter(&[SOL_GANG, SOL_GANG, GIRL_GANG], CAP, BONUS, 40)
            .unwrap();

        let range = EntryRange {
            start: 40,
            count: 3,
        };
        assert_eq!(
            entered,
            Entered {
                range,
                bonus_entries: 0
            }
        );
        assert_eq!(
            position,
            EntryPosition {
                entries_claimed: 3,
                collections_seen: 0b011,
                range_count: 1,
                ranges: {
                    let mut ranges = [EntryRange::default(); MAX_ENTRY_RANGES];
                    ranges[0] = range;
                    ranges
                },
                ..opened()
            }
        );
        assert_eq!(position.ranges(), [range]);
    }

    /// A wallet that claims in several transactions gains a range with each,
    /// in claim order: other wallets claim in between, so the ranges aren't
    /// one run. The wallet holds the indexes of its ranges, from the first of
    /// each to its last, and no index next to them.
    #[test]
    fn claims_across_transactions_gain_ranges_that_are_not_one_run() {
        let mut position = opened();

        // Others hold 0 to 4, then 7 to 19, then 21 to 99.
        let ranges = [
            position.enter(&[SOL_GANG, GIRL_GANG], CAP, BONUS, 5),
            position.enter(&[GIRL_GANG], CAP, BONUS, 20),
            position.enter(&[SOL_GANG; 4], CAP, BONUS, 100),
        ]
        .map(|entered| entered.unwrap().range);

        assert_eq!(
            ranges,
            [
                EntryRange { start: 5, count: 2 },
                EntryRange {
                    start: 20,
                    count: 1
                },
                EntryRange {
                    start: 100,
                    count: 4
                },
            ]
        );
        assert_eq!(position.ranges(), ranges);
        assert_eq!(position.entries_claimed, 7);
        assert_eq!(position.allowance(CAP), 3);
        for index in [5, 6, 20, 100, 103] {
            assert!(position.holds_entry(index), "{index}");
        }
        for index in [0, 4, 7, 19, 21, 99, 104, u32::MAX] {
            assert!(!position.holds_entry(index), "{index}");
        }
    }

    /// Spec E-E1: a claim with more NFTs than the wallet's allowance fails
    /// whole. Nothing of it is entered, not even the NFTs that would have
    /// fit, and one that fits the allowance to the last entry passes. These
    /// are NFTs of one collection, so none of them completes a set.
    #[test]
    fn a_claim_past_the_allowance_fails_whole() {
        for cap in 1..=MAX_ENTRY_CAP {
            for claimed in 0..=cap {
                let mut position = opened();
                position
                    .enter(&vec![SOL_GANG; usize::from(claimed)], cap, BONUS, 0)
                    .unwrap();
                let allowance = cap - claimed;
                assert_eq!(position.allowance(cap), allowance, "{claimed} of {cap}");
                let before = position.clone();

                // One too many, and far too many.
                for too_many in [usize::from(allowance) + 1, 255, 256, 1_232] {
                    for rule_index in [SOL_GANG, GIRL_GANG] {
                        let claim = vec![rule_index; too_many];
                        assert!(!position.admits(&claim, cap));
                        assert_error(
                            position.enter(&claim, cap, BONUS, 500),
                            RaffleError::EntryCapExceeded,
                        );
                        assert_eq!(position, before, "{claimed} of {cap}, and {too_many}");
                    }
                }

                let fits = vec![GIRL_GANG; usize::from(allowance)];
                assert!(position.admits(&fits, cap));
                let entered = position.enter(&fits, cap, BONUS, 500).unwrap();
                assert_eq!(entered.range.count, allowance, "{claimed} of {cap}");
                assert_eq!(position.entries_claimed, cap);
                assert_eq!(position.allowance(cap), 0);
            }
        }
    }

    /// The cap holds across a wallet's claims, however they are cut: the
    /// position counts what was entered, and the next claim has what is left.
    #[test]
    fn the_cap_holds_across_several_claims() {
        let mut position = opened();

        position.enter(&[SOL_GANG; 6], CAP, BONUS, 0).unwrap();
        assert_error(
            position.enter(&[SOL_GANG; 5], CAP, BONUS, 6),
            RaffleError::EntryCapExceeded,
        );
        position.enter(&[SOL_GANG; 3], CAP, BONUS, 6).unwrap();
        assert_error(
            position.enter(&[SOL_GANG; 2], CAP, BONUS, 9),
            RaffleError::EntryCapExceeded,
        );
        position.enter(&[SOL_GANG], CAP, BONUS, 9).unwrap();
        assert_eq!((position.entries_claimed, position.allowance(CAP)), (10, 0));

        // At the cap no single NFT is entered: not one of the collection
        // the wallet has entered, and not one of another, which alone
        // leaves the set short.
        for rule_index in [SOL_GANG, GIRL_GANG, PIGGY_GANG] {
            assert_error(
                position.enter(&[rule_index], CAP, BONUS, 10),
                RaffleError::EntryCapExceeded,
            );
        }
        assert_eq!(position.range_count, 3);
    }

    /// The allowance is what the raffle's cap leaves, and never below zero:
    /// a cap can't change under a raffle, and a position that somehow held
    /// more than it has no allowance.
    #[test]
    fn the_allowance_is_what_the_cap_leaves() {
        let mut position = opened();
        position.enter(&[SOL_GANG; 4], CAP, BONUS, 0).unwrap();

        assert_eq!(position.allowance(10), 6);
        assert_eq!(position.allowance(4), 0);
        assert_eq!(position.allowance(3), 0);
        assert_eq!(position.allowance(0), 0);
        assert!(position.admits(&[SOL_GANG; 6], 10) && !position.admits(&[SOL_GANG; 7], 10));
        assert!(position.admits(&[], 3) && !position.admits(&[SOL_GANG], 3));
    }

    /// Under the highest cap `Config` may hold, a wallet that enters one NFT
    /// with each claim fills ten ranges. The eleventh is for the one claim
    /// that adds entries without an NFT's own: the one that completes the
    /// Full Gang set at the cap, for the bonus alone. After it the position
    /// takes nothing more, so it never needs a twelfth.
    #[test]
    fn a_position_has_a_range_for_every_claim_the_cap_allows() {
        let mut position = opened();

        for claim in 0..MAX_ENTRY_CAP {
            let start = u32::from(claim) * 1_000;
            let entered = position
                .enter(&[SOL_GANG], MAX_ENTRY_CAP, BONUS, start)
                .unwrap();
            assert_eq!(entered.range, EntryRange { start, count: 1 });
        }

        assert_eq!(position.ranges().len(), usize::from(MAX_ENTRY_CAP));
        assert_eq!(usize::from(position.range_count), MAX_ENTRY_RANGES - 1);
        assert_eq!(position.entries_claimed, MAX_ENTRY_CAP);
        for claim in 0..u32::from(MAX_ENTRY_CAP) {
            assert!(position.holds_entry(claim * 1_000));
            assert!(!position.holds_entry(claim * 1_000 + 1));
        }

        let entered = position
            .enter(&[GIRL_GANG, PIGGY_GANG], MAX_ENTRY_CAP, BONUS, 20_000)
            .unwrap();
        let bonus = EntryRange {
            start: 20_000,
            count: BONUS,
        };
        assert_eq!(
            entered,
            Entered {
                range: bonus,
                bonus_entries: BONUS
            }
        );
        assert_eq!(position.ranges().len(), MAX_ENTRY_RANGES);
        assert_eq!(position.ranges().last(), Some(&bonus));
        assert!(position.holds_entry(20_002) && !position.holds_entry(20_003));
        for claim in [
            vec![SOL_GANG],
            vec![GIRL_GANG],
            vec![GIRL_GANG, PIGGY_GANG],
            claim_of([1, 1, 1]),
        ] {
            assert!(!position.admits(&claim, MAX_ENTRY_CAP), "{claim:?}");
        }
    }

    /// No raffle has a cap above `MAX_ENTRY_CAP`: `Config` refuses one, and
    /// a raffle's is at most `Config`'s. If one had, a wallet would run out
    /// of ranges before it ran out of allowance, and the claim that needed
    /// the twelfth fails like one past the cap, with the position as it was.
    #[test]
    fn a_position_out_of_ranges_takes_no_further_claim() {
        let mut position = opened();
        for claim in 0..u32::try_from(MAX_ENTRY_RANGES).unwrap() {
            position.enter(&[SOL_GANG], u8::MAX, BONUS, claim).unwrap();
        }
        assert_eq!(position.ranges().len(), MAX_ENTRY_RANGES);
        assert!(position.allowance(u8::MAX) > 0);
        let before = position.clone();

        // An entry, and the bonus with it: neither has a range to go to.
        for claim in [vec![SOL_GANG], vec![GIRL_GANG, PIGGY_GANG]] {
            assert_error(
                position.enter(&claim, u8::MAX, BONUS, 11),
                RaffleError::EntryCapExceeded,
            );
            assert_eq!(position, before);
        }
    }

    /// Bit `i` of `collections_seen` is membership rule `i`: an NFT sets the
    /// bit of the rule it was claimed under, and a bit stays set. All three
    /// are the Full Gang set.
    #[test]
    fn an_nft_sets_the_bit_of_its_rule() {
        for (rule_index, bit) in [(SOL_GANG, 0b001), (GIRL_GANG, 0b010), (PIGGY_GANG, 0b100)] {
            let mut position = opened();
            position.enter(&[rule_index], CAP, BONUS, 0).unwrap();
            assert_eq!(position.collections_seen, bit);
            // A second NFT of the collection changes nothing about it.
            position.enter(&[rule_index], CAP, BONUS, 1).unwrap();
            assert_eq!(position.collections_seen, bit);
        }

        let mut position = opened();
        position
            .enter(&[PIGGY_GANG, SOL_GANG], CAP, BONUS, 0)
            .unwrap();
        assert_eq!(position.collections_seen, 0b101);
        position.enter(&[GIRL_GANG], CAP, BONUS, 2).unwrap();
        assert_eq!(position.collections_seen, FULL_GANG);
    }

    /// A rule index names one of the raffle's three rules. A claim checks
    /// each before it reads the NFT, so none other reaches a position: if
    /// one did, it would be refused here, and set no bit.
    #[test]
    fn a_rule_index_past_the_rules_sets_no_bit() {
        let mut position = opened();
        position.enter(&[SOL_GANG], CAP, BONUS, 0).unwrap();
        let before = position.clone();

        for rule_index in [3, 7, 8, u8::MAX] {
            assert_error(
                position.enter(&[GIRL_GANG, rule_index], CAP, BONUS, 1),
                RaffleError::InvalidRuleIndex,
            );
            assert_eq!(position, before, "{rule_index}");
        }
    }

    /// An index that names no rule names no collection, and no NFT that a
    /// claim can enter: it completes no set, and it takes the place of
    /// nothing that does, an entry of the allowance's included. A claim that
    /// is past the allowance with one is refused for the cap, before an NFT
    /// is read. Within the allowance, the index itself is what is refused.
    #[test]
    fn a_rule_index_past_the_rules_completes_no_set() {
        let mut at_the_cap = opened();
        at_the_cap.enter(&[SOL_GANG; 10], CAP, BONUS, 0).unwrap();
        let before = at_the_cap.clone();

        for rule_index in [3, 8, u8::MAX] {
            for claim in [
                vec![rule_index],
                vec![GIRL_GANG, rule_index],
                vec![GIRL_GANG, PIGGY_GANG, rule_index],
                vec![rule_index, PIGGY_GANG, GIRL_GANG],
            ] {
                assert!(!at_the_cap.admits(&claim, CAP), "{claim:?}");
                assert_error(
                    at_the_cap.enter(&claim, CAP, BONUS, 10),
                    RaffleError::EntryCapExceeded,
                );
                assert_eq!(at_the_cap, before);
            }
        }

        // An allowance of one, and two collections to go. An NFT of each
        // completes the set next to an entry, and not next to an index that
        // names no rule, wherever that one stands: it is no entry.
        let mut nine = opened();
        nine.enter(&[SOL_GANG; 9], CAP, BONUS, 0).unwrap();
        let before = nine.clone();
        assert!(nine.admits(&[SOL_GANG, GIRL_GANG, PIGGY_GANG], CAP));
        for rule_index in [3, 8, u8::MAX] {
            for claim in orders(&[GIRL_GANG, PIGGY_GANG, rule_index]) {
                assert!(!nine.admits(&claim, CAP), "{claim:?}");
                assert_error(
                    nine.enter(&claim, CAP, BONUS, 9),
                    RaffleError::EntryCapExceeded,
                );
                assert_eq!(nine, before);
            }
            // Within the allowance the claim fits, and the index is refused.
            assert!(nine.admits(&[rule_index], CAP));
            assert_error(
                nine.enter(&[rule_index], CAP, BONUS, 9),
                RaffleError::InvalidRuleIndex,
            );
            assert_eq!(nine, before);
        }

        // The same under a cap of one, for a wallet's first claim: an NFT
        // of each collection is an entry and two that complete the set, and
        // a fourth that names no rule is one too many.
        let position = opened();
        assert!(position.admits(&[SOL_GANG, GIRL_GANG, PIGGY_GANG], 1));
        assert!(!position.admits(&[SOL_GANG, GIRL_GANG, PIGGY_GANG, 3], 1));
        assert!(!position.admits(&[3, GIRL_GANG, PIGGY_GANG], 1));
    }

    /// Only a claim that adds entries adds a range. `claim_entries` refuses
    /// a claim without an NFT before it gets here.
    #[test]
    fn a_claim_without_an_nft_gains_no_range() {
        let mut position = opened();
        position.enter(&[SOL_GANG], CAP, BONUS, 0).unwrap();
        let before = position.clone();

        let entered = position.enter(&[], CAP, BONUS, 7).unwrap();

        assert_eq!(
            entered,
            Entered {
                range: EntryRange { start: 7, count: 0 },
                bonus_entries: 0
            }
        );
        assert_eq!(position, before);
        assert!(!position.holds_entry(7));
    }

    /// A range is where the raffle's entries ended, wherever that is: the
    /// last index a raffle can have is held like any other.
    #[test]
    fn a_range_can_end_at_the_last_index_there_is() {
        let mut position = opened();

        let entered = position
            .enter(&[SOL_GANG; 2], CAP, BONUS, u32::MAX - 1)
            .unwrap();

        assert_eq!(entered.range.start, u32::MAX - 1);
        assert!(position.holds_entry(u32::MAX - 1) && position.holds_entry(u32::MAX));
        assert!(!position.holds_entry(u32::MAX - 2) && !position.holds_entry(0));
    }

    // The Full Gang bonus.

    /// Spec D2: a wallet that enters an NFT of each of the three collections
    /// has the Full Gang set, and its bonus on top of the entries of its
    /// NFTs. The claim that brings the last collection adds the bonus to its
    /// own range, after the entries of its NFTs.
    #[test]
    fn the_claim_that_completes_the_set_adds_the_bonus() {
        // The set in one claim: three entries and the bonus, one range.
        let mut position = opened();
        let entered = position
            .enter(&[SOL_GANG, GIRL_GANG, PIGGY_GANG], CAP, BONUS, 40)
            .unwrap();

        let range = EntryRange {
            start: 40,
            count: 3 + BONUS,
        };
        assert_eq!(
            entered,
            Entered {
                range,
                bonus_entries: BONUS
            }
        );
        assert_eq!(
            position,
            EntryPosition {
                entries_claimed: 3,
                collections_seen: FULL_GANG,
                bonus_awarded: true,
                range_count: 1,
                ranges: {
                    let mut ranges = [EntryRange::default(); MAX_ENTRY_RANGES];
                    ranges[0] = range;
                    ranges
                },
                ..opened()
            }
        );
        // The cap counts the NFTs' entries, and the bonus is on top of it.
        assert_eq!(position.allowance(CAP), CAP - 3);
        assert!(position.holds_entry(45) && !position.holds_entry(46));
    }

    /// Spec E-E7: the set comes together across claims, in any order of the
    /// collections and however the NFTs are cut into claims. The claim with
    /// the last collection adds the bonus, and no claim before it or after
    /// it does: a wallet has the bonus once.
    #[test]
    fn the_set_completes_across_claims_and_the_bonus_is_added_once() {
        for order in orders(&[SOL_GANG, GIRL_GANG, PIGGY_GANG]) {
            // A claim for each collection, with two NFTs of the first.
            let mut position = opened();
            let first = position.enter(&[order[0]; 2], CAP, BONUS, 0).unwrap();
            let second = position.enter(&[order[1]], CAP, BONUS, 10).unwrap();
            assert_eq!((first.bonus_entries, second.bonus_entries), (0, 0));
            assert!(!position.bonus_awarded);
            assert_ne!(position.collections_seen, FULL_GANG);

            let third = position.enter(&[order[2]], CAP, BONUS, 20).unwrap();
            assert_eq!(
                third,
                Entered {
                    range: EntryRange {
                        start: 20,
                        count: 1 + BONUS
                    },
                    bonus_entries: BONUS
                },
                "{order:?}"
            );
            assert_eq!(
                (position.entries_claimed, position.bonus_awarded),
                (4, true)
            );
            assert_eq!(entries_held(&position), 4 + u32::from(BONUS));

            // Nothing after it adds a second: not more of one collection,
            // and not the whole set again.
            for (claim, start) in [(vec![order[0]], 30), (claim_of([1, 1, 1]), 40)] {
                let later = position.enter(&claim, CAP, BONUS, start).unwrap();
                assert_eq!(later.bonus_entries, 0);
                assert_eq!(usize::from(later.range.count), claim.len());
            }
            assert_eq!(position.entries_claimed, 8);
            assert_eq!(entries_held(&position), 8 + u32::from(BONUS));

            // Two collections in the first claim, or in the last.
            let mut position = opened();
            position.enter(&order[..2], CAP, BONUS, 0).unwrap();
            assert!(!position.bonus_awarded);
            let last = position.enter(&order[2..], CAP, BONUS, 2).unwrap();
            assert_eq!((last.range.count, last.bonus_entries), (1 + BONUS, BONUS));

            let mut position = opened();
            position.enter(&order[..1], CAP, BONUS, 0).unwrap();
            let last = position.enter(&order[1..], CAP, BONUS, 1).unwrap();
            assert_eq!((last.range.count, last.bonus_entries), (2 + BONUS, BONUS));
        }
    }

    /// Spec E-E15: the set is what a wallet entered, and not what it holds.
    /// A position knows the NFTs that a claim brought, and nothing else: two
    /// collections, however many NFTs of them, are no set. The first NFT of
    /// the third makes it one.
    #[test]
    fn two_collections_are_no_set_however_many_nfts_they_are() {
        for missing in [SOL_GANG, GIRL_GANG, PIGGY_GANG] {
            let mut entered = [4, 4, 4];
            entered[usize::from(missing)] = 0;
            let mut position = opened();

            let two = position.enter(&claim_of(entered), CAP, BONUS, 0).unwrap();

            assert_eq!((two.range.count, two.bonus_entries), (8, 0));
            assert_eq!(position.collections_seen, FULL_GANG & !(1 << missing));
            assert!(!position.bonus_awarded);
            // More of the two change nothing about it.
            let more = position.enter(&claim_of(entered)[..1], CAP, BONUS, 8);
            assert_eq!(more.unwrap().bonus_entries, 0);
            assert!(!position.bonus_awarded);

            let third = position.enter(&[missing], CAP, BONUS, 9).unwrap();
            assert_eq!((third.range.count, third.bonus_entries), (1 + BONUS, BONUS));
            assert!(position.bonus_awarded);
        }
    }

    /// Spec E-E16: a wallet at its cap still completes the set. The NFTs
    /// that complete it are entered past the cap, each for the set and for
    /// no entry of its own, and the claim's range is the bonus alone. The
    /// cap's count stays where it was.
    #[test]
    fn a_wallet_at_the_cap_completes_the_set_for_the_bonus_alone() {
        // The cap filled with one collection: the other two complete it.
        let mut position = opened();
        position.enter(&[SOL_GANG; 10], CAP, BONUS, 0).unwrap();
        assert_eq!(position.allowance(CAP), 0);
        let at_the_cap = position.clone();

        for completing in orders(&[GIRL_GANG, PIGGY_GANG]) {
            let mut position = at_the_cap.clone();
            assert!(position.admits(&completing, CAP));
            let entered = position.enter(&completing, CAP, BONUS, 70).unwrap();

            let bonus = EntryRange {
                start: 70,
                count: BONUS,
            };
            assert_eq!(
                entered,
                Entered {
                    range: bonus,
                    bonus_entries: BONUS
                }
            );
            assert_eq!(
                position,
                EntryPosition {
                    collections_seen: FULL_GANG,
                    bonus_awarded: true,
                    range_count: 2,
                    ranges: {
                        let mut ranges = at_the_cap.ranges;
                        ranges[1] = bonus;
                        ranges
                    },
                    ..at_the_cap.clone()
                }
            );
            assert_eq!(position.entries_claimed, CAP);
            assert_eq!(entries_held(&position), u32::from(CAP + BONUS));
            // And nothing after it: the set is complete, and the cap full.
            for more in [
                vec![SOL_GANG],
                vec![GIRL_GANG],
                vec![PIGGY_GANG],
                vec![GIRL_GANG, PIGGY_GANG],
                claim_of([1, 1, 1]),
            ] {
                assert!(!position.admits(&more, CAP), "{more:?}");
            }
        }

        // The cap filled with two collections: one NFT of the third.
        let mut position = opened();
        position.enter(&claim_of([5, 0, 5]), CAP, BONUS, 0).unwrap();
        let entered = position.enter(&[GIRL_GANG], CAP, BONUS, 10).unwrap();
        assert_eq!((entered.range.count, entered.bonus_entries), (BONUS, BONUS));
        assert_eq!(
            (position.entries_claimed, position.bonus_awarded),
            (CAP, true)
        );
    }

    /// Past the allowance a claim is taken only for the bonus (spec E-E1,
    /// E-E16): it has to complete the set, and each NFT past the allowance
    /// has to be needed for that. A claim that leaves the set short is past
    /// the cap like any other, and so is one with an NFT to spare. Each
    /// fails whole, and leaves the position as it was.
    #[test]
    fn past_the_allowance_a_claim_has_to_complete_the_set_and_no_more() {
        let mut position = opened();
        position.enter(&[SOL_GANG; 10], CAP, BONUS, 0).unwrap();
        let before = position.clone();

        for refused in [
            // One of the two that are missing: the set stays short.
            vec![GIRL_GANG],
            vec![PIGGY_GANG],
            // Both, and one to spare: of a collection that the claim
            // already brings, or of the one that the wallet has entered.
            vec![GIRL_GANG, GIRL_GANG, PIGGY_GANG],
            vec![GIRL_GANG, PIGGY_GANG, PIGGY_GANG],
            vec![SOL_GANG, GIRL_GANG, PIGGY_GANG],
            vec![GIRL_GANG, PIGGY_GANG, SOL_GANG],
            // Two of one, which complete nothing.
            vec![GIRL_GANG, GIRL_GANG],
        ] {
            assert!(!position.admits(&refused, CAP), "{refused:?}");
            assert_error(
                position.enter(&refused, CAP, BONUS, 10),
                RaffleError::EntryCapExceeded,
            );
            assert_eq!(position, before, "{refused:?}");
        }
    }

    /// A claim can use up the allowance and complete the set in one: as many
    /// of its NFTs as the allowance has left are entries, and the ones that
    /// complete the set come on top of them. Which NFT stands where in the
    /// claim makes no difference.
    #[test]
    fn a_claim_fills_the_allowance_and_completes_the_set_past_it() {
        let mut eight = opened();
        eight.enter(&[SOL_GANG; 8], CAP, BONUS, 0).unwrap();

        // Two more of the collection it has entered, and one of each other:
        // two entries, two for the set, and the bonus.
        for claim in orders(&[SOL_GANG, SOL_GANG, GIRL_GANG, PIGGY_GANG]) {
            let mut position = eight.clone();
            let entered = position.enter(&claim, CAP, BONUS, 8).unwrap();
            assert_eq!(
                entered,
                Entered {
                    range: EntryRange {
                        start: 8,
                        count: 2 + BONUS
                    },
                    bonus_entries: BONUS
                },
                "{claim:?}"
            );
            assert_eq!(
                (position.entries_claimed, position.collections_seen),
                (CAP, FULL_GANG)
            );
            assert!(position.bonus_awarded);
        }

        // The allowance can go to the collections that complete the set
        // too: two NFTs of one of them, and one of the other past it.
        for claim in orders(&[GIRL_GANG, GIRL_GANG, PIGGY_GANG]) {
            let mut position = eight.clone();
            let entered = position.enter(&claim, CAP, BONUS, 8).unwrap();
            assert_eq!((entered.range.count, entered.bonus_entries), (5, BONUS));
        }
        // Just the two of them: both are entries, within the allowance.
        let mut position = eight.clone();
        let entered = position
            .enter(&[GIRL_GANG, PIGGY_GANG], CAP, BONUS, 8)
            .unwrap();
        assert_eq!((entered.range.count, entered.bonus_entries), (5, BONUS));
        assert_eq!(position.entries_claimed, CAP);

        // One NFT more than that is one to spare, wherever it stands.
        for spare in [
            claim_of([3, 1, 1]),
            claim_of([2, 2, 1]),
            claim_of([0, 2, 2]),
            claim_of([1, 3, 1]),
        ] {
            for claim in orders(&spare) {
                assert!(!eight.admits(&claim, CAP), "{claim:?}");
            }
        }
        // And the allowance with one NFT more, which completes nothing.
        assert!(!eight.admits(&claim_of([2, 1, 0]), CAP));
        assert!(eight.admits(&claim_of([1, 1, 0]), CAP));
    }

    /// A row of the spec's worked examples (§5): what the wallet holds, the
    /// NFTs of each collection in each of its claims, and the row's
    /// "Per-NFT", "Bonus" and "Total".
    struct Example {
        wallet_holds: &'static str,
        claims: &'static [[usize; MEMBERSHIP_RULE_COUNT]],
        per_nft: u8,
        bonus: u8,
        total: u32,
    }

    /// The spec's worked examples (§5), under its cap of 10 and its bonus of
    /// 3: what a wallet enters in each, claim by claim, and the per-NFT
    /// entries, the bonus and the total it then has. The `claim` tests run
    /// the same rows through the program.
    #[test]
    fn the_specs_worked_examples_add_up() {
        let examples = [
            Example {
                wallet_holds: "3 SOL Gang",
                claims: &[[3, 0, 0]],
                per_nft: 3,
                bonus: 0,
                total: 3,
            },
            // The service picks the first ten of the 200.
            Example {
                wallet_holds: "200 Piggy Gang",
                claims: &[[0, 0, 6], [0, 0, 4]],
                per_nft: 10,
                bonus: 0,
                total: 10,
            },
            Example {
                wallet_holds: "4 SOL + 3 Girl + 2 Gang",
                claims: &[[4, 2, 0], [0, 1, 2]],
                per_nft: 9,
                bonus: 3,
                total: 12,
            },
            // The first ten in mint order are SOL Gang's here, and a pig of
            // each other collection completes the set.
            Example {
                wallet_holds: "120 SOL + 40 Girl + 40 Gang",
                claims: &[[6, 0, 0], [4, 1, 1]],
                per_nft: 10,
                bonus: 3,
                total: 13,
            },
            Example {
                wallet_holds: "10 SOL entered, then buys 1 Girl + 1 Gang",
                claims: &[[6, 0, 0], [4, 0, 0], [0, 1, 1]],
                per_nft: 10,
                bonus: 3,
                total: 13,
            },
            // The three that their seller entered never reach a position:
            // their receipts refuse them.
            Example {
                wallet_holds: "10 pigs, 3 already used by seller",
                claims: &[[4, 0, 0], [3, 0, 0]],
                per_nft: 7,
                bonus: 0,
                total: 7,
            },
        ];

        for example in examples {
            let wallet_holds = example.wallet_holds;
            let mut position = opened();
            let (mut start, mut bonus_entries) = (0, 0);
            for nfts in example.claims {
                let entered = position.enter(&claim_of(*nfts), CAP, BONUS, start).unwrap();
                start += u32::from(entered.range.count);
                bonus_entries += entered.bonus_entries;
            }

            assert_eq!(position.entries_claimed, example.per_nft, "{wallet_holds}");
            assert_eq!(bonus_entries, example.bonus, "{wallet_holds}");
            assert_eq!(position.bonus_awarded, example.bonus > 0, "{wallet_holds}");
            assert_eq!(entries_held(&position), example.total, "{wallet_holds}");
            assert_eq!(start, example.total, "{wallet_holds}");
            assert_eq!(
                position.ranges().len(),
                example.claims.len(),
                "{wallet_holds}"
            );
        }
        // A wallet holds 13 entries at the most: the cap and the bonus.
        assert_eq!(u32::from(CAP + BONUS), 13);
    }

    /// The bonus is the raffle's own, whatever it is, and comes on top of
    /// any cap: a GM raffle's cap of one too. A raffle whose bonus is zero
    /// still has a set to complete, which then adds nothing, and at the cap
    /// no range.
    #[test]
    fn the_bonus_is_the_raffles_own_on_top_of_any_cap() {
        for bonus in [0, 1, BONUS, 5, u8::MAX - CAP] {
            let mut position = opened();
            let entered = position.enter(&claim_of([1, 1, 1]), CAP, bonus, 0).unwrap();
            assert_eq!(
                (entered.range.count, entered.bonus_entries),
                (3 + bonus, bonus)
            );
            assert!(position.bonus_awarded);
        }

        // A cap of one: the wallet's one entry, and the bonus with it or
        // after it.
        let mut position = opened();
        let entered = position.enter(&claim_of([1, 1, 1]), 1, BONUS, 0).unwrap();
        assert_eq!(
            (entered.range.count, entered.bonus_entries),
            (1 + BONUS, BONUS)
        );
        assert_eq!((position.entries_claimed, position.allowance(1)), (1, 0));
        let mut position = opened();
        position.enter(&[PIGGY_GANG], 1, BONUS, 0).unwrap();
        assert_error(
            position.enter(&[SOL_GANG], 1, BONUS, 1),
            RaffleError::EntryCapExceeded,
        );
        let entered = position.enter(&[SOL_GANG, GIRL_GANG], 1, BONUS, 1).unwrap();
        assert_eq!((entered.range.count, entered.bonus_entries), (BONUS, BONUS));
        assert_eq!(entries_held(&position), 1 + u32::from(BONUS));

        // A bonus of zero, completed at the cap: the set is marked, and the
        // claim adds no entry and no range.
        let mut position = opened();
        position.enter(&[SOL_GANG; 10], CAP, 0, 0).unwrap();
        let entered = position
            .enter(&[GIRL_GANG, PIGGY_GANG], CAP, 0, 10)
            .unwrap();
        assert_eq!(
            entered,
            Entered {
                range: EntryRange {
                    start: 10,
                    count: 0
                },
                bonus_entries: 0
            }
        );
        assert_eq!(
            (position.collections_seen, position.bonus_awarded),
            (FULL_GANG, true)
        );
        assert_eq!(position.ranges().len(), 1);
    }

    /// `Config` keeps a cap and a bonus within what one range counts, and a
    /// raffle's cap is at most its config's. A position that was given a cap
    /// and a bonus past that refuses the claim whose range they don't fit,
    /// and stays as it was.
    #[test]
    fn a_cap_and_a_bonus_past_one_range_refuse_the_claim() {
        let all: Vec<u8> = [vec![SOL_GANG; 253], vec![GIRL_GANG, PIGGY_GANG]].concat();
        let mut position = opened();

        assert_error(
            position.enter(&all, u8::MAX, 1, 0),
            RaffleError::InvalidFullGangBonus,
        );
        assert_eq!(position, opened());

        let entered = position.enter(&all, u8::MAX, 0, 0).unwrap();
        assert_eq!(entered.range.count, u8::MAX);
    }

    /// The bonus is evaluated with every claim, against the set and the
    /// flag (spec E-E7), so a position that has the set without the bonus
    /// gets it with its wallet's next claim. No claim leaves a position that
    /// way, and none could at the cap, where no claim fits: the build before
    /// the bonus kept the set and added nothing, and no cluster ran it
    /// (`deployments.json`).
    #[test]
    fn a_position_with_the_set_and_no_bonus_gets_it_with_its_next_claim() {
        let without_the_bonus = |entries: usize| {
            let mut position = opened();
            position
                .enter(&vec![SOL_GANG; entries], CAP, BONUS, 0)
                .unwrap();
            position.collections_seen = FULL_GANG;
            assert!(!position.bonus_awarded);
            position
        };

        let mut under_the_cap = without_the_bonus(3);
        let entered = under_the_cap.enter(&[SOL_GANG], CAP, BONUS, 3).unwrap();
        assert_eq!(
            entered,
            Entered {
                range: EntryRange {
                    start: 3,
                    count: 1 + BONUS
                },
                bonus_entries: BONUS
            }
        );
        assert!(under_the_cap.bonus_awarded);
        // And once: the claim after it adds its entry alone.
        let entered = under_the_cap.enter(&[GIRL_GANG], CAP, BONUS, 7).unwrap();
        assert_eq!((entered.range.count, entered.bonus_entries), (1, 0));

        let at_the_cap = without_the_bonus(10);
        for claim in [
            vec![],
            vec![SOL_GANG],
            vec![GIRL_GANG, PIGGY_GANG],
            claim_of([1, 1, 1]),
        ] {
            let mut position = at_the_cap.clone();
            let entered = position.enter(&claim, CAP, BONUS, 10);
            if claim.is_empty() {
                // The one claim that fits is the one without an NFT, which
                // `claim_entries` refuses before it gets here.
                assert_eq!(entered.unwrap().bonus_entries, BONUS);
            } else {
                assert_error(entered, RaffleError::EntryCapExceeded);
                assert_eq!(position, at_the_cap);
            }
        }
    }

    /// The rule of [`EntryPosition::admits`], as the claim spike had it
    /// (PIG-133 §6), NFT by NFT: an NFT is an entry while the allowance
    /// lasts, and past it an NFT has to be of a collection that nothing
    /// before it brought. Here a claim's NFTs come in the order that suits
    /// them best, the ones past the allowance last, and the claim has to
    /// leave the set complete.
    fn fits_in_some_order(
        position: &EntryPosition,
        nfts: [usize; MEMBERSHIP_RULE_COUNT],
        entry_cap: u8,
    ) -> bool {
        let allowance = usize::from(position.allowance(entry_cap));
        let all: usize = nfts.iter().sum();
        if all <= allowance {
            return true;
        }
        let past = all - allowance;
        // Every choice of the collections that the last NFTs are of.
        (0_u8..1 << MEMBERSHIP_RULE_COUNT).any(|last| {
            if usize::try_from(last.count_ones()).unwrap() != past {
                return false;
            }
            let mut seen = position.collections_seen;
            for (rule_index, &brought) in nfts.iter().enumerate() {
                let is_last = last & (1 << rule_index) != 0;
                if is_last && brought == 0 {
                    return false;
                }
                // The ones before the last: entries, which set their bits.
                if brought > usize::from(is_last) {
                    seen |= 1 << rule_index;
                }
            }
            // The last ones: each of a collection that nothing brought yet.
            for rule_index in 0..MEMBERSHIP_RULE_COUNT {
                if last & (1 << rule_index) != 0 {
                    if seen & (1 << rule_index) != 0 {
                        return false;
                    }
                    seen |= 1 << rule_index;
                }
            }
            seen == FULL_GANG && !position.bonus_awarded
        })
    }

    /// Every position that claims can lead to under every cap `Config` may
    /// hold, and on each of them every claim of up to four NFTs more than
    /// the cap, in every mix of the three collections: a wallet's first
    /// claim of a whole cap among them, and of a cap with the two that
    /// complete the set. A claim of more NFTs than that fails by its length.
    ///
    /// A claim fits exactly when the spike's rule takes it in some order and
    /// it leaves no set short. One that fits is entered: the cap holds, the
    /// bonus is added exactly when the set becomes complete, the ranges hold
    /// the entries and the bonus and nothing else, and no position runs out
    /// of ranges. One that doesn't fit leaves the position as it was.
    #[test]
    fn every_claim_on_every_position_keeps_the_cap_the_bonus_and_the_ranges() {
        // The claims under `cap`, by their NFTs of each collection.
        let claims_under = |cap: u8| -> Vec<[usize; 3]> {
            let most = usize::from(cap) + 4;
            let mut claims = Vec::new();
            for sol in 0..=most {
                for girl in 0..=most - sol {
                    for pig in 0..=most - sol - girl {
                        claims.push([sol, girl, pig]);
                    }
                }
            }
            claims
        };
        let state = |position: &EntryPosition| {
            (
                position.entries_claimed,
                position.collections_seen,
                position.bonus_awarded,
                position.range_count,
            )
        };

        for cap in 1..=MAX_ENTRY_CAP {
            let claims = claims_under(cap);
            let mut reached = vec![opened()];
            let mut seen = std::collections::BTreeSet::from([state(&opened())]);
            let (mut entered_claims, mut refused_claims) = (0_u32, 0_u32);
            while let Some(position) = reached.pop() {
                let held = entries_held(&position);
                for nfts in &claims {
                    let claim = claim_of(*nfts);
                    let fits = fits_in_some_order(&position, *nfts, cap);
                    assert_eq!(
                        position.admits(&claim, cap),
                        fits,
                        "{nfts:?} on {position:?}"
                    );
                    let mut after = position.clone();
                    let entered = after.enter(&claim, cap, BONUS, held);
                    if !fits {
                        assert_error(entered, RaffleError::EntryCapExceeded);
                        assert_eq!(after, position);
                        refused_claims += 1;
                        continue;
                    }
                    let entered = entered.unwrap();
                    entered_claims += 1;

                    // The entries of the NFTs: all of them, or what the
                    // allowance had left.
                    let all = u8::try_from(claim.len()).unwrap();
                    let entries = all.min(position.allowance(cap));
                    assert_eq!(after.entries_claimed, position.entries_claimed + entries);
                    assert!(after.entries_claimed <= cap);
                    // The bonus: once, with the claim that completes the
                    // set, and with every claim that goes past the cap.
                    let completes = after.collections_seen == FULL_GANG && !position.bonus_awarded;
                    assert_eq!(entered.bonus_entries, if completes { BONUS } else { 0 });
                    assert_eq!(after.bonus_awarded, position.bonus_awarded || completes);
                    assert_eq!(after.bonus_awarded, after.collections_seen == FULL_GANG);
                    assert!(all == entries || completes, "{nfts:?} on {position:?}");
                    // No more than two NFTs past the cap.
                    assert!(all - entries <= 2, "{nfts:?} on {position:?}");
                    // The range: the entries and the bonus, at the end of
                    // what the raffle had.
                    assert_eq!(
                        entered.range,
                        EntryRange {
                            start: held,
                            count: entries + entered.bonus_entries
                        }
                    );
                    let gained = usize::from(entered.range.count > 0);
                    assert_eq!(after.ranges().len(), position.ranges().len() + gained);
                    assert_eq!(
                        entries_held(&after),
                        u32::from(after.entries_claimed)
                            + if after.bonus_awarded {
                                u32::from(BONUS)
                            } else {
                                0
                            }
                    );
                    assert!(entries_held(&after) <= u32::from(cap + BONUS));

                    if seen.insert(state(&after)) {
                        reached.push(after);
                    }
                }
            }
            // Both happen under every cap, and a position is reached that
            // has used every range it could need.
            assert!(entered_claims > 0 && refused_claims > 0, "{cap}");
            let most_ranges = seen.iter().map(|state| state.3).max().unwrap();
            assert_eq!(most_ranges, cap + 1, "{cap}");
            // A whole cap of one collection in a wallet's first claim, and
            // the bonus with the cap in one claim, are among the positions.
            assert!(seen.contains(&(cap, 0b001, false, 1)), "{cap}");
            assert!(seen.contains(&(cap, FULL_GANG, true, 1)), "{cap}");
        }
        assert_eq!(usize::from(MAX_ENTRY_CAP) + 1, MAX_ENTRY_RANGES);
    }

    /// The order of a claim's NFTs changes nothing of what a position gains
    /// from it: the same claim in every order, on positions short of the
    /// cap, at it, and with one or two collections to go.
    #[test]
    fn the_order_of_a_claims_nfts_makes_no_difference() {
        let mut positions = vec![opened()];
        for claimed in [
            claim_of([3, 0, 0]),
            claim_of([4, 4, 0]),
            claim_of([10, 0, 0]),
        ] {
            let mut position = opened();
            position.enter(&claimed, CAP, BONUS, 0).unwrap();
            positions.push(position);
        }

        for position in &positions {
            for nfts in [
                [1, 1, 1],
                [2, 1, 1],
                [1, 2, 1],
                [0, 1, 1],
                [0, 0, 1],
                [3, 2, 1],
                [0, 2, 2],
            ] {
                let mut results = orders(&claim_of(nfts)).into_iter().map(|claim| {
                    let mut after = position.clone();
                    let entered = after.enter(&claim, CAP, BONUS, 100).ok();
                    (entered, after)
                });
                let first = results.next().unwrap();
                assert!(results.all(|result| result == first), "{nfts:?}");
            }
        }
    }

    // Fuzzing (docs/security.md, section 9): wallets' claims in one raffle,
    // made up at random, run through `admits` and `enter` as `claim_entries`
    // runs them. Whatever the claims, each enters whole or not at all, in
    // any order of its NFTs, no wallet passes its cap or has the bonus twice,
    // and the ranges of all the positions hold every entry index below the
    // raffle's total once: what the draw relies on (spec E-D6).

    /// One claim of a wallet's, as a byte per NFT: mostly the place of one
    /// of the three rules, and now and then a byte that names none.
    fn any_claim() -> impl Strategy<Value = (usize, Vec<u8>)> {
        let rule_index = prop_oneof![12 => 0_u8..3, 1 => Just(3_u8), 1 => any::<u8>()];
        (0..4_usize, prop::collection::vec(rule_index, 1..=14))
    }

    /// `rule_indexes` as `claim_entries` takes them on `position`, in a
    /// raffle whose cap is `cap`, whose bonus is `bonus` and that has handed
    /// out `total` entries: `admits` before any NFT is read, then an index
    /// that names no rule refused as the handler's loop reaches it, then
    /// `enter`. What the claim gained, or the number of its error.
    fn run_claim(
        position: &mut EntryPosition,
        rule_indexes: &[u8],
        (cap, bonus): (u8, u8),
        total: u32,
    ) -> std::result::Result<Entered, u32> {
        if !position.admits(rule_indexes, cap) {
            return Err(u32::from(RaffleError::EntryCapExceeded));
        }
        if rule_indexes
            .iter()
            .any(|&rule_index| usize::from(rule_index) >= MEMBERSHIP_RULE_COUNT)
        {
            return Err(u32::from(RaffleError::InvalidRuleIndex));
        }
        error_number(position.enter(rule_indexes, cap, bonus, total))
    }

    /// Spec E-E1, E-E7 and E-E16, and the draw's partition of the entries
    /// (spec E-D6), whatever claims the wallets send in whatever order.
    #[test]
    fn any_claims_keep_the_cap_the_bonus_and_the_draws_partition() {
        let raffle = (1..=MAX_ENTRY_CAP).prop_flat_map(|cap| (Just(cap), 0..=u8::MAX - cap));
        proptest!(
            fuzz_config(2_048),
            |((cap, bonus) in raffle, claims in prop::collection::vec(any_claim(), 1..=16))| {
                let mut positions: Vec<EntryPosition> = (0..4).map(|_| opened()).collect();
                let mut nfts_entered = [0_usize; 4];
                let mut bonuses = [0_u8; 4];
                let mut total = 0_u32;

                for (wallet, rule_indexes) in claims {
                    let before = positions[wallet].clone();
                    let mut after = before.clone();
                    let result = run_claim(&mut after, &rule_indexes, (cap, bonus), total);

                    // The same NFTs in another order: the same answer, and
                    // the same position.
                    for order in [
                        rule_indexes.iter().rev().copied().collect::<Vec<_>>(),
                        {
                            let mut sorted = rule_indexes.clone();
                            sorted.sort_unstable();
                            sorted
                        },
                    ] {
                        let mut other = before.clone();
                        let answer = run_claim(&mut other, &order, (cap, bonus), total);
                        prop_assert_eq!(&answer, &result);
                        prop_assert_eq!(&other, &after);
                    }

                    let Ok(entered) = result else {
                        // Whole or not at all.
                        prop_assert_eq!(&after, &before);
                        continue;
                    };
                    // The entries are the NFTs within the allowance, the
                    // bonus is on top where the claim completes the set, and
                    // a claim past the allowance is the one that does.
                    let allowance = cap - before.entries_claimed;
                    let entries = rule_indexes.len().min(usize::from(allowance));
                    let collections = rule_indexes.iter().fold(0_u8, |bits, &rule| bits | (1 << rule));
                    let completes =
                        !before.bonus_awarded && before.collections_seen | collections == FULL_GANG;
                    prop_assert!(rule_indexes.len() <= entries || completes);
                    prop_assert_eq!(entered.bonus_entries, if completes { bonus } else { 0 });
                    prop_assert_eq!(usize::from(entered.range.count), entries + usize::from(entered.bonus_entries));
                    prop_assert_eq!(entered.range.start, total);

                    total += u32::from(entered.range.count);
                    nfts_entered[wallet] += rule_indexes.len();
                    bonuses[wallet] += u8::from(entered.bonus_entries > 0);
                    prop_assert!(after.entries_claimed <= cap);
                    prop_assert!(nfts_entered[wallet] <= usize::from(cap) + 2);
                    prop_assert!(bonuses[wallet] <= 1);
                    positions[wallet] = after;
                }

                // Each entry index below the total is one position's, and
                // none past it is anybody's.
                for index in 0..total + 3 {
                    let holders = positions.iter().filter(|position| position.holds_entry(index)).count();
                    prop_assert_eq!(holders, usize::from(index < total), "index {}", index);
                }
            }
        );
    }
}
