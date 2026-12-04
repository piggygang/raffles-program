use {
    crate::{
        constants::{MAX_ENTRY_RANGES, MEMBERSHIP_RULE_COUNT, POSITION_SEED},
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
    /// doesn't count.
    pub entries_claimed: u8,
    /// Bit `i` is set once an NFT of membership rule `i` is entered. All of
    /// them is the Full Gang set.
    pub collections_seen: u8,
    /// The Full Gang bonus was added. It is added once.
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

    /// How many NFTs the wallet can still enter under `entry_cap`, the
    /// raffle's own: its allowance. The cap counts the entries this wallet
    /// claimed, and not the NFTs it holds (spec E-E2).
    pub fn allowance(&self, entry_cap: u8) -> u8 {
        entry_cap.saturating_sub(self.entries_claimed)
    }

    /// Whether a claim of `nfts` NFTs fits the wallet's allowance under
    /// `entry_cap` (spec E-E1).
    pub fn admits(&self, nfts: usize, entry_cap: u8) -> bool {
        nfts <= usize::from(self.allowance(entry_cap))
    }

    /// Enters the NFTs of one claim: one for each of `rule_indexes`, which
    /// is the place of the membership rule that the NFT was claimed under.
    /// `entry_cap` is the raffle's, and `start` its `total_entries`: the
    /// first index that nobody holds yet.
    ///
    /// Each NFT is an entry, and sets its rule's bit in `collections_seen`.
    /// The entries are one range from `start`, which the position gains and
    /// this returns. A claim without an NFT gains none.
    ///
    /// A claim enters whole or not at all (spec E-E1): with more NFTs than
    /// the wallet's allowance it fails, and nothing of it is cut down to
    /// fit. The position is then as it was.
    pub fn enter(&mut self, rule_indexes: &[u8], entry_cap: u8, start: u32) -> Result<EntryRange> {
        require!(
            self.admits(rule_indexes.len(), entry_cap),
            RaffleError::EntryCapExceeded
        );
        // Within the allowance, which is a `u8`.
        let count = u8::try_from(rule_indexes.len()).map_err(|_| RaffleError::EntryCapExceeded)?;
        let mut collections = 0_u8;
        for &rule_index in rule_indexes {
            require!(
                usize::from(rule_index) < MEMBERSHIP_RULE_COUNT,
                RaffleError::InvalidRuleIndex
            );
            collections |= 1 << rule_index;
        }

        let range = EntryRange { start, count };
        if count > 0 {
            // `MAX_ENTRY_CAP` keeps a position from running out of ranges:
            // each one holds an entry of the cap. A raffle with a higher cap
            // would run out here, with its wallets past what a position
            // holds.
            let free = self
                .ranges
                .get_mut(usize::from(self.range_count))
                .ok_or(RaffleError::EntryCapExceeded)?;
            *free = range;
            self.range_count = self.range_count.saturating_add(1);
        }
        // At most the cap, as checked above.
        self.entries_claimed = self.entries_claimed.saturating_add(count);
        self.collections_seen |= collections;
        Ok(range)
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
            state::testing::{assert_error, assert_layout, assert_record, field, key},
        },
    };

    /// The places of the three membership rules.
    const SOL_GANG: u8 = 0;
    const GIRL_GANG: u8 = 1;
    const PIGGY_GANG: u8 = 2;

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
        entered.enter(&[SOL_GANG], MAX_ENTRY_CAP, 0).unwrap();
        assert!(!entered.is_blank());
    }

    // Entering a claim's NFTs.

    #[test]
    fn a_claim_gains_one_range_with_an_entry_for_each_nft() {
        let mut position = opened();

        // The raffle had 40 entries: the wallet gains 40, 41 and 42.
        let range = position
            .enter(&[SOL_GANG, SOL_GANG, GIRL_GANG], MAX_ENTRY_CAP, 40)
            .unwrap();

        assert_eq!(
            range,
            EntryRange {
                start: 40,
                count: 3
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
            position.enter(&[SOL_GANG, GIRL_GANG], 10, 5).unwrap(),
            position.enter(&[PIGGY_GANG], 10, 20).unwrap(),
            position.enter(&[SOL_GANG; 4], 10, 100).unwrap(),
        ];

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
        assert_eq!(position.allowance(10), 3);
        for index in [5, 6, 20, 100, 103] {
            assert!(position.holds_entry(index), "{index}");
        }
        for index in [0, 4, 7, 19, 21, 99, 104, u32::MAX] {
            assert!(!position.holds_entry(index), "{index}");
        }
    }

    /// Spec E-E1: a claim with more NFTs than the wallet's allowance fails
    /// whole. Nothing of it is entered, not even the NFTs that would have
    /// fit, and one that fits the allowance to the last entry passes.
    #[test]
    fn a_claim_past_the_allowance_fails_whole() {
        for cap in 1..=MAX_ENTRY_CAP {
            for claimed in 0..=cap {
                let mut position = opened();
                position
                    .enter(&vec![SOL_GANG; usize::from(claimed)], cap, 0)
                    .unwrap();
                let allowance = cap - claimed;
                assert_eq!(position.allowance(cap), allowance, "{claimed} of {cap}");
                let before = position.clone();

                // One too many, and far too many.
                for too_many in [usize::from(allowance) + 1, 255, 256, 1_232] {
                    assert!(!position.admits(too_many, cap));
                    assert_error(
                        position.enter(&vec![GIRL_GANG; too_many], cap, 500),
                        RaffleError::EntryCapExceeded,
                    );
                    assert_eq!(position, before, "{claimed} of {cap}, and {too_many}");
                }

                assert!(position.admits(usize::from(allowance), cap));
                let range = position
                    .enter(&vec![GIRL_GANG; usize::from(allowance)], cap, 500)
                    .unwrap();
                assert_eq!(range.count, allowance, "{claimed} of {cap}");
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

        position.enter(&[SOL_GANG; 6], 10, 0).unwrap();
        assert_error(
            position.enter(&[SOL_GANG; 5], 10, 6),
            RaffleError::EntryCapExceeded,
        );
        position.enter(&[SOL_GANG; 3], 10, 6).unwrap();
        assert_error(
            position.enter(&[SOL_GANG; 2], 10, 9),
            RaffleError::EntryCapExceeded,
        );
        position.enter(&[SOL_GANG], 10, 9).unwrap();
        assert_eq!((position.entries_claimed, position.allowance(10)), (10, 0));

        // At the cap nothing more is entered: not one NFT, and not one of a
        // collection the wallet hasn't entered. That one is PIG-145's (spec
        // E-E16).
        for rule_index in [SOL_GANG, GIRL_GANG, PIGGY_GANG] {
            assert_error(
                position.enter(&[rule_index], 10, 10),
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
        position.enter(&[SOL_GANG; 4], 10, 0).unwrap();

        assert_eq!(position.allowance(10), 6);
        assert_eq!(position.allowance(4), 0);
        assert_eq!(position.allowance(3), 0);
        assert_eq!(position.allowance(0), 0);
        assert!(position.admits(6, 10) && !position.admits(7, 10));
        assert!(position.admits(0, 3) && !position.admits(1, 3));
    }

    /// Under the highest cap `Config` may hold, a wallet that enters one NFT
    /// with each claim fills ten ranges. The eleventh stays free for the one
    /// claim that adds entries without an NFT's own: the Full Gang bonus
    /// (PIG-145).
    #[test]
    fn a_position_has_a_range_for_every_claim_the_cap_allows() {
        let mut position = opened();

        for claim in 0..MAX_ENTRY_CAP {
            let start = u32::from(claim) * 1_000;
            let range = position.enter(&[SOL_GANG], MAX_ENTRY_CAP, start).unwrap();
            assert_eq!(range, EntryRange { start, count: 1 });
        }

        assert_eq!(position.ranges().len(), usize::from(MAX_ENTRY_CAP));
        assert_eq!(usize::from(position.range_count), MAX_ENTRY_RANGES - 1);
        assert_eq!(position.entries_claimed, MAX_ENTRY_CAP);
        for claim in 0..u32::from(MAX_ENTRY_CAP) {
            assert!(position.holds_entry(claim * 1_000));
            assert!(!position.holds_entry(claim * 1_000 + 1));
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
            position.enter(&[SOL_GANG], u8::MAX, claim).unwrap();
        }
        assert_eq!(position.ranges().len(), MAX_ENTRY_RANGES);
        assert!(position.allowance(u8::MAX) > 0);
        let before = position.clone();

        assert_error(
            position.enter(&[SOL_GANG], u8::MAX, 11),
            RaffleError::EntryCapExceeded,
        );
        assert_eq!(position, before);
    }

    /// Bit `i` of `collections_seen` is membership rule `i`: an NFT sets the
    /// bit of the rule it was claimed under, and a bit stays set. All three
    /// are the Full Gang set. Its bonus is PIG-145's: no claim awards it yet.
    #[test]
    fn an_nft_sets_the_bit_of_its_rule() {
        for (rule_index, bit) in [(SOL_GANG, 0b001), (GIRL_GANG, 0b010), (PIGGY_GANG, 0b100)] {
            let mut position = opened();
            position.enter(&[rule_index], 10, 0).unwrap();
            assert_eq!(position.collections_seen, bit);
            // A second NFT of the collection changes nothing about it.
            position.enter(&[rule_index], 10, 1).unwrap();
            assert_eq!(position.collections_seen, bit);
        }

        let mut position = opened();
        position.enter(&[PIGGY_GANG, SOL_GANG], 10, 0).unwrap();
        assert_eq!(position.collections_seen, 0b101);
        position.enter(&[GIRL_GANG], 10, 2).unwrap();
        assert_eq!(position.collections_seen, FULL_GANG);
        assert!(!position.bonus_awarded);
        // The full set in one claim: three entries, and no bonus on top.
        let mut position = opened();
        let range = position
            .enter(&[SOL_GANG, GIRL_GANG, PIGGY_GANG], 10, 0)
            .unwrap();
        assert_eq!((position.collections_seen, range.count), (FULL_GANG, 3));
        assert_eq!(
            (position.entries_claimed, position.bonus_awarded),
            (3, false)
        );
    }

    /// A rule index names one of the raffle's three rules. A claim checks
    /// each before it reads the NFT, so none other reaches a position: if
    /// one did, it would be refused here, and set no bit.
    #[test]
    fn a_rule_index_past_the_rules_sets_no_bit() {
        let mut position = opened();
        position.enter(&[SOL_GANG], 10, 0).unwrap();
        let before = position.clone();

        for rule_index in [3, 7, 8, u8::MAX] {
            assert_error(
                position.enter(&[GIRL_GANG, rule_index], 10, 1),
                RaffleError::InvalidRuleIndex,
            );
            assert_eq!(position, before, "{rule_index}");
        }
    }

    /// Only a claim that adds entries adds a range. `claim_entries` refuses
    /// a claim without an NFT before it gets here.
    #[test]
    fn a_claim_without_an_nft_gains_no_range() {
        let mut position = opened();
        position.enter(&[SOL_GANG], 10, 0).unwrap();
        let before = position.clone();

        let range = position.enter(&[], 10, 7).unwrap();

        assert_eq!(range, EntryRange { start: 7, count: 0 });
        assert_eq!(position, before);
        assert!(!position.holds_entry(7));
    }

    /// A range is where the raffle's entries ended, wherever that is: the
    /// last index a raffle can have is held like any other.
    #[test]
    fn a_range_can_end_at_the_last_index_there_is() {
        let mut position = opened();

        let range = position.enter(&[SOL_GANG; 2], 10, u32::MAX - 1).unwrap();

        assert_eq!(range.start, u32::MAX - 1);
        assert!(position.holds_entry(u32::MAX - 1) && position.holds_entry(u32::MAX));
        assert!(!position.holds_entry(u32::MAX - 2) && !position.holds_entry(0));
    }
}
