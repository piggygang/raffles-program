use {
    super::{ConfigSettings, EntryPosition, MembershipRule},
    crate::{
        constants::{
            BREAK_GLASS_DELAY_SECS, CLAIM_WINDOW_SECS, CLOSE_GRACE_SECS, DRAW_FEE_REQUESTS,
            MAX_DESCRIPTION_LEN, MAX_RULES_URI_LEN, MAX_TITLE_LEN, MEMBERSHIP_RULE_COUNT,
            RAFFLE_SEED, VAULT_SEED, VRF_REQUEST_FEE_LAMPORTS, VRF_REQUEST_SPACE,
            VRF_RETRY_TIMEOUT_SLOTS, VRF_SEED_PREFIX,
        },
        error::RaffleError,
    },
    anchor_lang::prelude::*,
    anchor_spl::associated_token::get_associated_token_address,
    solana_sha256_hasher::hashv,
};

byte_enum! {
    /// Where a raffle is in its life (spec §7).
    ///
    /// The spec's "Ended" isn't a value: no instruction ends a raffle. It has
    /// ended when it is still Active and the clock has passed `end_ts`
    /// (`Raffle::has_ended`).
    pub enum RaffleState, InvalidRaffleState {
        /// Created, with the prize in escrow. Entries can be claimed until
        /// `end_ts`.
        Active = 0,
        /// Randomness is requested. The entries are final.
        Drawing = 1,
        /// The winner is recorded and can claim the prize.
        Drawn = 2,
        /// The prize left escrow, to the winner or back to the creator.
        Settled = 3,
        /// The admin cancelled the raffle. Its entries are void.
        Cancelled = 4,
    }
}

impl RaffleState {
    /// Whether the state machine has an edge from this state to `next`. These
    /// six are all of them (spec §7), so state only ever moves forward.
    pub fn can_become(self, next: Self) -> bool {
        matches!(
            (self, next),
            (
                Self::Active,
                // request_draw: ended, with at least one entry.
                Self::Drawing
                // reclaim_prize: ended, with no entry.
                | Self::Settled
                // cancel_raffle: before the draw is requested.
                | Self::Cancelled
            ) | (
                Self::Drawing,
                // fulfill_draw: the randomness arrived, and the winner is
                // recorded.
                Self::Drawn
                // cancel_raffle, break-glass: stuck in Drawing.
                | Self::Cancelled
            ) | (
                Self::Drawn,
                // claim_prize, or reclaim_prize after the claim window.
                Self::Settled
            )
        )
    }

    /// Settled and Cancelled: the state never changes again, and the entry
    /// accounts can close. So can the raffle, once its prize is out and its
    /// entry accounts are closed.
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Settled | Self::Cancelled)
    }
}

byte_enum! {
    /// How the Raffle PDA holds the prize.
    pub enum EscrowKind, InvalidEscrowKind {
        /// In its associated token account for `prize_mint`
        /// (`Raffle::escrow_address`).
        Token = 0,
        /// As the owner of the Core asset `prize_mint` names (spec D22).
        Core = 1,
    }
}

byte_enum! {
    /// Why the admin cancelled a raffle (spec E-A1).
    pub enum CancelReason, InvalidCancelReason {
        /// The raffle isn't cancelled.
        NotCancelled = 0,
        /// The prize isn't what the rules promise, or can't be given away.
        PrizeDefect = 1,
        /// The published rules misstate the raffle (spec E-I7).
        RulesDefect = 2,
        /// The entries can't be trusted, for example because a membership
        /// rule's key leaked (holder-proof §4).
        EntriesCompromised = 3,
        /// The randomness never arrived: the break-glass cancel (spec E-D5).
        DrawStuck = 4,
        /// None of the above.
        Other = 255,
    }
}

impl CancelReason {
    /// Whether the authority may give this reason for cancelling a raffle in
    /// `state`. `DrawStuck` is the break-glass cancel's, of a raffle that is
    /// Drawing (spec E-D5), and each of the others but `NotCancelled` is a
    /// cancel's before the draw is requested (spec E-A1). `NotCancelled` is
    /// no reason, and a raffle in another state isn't cancelled at all.
    pub fn cancels(self, state: RaffleState) -> bool {
        match self {
            Self::NotCancelled => false,
            Self::DrawStuck => state == RaffleState::Drawing,
            Self::PrizeDefect | Self::RulesDefect | Self::EntriesCompromised | Self::Other => {
                state == RaffleState::Active
            }
        }
    }
}

/// One raffle, at `[RAFFLE_SEED, creator, nonce]`.
///
/// The creator pays its rent and gets it back from `close_raffle`, or
/// `close_core_raffle` for a Core prize. The Raffle PDA is also the escrow's
/// authority: it signs the prize out to the winner, or back to the creator,
/// and to nobody else.
#[account]
#[derive(Debug, PartialEq, Eq, InitSpace)]
pub struct Raffle {
    pub bump: u8,
    /// Bump of the draw-fee vault, `[VAULT_SEED, raffle]`.
    pub vault_bump: u8,
    /// Created the raffle and escrowed the prize; also a seed. A reclaimed
    /// prize, the vault's remainder and this account's rent go here and
    /// nowhere else. It can't enter its own raffle.
    pub creator: Pubkey,
    /// Chosen by the creator; also a seed. The address is therefore known
    /// before the raffle exists, so the rules document can name it. The GM
    /// bot derives the nonce from the period, so a second raffle for a
    /// period can't be created while the first exists.
    pub nonce: u64,
    /// A [`RaffleState`].
    pub state: u8,
    /// A [`CancelReason`].
    pub cancel_reason: u8,
    /// An [`EscrowKind`].
    pub escrow_kind: u8,
    /// Set once the prize has left escrow, by `claim_prize` or
    /// `reclaim_prize`. The closes of the raffle require it: nothing could
    /// sign a Core asset out of a closed Raffle (spec D22).
    pub prize_out: bool,
    /// The prize: a classic SPL Token mint, or the Core asset itself.
    pub prize_mint: Pubkey,
    /// Base units escrowed at create: 1 for an NFT or a Core asset.
    pub prize_amount: u64,
    /// Cluster time of the create.
    pub start_ts: i64,
    /// Cluster time at which entries close and the draw opens. It never
    /// moves, not even under a pause.
    pub end_ts: i64,
    /// Entries handed out so far, bonuses included. The next claim's range
    /// starts here, and the draw picks an index below it.
    pub total_entries: u32,
    /// `EntryPosition`s and `EntryReceipt`s that aren't closed yet. The
    /// closes of the raffle require zero: closing one needs this account
    /// (spec E-S9).
    pub open_entry_accounts: u32,
    /// Lamports the creator put into the vault at create, to pay for the
    /// draw (spec R14).
    pub draw_fee_lamports: u64,
    /// Cluster time of the first `request_draw`, when the raffle entered
    /// Drawing; zero before. The break-glass cancel counts from it.
    pub draw_requested_at: i64,
    /// Randomness requests so far, re-requests included.
    pub vrf_requests: u32,
    /// Slot of the latest request. The retry timeout counts from it.
    pub vrf_requested_slot: u64,
    /// Seed of the latest request, the only one the draw accepts; zero
    /// before the first.
    pub vrf_seed: [u8; 32],
    /// The randomness the winner was drawn from; zero until Drawn.
    pub vrf_randomness: [u8; 64],
    /// The winning entry's index, below `total_entries`. Set when Drawn.
    pub winner_index: u32,
    /// The wallet of the `EntryPosition` that holds `winner_index`, and the
    /// only one `claim_prize` pays. Zero until Drawn, and for good when a
    /// raffle ends without a draw.
    pub winner: Pubkey,
    /// Cluster time at which the raffle became Drawn; zero before. The claim
    /// window and the backstop count from it, not from `end_ts`: a draw can
    /// finish long after the raffle ended.
    pub drawn_at: i64,
    /// `Config::membership_rules` at create (spec D14). Claims are checked
    /// against these, never against `Config`.
    pub membership_rules: [MembershipRule; MEMBERSHIP_RULE_COUNT],
    /// The cap this raffle applies: the one its creator set, at most
    /// `Config::entry_cap` at create (spec D6).
    pub entry_cap: u8,
    /// `Config::full_gang_bonus` at create.
    pub full_gang_bonus: u8,
    /// `Config::min_duration` at create: the bound the raffle was checked
    /// against.
    pub min_duration: u32,
    /// `Config::max_duration` at create.
    pub max_duration: u32,
    /// Zero. Room for a later field on raffles that are already running.
    pub _reserved: [u8; 32],
    /// sha256 of the rules document's exact bytes (spec D20). Never zero.
    pub rules_hash: [u8; 32],
    /// Where the rules document is published, `ar://<id>` today: 1 to
    /// `MAX_RULES_URI_LEN` bytes.
    #[max_len(MAX_RULES_URI_LEN)]
    pub rules_uri: String,
    /// The title, as the rules document states it: 1 to `MAX_TITLE_LEN`
    /// bytes.
    #[max_len(MAX_TITLE_LEN)]
    pub title: String,
}

/// What a creator decides about its raffle beyond the prize, as
/// `create_raffle` and `create_core_raffle` take it.
///
/// A creator states here what its rules document states: the end time, the
/// cap, the bonus and the title, with the document's own hash and URI (rules
/// §4). The program checks the terms against `Config`, and against nothing
/// else: a create that states a cap, a bonus or an end which `Config` doesn't
/// allow fails. So a raffle has the end, the cap and the bonus that its
/// create states. A change of `Config` between the document and the create
/// can't give it others: the create fails when `Config` no longer allows a
/// stated term, and the terms stand as stated when it still does (rules §7).
///
/// The program can't read the document. Terms that `Config` allows pass,
/// whatever the document behind the hash says: that the two agree is the
/// rules generator's to get right, and the rules page's to check (rules §3,
/// §4, spec E-I7).
#[derive(AnchorSerialize, AnchorDeserialize, Clone, Debug, PartialEq, Eq)]
pub struct RaffleTerms {
    /// Cluster time at which entries close and the draw opens. Counted from
    /// the create, it is `Config`'s shortest duration away at the least and
    /// its longest at the most.
    pub end_ts: i64,
    /// The per-wallet cap the raffle applies: 1 to `Config::entry_cap` (spec
    /// D6). A GM raffle takes 1.
    pub entry_cap: u8,
    /// The Full Gang bonus the rules document states. It has to be
    /// `Config`'s: a creator doesn't choose it.
    pub full_gang_bonus: u8,
    /// sha256 of the rules document's exact bytes: never all zero (spec D20).
    pub rules_hash: [u8; 32],
    /// Where the rules document is published: 1 to `MAX_RULES_URI_LEN` bytes.
    /// The program doesn't read the scheme.
    pub rules_uri: String,
    /// The title, as the rules document states it: 1 to `MAX_TITLE_LEN`
    /// bytes.
    pub title: String,
    /// The organizer's free text: at most `MAX_DESCRIPTION_LEN` bytes, or
    /// none. The Raffle doesn't keep it: `RaffleCreated` carries it.
    pub description: String,
}

impl RaffleTerms {
    /// What the terms have to be for a raffle created at `now` under
    /// `settings` (docs/instructions.md, section 4), checked in the order of
    /// the fields.
    ///
    /// A length is in bytes, as the account is sized. A `String` is UTF-8
    /// already: an instruction with another one doesn't deserialize.
    pub fn validate(&self, settings: &ConfigSettings, now: i64) -> Result<()> {
        // Spec E-C3. An end that isn't after `now` is shorter than the
        // shortest duration, which is above zero.
        let bounds = i64::from(settings.min_duration)..=i64::from(settings.max_duration);
        require!(
            self.end_ts
                .checked_sub(now)
                .is_some_and(|duration| bounds.contains(&duration)),
            RaffleError::InvalidDuration
        );
        // Spec E-A4. `settings` keeps the cap and the bonus within one entry
        // range, so a lower cap fits it too.
        require!(
            (1..=settings.entry_cap).contains(&self.entry_cap),
            RaffleError::InvalidRaffleCap
        );
        require!(
            self.full_gang_bonus == settings.full_gang_bonus,
            RaffleError::FullGangBonusMismatch
        );
        // Spec E-C8.
        require!(self.rules_hash != [0; 32], RaffleError::InvalidRulesHash);
        require!(
            (1..=usize::from(MAX_RULES_URI_LEN)).contains(&self.rules_uri.len()),
            RaffleError::InvalidRulesUri
        );
        require!(
            (1..=usize::from(MAX_TITLE_LEN)).contains(&self.title.len()),
            RaffleError::InvalidTitle
        );
        require!(
            self.description.len() <= usize::from(MAX_DESCRIPTION_LEN),
            RaffleError::InvalidDescription
        );
        Ok(())
    }
}

/// What a create fixes about its raffle by running, for [`Raffle::new`]: the
/// raffle's two bumps, who created it under which nonce, the prize it
/// escrowed, the fee it paid and the time.
#[derive(Clone, Copy, Debug)]
pub struct Creation {
    pub bump: u8,
    /// Bump of the draw-fee vault.
    pub vault_bump: u8,
    pub creator: Pubkey,
    pub nonce: u64,
    pub escrow_kind: EscrowKind,
    pub prize_mint: Pubkey,
    pub prize_amount: u64,
    /// Cluster time of the create.
    pub start_ts: i64,
    /// What the creator put into the vault.
    pub draw_fee_lamports: u64,
}

/// How far the VRF provider has answered a raffle's latest request, as a
/// later request finds it before it replaces that one, for
/// [`Raffle::request_draw`].
///
/// The provider's authorities answer one at a time, each in a transaction of
/// its own, and the randomness is what a quorum's answers come to together.
/// So the answers short of a quorum say nothing of it, but the one that
/// completes the quorum says all of it, to whoever sees that answer before it
/// lands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answered {
    /// None of the provider's authorities has answered the request.
    No,
    /// Some have, short of the quorum: the randomness isn't out yet.
    Partly,
    /// A quorum has: the randomness is out.
    Fully,
}

impl Raffle {
    pub const SPACE: usize = 8 + Self::INIT_SPACE;

    pub fn find_address(creator: &Pubkey, nonce: u64) -> (Pubkey, u8) {
        Pubkey::find_program_address(
            &[RAFFLE_SEED, creator.as_ref(), &nonce.to_le_bytes()],
            &crate::ID,
        )
    }

    /// The draw-fee vault of the raffle at `raffle`: a system account without
    /// data, so that it can pay the VRF provider by CPI. It holds
    /// `draw_fee_lamports` from create, takes the provider's refunds, and
    /// `close_raffle` returns what is left to the creator.
    pub fn find_vault_address(raffle: &Pubkey) -> (Pubkey, u8) {
        Pubkey::find_program_address(&[VAULT_SEED, raffle.as_ref()], &crate::ID)
    }

    /// The escrow of a token prize: the associated token account of the
    /// Raffle PDA at `raffle` for `prize_mint`, under the classic Token
    /// program. A Core prize has none: the Raffle PDA owns the asset.
    pub fn escrow_address(raffle: &Pubkey, prize_mint: &Pubkey) -> Pubkey {
        get_associated_token_address(raffle, prize_mint)
    }

    /// The draw fee: what a create moves from the creator into the raffle's
    /// vault, and what the vault then pays the VRF provider from (spec R14).
    ///
    /// It covers `DRAW_FEE_REQUESTS` requests that are all pending at once. A
    /// re-request is made because the request before it wasn't fulfilled, so
    /// that one still holds its whole rent (PIG-114 §3). A request costs the
    /// provider's fee and the rent of its account. On top comes the least the
    /// vault itself may hold, so that it is still an account after the last
    /// of them.
    ///
    /// The rent comes from the sysvar and not from a constant: its rate has
    /// changed before. It is the rent of this moment, and the fee is counted
    /// once. A request is paid at the rent and at the provider's fee of its
    /// own moment, so the fee is a budget and no guarantee: once either has
    /// risen, the vault pays for fewer requests than this
    /// (docs/instructions.md, section 9).
    ///
    /// What the draw leaves in the vault, the rent that a fulfilled request
    /// returns included, goes back to the creator with `close_raffle`.
    pub fn draw_fee(rent: &Rent) -> u64 {
        let request = VRF_REQUEST_FEE_LAMPORTS
            .saturating_add(rent.minimum_balance(usize::from(VRF_REQUEST_SPACE)));
        u64::from(DRAW_FEE_REQUESTS)
            .saturating_mul(request)
            .saturating_add(rent.minimum_balance(0))
    }

    /// The raffle a create writes: Active, without an entry, with
    /// `prize_amount` of `prize_mint` in the escrow that `escrow_kind` names
    /// and the draw fee in its vault. The caller has checked the creator, the
    /// prize and `terms`, and escrows the prize and funds the vault in the
    /// same instruction.
    ///
    /// The raffle keeps the rules, the bonus and the bounds of `settings` as
    /// they are at that moment, and the cap of `terms` (spec D14, D6):
    /// nothing reads them from `Config` again. What hasn't happened yet is
    /// zero.
    pub fn new(creation: Creation, settings: &ConfigSettings, terms: &RaffleTerms) -> Self {
        Self {
            bump: creation.bump,
            vault_bump: creation.vault_bump,
            creator: creation.creator,
            nonce: creation.nonce,
            state: RaffleState::Active.into(),
            cancel_reason: CancelReason::NotCancelled.into(),
            escrow_kind: creation.escrow_kind.into(),
            prize_out: false,
            prize_mint: creation.prize_mint,
            prize_amount: creation.prize_amount,
            start_ts: creation.start_ts,
            end_ts: terms.end_ts,
            total_entries: 0,
            open_entry_accounts: 0,
            draw_fee_lamports: creation.draw_fee_lamports,
            draw_requested_at: 0,
            vrf_requests: 0,
            vrf_requested_slot: 0,
            vrf_seed: [0; 32],
            vrf_randomness: [0; 64],
            winner_index: 0,
            winner: Pubkey::default(),
            drawn_at: 0,
            membership_rules: settings.membership_rules,
            entry_cap: terms.entry_cap,
            full_gang_bonus: settings.full_gang_bonus,
            min_duration: settings.min_duration,
            max_duration: settings.max_duration,
            _reserved: [0; 32],
            rules_hash: terms.rules_hash,
            rules_uri: terms.rules_uri.clone(),
            title: terms.title.clone(),
        }
    }

    pub fn state(&self) -> Result<RaffleState> {
        RaffleState::try_from(self.state)
    }

    pub fn escrow_kind(&self) -> Result<EscrowKind> {
        EscrowKind::try_from(self.escrow_kind)
    }

    pub fn cancel_reason(&self) -> Result<CancelReason> {
        CancelReason::try_from(self.cancel_reason)
    }

    /// Moves the raffle to `next`, if the state machine has that edge. Every
    /// state change goes through here.
    pub fn transition(&mut self, next: RaffleState) -> Result<()> {
        require!(
            self.state()?.can_become(next),
            RaffleError::InvalidTransition
        );
        self.state = next.into();
        Ok(())
    }

    /// Counts what a claim added: `entries` at the end of the raffle's
    /// entries, which are the range its wallet gained, and the
    /// `entry_accounts` it created, a receipt for each NFT and the wallet's
    /// position when the claim opened it.
    ///
    /// Both counts are checked (spec E-D9). `total_entries` is what the draw
    /// picks below, and the next range starts there: a count that wrapped
    /// would hand out indexes twice. `close_raffle` waits for
    /// `open_entry_accounts` to come back to zero, so every account counted
    /// here has to be one that a close then finds. A raffle whose counts are
    /// full takes no further claim, and stays as it was.
    pub fn count_claim(&mut self, entries: u8, entry_accounts: u32) -> Result<()> {
        let total_entries = self
            .total_entries
            .checked_add(u32::from(entries))
            .ok_or(RaffleError::RaffleFull)?;
        let open_entry_accounts = self
            .open_entry_accounts
            .checked_add(entry_accounts)
            .ok_or(RaffleError::RaffleFull)?;
        self.total_entries = total_entries;
        self.open_entry_accounts = open_entry_accounts;
        Ok(())
    }

    /// The seed of the raffle's `request`-th randomness request, counted
    /// from 1: what the VRF provider is asked for, and all that says which
    /// request an answer is for. `raffle` is the raffle's address, and
    /// `slot_hash` the hash of the recent slot that the request names.
    ///
    /// It is `sha256(VRF_SEED_PREFIX, raffle, request, slot_hash)`, the number
    /// as a little-endian `u32`:
    ///
    /// - The prefix makes it this program's seed for a draw, and nothing
    ///   else's.
    /// - The raffle and the number make it this request's: no other raffle
    ///   has it, and nor has this raffle's next request.
    /// - The slot's hash makes it a seed that didn't exist until that slot
    ///   ended. Nobody could ask the provider for it before, and nobody could
    ///   work out what it will answer while the hash was still to come. It
    ///   also keeps a later raffle at the same address, with the same
    ///   numbers, on seeds of its own.
    ///
    /// The hash is no randomness, and nothing is drawn from it: the winner
    /// comes from what the provider answers for the seed.
    pub fn draw_seed(raffle: &Pubkey, request: u32, slot_hash: &[u8; 32]) -> [u8; 32] {
        hashv(&[
            VRF_SEED_PREFIX,
            raffle.as_ref(),
            &request.to_le_bytes(),
            slot_hash,
        ])
        .to_bytes()
    }

    /// The seed of the request that a request in `slot` replaces: `None` for
    /// a raffle whose draw isn't requested yet, and the latest request's for
    /// a raffle that is Drawing, once the retry timeout has passed since it
    /// (spec E-D4). Before that a raffle that is Drawing takes no request
    /// (spec E-D3), and one past its draw, or cancelled, takes none at all.
    ///
    /// `request_draw` reads the provider's account for that seed, to see that
    /// none of its authorities has answered the request, before it asks
    /// again.
    pub fn replaced_seed(&self, slot: u64) -> Result<Option<[u8; 32]>> {
        let state = self.state()?;
        if state == RaffleState::Drawing {
            require!(
                self.retry_slot().is_some_and(|retry| slot >= retry),
                RaffleError::VrfRequestTooRecent
            );
            return Ok(Some(self.vrf_seed));
        }
        require!(
            state.can_become(RaffleState::Drawing),
            RaffleError::InvalidTransition
        );
        Ok(None)
    }

    /// Writes the raffle's next randomness request, which `request_draw`
    /// then makes: its first, which moves the raffle to Drawing, or a later
    /// one, while it is Drawing. `address` is the raffle's own, `clock` the
    /// cluster's, `answered` how far the VRF provider has answered the
    /// request that this one replaces, and `slot_hash` the hash of the slot
    /// that the request names, or `None` when that slot is none of the
    /// recent ones that have a hash.
    ///
    /// The first request is for a raffle that has ended and has an entry
    /// (spec §7): it is checked in that order, the state, the end, the
    /// entries, and then the slot. A later one is for a raffle that is
    /// Drawing (spec E-D4): the state, the retry timeout, the answer, and
    /// then the slot. A raffle that fails one stays as it was.
    ///
    /// - Only an Active raffle moves to Drawing, so a raffle's draw opens
    ///   once (spec E-D3).
    /// - The end is `end_ts` to the second: where a claim is too late, a
    ///   request is in time (spec E-E6). The entries are final from here on.
    /// - A raffle without an entry has nobody to draw: its prize goes back
    ///   to its creator instead (spec E-D1, R17).
    /// - A raffle that is Drawing asks again once the retry timeout has
    ///   passed since its latest request (`retry_slot`), and only while none
    ///   of the provider's authorities has answered that request. An answer
    ///   that is out stands: nobody drops a winner by asking again (PIG-114
    ///   §3). Nor does an answer on its way. Once an authority has answered,
    ///   whoever sees the answer that completes the quorum before it lands
    ///   knows the winner, and could otherwise ask again ahead of it, for a
    ///   second draw (security finding F-3).
    ///
    /// This is the one place a request is written. Each has the next number,
    /// counted from 1, its slot is the one it lands in, which the retry
    /// timeout counts from, and its seed is the only one the draw takes from
    /// then on. `draw_requested_at` is the cluster time of the first, which
    /// the break-glass delay counts from: a later request leaves it alone, so
    /// asking again, which anyone can, never holds the delay back.
    pub fn request_draw(
        &mut self,
        address: &Pubkey,
        clock: &Clock,
        answered: Answered,
        slot_hash: Option<[u8; 32]>,
    ) -> Result<()> {
        let again = self.replaced_seed(clock.slot)?.is_some();
        if again {
            require!(
                answered != Answered::Fully,
                RaffleError::VrfRequestFulfilled
            );
            require!(
                answered == Answered::No,
                RaffleError::VrfRequestPartlyAnswered
            );
        } else {
            require!(
                self.has_ended(clock.unix_timestamp),
                RaffleError::RaffleNotEnded
            );
            require!(self.total_entries > 0, RaffleError::RaffleHasNoEntries);
        }
        let slot_hash = slot_hash.ok_or(RaffleError::SeedSlotNotRecent)?;

        if !again {
            self.transition(RaffleState::Drawing)?;
            self.draw_requested_at = clock.unix_timestamp;
        }
        // A count that stopped at its last value would repeat a number, and
        // no seed: each request names a slot of its own time.
        let request = self.vrf_requests.saturating_add(1);
        self.vrf_requests = request;
        self.vrf_requested_slot = clock.slot;
        self.vrf_seed = Self::draw_seed(address, request, &slot_hash);
        Ok(())
    }

    /// The entry that `randomness` draws among `total_entries`: the first 8
    /// bytes of the randomness as a little-endian `u64`, modulo
    /// `total_entries` (spec §8). `None` for a raffle without an entry,
    /// which has no draw. The other 56 bytes aren't read.
    ///
    /// The modulo leaves a bias, which the spec accepts (E-D8). Of the 2⁶⁴
    /// values that the 8 bytes can take, each index below `2⁶⁴ mod
    /// total_entries` is drawn by one more than each index above it. So no
    /// index is likelier than another by more than one part in
    /// `⌊2⁶⁴ / total_entries⌋`: one in 737,869,762,948,382 for 25,000
    /// entries, which is below 2⁻⁴⁹, and at most 2⁻⁴⁰ for up to 2²⁴ entries.
    pub fn winner_index(randomness: &[u8; 64], total_entries: u32) -> Option<u32> {
        let first = randomness.first_chunk::<8>()?;
        let index = u64::from_le_bytes(*first).checked_rem(u64::from(total_entries))?;
        u32::try_from(index).ok()
    }

    /// The seed of the request whose answer the raffle's draw waits for: the
    /// latest, which is the only one the draw takes. A raffle waits for an
    /// answer only while it is Drawing. Before, its draw isn't requested,
    /// and after, it has its winner, or it is cancelled.
    pub fn awaited_seed(&self) -> Result<[u8; 32]> {
        require!(
            self.state()?.can_become(RaffleState::Drawn),
            RaffleError::InvalidTransition
        );
        Ok(self.vrf_seed)
    }

    /// Records the draw's winner, and moves the raffle to Drawn: the claim
    /// window opens. `address` is the raffle's own, `randomness` the VRF
    /// provider's answer to the request that the raffle waits for, or
    /// `None` while it has none, `position` the entry position passed as the
    /// winner's, and `now` the cluster time.
    ///
    /// It is checked in that order: the state, the answer, and the position.
    /// A raffle that fails one stays as it was.
    ///
    /// - Only a raffle that is Drawing moves to Drawn, so a raffle has one
    ///   winner: a second answer finds it Drawn.
    /// - The answer is to the latest request, whose account the caller found
    ///   at the address of `awaited_seed`.
    /// - The winning entry is `winner_index` of the answer among the raffle's
    ///   entries, which are final from the request on. The ranges of the
    ///   raffle's positions hold each index below `total_entries` once, so
    ///   one position holds it, and it is the only one that passes: the
    ///   raffle's, with a range that contains the index (spec E-D6, R18).
    ///
    /// This is the one place a winner is written. The raffle keeps the
    /// randomness, the winning index, the position's wallet as `winner`, and
    /// `now` as `drawn_at`, which the claim window counts from.
    pub fn draw_winner(
        &mut self,
        address: &Pubkey,
        randomness: Option<[u8; 64]>,
        position: &EntryPosition,
        now: i64,
    ) -> Result<()> {
        self.awaited_seed()?;
        let randomness = randomness.ok_or(RaffleError::VrfRequestNotFulfilled)?;
        // A raffle that is Drawing has an entry: its request needed one, and
        // nothing enters it since.
        let winner_index = Self::winner_index(&randomness, self.total_entries)
            .ok_or(RaffleError::RaffleHasNoEntries)?;
        require!(
            position.raffle == *address && position.holds_entry(winner_index),
            RaffleError::NotWinningPosition
        );

        self.transition(RaffleState::Drawn)?;
        self.vrf_randomness = randomness;
        self.winner_index = winner_index;
        self.winner = position.wallet;
        self.drawn_at = now;
        Ok(())
    }

    /// The seed of the request that a cancel at `now` has to find
    /// unanswered: `None` for a raffle whose draw isn't requested yet, which
    /// the authority cancels without one, and the latest request's for a
    /// raffle that is Drawing, once the break-glass delay has passed since
    /// its first (spec E-D5). Before that a raffle that is Drawing can't be
    /// cancelled (spec E-D7), and one past its draw, or cancelled, can't be
    /// at all.
    ///
    /// `cancel_raffle` reads the provider's account for that seed, to see
    /// that the request is unanswered, before it cancels.
    pub fn stuck_seed(&self, now: i64) -> Result<Option<[u8; 32]>> {
        let state = self.state()?;
        if state == RaffleState::Drawing {
            require!(
                self.break_glass_at().is_some_and(|at| now >= at),
                RaffleError::DrawNotStuck
            );
            return Ok(Some(self.vrf_seed));
        }
        require!(
            state.can_become(RaffleState::Cancelled),
            RaffleError::InvalidTransition
        );
        Ok(None)
    }

    /// Cancels the raffle for `reason`, a `CancelReason`'s byte: it moves to
    /// Cancelled, and its entries are void (spec E-A1). `now` is the cluster
    /// time, and `answered` whether a quorum of the VRF provider's
    /// authorities has answered the raffle's latest request, for a raffle
    /// that is Drawing.
    ///
    /// It is checked in that order: the state, then for a raffle that is
    /// Drawing the break-glass delay and the answer, and then the reason. A
    /// raffle that fails one stays as it was.
    ///
    /// - A raffle is cancelled before its draw is requested, live or ended
    ///   (spec E-A1), or once its draw has been stuck for the break-glass
    ///   delay (spec E-D5). That is the whole cancel window (spec E-D7).
    /// - The break-glass cancel finds the latest request unanswered. An
    ///   answer that is out stands: anyone can record its winner, the pause
    ///   or not, and nobody, the authority included, drops a winner that it
    ///   has seen. Answers short of a quorum don't count here, as they do
    ///   for a later request ([`Answered`]): a raffle whose quorum never
    ///   completes can't ask again, and this cancel is its way out.
    /// - The reason is the cancel's own (`CancelReason::cancels`): `DrawStuck`
    ///   is the break-glass cancel's and no other's.
    ///
    /// This is the one place a raffle is cancelled. It writes the state and
    /// `cancel_reason`, and nothing else: the prize stays in escrow and the
    /// entries in their accounts, for the reclaim and the closes.
    pub fn cancel(&mut self, reason: u8, now: i64, answered: bool) -> Result<()> {
        if self.stuck_seed(now)?.is_some() {
            require!(!answered, RaffleError::VrfRequestFulfilled);
        }
        let reason = CancelReason::try_from(reason)?;
        require!(
            reason.cancels(self.state()?),
            RaffleError::CancelReasonMismatch
        );

        self.transition(RaffleState::Cancelled)?;
        self.cancel_reason = reason.into();
        Ok(())
    }

    /// Records that the raffle's winner claims the prize: the raffle is
    /// Settled, and its prize out of escrow (spec §9). `kind` is the escrow
    /// that the instruction moves a prize out of, `claimer` the wallet that
    /// signs the claim, and `now` the cluster time.
    ///
    /// It is checked in that order: the escrow, the state, the claimer, and
    /// the claim window. A raffle that fails one stays as it was.
    ///
    /// - The instruction is the one for the raffle's escrow: a token's, or a
    ///   Core asset's.
    /// - Only a raffle that is Drawn has a winner to pay. So a prize is
    ///   claimed once (spec E-S3), and a cancelled raffle's entries win
    ///   nothing.
    /// - The claimer is the winner that the draw recorded, and nobody else
    ///   (spec E-S4).
    /// - The winner claims before `claim_expires_at`: `CLAIM_WINDOW_SECS`
    ///   after `drawn_at` (spec D5, E-S1). From then on the prize is
    ///   `reclaim_prize`'s, and no draw is made again.
    ///
    /// This is the one place a claim is written. The caller moves the prize
    /// in the same instruction, to the winner and to nobody else (spec
    /// E-S5).
    pub fn claim_prize(&mut self, kind: EscrowKind, claimer: &Pubkey, now: i64) -> Result<()> {
        require!(self.escrow_kind()? == kind, RaffleError::EscrowKindMismatch);
        require!(
            self.state()? == RaffleState::Drawn,
            RaffleError::InvalidTransition
        );
        require_keys_eq!(*claimer, self.winner, RaffleError::NotWinner);
        require!(
            self.claim_expires_at().is_some_and(|expiry| now < expiry),
            RaffleError::ClaimWindowClosed
        );

        self.transition(RaffleState::Settled)?;
        self.prize_out = true;
        Ok(())
    }

    /// Records that the prize goes back to the raffle's creator (spec §9,
    /// D21). `kind` is the escrow that the instruction moves a prize out of,
    /// and `now` the cluster time. Anyone may ask: the prize goes to
    /// `creator` and nowhere else, so whoever asks only does the creator a
    /// favour.
    ///
    /// It is checked in that order: the escrow, the prize, the state, and
    /// what the state asks. A raffle that fails one stays as it was.
    ///
    /// - The instruction is the one for the raffle's escrow.
    /// - The prize is still in escrow: it leaves once (prize escrow §6).
    /// - A raffle that is Active has ended without an entry (spec E-D1): one
    ///   with an entry has its prize drawn instead (spec R17).
    /// - A raffle that is Drawn has passed its claim expiry, which ends the
    ///   winner's claim window (spec E-S1, E-S2).
    /// - A raffle that is Cancelled has its prize back at any time, and stays
    ///   Cancelled (spec E-A1).
    /// - A raffle that is Drawing has randomness in flight: its prize waits
    ///   for the draw, or for the break-glass cancel.
    ///
    /// This is the one place a reclaim is written. The first two move to
    /// Settled, through `transition`, and every reclaim sets `prize_out`. The
    /// caller moves the prize in the same instruction, to `creator`.
    pub fn reclaim_prize(&mut self, kind: EscrowKind, now: i64) -> Result<()> {
        require!(self.escrow_kind()? == kind, RaffleError::EscrowKindMismatch);
        require!(!self.prize_out, RaffleError::PrizeOut);
        let state = self.state()?;
        match state {
            RaffleState::Active => {
                require!(self.has_ended(now), RaffleError::RaffleNotEnded);
                require!(self.total_entries == 0, RaffleError::RaffleHasEntries);
            }
            RaffleState::Drawn => require!(
                self.claim_expires_at().is_some_and(|expiry| now >= expiry),
                RaffleError::ClaimWindowOpen
            ),
            // Drawing has no edge to Settled, which `transition` refuses. A
            // raffle that is Settled had its prize out, which no instruction
            // undoes.
            RaffleState::Drawing | RaffleState::Settled | RaffleState::Cancelled => {}
        }

        if state != RaffleState::Cancelled {
            self.transition(RaffleState::Settled)?;
        }
        self.prize_out = true;
        Ok(())
    }

    /// Whether the raffle's entry accounts can close at `now`, the cluster
    /// time, and their wallets have the rent back: the gate of every close
    /// (spec §9, R2, E-S6).
    ///
    /// - A raffle that is Settled or Cancelled lets them close at once, and
    ///   for good: its state never changes again.
    /// - A raffle that is still Drawn lets them close from its backstop on
    ///   (`backstop_at`): `CLOSE_GRACE_SECS` after its claim expiry, whatever
    ///   became of the prize (spec E-S8). A prize that can't move keeps the
    ///   raffle Drawn, and the rent doesn't wait for it.
    /// - Before that a close is too early. A raffle that is Active takes
    ///   claims, which read the positions and the receipts, and one that is
    ///   Drawing needs the winner's position for its draw. A raffle that is
    ///   Drawn keeps them until its prize has moved, or until its backstop.
    ///
    /// The backstop counts from `drawn_at`, and both of its periods are
    /// constants: once a raffle is Drawn, nothing moves the day its entry
    /// accounts can close.
    pub fn require_closable(&self, now: i64) -> Result<()> {
        let open = self.state()?.is_terminal()
            || self.backstop_at().is_some_and(|backstop| now >= backstop);
        require!(open, RaffleError::CloseTooEarly);
        Ok(())
    }

    /// Takes the `entry_accounts` that a close closed at `now` off
    /// `open_entry_accounts`, which `close_raffle` waits to see at zero. The
    /// gate comes first, as `require_closable` has it: a raffle that fails it
    /// stays as it was.
    ///
    /// This is the one place a close is counted. The count can't go below
    /// zero: the raffle counts every entry account of its own that exists
    /// (`count_claim`), and a close takes off those alone, each once. Where
    /// it would all the same, it stops at zero rather than fail: nothing
    /// about the count may hold a refund back (spec §2, Invariant 1).
    pub fn close_entry_accounts(&mut self, entry_accounts: u32, now: i64) -> Result<()> {
        self.require_closable(now)?;
        self.open_entry_accounts = self.open_entry_accounts.saturating_sub(entry_accounts);
        Ok(())
    }

    /// Whether the raffle closes, by the instruction that closes a raffle
    /// whose prize is escrowed as `kind`: `close_raffle` for a token, and
    /// `close_core_raffle` for a Core asset (spec §9, E-S9). The close takes
    /// the Raffle whole, with its escrow and its vault, and every lamport
    /// goes to `creator`.
    ///
    /// It is checked in that order: the escrow, the state, the prize, and the
    /// entry accounts.
    ///
    /// - The instruction is the one for the raffle's escrow. A token's close
    ///   closes the escrow account as well, which a Core asset has none of. A
    ///   token's raffle closed by a Core asset's instruction would leave its
    ///   escrow and the escrow's rent behind for good.
    /// - The raffle is over: Settled or Cancelled, whose state never changes
    ///   again. One that is Active or Drawing has its draw to come. One that is
    ///   Drawn still has its prize for its winner or its creator, also once
    ///   its entry accounts have closed at its backstop.
    /// - Its prize has left escrow (prize escrow §6). A Settled raffle's has,
    ///   and a Cancelled raffle's once it is reclaimed. Nothing could sign a
    ///   Core asset out of a closed Raffle, and the Token program closes no
    ///   escrow with the prize in it.
    /// - Every entry account is closed (spec E-S9). `close_entry_accounts`
    ///   checks its gate against the Raffle, so an entry account that outlived
    ///   it could never refund. Anyone can close them, so nobody holds a
    ///   creator's close back by leaving one open.
    ///
    /// This is the one place a close of a raffle is checked. It writes
    /// nothing: the account goes.
    pub fn close_raffle(&self, kind: EscrowKind) -> Result<()> {
        require!(self.escrow_kind()? == kind, RaffleError::EscrowKindMismatch);
        require!(self.state()?.is_terminal(), RaffleError::RaffleNotOver);
        require!(self.prize_out, RaffleError::PrizeInEscrow);
        require!(
            self.open_entry_accounts == 0,
            RaffleError::EntryAccountsOpen
        );
        Ok(())
    }

    /// Entries can be claimed: the raffle is Active and `now` is before
    /// `end_ts`.
    pub fn is_live(&self, now: i64) -> bool {
        self.state == u8::from(RaffleState::Active) && now < self.end_ts
    }

    /// The spec's Ended: still Active, with `end_ts` reached. A draw can be
    /// requested, or with no entries the prize reclaimed.
    pub fn has_ended(&self, now: i64) -> bool {
        self.state == u8::from(RaffleState::Active) && now >= self.end_ts
    }

    /// When the winner's claim window closes and the prize can be reclaimed
    /// instead.
    ///
    /// `None` unless the raffle is Drawn, so a comparison with the clock can
    /// only hold for a raffle that has a winner and still has its prize. In
    /// any other state `drawn_at` is zero or the window no longer matters.
    pub fn claim_expires_at(&self) -> Option<i64> {
        (self.state == u8::from(RaffleState::Drawn))
            .then(|| self.drawn_at.saturating_add(CLAIM_WINDOW_SECS))
    }

    /// When a raffle still Drawn lets its entry accounts close whatever
    /// happened to the prize (spec E-S8). `None` unless the raffle is Drawn,
    /// like `claim_expires_at`.
    pub fn backstop_at(&self) -> Option<i64> {
        self.claim_expires_at()
            .map(|expiry| expiry.saturating_add(CLOSE_GRACE_SECS))
    }

    /// The first slot in which a raffle that is Drawing may ask again for its
    /// randomness: `VRF_RETRY_TIMEOUT_SLOTS` after its latest request (spec
    /// E-D4). `None` unless the raffle is Drawing, like `claim_expires_at`:
    /// before the first request `vrf_requested_slot` is zero, and after the
    /// draw nothing asks again.
    pub fn retry_slot(&self) -> Option<u64> {
        (self.state == u8::from(RaffleState::Drawing)).then(|| {
            self.vrf_requested_slot
                .saturating_add(VRF_RETRY_TIMEOUT_SLOTS)
        })
    }

    /// When the authority may cancel a raffle that is still Drawing:
    /// `BREAK_GLASS_DELAY_SECS` after its first request (spec D15, E-D5).
    /// `None` unless the raffle is Drawing. The delay counts from the first
    /// request, and not from the latest: anyone can ask again, and a clock
    /// that started over with each request could be held back for good.
    pub fn break_glass_at(&self) -> Option<i64> {
        (self.state == u8::from(RaffleState::Drawing)).then(|| {
            self.draw_requested_at
                .saturating_add(BREAK_GLASS_DELAY_SECS)
        })
    }
}

#[cfg(test)]
mod tests {
    use {
        super::*,
        crate::{
            constants::MAX_ENTRY_CAP,
            state::{
                config::tests::{membership_rules, settings},
                testing::{
                    assert_arguments, assert_enum, assert_error, assert_layout, assert_table,
                    doc_says, field, grouped, key, INSTRUCTIONS,
                },
                EntryRange, RuleKind,
            },
        },
    };

    const DAY: i64 = 86_400;
    /// Cluster time of the creates here.
    const NOW: i64 = 1_794_000_000;

    /// A raffle with a different value in every field, and both strings at
    /// their longest.
    fn raffle() -> Raffle {
        Raffle {
            bump: 253,
            vault_bump: 254,
            creator: Pubkey::new_from_array([1; 32]),
            nonce: 0x0807_0605_0403_0201,
            state: RaffleState::Drawn.into(),
            cancel_reason: CancelReason::Other.into(),
            escrow_kind: EscrowKind::Core.into(),
            prize_out: false,
            prize_mint: Pubkey::new_from_array([2; 32]),
            prize_amount: 500_000_000,
            start_ts: 1_794_000_000,
            end_ts: 1_794_604_800,
            total_entries: 3_400,
            open_entry_accounts: 2_750,
            draw_fee_lamports: 15_515_720,
            draw_requested_at: 1_794_604_830,
            vrf_requests: 2,
            vrf_requested_slot: 512_345_678,
            vrf_seed: [3; 32],
            vrf_randomness: [4; 64],
            winner_index: 1_234,
            winner: Pubkey::new_from_array([5; 32]),
            drawn_at: 1_794_604_860,
            membership_rules: [
                MembershipRule {
                    kind: RuleKind::TmCreator.into(),
                    address: Pubkey::new_from_array([6; 32]),
                    update_authority: Pubkey::new_from_array([7; 32]),
                    symbol: *b"PSG\0\0\0\0\0\0\0",
                },
                MembershipRule {
                    kind: RuleKind::TmCreator.into(),
                    address: Pubkey::new_from_array([6; 32]),
                    update_authority: Pubkey::new_from_array([7; 32]),
                    symbol: *b"PGG\0\0\0\0\0\0\0",
                },
                MembershipRule {
                    kind: RuleKind::CoreCollection.into(),
                    address: Pubkey::new_from_array([8; 32]),
                    ..MembershipRule::default()
                },
            ],
            entry_cap: 10,
            full_gang_bonus: 3,
            min_duration: 3_600,
            max_duration: 2_592_000,
            _reserved: [0; 32],
            rules_hash: [9; 32],
            rules_uri: "u".repeat(usize::from(MAX_RULES_URI_LEN)),
            title: "t".repeat(usize::from(MAX_TITLE_LEN)),
        }
    }

    /// A raffle in `state` that ends at `end_ts`.
    fn raffle_in(state: RaffleState, end_ts: i64) -> Raffle {
        Raffle {
            state: state.into(),
            end_ts,
            ..raffle()
        }
    }

    #[test]
    fn raffle_serializes_to_its_documented_layout() {
        let raffle = raffle();

        assert_layout(
            "Raffle",
            &raffle,
            &[
                field!(raffle.bump: u8),
                field!(raffle.vault_bump: u8),
                field!(raffle.creator: Pubkey),
                field!(raffle.nonce: u64),
                field!(raffle.state: u8),
                field!(raffle.cancel_reason: u8),
                field!(raffle.escrow_kind: u8),
                field!(raffle.prize_out: bool),
                field!(raffle.prize_mint: Pubkey),
                field!(raffle.prize_amount: u64),
                field!(raffle.start_ts: i64),
                field!(raffle.end_ts: i64),
                field!(raffle.total_entries: u32),
                field!(raffle.open_entry_accounts: u32),
                field!(raffle.draw_fee_lamports: u64),
                field!(raffle.draw_requested_at: i64),
                field!(raffle.vrf_requests: u32),
                field!(raffle.vrf_requested_slot: u64),
                field!(raffle.vrf_seed: [u8; 32]),
                field!(raffle.vrf_randomness: [u8; 64]),
                field!(raffle.winner_index: u32),
                field!(raffle.winner: Pubkey),
                field!(raffle.drawn_at: i64),
                field!(raffle.membership_rules: [MembershipRule; 3]),
                field!(raffle.entry_cap: u8),
                field!(raffle.full_gang_bonus: u8),
                field!(raffle.min_duration: u32),
                field!(raffle.max_duration: u32),
                field!(raffle._reserved: [u8; 32]),
                field!(raffle.rules_hash: [u8; 32]),
                field!(raffle.rules_uri: String),
                field!(raffle.title: String),
            ],
            Raffle::SPACE,
        );
    }

    #[test]
    fn a_raffle_with_shorter_strings_reads_back_from_a_full_size_account() {
        let raffle = Raffle {
            rules_uri: "ar://bNbA3TEQVL60xlgCcqdz4ZPHFZ711cZ3hmkpGttDt_U".into(),
            title: "Piggy Gang #4521".into(),
            ..raffle()
        };
        // The account is allocated at `SPACE`, so zero bytes follow the data.
        let mut data = Vec::new();
        raffle.try_serialize(&mut data).unwrap();
        assert!(data.len() < Raffle::SPACE);
        data.resize(Raffle::SPACE, 0);

        assert_eq!(Raffle::try_deserialize(&mut &data[..]).unwrap(), raffle);
    }

    /// What a create at `NOW` fixed about its raffle.
    fn creation(escrow_kind: EscrowKind) -> Creation {
        Creation {
            bump: 253,
            vault_bump: 254,
            creator: key(1),
            nonce: 0x0807_0605_0403_0201,
            escrow_kind,
            prize_mint: key(2),
            prize_amount: 500_000_000,
            start_ts: NOW,
            draw_fee_lamports: 15_515_720,
        }
    }

    /// Terms that the spec's settings admit at `NOW`: a week, the config's
    /// cap and bonus, and a rules document on Arweave.
    fn terms() -> RaffleTerms {
        RaffleTerms {
            end_ts: NOW + 7 * DAY,
            entry_cap: 10,
            full_gang_bonus: 3,
            rules_hash: [9; 32],
            rules_uri: "ar://bNbA3TEQVL60xlgCcqdz4ZPHFZ711cZ3hmkpGttDt_U".into(),
            title: "Piggy Gang #4521".into(),
            description: "Hold a Piggy, win a Piggy.".into(),
        }
    }

    /// Every field, spelled out: what the create, the config and the terms
    /// give it, and zero for what hasn't happened yet. A field that `Raffle`
    /// gains has to be given its value here too.
    #[test]
    fn a_new_raffle_is_active_and_holds_what_its_create_gives_it() {
        for &escrow_kind in EscrowKind::ALL {
            let raffle = Raffle::new(creation(escrow_kind), &settings(), &terms());

            assert_eq!(
                raffle,
                Raffle {
                    bump: 253,
                    vault_bump: 254,
                    creator: key(1),
                    nonce: 0x0807_0605_0403_0201,
                    state: 0,
                    cancel_reason: 0,
                    escrow_kind: escrow_kind.into(),
                    prize_out: false,
                    prize_mint: key(2),
                    prize_amount: 500_000_000,
                    start_ts: NOW,
                    end_ts: NOW + 7 * DAY,
                    total_entries: 0,
                    open_entry_accounts: 0,
                    draw_fee_lamports: 15_515_720,
                    draw_requested_at: 0,
                    vrf_requests: 0,
                    vrf_requested_slot: 0,
                    vrf_seed: [0; 32],
                    vrf_randomness: [0; 64],
                    winner_index: 0,
                    winner: Pubkey::default(),
                    drawn_at: 0,
                    membership_rules: membership_rules(),
                    entry_cap: 10,
                    full_gang_bonus: 3,
                    min_duration: 3_600,
                    max_duration: 2_592_000,
                    _reserved: [0; 32],
                    rules_hash: [9; 32],
                    rules_uri: "ar://bNbA3TEQVL60xlgCcqdz4ZPHFZ711cZ3hmkpGttDt_U".into(),
                    title: "Piggy Gang #4521".into(),
                }
            );
            assert_eq!(raffle.state().unwrap(), RaffleState::Active);
            assert_eq!(raffle.cancel_reason().unwrap(), CancelReason::NotCancelled);
            assert_eq!(raffle.escrow_kind().unwrap(), escrow_kind);
        }
    }

    /// Spec D14: a raffle copies the rules, the bonus and the bounds out of
    /// the settings it is created under, whatever they are. The cap is the
    /// one its terms set (spec D6), and nothing else of the raffle depends on
    /// the settings.
    #[test]
    fn a_new_raffle_keeps_the_settings_it_is_created_under() {
        let mut rules = membership_rules();
        rules.swap(0, 2);
        let other = ConfigSettings {
            paused: true,
            membership_rules: rules,
            entry_cap: 5,
            full_gang_bonus: 1,
            min_duration: 60,
            max_duration: 86_400,
        };
        let capped = RaffleTerms {
            entry_cap: 2,
            full_gang_bonus: 1,
            ..terms()
        };

        let raffle = Raffle::new(creation(EscrowKind::Token), &other, &capped);

        assert_eq!(
            raffle,
            Raffle {
                membership_rules: rules,
                entry_cap: 2,
                full_gang_bonus: 1,
                min_duration: 60,
                max_duration: 86_400,
                ..Raffle::new(creation(EscrowKind::Token), &settings(), &terms())
            }
        );
    }

    /// A new raffle is live from its create to its end, and has ended from
    /// then on. It isn't Drawn, so it has neither deadline.
    #[test]
    fn a_new_raffle_is_live_until_its_end() {
        let raffle = Raffle::new(creation(EscrowKind::Token), &settings(), &terms());

        for now in [NOW, NOW + 1, NOW + 7 * DAY - 1] {
            assert!(raffle.is_live(now), "{now}");
            assert!(!raffle.has_ended(now), "{now}");
        }
        for now in [NOW + 7 * DAY, NOW + 7 * DAY + 1, i64::MAX] {
            assert!(!raffle.is_live(now), "{now}");
            assert!(raffle.has_ended(now), "{now}");
        }
        assert_eq!(raffle.claim_expires_at(), None);
        assert_eq!(raffle.backstop_at(), None);
    }

    /// The account is allocated at `SPACE` whatever the strings hold. With
    /// both at their longest a new raffle fills it to the byte, and with
    /// shorter ones zero bytes follow. The description takes no room: the
    /// Raffle doesn't keep it.
    #[test]
    fn a_new_raffle_fits_its_account_with_any_strings_the_terms_allow() {
        let (uri, title) = (usize::from(MAX_RULES_URI_LEN), usize::from(MAX_TITLE_LEN));
        let longest = RaffleTerms {
            rules_uri: "u".repeat(uri),
            title: "t".repeat(title),
            description: "d".repeat(usize::from(MAX_DESCRIPTION_LEN)),
            ..terms()
        };
        let shortest = RaffleTerms {
            rules_uri: "u".into(),
            title: "t".into(),
            description: String::new(),
            ..terms()
        };

        for (terms, spare) in [(longest, 0), (shortest, uri - 1 + title - 1)] {
            terms.validate(&settings(), NOW).unwrap();
            let raffle = Raffle::new(creation(EscrowKind::Token), &settings(), &terms);
            let mut data = Vec::new();
            raffle.try_serialize(&mut data).unwrap();

            assert_eq!(data.len(), Raffle::SPACE - spare);
            data.resize(Raffle::SPACE, 0);
            assert_eq!(Raffle::try_deserialize(&mut &data[..]).unwrap(), raffle);
        }
    }

    // The terms.

    #[test]
    fn raffle_terms_serialize_to_their_documented_layout() {
        // Every string at its longest: the table says how long that is.
        let terms = RaffleTerms {
            rules_uri: "u".repeat(usize::from(MAX_RULES_URI_LEN)),
            title: "t".repeat(usize::from(MAX_TITLE_LEN)),
            description: "d".repeat(usize::from(MAX_DESCRIPTION_LEN)),
            ..terms()
        };
        terms.validate(&settings(), NOW).unwrap();

        assert_arguments(
            "RaffleTerms",
            &terms,
            &[
                field!(terms.end_ts: i64),
                field!(terms.entry_cap: u8),
                field!(terms.full_gang_bonus: u8),
                field!(terms.rules_hash: [u8; 32]),
                field!(terms.rules_uri: String),
                field!(terms.title: String),
                field!(terms.description: String),
            ],
        );
    }

    /// What `create_raffle`'s data comes to: its discriminator, the nonce
    /// and the prize amount, then the terms with the strings a create can
    /// have, from the shortest to the longest.
    #[test]
    fn the_document_gives_the_size_of_a_creates_data() {
        let size = |terms: &RaffleTerms| {
            let mut bytes = Vec::new();
            terms.serialize(&mut bytes).unwrap();
            8 + 8 + 8 + bytes.len()
        };
        let shortest = RaffleTerms {
            rules_uri: "u".into(),
            title: "t".into(),
            description: String::new(),
            ..terms()
        };
        let longest = RaffleTerms {
            rules_uri: "u".repeat(usize::from(MAX_RULES_URI_LEN)),
            title: "t".repeat(usize::from(MAX_TITLE_LEN)),
            description: "d".repeat(usize::from(MAX_DESCRIPTION_LEN)),
            ..terms()
        };
        for terms in [&shortest, &longest] {
            terms.validate(&settings(), NOW).unwrap();
        }

        let sizes = format!(
            "`create_raffle`'s data is {} to {} bytes",
            size(&shortest),
            size(&longest)
        );
        assert!(INSTRUCTIONS.says(&sizes), "{sizes}");
    }

    #[test]
    fn terms_of_the_specs_settings_are_valid() {
        terms().validate(&settings(), NOW).unwrap();
        // The pause is the config's own guard, and no term's.
        let paused = ConfigSettings {
            paused: true,
            ..settings()
        };
        terms().validate(&paused, NOW).unwrap();
    }

    /// Spec E-C3: counted from the create, the end is the shortest duration
    /// away at the least and the longest at the most.
    #[test]
    fn a_raffle_ends_within_the_duration_bounds() {
        let settings = settings();
        let (shortest, longest) = (
            i64::from(settings.min_duration),
            i64::from(settings.max_duration),
        );
        let ending = |end_ts| RaffleTerms { end_ts, ..terms() };

        for end_ts in [
            NOW + shortest,
            NOW + shortest + 1,
            NOW + 7 * DAY,
            NOW + longest - 1,
            NOW + longest,
        ] {
            ending(end_ts).validate(&settings, NOW).unwrap();
        }
        for end_ts in [
            NOW + shortest - 1,
            NOW + longest + 1,
            // Now and before it: a raffle that has ended already.
            NOW,
            NOW - 1,
            0,
            // Where the distance leaves an `i64`, and where it only looks
            // as if it could.
            i64::MIN,
            i64::MAX,
        ] {
            assert_error(
                ending(end_ts).validate(&settings, NOW),
                RaffleError::InvalidDuration,
            );
        }
        // The bounds are counted from the create's own time.
        assert_error(
            ending(NOW + shortest).validate(&settings, NOW + 1),
            RaffleError::InvalidDuration,
        );
        ending(NOW + longest + 1)
            .validate(&settings, NOW + 1)
            .unwrap();
        // A clock before 1970 is no clock, and overflows nothing.
        assert_error(
            ending(i64::MAX).validate(&settings, -1),
            RaffleError::InvalidDuration,
        );
    }

    /// The bounds are the config's, whatever it holds: its widest are one
    /// second to a `u32` of them.
    #[test]
    fn a_raffle_ends_within_the_widest_bounds_a_config_holds() {
        let widest = ConfigSettings {
            min_duration: 1,
            max_duration: u32::MAX,
            ..settings()
        };
        let ending = |end_ts| RaffleTerms { end_ts, ..terms() };

        for end_ts in [NOW + 1, NOW + i64::from(u32::MAX)] {
            ending(end_ts).validate(&widest, NOW).unwrap();
        }
        for end_ts in [NOW, NOW + i64::from(u32::MAX) + 1] {
            assert_error(
                ending(end_ts).validate(&widest, NOW),
                RaffleError::InvalidDuration,
            );
        }
    }

    /// Spec E-A4: a raffle's cap is 1 to the config's. A GM raffle takes 1.
    #[test]
    fn a_raffles_cap_is_one_to_the_configs() {
        for config_cap in [1, 5, MAX_ENTRY_CAP] {
            let settings = ConfigSettings {
                entry_cap: config_cap,
                ..settings()
            };
            let capped = |entry_cap| RaffleTerms {
                entry_cap,
                ..terms()
            };

            for entry_cap in 1..=config_cap {
                capped(entry_cap).validate(&settings, NOW).unwrap();
            }
            for entry_cap in [0, config_cap + 1, u8::MAX] {
                assert_error(
                    capped(entry_cap).validate(&settings, NOW),
                    RaffleError::InvalidRaffleCap,
                );
            }
        }
    }

    /// A creator doesn't choose the bonus. The terms state it, as the rules
    /// document does, so that a create fails when the config has another one
    /// by then (rules §7).
    #[test]
    fn the_bonus_is_the_configs() {
        for config_bonus in [0, 3, 200] {
            let settings = ConfigSettings {
                full_gang_bonus: config_bonus,
                ..settings()
            };
            let with = |full_gang_bonus| RaffleTerms {
                full_gang_bonus,
                ..terms()
            };

            with(config_bonus).validate(&settings, NOW).unwrap();
            for other in [config_bonus.wrapping_sub(1), config_bonus + 1] {
                assert_error(
                    with(other).validate(&settings, NOW),
                    RaffleError::FullGangBonusMismatch,
                );
            }
        }
    }

    /// A change of the config between the rules document and the create
    /// fails the create only when the config no longer allows a term. Terms
    /// that it still allows pass as they are, and the raffle has the end, the
    /// cap and the bonus they state (rules §7).
    #[test]
    fn a_config_change_fails_only_the_terms_it_no_longer_allows() {
        let week = 604_800;
        // What a rules document states that was written under the spec's
        // settings: a week, and a cap of 2.
        let stated = RaffleTerms {
            entry_cap: 2,
            ..terms()
        };
        assert_eq!(stated.end_ts, NOW + i64::from(week));
        stated.validate(&settings(), NOW).unwrap();

        let mut rules = membership_rules();
        rules.swap(0, 2);
        for still_allows in [
            // A lower cap that is at least the terms'.
            ConfigSettings {
                entry_cap: 9,
                ..settings()
            },
            ConfigSettings {
                entry_cap: 2,
                ..settings()
            },
            // Other bounds, with the end still within them.
            ConfigSettings {
                min_duration: week,
                max_duration: week,
                ..settings()
            },
            // Other membership rules: no term states them.
            ConfigSettings {
                membership_rules: rules,
                ..settings()
            },
        ] {
            still_allows.validate().unwrap();
            assert_ne!(still_allows, settings());

            stated.validate(&still_allows, NOW).unwrap();
            let raffle = Raffle::new(creation(EscrowKind::Token), &still_allows, &stated);
            assert_eq!(
                (raffle.end_ts, raffle.entry_cap, raffle.full_gang_bonus),
                (NOW + i64::from(week), 2, 3)
            );
        }

        for (no_longer_allows, error) in [
            (
                ConfigSettings {
                    entry_cap: 1,
                    ..settings()
                },
                RaffleError::InvalidRaffleCap,
            ),
            (
                ConfigSettings {
                    full_gang_bonus: 2,
                    ..settings()
                },
                RaffleError::FullGangBonusMismatch,
            ),
            (
                ConfigSettings {
                    min_duration: week + 1,
                    ..settings()
                },
                RaffleError::InvalidDuration,
            ),
            (
                ConfigSettings {
                    max_duration: week - 1,
                    ..settings()
                },
                RaffleError::InvalidDuration,
            ),
        ] {
            no_longer_allows.validate().unwrap();

            assert_error(stated.validate(&no_longer_allows, NOW), error);
        }
    }

    /// Spec E-C8: a raffle has its rules. The hash is a document's, so it is
    /// never all zero, and the URI is 1 to 96 bytes.
    #[test]
    fn a_raffle_names_its_rules() {
        let settings = settings();
        let hashed = |rules_hash| RaffleTerms {
            rules_hash,
            ..terms()
        };
        let published_at = |rules_uri: String| RaffleTerms {
            rules_uri,
            ..terms()
        };

        assert_error(
            hashed([0; 32]).validate(&settings, NOW),
            RaffleError::InvalidRulesHash,
        );
        // One bit anywhere makes it a hash.
        for byte in [0, 31] {
            let mut hash = [0; 32];
            hash[byte] = 1;
            hashed(hash).validate(&settings, NOW).unwrap();
        }

        let longest = usize::from(MAX_RULES_URI_LEN);
        for length in [1, 48, longest] {
            published_at("u".repeat(length))
                .validate(&settings, NOW)
                .unwrap();
        }
        for length in [0, longest + 1, 1_000] {
            assert_error(
                published_at("u".repeat(length)).validate(&settings, NOW),
                RaffleError::InvalidRulesUri,
            );
        }
        // The program doesn't read the scheme: the rules page does (rules
        // §2).
        published_at("https://example.com/rules.md".into())
            .validate(&settings, NOW)
            .unwrap();
    }

    #[test]
    fn a_raffle_has_a_title_of_1_to_64_bytes() {
        let settings = settings();
        let titled = |title: String| RaffleTerms { title, ..terms() };

        let longest = usize::from(MAX_TITLE_LEN);
        for length in [1, 16, longest] {
            titled("t".repeat(length)).validate(&settings, NOW).unwrap();
        }
        for length in [0, longest + 1, 1_000] {
            assert_error(
                titled("t".repeat(length)).validate(&settings, NOW),
                RaffleError::InvalidTitle,
            );
        }
        // Blank is a title too: the program reads no text.
        titled(" ".into()).validate(&settings, NOW).unwrap();
    }

    #[test]
    fn a_description_is_at_most_100_bytes_or_none() {
        let settings = settings();
        let described = |description: String| RaffleTerms {
            description,
            ..terms()
        };

        let longest = usize::from(MAX_DESCRIPTION_LEN);
        for length in [0, 1, longest] {
            described("d".repeat(length))
                .validate(&settings, NOW)
                .unwrap();
        }
        for length in [longest + 1, 1_000] {
            assert_error(
                described("d".repeat(length)).validate(&settings, NOW),
                RaffleError::InvalidDescription,
            );
        }
    }

    /// A length is in bytes, as the account is sized and as a transaction is
    /// counted. A pig is four of them.
    #[test]
    fn the_lengths_count_bytes_and_not_characters() {
        let settings = settings();
        let pigs = |count: usize| "🐷".repeat(count);
        assert_eq!(pigs(1).len(), 4);

        let fits = RaffleTerms {
            rules_uri: pigs(24),
            title: pigs(16),
            description: pigs(25),
            ..terms()
        };
        fits.validate(&settings, NOW).unwrap();

        let uri = RaffleTerms {
            rules_uri: pigs(25),
            ..fits.clone()
        };
        assert_error(uri.validate(&settings, NOW), RaffleError::InvalidRulesUri);
        let title = RaffleTerms {
            title: pigs(17),
            ..fits.clone()
        };
        assert_error(title.validate(&settings, NOW), RaffleError::InvalidTitle);
        let description = RaffleTerms {
            description: pigs(26),
            ..fits
        };
        assert_error(
            description.validate(&settings, NOW),
            RaffleError::InvalidDescription,
        );
    }

    /// The terms are checked in the order of their fields, so terms with
    /// several things wrong get the error of the first.
    #[test]
    fn the_terms_are_checked_in_the_order_of_their_fields() {
        let settings = settings();
        let good = terms();
        let mut terms = RaffleTerms {
            end_ts: NOW,
            entry_cap: 0,
            full_gang_bonus: 4,
            rules_hash: [0; 32],
            rules_uri: String::new(),
            title: String::new(),
            description: "d".repeat(usize::from(MAX_DESCRIPTION_LEN) + 1),
        };

        assert_error(terms.validate(&settings, NOW), RaffleError::InvalidDuration);
        terms.end_ts = good.end_ts;
        assert_error(
            terms.validate(&settings, NOW),
            RaffleError::InvalidRaffleCap,
        );
        terms.entry_cap = good.entry_cap;
        assert_error(
            terms.validate(&settings, NOW),
            RaffleError::FullGangBonusMismatch,
        );
        terms.full_gang_bonus = good.full_gang_bonus;
        assert_error(
            terms.validate(&settings, NOW),
            RaffleError::InvalidRulesHash,
        );
        terms.rules_hash = good.rules_hash;
        assert_error(terms.validate(&settings, NOW), RaffleError::InvalidRulesUri);
        terms.rules_uri = good.rules_uri.clone();
        assert_error(terms.validate(&settings, NOW), RaffleError::InvalidTitle);
        terms.title = good.title.clone();
        assert_error(
            terms.validate(&settings, NOW),
            RaffleError::InvalidDescription,
        );
        terms.description = good.description.clone();
        terms.validate(&settings, NOW).unwrap();
        assert_eq!(terms, good);
    }

    // The draw fee.

    /// At today's rent, 5,080 lamports per byte (docs/account-model.md,
    /// section 3), the fee is the one both documents give.
    #[test]
    fn the_draw_fee_pays_for_three_pending_requests_and_the_vault() {
        let rent = Rent::with_lamports_per_byte(5_080);
        // A pending request's account, and an account without data.
        let (request, vault) = (rent.minimum_balance(749), rent.minimum_balance(0));
        assert_eq!((request, vault), (4_455_160, 650_240));

        let fee = Raffle::draw_fee(&rent);

        assert_eq!(fee, 3 * (500_000 + request) + vault);
        assert_eq!(fee, 15_515_720);
        let sentence = format!("The draw fee is {} lamports", grouped(fee));
        assert!(doc_says(&sentence), "{sentence}");
        assert!(INSTRUCTIONS.says(&sentence), "{sentence}");
    }

    /// The fee follows the Rent sysvar: its rate has changed before (PIG-114
    /// §3).
    #[test]
    fn the_draw_fee_follows_the_rent() {
        // The rate until it dropped, which LiteSVM still has.
        assert_eq!(
            Raffle::draw_fee(&Rent::default()),
            3 * (500_000 + (128 + 749) * 6_960) + 128 * 6_960
        );
        // Without rent, the provider's fees are what is left.
        assert_eq!(Raffle::draw_fee(&Rent::free()), 1_500_000);
    }

    /// The fee is counted once, at the rent of the create, and a request is
    /// paid at the rent of its own moment. A fee that was three requests'
    /// worth to the lamport is fewer once the rate has risen: two at the rate
    /// that clusters had before it dropped (docs/instructions.md, section
    /// 3).
    #[test]
    fn the_draw_fee_of_one_rent_pays_for_fewer_requests_at_a_higher_one() {
        let fee = Raffle::draw_fee(&Rent::with_lamports_per_byte(5_080));
        // How many requests the vault pays for at `rate` while all of them
        // are pending, and stays an account.
        let pending_at = |rate: u64| {
            let rent = Rent::with_lamports_per_byte(rate);
            let request =
                VRF_REQUEST_FEE_LAMPORTS + rent.minimum_balance(usize::from(VRF_REQUEST_SPACE));
            (fee - rent.minimum_balance(0)) / request
        };

        // Nothing to spare at the create's own rate.
        assert_eq!((pending_at(5_080), pending_at(5_081)), (3, 2));
        assert_eq!(pending_at(6_960), 2);
        assert_eq!((pending_at(7_712), pending_at(7_713)), (2, 1));
        assert_eq!((pending_at(14_941), pending_at(14_942)), (1, 0));

        // What three would take at the old rate, as the document gives it.
        let short = Raffle::draw_fee(&Rent::with_lamports_per_byte(6_960)) - fee;
        assert_eq!(short, 5_186_920);
        let sentence = format!("three would need {} lamports more", grouped(short));
        assert!(INSTRUCTIONS.says(&sentence), "{sentence}");
    }

    #[test]
    fn the_draw_fee_saturates_instead_of_overflowing() {
        // A rate at which one request's rent still fits a `u64`, and three
        // of them don't.
        let rent = Rent::with_lamports_per_byte(u64::MAX / 1_000);

        assert_eq!(Raffle::draw_fee(&rent), u64::MAX);
    }

    #[test]
    fn raffle_state_bytes_are_stable() {
        assert_enum("RaffleState", RaffleState::ALL, &[0, 1, 2, 3, 4]);
    }

    #[test]
    fn escrow_kind_bytes_are_stable() {
        assert_enum("EscrowKind", EscrowKind::ALL, &[0, 1]);
    }

    #[test]
    fn cancel_reason_bytes_are_stable() {
        assert_enum("CancelReason", CancelReason::ALL, &[0, 1, 2, 3, 4, 255]);
    }

    #[test]
    fn a_raffle_reads_its_bytes_as_enums_and_rejects_unknown_ones() {
        let mut raffle = raffle();
        assert_eq!(raffle.state().unwrap(), RaffleState::Drawn);
        assert_eq!(raffle.escrow_kind().unwrap(), EscrowKind::Core);
        assert_eq!(raffle.cancel_reason().unwrap(), CancelReason::Other);

        raffle.state = 5;
        raffle.escrow_kind = 2;
        raffle.cancel_reason = 5;
        assert_error(raffle.state(), RaffleError::InvalidRaffleState);
        assert_error(raffle.escrow_kind(), RaffleError::InvalidEscrowKind);
        assert_error(raffle.cancel_reason(), RaffleError::InvalidCancelReason);
    }

    #[test]
    fn the_state_machine_has_exactly_the_edges_of_the_spec() {
        use RaffleState::{Active, Cancelled, Drawing, Drawn, Settled};
        let edges = [
            (Active, Drawing),
            (Active, Settled),
            (Active, Cancelled),
            (Drawing, Drawn),
            (Drawing, Cancelled),
            (Drawn, Settled),
        ];

        for &from in RaffleState::ALL {
            for &to in RaffleState::ALL {
                let edge = edges.contains(&(from, to));
                assert_eq!(from.can_become(to), edge, "{from:?} -> {to:?}");
            }
        }
        // The document's table of state changes is these edges and no others.
        let rows: Vec<String> = edges
            .iter()
            .map(|(from, to)| format!("| {from:?} → {to:?} |"))
            .collect();
        assert_table("### Changes of state", "", &rows);
    }

    #[test]
    fn terminal_states_have_no_way_out() {
        for &state in RaffleState::ALL {
            let has_exit = RaffleState::ALL.iter().any(|&next| state.can_become(next));
            assert_eq!(state.is_terminal(), !has_exit, "{state:?}");
        }
        assert!(RaffleState::Settled.is_terminal());
        assert!(RaffleState::Cancelled.is_terminal());
    }

    #[test]
    fn transition_follows_an_edge_and_refuses_anything_else() {
        let mut raffle = raffle_in(RaffleState::Active, 0);

        raffle.transition(RaffleState::Drawing).unwrap();
        raffle.transition(RaffleState::Drawn).unwrap();
        assert_eq!(raffle.state().unwrap(), RaffleState::Drawn);

        // Not backwards, not to itself, and no cancel once a winner is drawn.
        for next in [
            RaffleState::Active,
            RaffleState::Drawing,
            RaffleState::Drawn,
            RaffleState::Cancelled,
        ] {
            assert_error(raffle.transition(next), RaffleError::InvalidTransition);
            assert_eq!(raffle.state().unwrap(), RaffleState::Drawn);
        }

        raffle.transition(RaffleState::Settled).unwrap();
        for &next in RaffleState::ALL {
            assert_error(raffle.transition(next), RaffleError::InvalidTransition);
        }
    }

    #[test]
    fn transition_refuses_a_state_byte_it_does_not_know() {
        let mut raffle = raffle();
        raffle.state = 9;

        assert_error(
            raffle.transition(RaffleState::Settled),
            RaffleError::InvalidRaffleState,
        );
        assert_eq!(raffle.state, 9);
    }

    // What a claim counts.

    /// A claim's entries come after the raffle's, and its accounts on top of
    /// the ones that are open: a position and three receipts, then two
    /// receipts for a wallet whose position exists.
    #[test]
    fn a_claim_adds_its_entries_and_its_entry_accounts() {
        let mut raffle = Raffle::new(creation(EscrowKind::Token), &settings(), &terms());
        let created = raffle.clone();

        raffle.count_claim(3, 4).unwrap();
        assert_eq!((raffle.total_entries, raffle.open_entry_accounts), (3, 4));
        raffle.count_claim(2, 2).unwrap();
        assert_eq!((raffle.total_entries, raffle.open_entry_accounts), (5, 6));

        // Nothing else about the raffle moves.
        assert_eq!(
            raffle,
            Raffle {
                total_entries: 5,
                open_entry_accounts: 6,
                ..created
            }
        );
    }

    /// Spec E-D9: the counts are checked. A raffle whose entries, or whose
    /// entry accounts, wouldn't fit their `u32` refuses the claim and keeps
    /// both counts, where a count that wrapped would start again at zero:
    /// the next range would be one that a wallet already holds.
    #[test]
    fn a_count_that_would_not_fit_refuses_the_claim() {
        let full = |total_entries, open_entry_accounts| Raffle {
            total_entries,
            open_entry_accounts,
            ..raffle()
        };

        // The last entry there is, and the last account.
        let mut raffle = full(u32::MAX - 1, u32::MAX - 2);
        raffle.count_claim(1, 2).unwrap();
        assert_eq!(
            (raffle.total_entries, raffle.open_entry_accounts),
            (u32::MAX, u32::MAX)
        );

        for (total_entries, open_entry_accounts, entries, entry_accounts) in [
            // One entry too many, with room for the accounts.
            (u32::MAX, 0, 1, 1),
            (u32::MAX - 9, 0, 10, 11),
            (u32::MAX - 12, 0, 13, 13),
            // One account too many, with room for the entries.
            (0, u32::MAX, 1, 1),
            (0, u32::MAX - 10, 10, 11),
            // Both.
            (u32::MAX, u32::MAX, u8::MAX, u32::MAX),
        ] {
            let mut raffle = full(total_entries, open_entry_accounts);
            assert_error(
                raffle.count_claim(entries, entry_accounts),
                RaffleError::RaffleFull,
            );
            assert_eq!(raffle, full(total_entries, open_entry_accounts));
        }

        // A claim that adds nothing fits a raffle that is full.
        let mut raffle = full(u32::MAX, u32::MAX);
        raffle.count_claim(0, 0).unwrap();
        assert_eq!(raffle, full(u32::MAX, u32::MAX));
    }

    // The draw's request.

    /// The cluster's clock at `unix_timestamp`, in `slot`.
    fn clock(unix_timestamp: i64, slot: u64) -> Clock {
        Clock {
            slot,
            unix_timestamp,
            ..Clock::default()
        }
    }

    /// A raffle that ended at `NOW + 7 * DAY` with `total_entries` entries,
    /// as its claims left it: Active, and nothing requested.
    fn ended(total_entries: u32) -> Raffle {
        Raffle {
            total_entries,
            open_entry_accounts: total_entries,
            ..Raffle::new(creation(EscrowKind::Token), &settings(), &terms())
        }
    }

    const END: i64 = NOW + 7 * DAY;
    const SLOT_HASH: [u8; 32] = [2; 32];

    /// The seed is the sha256 of its four parts, end to end: the prefix, the
    /// raffle, the request's number as a little-endian `u32`, and the slot's
    /// hash. The values are fixed here, so that a client can hold its own
    /// derivation to the same ones (clients/rust).
    #[test]
    fn the_draw_seed_is_the_sha256_of_its_four_parts() {
        let seed = Raffle::draw_seed(&key(1), 1, &SLOT_HASH);

        let mut hashed = b"raffle-draw".to_vec();
        hashed.extend_from_slice(&[1; 32]);
        hashed.extend_from_slice(&[1, 0, 0, 0]);
        hashed.extend_from_slice(&[2; 32]);
        assert_eq!(hashed.len(), 11 + 32 + 4 + 32);
        assert_eq!(seed, solana_sha256_hasher::hash(&hashed).to_bytes());
        let hex: String = seed.iter().map(|byte| format!("{byte:02x}")).collect();
        assert_eq!(
            hex,
            "a4b005b44c38d3bf9ccae9cb234a7e45cf05c6535c5467e349c4a0095ac0dc33"
        );
        // Both documents give the recipe as the code has it.
        let recipe = "`sha256(b\"raffle-draw\", raffle, vrf_requests, slot hash)`";
        assert!(doc_says(recipe), "{recipe}");
        assert!(INSTRUCTIONS.says(recipe), "{recipe}");
    }

    /// Each part makes the seed another one: no other raffle has a request's
    /// seed, nor has the raffle's own next request, nor a request that names
    /// another slot. A seed is never zero, which the provider refuses.
    #[test]
    fn each_part_of_the_draw_seed_makes_it_another_seed() {
        let seed = Raffle::draw_seed(&key(1), 1, &SLOT_HASH);

        let others = [
            Raffle::draw_seed(&key(3), 1, &SLOT_HASH),
            Raffle::draw_seed(&key(1), 2, &SLOT_HASH),
            // The number is four bytes, and each of them counts.
            Raffle::draw_seed(&key(1), 1 + (1 << 8), &SLOT_HASH),
            Raffle::draw_seed(&key(1), 1 + (1 << 24), &SLOT_HASH),
            Raffle::draw_seed(&key(1), 1, &[3; 32]),
            // The raffle and the slot's hash don't stand in for each other.
            Raffle::draw_seed(&Pubkey::new_from_array(SLOT_HASH), 1, &[1; 32]),
        ];
        for (index, other) in others.iter().enumerate() {
            assert_ne!(*other, seed, "{index}");
            assert_ne!(*other, [0; 32], "{index}");
            assert!(!others[..index].contains(other), "{index}");
        }
        assert_ne!(seed, [0; 32]);
    }

    /// A request moves an ended raffle with an entry to Drawing, and writes
    /// what the request is: when it came, in which slot, its number and its
    /// seed. Nothing else of the raffle changes: its entries are final.
    #[test]
    fn a_request_moves_an_ended_raffle_to_drawing_with_its_seed() {
        let mut raffle = ended(5);
        let before = raffle.clone();
        let address = key(11);

        raffle
            .request_draw(
                &address,
                &clock(END + 30, 512_345_678),
                Answered::No,
                Some(SLOT_HASH),
            )
            .unwrap();

        assert_eq!(
            raffle,
            Raffle {
                state: RaffleState::Drawing.into(),
                draw_requested_at: END + 30,
                vrf_requests: 1,
                vrf_requested_slot: 512_345_678,
                vrf_seed: Raffle::draw_seed(&address, 1, &SLOT_HASH),
                ..before
            }
        );
        assert_ne!(raffle.vrf_seed, [0; 32]);
        // No winner yet, and no claim window.
        assert_eq!((raffle.winner, raffle.drawn_at), (Pubkey::default(), 0));
        assert_eq!(raffle.claim_expires_at(), None);
        // The entries are final: the raffle is no longer live, at any time.
        assert!(!raffle.is_live(END - 1) && !raffle.has_ended(END + 30));
    }

    /// Spec E-D3: a draw opens at `end_ts`, to the second, and not before.
    /// It is the second at which a claim is too late (spec E-E6).
    #[test]
    fn a_draw_opens_at_the_end_and_not_before() {
        for now in [NOW, END - DAY, END - 1] {
            let mut raffle = ended(5);
            assert!(raffle.is_live(now), "{now}");
            assert_error(
                raffle.request_draw(&key(11), &clock(now, 1), Answered::No, Some(SLOT_HASH)),
                RaffleError::RaffleNotEnded,
            );
            assert_eq!(raffle, ended(5), "{now}");
        }
        for now in [END, END + 1, END + 365 * DAY, i64::MAX] {
            let mut raffle = ended(5);
            assert!(!raffle.is_live(now), "{now}");
            raffle
                .request_draw(&key(11), &clock(now, 1), Answered::No, Some(SLOT_HASH))
                .unwrap();
            assert_eq!(raffle.draw_requested_at, now);
        }
    }

    /// Spec E-D1 and R17: a raffle without an entry has nobody to draw, and
    /// one entry is enough.
    #[test]
    fn a_raffle_without_an_entry_has_no_draw() {
        let mut raffle = ended(0);
        assert_error(
            raffle.request_draw(&key(11), &clock(END, 1), Answered::No, Some(SLOT_HASH)),
            RaffleError::RaffleHasNoEntries,
        );
        assert_eq!(raffle, ended(0));

        for total_entries in [1, 2, 25_000, u32::MAX] {
            let mut raffle = ended(total_entries);
            raffle
                .request_draw(&key(11), &clock(END, 1), Answered::No, Some(SLOT_HASH))
                .unwrap();
            assert_eq!(raffle.total_entries, total_entries);
        }
    }

    /// Spec E-D3: a raffle's draw opens once. Only an Active raffle moves to
    /// Drawing. One that is Drawing takes no request before the retry
    /// timeout, and one past its draw or cancelled takes none, whatever the
    /// clock says.
    #[test]
    fn only_an_active_raffle_opens_its_draw() {
        for &state in RaffleState::ALL {
            let in_state = || Raffle {
                state: state.into(),
                ..ended(5)
            };
            let mut raffle = in_state();
            let requested =
                raffle.request_draw(&key(11), &clock(END, 1), Answered::No, Some(SLOT_HASH));

            match state {
                RaffleState::Active => {
                    requested.unwrap();
                    assert_eq!(raffle.state().unwrap(), RaffleState::Drawing);
                }
                RaffleState::Drawing => {
                    assert_error(requested, RaffleError::VrfRequestTooRecent);
                    assert_eq!(raffle, in_state());
                }
                _ => {
                    assert_error(requested, RaffleError::InvalidTransition);
                    assert_eq!(raffle, in_state(), "{state:?}");
                }
            }
        }

        // The request it took moved it to Drawing: a second one, in the same
        // slot or in any other before the retry timeout, is refused.
        let mut raffle = ended(5);
        raffle
            .request_draw(&key(11), &clock(END, 1), Answered::No, Some(SLOT_HASH))
            .unwrap();
        let drawing = raffle.clone();
        for slot in [1, 2, VRF_RETRY_TIMEOUT_SLOTS] {
            assert_error(
                raffle.request_draw(
                    &key(11),
                    &clock(END + 600, slot),
                    Answered::No,
                    Some([3; 32]),
                ),
                RaffleError::VrfRequestTooRecent,
            );
            assert_eq!(raffle, drawing, "{slot}");
        }

        // A state byte the program doesn't know is no state to leave.
        let mut raffle = Raffle {
            state: 9,
            ..ended(5)
        };
        assert_error(
            raffle.request_draw(&key(11), &clock(END, 1), Answered::No, Some(SLOT_HASH)),
            RaffleError::InvalidRaffleState,
        );
    }

    /// A request names a slot whose hash the chain still has among its
    /// recent ones. Without one there is no seed, and no request.
    #[test]
    fn a_request_without_a_recent_slots_hash_is_refused() {
        let mut raffle = ended(5);

        assert_error(
            raffle.request_draw(&key(11), &clock(END, 1), Answered::No, None),
            RaffleError::SeedSlotNotRecent,
        );
        assert_eq!(raffle, ended(5));
    }

    /// The state, the end, the entries, and then the slot: a raffle with
    /// several of them wrong gets the error of the first.
    #[test]
    fn a_requests_checks_come_in_their_order() {
        // Cancelled, before its end, without an entry, and no slot's hash.
        let mut raffle = Raffle {
            state: RaffleState::Cancelled.into(),
            ..ended(0)
        };
        let early = clock(END - 1, 1);
        let on_time = clock(END, 1);

        assert_error(
            raffle.request_draw(&key(11), &early, Answered::No, None),
            RaffleError::InvalidTransition,
        );
        raffle.state = RaffleState::Active.into();
        assert_error(
            raffle.request_draw(&key(11), &early, Answered::No, None),
            RaffleError::RaffleNotEnded,
        );
        assert_error(
            raffle.request_draw(&key(11), &on_time, Answered::No, None),
            RaffleError::RaffleHasNoEntries,
        );
        raffle.total_entries = 1;
        assert_error(
            raffle.request_draw(&key(11), &on_time, Answered::No, None),
            RaffleError::SeedSlotNotRecent,
        );
        raffle
            .request_draw(&key(11), &on_time, Answered::No, Some(SLOT_HASH))
            .unwrap();
    }

    /// The request's number only counts up. No raffle comes near its last
    /// value: a count that stopped there would repeat the number, and a
    /// request would still have a seed of its own slot.
    #[test]
    fn the_request_count_stops_at_its_last_value() {
        let mut raffle = Raffle {
            vrf_requests: u32::MAX,
            ..ended(5)
        };

        raffle
            .request_draw(&key(11), &clock(END, 1), Answered::No, Some(SLOT_HASH))
            .unwrap();

        assert_eq!(raffle.vrf_requests, u32::MAX);
        assert_eq!(
            raffle.vrf_seed,
            Raffle::draw_seed(&key(11), u32::MAX, &SLOT_HASH)
        );
    }

    // Asking again.

    /// Spec E-D4: a raffle whose latest request goes unanswered asks again
    /// once `VRF_RETRY_TIMEOUT_SLOTS` have passed since the slot that request
    /// ran in, and not a slot before. The request is the next one: its
    /// number, the slot it runs in and its seed, which the draw takes from
    /// then on. The raffle stays Drawing, and `draw_requested_at` stays the
    /// first request's, which the break-glass delay counts from.
    #[test]
    fn a_drawing_raffle_asks_again_once_the_retry_timeout_has_passed() {
        let first = drawing(5);
        let requested_in = first.vrf_requested_slot;
        let retry = requested_in + VRF_RETRY_TIMEOUT_SLOTS;
        assert_eq!(first.retry_slot(), Some(retry));
        let later = END + 10 * 60;

        for slot in [requested_in, requested_in + 1, retry - 1] {
            let mut raffle = first.clone();
            assert_error(
                raffle.request_draw(&address(), &clock(later, slot), Answered::No, Some([3; 32])),
                RaffleError::VrfRequestTooRecent,
            );
            assert_eq!(raffle, first, "{slot}");
        }
        for slot in [retry, retry + 1, u64::MAX] {
            let mut raffle = first.clone();
            raffle
                .request_draw(&address(), &clock(later, slot), Answered::No, Some([3; 32]))
                .unwrap();

            assert_eq!(
                raffle,
                Raffle {
                    vrf_requests: 2,
                    vrf_requested_slot: slot,
                    vrf_seed: Raffle::draw_seed(&address(), 2, &[3; 32]),
                    ..first.clone()
                },
                "{slot}"
            );
            assert_eq!(raffle.state().unwrap(), RaffleState::Drawing);
            assert_eq!(raffle.draw_requested_at, END);
            // The draw waits for the new request's answer, and no other.
            assert_eq!(raffle.awaited_seed().unwrap(), raffle.vrf_seed);
            assert_ne!(raffle.vrf_seed, first.vrf_seed);
        }
    }

    /// The retry timeout counts from the latest request, so a third request
    /// waits for it after the second. The break-glass delay counts from the
    /// first, however many came after it.
    #[test]
    fn each_request_starts_the_retry_timeout_again() {
        let mut raffle = drawing(5);
        let second_in = raffle.vrf_requested_slot + VRF_RETRY_TIMEOUT_SLOTS;
        raffle
            .request_draw(
                &address(),
                &clock(END + 300, second_in),
                Answered::No,
                Some([3; 32]),
            )
            .unwrap();
        let third_in = second_in + VRF_RETRY_TIMEOUT_SLOTS;
        assert_eq!(raffle.retry_slot(), Some(third_in));
        let second = raffle.clone();

        assert_error(
            raffle.request_draw(
                &address(),
                &clock(END + 600, third_in - 1),
                Answered::No,
                Some([4; 32]),
            ),
            RaffleError::VrfRequestTooRecent,
        );
        assert_eq!(raffle, second);
        raffle
            .request_draw(
                &address(),
                &clock(END + 600, third_in),
                Answered::No,
                Some([4; 32]),
            )
            .unwrap();

        assert_eq!(
            (raffle.vrf_requests, raffle.vrf_requested_slot),
            (3, third_in)
        );
        assert_eq!(raffle.vrf_seed, Raffle::draw_seed(&address(), 3, &[4; 32]));
        assert_eq!(raffle.draw_requested_at, END);
        assert_eq!(raffle.break_glass_at(), Some(END + BREAK_GLASS_DELAY_SECS));
    }

    /// An answer that is out stands (PIG-114 §3): a raffle whose latest
    /// request the provider has answered asks no more, however long ago the
    /// request was, and stays as it was for its winner. A first request
    /// replaces nothing, so no answer comes into it.
    #[test]
    fn an_answered_request_is_not_asked_again() {
        let first = drawing(5);
        for slot in [first.retry_slot().unwrap(), u64::MAX] {
            let mut raffle = first.clone();
            assert_error(
                raffle.request_draw(
                    &address(),
                    &clock(END + DAY, slot),
                    Answered::Fully,
                    Some([3; 32]),
                ),
                RaffleError::VrfRequestFulfilled,
            );
            assert_eq!(raffle, first, "{slot}");
        }

        let mut raffle = ended(5);
        raffle
            .request_draw(&address(), &clock(END, 1), Answered::Fully, Some(SLOT_HASH))
            .unwrap();
        assert_eq!(raffle.vrf_requests, 1);
    }

    /// Security finding F-3: nor does an answer on its way. A raffle whose
    /// latest request has answers short of the quorum asks no more, however
    /// long ago the request was: whoever saw the answer that completes the
    /// quorum before it landed could otherwise ask again ahead of it, for a
    /// second draw. The raffle stays as it was, waiting for the rest of the
    /// quorum. A first request replaces nothing, so no answer comes into it.
    #[test]
    fn a_partly_answered_request_is_not_asked_again() {
        let first = drawing(5);
        for slot in [first.retry_slot().unwrap(), u64::MAX] {
            let mut raffle = first.clone();
            assert_error(
                raffle.request_draw(
                    &address(),
                    &clock(END + DAY, slot),
                    Answered::Partly,
                    Some([3; 32]),
                ),
                RaffleError::VrfRequestPartlyAnswered,
            );
            assert_eq!(raffle, first, "{slot}");
            assert_eq!(raffle.awaited_seed().unwrap(), first.vrf_seed);
        }

        let mut raffle = ended(5);
        raffle
            .request_draw(
                &address(),
                &clock(END, 1),
                Answered::Partly,
                Some(SLOT_HASH),
            )
            .unwrap();
        assert_eq!(raffle.vrf_requests, 1);
    }

    /// The state, the retry timeout, the answer, and then the slot: a raffle
    /// asked again with several of them wrong gets the error of the first.
    /// The answer is one check, whether a quorum has given it or only some
    /// of the provider's authorities.
    #[test]
    fn a_later_requests_checks_come_in_their_order() {
        let first = drawing(5);
        let too_early = clock(END + 60, first.vrf_requested_slot + 1);
        let in_time = clock(END + 600, first.retry_slot().unwrap());
        let mut raffle = Raffle {
            state: RaffleState::Drawn.into(),
            ..first.clone()
        };

        assert_error(
            raffle.request_draw(&address(), &too_early, Answered::Fully, None),
            RaffleError::InvalidTransition,
        );
        raffle.state = RaffleState::Drawing.into();
        assert_error(
            raffle.request_draw(&address(), &too_early, Answered::Fully, None),
            RaffleError::VrfRequestTooRecent,
        );
        assert_error(
            raffle.request_draw(&address(), &in_time, Answered::Fully, None),
            RaffleError::VrfRequestFulfilled,
        );
        assert_error(
            raffle.request_draw(&address(), &in_time, Answered::Partly, None),
            RaffleError::VrfRequestPartlyAnswered,
        );
        assert_error(
            raffle.request_draw(&address(), &in_time, Answered::No, None),
            RaffleError::SeedSlotNotRecent,
        );
        assert_eq!(raffle, first);
        raffle
            .request_draw(&address(), &in_time, Answered::No, Some([3; 32]))
            .unwrap();
    }

    /// The seed that a request replaces, which `request_draw` reads the
    /// provider's answer to: none for a first request, live or ended, and
    /// the latest for a raffle that is Drawing, from its retry slot on.
    #[test]
    fn a_later_request_replaces_the_latest_seed_and_a_first_one_none() {
        let live = Raffle::new(creation(EscrowKind::Token), &settings(), &terms());
        for slot in [0, 1, u64::MAX] {
            assert_eq!(live.replaced_seed(slot).unwrap(), None);
            assert_eq!(ended(5).replaced_seed(slot).unwrap(), None);
        }

        let raffle = drawing(5);
        let retry = raffle.retry_slot().unwrap();
        assert_error(
            raffle.replaced_seed(retry - 1),
            RaffleError::VrfRequestTooRecent,
        );
        assert_eq!(raffle.replaced_seed(retry).unwrap(), Some(raffle.vrf_seed));

        for state in [
            RaffleState::Drawn,
            RaffleState::Settled,
            RaffleState::Cancelled,
        ] {
            let past = Raffle {
                state: state.into(),
                ..raffle.clone()
            };
            assert_error(past.replaced_seed(u64::MAX), RaffleError::InvalidTransition);
        }
        let unknown = Raffle { state: 9, ..raffle };
        assert_error(
            unknown.replaced_seed(u64::MAX),
            RaffleError::InvalidRaffleState,
        );
    }

    /// The retry slot and the break-glass time exist only while a raffle is
    /// Drawing, as the claim window exists only while it is Drawn. Before
    /// the first request both counts are zero: a time computed from them
    /// anyway would be one that every clock is past.
    #[test]
    fn only_a_drawing_raffle_has_a_retry_slot_or_a_break_glass_time() {
        for &state in RaffleState::ALL {
            let raffle = Raffle {
                state: state.into(),
                ..drawing(5)
            };
            let is_drawing = state == RaffleState::Drawing;
            assert_eq!(raffle.retry_slot().is_some(), is_drawing, "{state:?}");
            assert_eq!(raffle.break_glass_at().is_some(), is_drawing, "{state:?}");
        }
        let raffle = drawing(5);
        assert_eq!(raffle.retry_slot(), Some(512_345_678 + 750));
        assert_eq!(raffle.break_glass_at(), Some(END + 7 * DAY));
    }

    #[test]
    fn the_retry_slot_and_the_break_glass_time_saturate_instead_of_overflowing() {
        let raffle = Raffle {
            vrf_requested_slot: u64::MAX - 1,
            draw_requested_at: i64::MAX - 1,
            ..drawing(5)
        };

        assert_eq!(raffle.retry_slot(), Some(u64::MAX));
        assert_eq!(raffle.break_glass_at(), Some(i64::MAX));
    }

    // The draw's answer.

    /// The raffle's own address in these tests, which its positions name.
    fn address() -> Pubkey {
        key(11)
    }

    /// A raffle with `total_entries` entries, whose draw was requested at its
    /// end: Drawing, and waiting for the answer to its first request.
    fn drawing(total_entries: u32) -> Raffle {
        let mut raffle = ended(total_entries);
        raffle
            .request_draw(
                &address(),
                &clock(END, 512_345_678),
                Answered::No,
                Some(SLOT_HASH),
            )
            .unwrap();
        raffle
    }

    /// Randomness whose first 8 bytes are `value` as a little-endian `u64`,
    /// and whose other 56 bytes are `rest` each.
    fn randomness(value: u64, rest: u8) -> [u8; 64] {
        let mut randomness = [rest; 64];
        randomness[..8].copy_from_slice(&value.to_le_bytes());
        randomness
    }

    /// `wallet`'s position in `raffle`, with a range for each of its claims.
    fn position(raffle: Pubkey, wallet: Pubkey, ranges: &[(u32, u8)]) -> EntryPosition {
        let mut position = EntryPosition::new(250, raffle, wallet);
        for (place, &(start, count)) in ranges.iter().enumerate() {
            position.ranges[place] = EntryRange { start, count };
        }
        position.range_count = u8::try_from(ranges.len()).unwrap();
        position
    }

    /// When the answer is recorded: a minute and a half after the request.
    const DRAWN_AT: i64 = END + 90;

    /// The answer moves a raffle that is Drawing to Drawn, with the
    /// randomness, the winning entry, the wallet of the position that holds
    /// it, and the time. Nothing else of the raffle changes, and the winner's
    /// claim window opens.
    #[test]
    fn an_answer_moves_a_drawing_raffle_to_drawn_with_its_winner() {
        let mut raffle = drawing(5);
        let before = raffle.clone();
        // 7 modulo 5.
        let answer = randomness(7, 0xab);
        let winner = position(address(), key(12), &[(1, 3)]);

        raffle
            .draw_winner(&address(), Some(answer), &winner, DRAWN_AT)
            .unwrap();

        assert_eq!(
            raffle,
            Raffle {
                state: RaffleState::Drawn.into(),
                vrf_randomness: answer,
                winner_index: 2,
                winner: key(12),
                drawn_at: DRAWN_AT,
                ..before
            }
        );
        assert_eq!(raffle.claim_expires_at(), Some(DRAWN_AT + 30 * DAY));
        assert_eq!(raffle.backstop_at(), Some(DRAWN_AT + 60 * DAY));
    }

    /// The winning entry is the first 8 bytes of the randomness as a
    /// little-endian `u64`, modulo the raffle's entries. The other 56 bytes
    /// don't count. The values are fixed here, so that a client can hold its
    /// own to the same ones (clients/rust, clients/ts).
    #[test]
    fn the_winning_entry_is_the_first_8_bytes_modulo_the_entries() {
        // The bytes 1 to 64: the first 8 are 0x0807060504030201.
        let sample: [u8; 64] = core::array::from_fn(|place| u8::try_from(place + 1).unwrap());
        assert_eq!(
            u64::from_le_bytes(*sample.first_chunk().unwrap()),
            578_437_695_752_307_201
        );
        for (total_entries, index) in [(1, 0), (2, 1), (3, 0), (13, 5), (25_000, 7_201)] {
            assert_eq!(
                Raffle::winner_index(&sample, total_entries),
                Some(index),
                "{total_entries}"
            );
        }
        // The other 56 bytes don't count.
        for rest in [0, 0x5a, 0xff] {
            assert_eq!(
                Raffle::winner_index(&randomness(1_000_003, rest), 1_000),
                Some(3)
            );
        }
        // The highest the 8 bytes hold, in the largest raffle there can be:
        // 2^64 - 1 is a multiple of 2^32 - 1.
        assert_eq!(Raffle::winner_index(&randomness(u64::MAX, 0), 1), Some(0));
        assert_eq!(
            Raffle::winner_index(&randomness(u64::MAX, 0), u32::MAX),
            Some(0)
        );
        assert_eq!(
            Raffle::winner_index(&randomness(u64::MAX - 1, 0), u32::MAX),
            Some(u32::MAX - 1)
        );
        // A raffle without an entry has no draw.
        assert_eq!(Raffle::winner_index(&sample, 0), None);
    }

    /// Spec E-D8: the modulo is biased, and the bias is accepted. Of the
    /// 2⁶⁴ values of the 8 bytes, each index below `2⁶⁴ mod n` is drawn by
    /// `⌊2⁶⁴ / n⌋ + 1` of them, and each one above by `⌊2⁶⁴ / n⌋`. The
    /// counts are checked here for every value of a single byte, and the
    /// figures the document gives for 2⁶⁴ are worked out.
    #[test]
    fn the_modulo_bias_is_one_value_in_each_count() {
        // The same rule for a single byte's 256 values, counted.
        for total_entries in 1..=40_u32 {
            let mut drawn = vec![0_u32; usize::try_from(total_entries).unwrap()];
            for value in 0..=u8::MAX {
                let index =
                    Raffle::winner_index(&randomness(value.into(), 0), total_entries).unwrap();
                drawn[usize::try_from(index).unwrap()] += 1;
            }
            let (each, more) = (256 / total_entries, 256 % total_entries);
            for (index, count) in (0..).zip(drawn) {
                let expected = if index < more { each + 1 } else { each };
                assert_eq!(count, expected, "{index} of {total_entries}");
            }
        }

        // One part in `⌊2⁶⁴ / n⌋`, for the spec's 25,000 Piggies.
        let values = 1_u128 << 64;
        let each = |total_entries: u128| values / total_entries;
        assert_eq!(
            (each(25_000), values % 25_000),
            (737_869_762_948_382, 1_616)
        );
        assert!(each(25_000) > 1 << 49);
        // At most 2⁻⁴⁰ for up to 2²⁴ entries, and no further.
        assert!(each((1 << 24) - 1) > 1 << 40);
        assert_eq!(each(1 << 24), 1 << 40);
        assert!(each((1 << 24) + 1) < 1 << 40);
        for figure in [
            "one in 737,869,762,948,382 for 25,000 entries",
            "below 2⁻⁴⁹",
            "at most 2⁻⁴⁰ for up to 2²⁴",
        ] {
            assert!(INSTRUCTIONS.says(figure), "{figure}");
        }
    }

    /// Spec E-D6 and R18: the position passed has to hold the winning entry,
    /// in any of its ranges. The raffle's first entry and its last can win,
    /// and so can an entry of a wallet's second or third claim. Every
    /// position but the one that holds the index is refused, and leaves the
    /// raffle as it was.
    #[test]
    fn only_the_position_that_holds_the_winning_entry_wins() {
        // Three wallets in 13 entries: the second and the third claimed
        // twice, around each other.
        let positions = [
            position(address(), key(21), &[(0, 3)]),
            position(address(), key(22), &[(3, 2), (9, 1)]),
            position(address(), key(23), &[(5, 4), (10, 3)]),
        ];
        for (index, holder) in [
            // The first entry, and the last.
            (0, 0),
            (12, 2),
            // Each range's first and last entry.
            (2, 0),
            (3, 1),
            (4, 1),
            (9, 1),
            (5, 2),
            (8, 2),
            (10, 2),
        ] {
            // Randomness of three values that leave `index` modulo 13.
            for value in [index, index + 13, u64::from(u32::MAX) * 13 + index] {
                let answer = randomness(value, 0x77);
                for (place, position) in positions.iter().enumerate() {
                    let mut raffle = drawing(13);
                    let drawn = raffle.draw_winner(&address(), Some(answer), position, DRAWN_AT);
                    if place == holder {
                        drawn.unwrap();
                        assert_eq!(
                            (raffle.winner_index, raffle.winner),
                            (u32::try_from(index).unwrap(), position.wallet)
                        );
                    } else {
                        assert_error(drawn, RaffleError::NotWinningPosition);
                        assert_eq!(raffle, drawing(13), "{index}: {place}");
                    }
                }
            }
        }
    }

    /// A position is the raffle's own, at an address of the raffle and its
    /// wallet. One of another raffle doesn't win, also where its ranges hold
    /// the index, and nor does a position that holds no range, or holds the
    /// index only in a range past its `range_count`.
    #[test]
    fn a_position_that_is_not_the_raffles_does_not_win() {
        let answer = randomness(4, 0);
        let not_winning = [
            position(key(3), key(21), &[(0, 13)]),
            position(Pubkey::default(), key(21), &[(0, 13)]),
            position(address(), key(21), &[]),
            EntryPosition {
                range_count: 1,
                ..position(address(), key(21), &[(0, 3), (3, 10)])
            },
        ];

        for position in &not_winning {
            let mut raffle = drawing(13);
            assert_error(
                raffle.draw_winner(&address(), Some(answer), position, DRAWN_AT),
                RaffleError::NotWinningPosition,
            );
            assert_eq!(raffle, drawing(13));
        }
        // The same ranges, as the raffle's.
        let mut raffle = drawing(13);
        let winner = position(address(), key(21), &[(0, 13)]);
        raffle
            .draw_winner(&address(), Some(answer), &winner, DRAWN_AT)
            .unwrap();
    }

    /// The largest raffle there can be draws its last entry like any other:
    /// nothing is cut to fit.
    #[test]
    fn the_last_entry_of_the_largest_raffle_can_win() {
        let mut raffle = drawing(u32::MAX);
        let last = u32::MAX - 1;
        let winner = position(address(), key(21), &[(last - 12, 13)]);

        raffle
            .draw_winner(
                &address(),
                Some(randomness(u64::from(last), 0)),
                &winner,
                DRAWN_AT,
            )
            .unwrap();

        assert_eq!((raffle.winner_index, raffle.winner), (last, key(21)));
    }

    /// While the provider hasn't answered, the raffle waits: it stays
    /// Drawing, and waits for the same request.
    #[test]
    fn a_raffle_without_an_answer_keeps_waiting() {
        let mut raffle = drawing(5);
        let winner = position(address(), key(21), &[(0, 5)]);

        assert_error(
            raffle.draw_winner(&address(), None, &winner, DRAWN_AT),
            RaffleError::VrfRequestNotFulfilled,
        );

        assert_eq!(raffle, drawing(5));
        assert_eq!(raffle.awaited_seed().unwrap(), raffle.vrf_seed);
        assert_eq!(
            raffle.vrf_seed,
            Raffle::draw_seed(&address(), 1, &SLOT_HASH)
        );
    }

    /// Only a raffle that is Drawing waits for an answer, and takes one. One
    /// that is Active has no request yet, and one that is Drawn, Settled or
    /// Cancelled is past its draw: a second answer, for one, finds the
    /// raffle Drawn, whatever it says and whoever it names.
    #[test]
    fn only_a_drawing_raffle_takes_an_answer() {
        let winner = position(address(), key(21), &[(0, 5)]);
        for &state in RaffleState::ALL {
            let in_state = || Raffle {
                state: state.into(),
                ..drawing(5)
            };
            let mut raffle = in_state();
            let seed = raffle.awaited_seed();
            let drawn = raffle.draw_winner(&address(), Some(randomness(3, 0)), &winner, DRAWN_AT);

            if state == RaffleState::Drawing {
                assert_eq!(seed.unwrap(), raffle.vrf_seed);
                drawn.unwrap();
            } else {
                assert_error(seed, RaffleError::InvalidTransition);
                assert_error(drawn, RaffleError::InvalidTransition);
                assert_eq!(raffle, in_state(), "{state:?}");
            }
        }

        // The answer it took was its one.
        let mut raffle = drawing(5);
        raffle
            .draw_winner(&address(), Some(randomness(3, 0)), &winner, DRAWN_AT)
            .unwrap();
        let drawn = raffle.clone();
        let other = position(address(), key(22), &[(0, 5)]);
        for (answer, position) in [(randomness(3, 0), &winner), (randomness(4, 9), &other)] {
            assert_error(
                raffle.draw_winner(&address(), Some(answer), position, DRAWN_AT + 600),
                RaffleError::InvalidTransition,
            );
            assert_eq!(raffle, drawn);
        }

        // A state byte the program doesn't know is no state to leave.
        let mut raffle = Raffle {
            state: 9,
            ..drawing(5)
        };
        assert_error(raffle.awaited_seed(), RaffleError::InvalidRaffleState);
        assert_error(
            raffle.draw_winner(&address(), Some(randomness(3, 0)), &winner, DRAWN_AT),
            RaffleError::InvalidRaffleState,
        );
    }

    /// The state, the answer, and then the position: a raffle with several
    /// of them wrong gets the error of the first.
    #[test]
    fn an_answers_checks_come_in_their_order() {
        let mut raffle = Raffle {
            state: RaffleState::Active.into(),
            ..drawing(5)
        };
        let stranger = position(key(3), key(21), &[]);

        assert_error(
            raffle.draw_winner(&address(), None, &stranger, DRAWN_AT),
            RaffleError::InvalidTransition,
        );
        raffle.state = RaffleState::Drawing.into();
        assert_error(
            raffle.draw_winner(&address(), None, &stranger, DRAWN_AT),
            RaffleError::VrfRequestNotFulfilled,
        );
        assert_error(
            raffle.draw_winner(&address(), Some(randomness(3, 0)), &stranger, DRAWN_AT),
            RaffleError::NotWinningPosition,
        );
        let winner = position(address(), key(21), &[(0, 5)]);
        raffle
            .draw_winner(&address(), Some(randomness(3, 0)), &winner, DRAWN_AT)
            .unwrap();
    }

    // The cancel.

    /// When the break-glass cancel is first allowed: the delay after the
    /// request that `drawing` made at `END`.
    const STUCK_AT: i64 = END + BREAK_GLASS_DELAY_SECS;

    /// Which reason cancels which state (spec E-A1, E-D5): `DrawStuck` is
    /// the break-glass cancel's, of a raffle that is Drawing, and every other
    /// reason but `NotCancelled` is a cancel's before the draw is requested.
    /// No reason cancels a raffle in another state.
    #[test]
    fn a_reason_is_the_one_of_its_cancel() {
        use {
            CancelReason::{
                DrawStuck, EntriesCompromised, NotCancelled, Other, PrizeDefect, RulesDefect,
            },
            RaffleState::{Active, Drawing},
        };
        let cancels: [(CancelReason, &[RaffleState]); 6] = [
            (NotCancelled, &[]),
            (PrizeDefect, &[Active]),
            (RulesDefect, &[Active]),
            (EntriesCompromised, &[Active]),
            (DrawStuck, &[Drawing]),
            (Other, &[Active]),
        ];
        assert_eq!(cancels.map(|(reason, _)| reason), CancelReason::ALL);

        for (reason, states) in cancels {
            for &state in RaffleState::ALL {
                assert_eq!(
                    reason.cancels(state),
                    states.contains(&state),
                    "{reason:?} in {state:?}"
                );
            }
        }
    }

    /// Spec E-A1: the authority cancels a raffle before its draw is
    /// requested, live or ended, with its entries in it, for any reason but
    /// a stuck draw. The raffle is Cancelled with the reason, and nothing
    /// else of it changes: its entries are void, and stay counted for the
    /// closes of their accounts.
    #[test]
    fn an_active_raffle_is_cancelled_before_its_draw_is_requested() {
        let reasons = [
            CancelReason::PrizeDefect,
            CancelReason::RulesDefect,
            CancelReason::EntriesCompromised,
            CancelReason::Other,
        ];
        for now in [NOW, END - 1, END, END + 365 * DAY] {
            for reason in reasons {
                let mut raffle = ended(5);
                raffle.cancel(reason.into(), now, false).unwrap();

                assert_eq!(
                    raffle,
                    Raffle {
                        state: RaffleState::Cancelled.into(),
                        cancel_reason: reason.into(),
                        ..ended(5)
                    },
                    "{now}: {reason:?}"
                );
                assert_eq!(raffle.cancel_reason().unwrap(), reason);
                // Void: no claim, no draw, and no answer.
                assert!(!raffle.is_live(now) && !raffle.has_ended(now));
                assert_error(raffle.awaited_seed(), RaffleError::InvalidTransition);
            }
        }

        // Nothing is requested, so no answer comes into it.
        let mut raffle = ended(5);
        raffle
            .cancel(CancelReason::Other.into(), END, true)
            .unwrap();
        assert_eq!(raffle.state().unwrap(), RaffleState::Cancelled);
    }

    /// Spec E-D7: once its draw is requested, a raffle has randomness in
    /// flight, and isn't cancelled: not a second after the request, and not
    /// a second before the break-glass delay has passed. Spec E-D5: from
    /// then on it is, as stuck, and the raffle keeps everything of its draw
    /// but its state.
    #[test]
    fn a_drawing_raffle_is_cancelled_only_once_its_draw_is_stuck() {
        let first = drawing(5);
        assert_eq!(first.break_glass_at(), Some(STUCK_AT));
        let stuck = CancelReason::DrawStuck.into();

        for now in [END, END + 1, END + 6 * DAY, STUCK_AT - 1] {
            let mut raffle = first.clone();
            assert_error(raffle.cancel(stuck, now, false), RaffleError::DrawNotStuck);
            assert_eq!(raffle, first, "{now}");
        }
        for now in [STUCK_AT, STUCK_AT + 1, STUCK_AT + 365 * DAY, i64::MAX] {
            let mut raffle = first.clone();
            raffle.cancel(stuck, now, false).unwrap();

            assert_eq!(
                raffle,
                Raffle {
                    state: RaffleState::Cancelled.into(),
                    cancel_reason: stuck,
                    ..first.clone()
                },
                "{now}"
            );
            assert_eq!(raffle.cancel_reason().unwrap(), CancelReason::DrawStuck);
        }
    }

    /// The break-glass cancel finds the latest request unanswered. A raffle
    /// whose answer is out has a winner that anyone can record, and the
    /// authority doesn't drop it, however long the raffle has waited.
    #[test]
    fn a_raffle_whose_latest_request_is_answered_is_not_cancelled() {
        let first = drawing(5);

        for now in [STUCK_AT, i64::MAX] {
            let mut raffle = first.clone();
            assert_error(
                raffle.cancel(CancelReason::DrawStuck.into(), now, true),
                RaffleError::VrfRequestFulfilled,
            );
            assert_eq!(raffle, first, "{now}");
        }
    }

    /// The break-glass delay counts from the first request: a raffle asked
    /// for again the day before the delay is up is cancelled when it would
    /// have been without that, and the same request's answer would still
    /// stand.
    #[test]
    fn the_break_glass_delay_counts_from_the_first_request() {
        let mut raffle = drawing(5);
        let asked_in = raffle.retry_slot().unwrap() + 1_000_000;
        raffle
            .request_draw(
                &address(),
                &clock(STUCK_AT - DAY, asked_in),
                Answered::No,
                Some([3; 32]),
            )
            .unwrap();
        assert_eq!(raffle.vrf_requests, 2);
        assert_eq!(raffle.break_glass_at(), Some(STUCK_AT));
        let asked_again = raffle.clone();

        assert_error(
            raffle.cancel(CancelReason::DrawStuck.into(), STUCK_AT - 1, false),
            RaffleError::DrawNotStuck,
        );
        assert_eq!(raffle, asked_again);
        assert_eq!(raffle.stuck_seed(STUCK_AT).unwrap(), Some(raffle.vrf_seed));
        raffle
            .cancel(CancelReason::DrawStuck.into(), STUCK_AT, false)
            .unwrap();
    }

    /// The reason is the cancel's own. No raffle is cancelled as stuck
    /// before its draw is requested, and one that is Drawing is cancelled as
    /// stuck and for no other reason. `NotCancelled` cancels nothing, and a
    /// byte that is no reason at all is refused as that.
    #[test]
    fn a_cancel_takes_only_the_reasons_of_its_edge() {
        let not_cancelled = CancelReason::NotCancelled.into();
        for (raffle, now, refused) in [
            (
                ended(5),
                END,
                vec![not_cancelled, CancelReason::DrawStuck.into()],
            ),
            (
                drawing(5),
                STUCK_AT,
                vec![
                    not_cancelled,
                    CancelReason::PrizeDefect.into(),
                    CancelReason::RulesDefect.into(),
                    CancelReason::EntriesCompromised.into(),
                    CancelReason::Other.into(),
                ],
            ),
        ] {
            for reason in refused {
                let mut cancelled = raffle.clone();
                assert_error(
                    cancelled.cancel(reason, now, false),
                    RaffleError::CancelReasonMismatch,
                );
                assert_eq!(cancelled, raffle, "{reason}");
            }
            for byte in [5, 6, 128, 254] {
                let mut cancelled = raffle.clone();
                assert_error(
                    cancelled.cancel(byte, now, false),
                    RaffleError::InvalidCancelReason,
                );
                assert_eq!(cancelled, raffle, "{byte}");
            }
        }
    }

    /// Only a raffle that is Active or Drawing is cancelled. One that is
    /// Drawn has its winner, and one that is Settled or Cancelled is past
    /// that, whatever the reason and the clock.
    #[test]
    fn a_raffle_past_its_draw_is_not_cancelled() {
        for state in [
            RaffleState::Drawn,
            RaffleState::Settled,
            RaffleState::Cancelled,
        ] {
            for &reason in CancelReason::ALL {
                let past = Raffle {
                    state: state.into(),
                    ..drawing(5)
                };
                let mut raffle = past.clone();
                assert_error(
                    raffle.cancel(reason.into(), i64::MAX, false),
                    RaffleError::InvalidTransition,
                );
                assert_eq!(raffle, past, "{state:?}: {reason:?}");
            }
        }
        // A state byte the program doesn't know is no state to leave.
        let mut raffle = Raffle {
            state: 9,
            ..drawing(5)
        };
        assert_error(
            raffle.cancel(CancelReason::DrawStuck.into(), i64::MAX, false),
            RaffleError::InvalidRaffleState,
        );
    }

    /// The state, then the break-glass delay and the answer, and then the
    /// reason: a cancel with several of them wrong gets the error of the
    /// first.
    #[test]
    fn a_cancels_checks_come_in_their_order() {
        let first = drawing(5);
        let mut raffle = Raffle {
            state: RaffleState::Settled.into(),
            ..first.clone()
        };

        assert_error(raffle.cancel(9, END, true), RaffleError::InvalidTransition);
        raffle.state = RaffleState::Drawing.into();
        assert_error(raffle.cancel(9, END, true), RaffleError::DrawNotStuck);
        assert_error(
            raffle.cancel(9, STUCK_AT, true),
            RaffleError::VrfRequestFulfilled,
        );
        assert_error(
            raffle.cancel(9, STUCK_AT, false),
            RaffleError::InvalidCancelReason,
        );
        assert_error(
            raffle.cancel(CancelReason::Other.into(), STUCK_AT, false),
            RaffleError::CancelReasonMismatch,
        );
        assert_eq!(raffle, first);
        raffle
            .cancel(CancelReason::DrawStuck.into(), STUCK_AT, false)
            .unwrap();
    }

    /// The seed that a cancel has to find unanswered: none before the draw
    /// is requested, and the latest for a raffle that is Drawing, from the
    /// break-glass time on.
    #[test]
    fn a_break_glass_cancel_reads_the_latest_seed_and_an_early_one_none() {
        let live = Raffle::new(creation(EscrowKind::Token), &settings(), &terms());
        for now in [NOW, END, i64::MAX] {
            assert_eq!(live.stuck_seed(now).unwrap(), None);
        }

        let raffle = drawing(5);
        assert_error(raffle.stuck_seed(STUCK_AT - 1), RaffleError::DrawNotStuck);
        assert_eq!(raffle.stuck_seed(STUCK_AT).unwrap(), Some(raffle.vrf_seed));

        for state in [RaffleState::Drawn, RaffleState::Cancelled] {
            let past = Raffle {
                state: state.into(),
                ..raffle.clone()
            };
            assert_error(past.stuck_seed(i64::MAX), RaffleError::InvalidTransition);
        }
    }

    // The prize's way out of escrow.

    /// When the claim window of a raffle drawn at `DRAWN_AT` closes: its
    /// claim expiry.
    const EXPIRY: i64 = DRAWN_AT + CLAIM_WINDOW_SECS;

    /// A raffle that `drawing` left with 5 entries, whose answer drew entry 3
    /// at `DRAWN_AT`: Drawn, with `key(21)`, whose one range holds every
    /// entry, as its winner. Its prize is a token.
    fn drawn() -> Raffle {
        let mut raffle = drawing(5);
        let winner = position(address(), key(21), &[(0, 5)]);
        raffle
            .draw_winner(&address(), Some(randomness(3, 0)), &winner, DRAWN_AT)
            .unwrap();
        raffle
    }

    /// `raffle`, with its prize escrowed as `kind` has it.
    fn escrowed_as(kind: EscrowKind, raffle: Raffle) -> Raffle {
        Raffle {
            escrow_kind: kind.into(),
            ..raffle
        }
    }

    /// The winner claims the prize from the draw to the last second of its
    /// claim window, whichever way the prize is escrowed. The raffle is
    /// Settled with its prize out, and nothing else of it changes: the
    /// winner stays recorded.
    #[test]
    fn the_winner_claims_the_prize_within_its_claim_window() {
        for &kind in EscrowKind::ALL {
            for now in [DRAWN_AT, DRAWN_AT + 1, EXPIRY - 1] {
                let before = escrowed_as(kind, drawn());
                let mut raffle = before.clone();
                raffle.claim_prize(kind, &key(21), now).unwrap();

                assert_eq!(
                    raffle,
                    Raffle {
                        state: RaffleState::Settled.into(),
                        prize_out: true,
                        ..before
                    },
                    "{kind:?}: {now}"
                );
            }
        }
    }

    /// Spec E-S4: only the winner claims. The creator, another wallet, the
    /// raffle's own address and the zero address are each refused, and leave
    /// the raffle as it was.
    #[test]
    fn only_the_winner_claims_the_prize() {
        let drawn = drawn();
        assert_eq!(drawn.winner, key(21));

        for claimer in [drawn.creator, key(22), address(), Pubkey::default()] {
            let mut raffle = drawn.clone();
            assert_error(
                raffle.claim_prize(EscrowKind::Token, &claimer, DRAWN_AT),
                RaffleError::NotWinner,
            );
            assert_eq!(raffle, drawn, "{claimer}");
        }
    }

    /// Spec D5, E-S1: the claim window closes `CLAIM_WINDOW_SECS` after the
    /// draw, to the second, and stays closed. It counts from `drawn_at`, and
    /// not from the raffle's end: a draw that finished a week late has a
    /// window that closes a week later.
    #[test]
    fn the_claim_window_closes_30_days_after_the_draw() {
        assert_eq!(CLAIM_WINDOW_SECS, 30 * DAY);
        let drawn = drawn();
        assert_eq!(drawn.claim_expires_at(), Some(EXPIRY));

        for now in [EXPIRY, EXPIRY + 1, EXPIRY + 365 * DAY, i64::MAX] {
            let mut raffle = drawn.clone();
            assert_error(
                raffle.claim_prize(EscrowKind::Token, &key(21), now),
                RaffleError::ClaimWindowClosed,
            );
            assert_eq!(raffle, drawn, "{now}");
        }

        // Drawn a week after its end.
        let late = Raffle {
            drawn_at: DRAWN_AT + 7 * DAY,
            ..drawn
        };
        let mut raffle = late.clone();
        raffle
            .claim_prize(EscrowKind::Token, &key(21), EXPIRY + 7 * DAY - 1)
            .unwrap();
        let mut raffle = late;
        assert_error(
            raffle.claim_prize(EscrowKind::Token, &key(21), EXPIRY + 7 * DAY),
            RaffleError::ClaimWindowClosed,
        );
    }

    /// Spec E-S3: only a raffle that is Drawn pays its winner. One that is
    /// Active or Drawing has no winner yet, a cancelled one never has one,
    /// since its entries are void, and a Settled one has paid: a second
    /// claim finds it Settled. A state byte the program doesn't know is no
    /// state at all.
    #[test]
    fn only_a_drawn_raffle_pays_its_winner() {
        for &state in RaffleState::ALL {
            if state == RaffleState::Drawn {
                continue;
            }
            let other = Raffle {
                state: state.into(),
                ..drawn()
            };
            let mut raffle = other.clone();
            assert_error(
                raffle.claim_prize(EscrowKind::Token, &key(21), DRAWN_AT),
                RaffleError::InvalidTransition,
            );
            assert_eq!(raffle, other, "{state:?}");
        }

        // A second claim.
        let mut raffle = drawn();
        raffle
            .claim_prize(EscrowKind::Token, &key(21), DRAWN_AT)
            .unwrap();
        let claimed = raffle.clone();
        assert_error(
            raffle.claim_prize(EscrowKind::Token, &key(21), DRAWN_AT + 1),
            RaffleError::InvalidTransition,
        );
        assert_eq!(raffle, claimed);

        let mut raffle = Raffle {
            state: 9,
            ..drawn()
        };
        assert_error(
            raffle.claim_prize(EscrowKind::Token, &key(21), DRAWN_AT),
            RaffleError::InvalidRaffleState,
        );
    }

    /// The escrow, the state, the claimer and then the window: a claim with
    /// several of them wrong gets the error of the first.
    #[test]
    fn a_claims_checks_come_in_their_order() {
        let drawn = drawn();
        let mut raffle = Raffle {
            state: RaffleState::Active.into(),
            ..drawn.clone()
        };
        let stranger = key(22);

        assert_error(
            raffle.claim_prize(EscrowKind::Core, &stranger, EXPIRY),
            RaffleError::EscrowKindMismatch,
        );
        assert_error(
            raffle.claim_prize(EscrowKind::Token, &stranger, EXPIRY),
            RaffleError::InvalidTransition,
        );
        raffle.state = RaffleState::Drawn.into();
        assert_error(
            raffle.claim_prize(EscrowKind::Token, &stranger, EXPIRY),
            RaffleError::NotWinner,
        );
        assert_error(
            raffle.claim_prize(EscrowKind::Token, &key(21), EXPIRY),
            RaffleError::ClaimWindowClosed,
        );
        assert_eq!(raffle, drawn);
        raffle
            .claim_prize(EscrowKind::Token, &key(21), EXPIRY - 1)
            .unwrap();
    }

    /// Each instruction moves the prize of its own escrow: a token's claim or
    /// reclaim moves no Core asset, and a Core asset's none of a token's. A
    /// byte that is no escrow kind is refused as that.
    #[test]
    fn a_prize_moves_by_the_instructions_of_its_escrow() {
        for (escrowed, asked) in [
            (EscrowKind::Token, EscrowKind::Core),
            (EscrowKind::Core, EscrowKind::Token),
        ] {
            let drawn = escrowed_as(escrowed, drawn());
            let mut raffle = drawn.clone();
            assert_error(
                raffle.claim_prize(asked, &key(21), DRAWN_AT),
                RaffleError::EscrowKindMismatch,
            );
            assert_error(
                raffle.reclaim_prize(asked, EXPIRY),
                RaffleError::EscrowKindMismatch,
            );
            assert_eq!(raffle, drawn, "{escrowed:?}");
        }

        let unknown = Raffle {
            escrow_kind: 2,
            ..drawn()
        };
        for &kind in EscrowKind::ALL {
            let mut raffle = unknown.clone();
            assert_error(
                raffle.claim_prize(kind, &key(21), DRAWN_AT),
                RaffleError::InvalidEscrowKind,
            );
            assert_error(
                raffle.reclaim_prize(kind, EXPIRY),
                RaffleError::InvalidEscrowKind,
            );
            assert_eq!(raffle, unknown);
        }
    }

    /// Spec E-D1: a raffle that ends without an entry has nobody to draw.
    /// Its prize goes back from its end on, to the second, and before that
    /// the raffle still takes entries. It is Settled with its prize out, and
    /// has no winner.
    #[test]
    fn a_raffle_without_an_entry_returns_its_prize_from_its_end() {
        let empty = ended(0);

        for now in [NOW, END - 1] {
            let mut raffle = empty.clone();
            assert_error(
                raffle.reclaim_prize(EscrowKind::Token, now),
                RaffleError::RaffleNotEnded,
            );
            assert_eq!(raffle, empty, "{now}");
        }
        for now in [END, END + 1, END + 365 * DAY, i64::MAX] {
            let mut raffle = empty.clone();
            raffle.reclaim_prize(EscrowKind::Token, now).unwrap();

            assert_eq!(
                raffle,
                Raffle {
                    state: RaffleState::Settled.into(),
                    prize_out: true,
                    ..empty.clone()
                },
                "{now}"
            );
            assert_eq!(raffle.winner, Pubkey::default());
        }
    }

    /// Spec R17: a raffle that ends with an entry has its prize drawn, and
    /// never reclaimed: one entry draws, and none reclaims. Before its end it
    /// takes entries, so its prize isn't reclaimed then either.
    #[test]
    fn a_raffle_with_an_entry_keeps_its_prize_for_its_draw() {
        for entries in [1, 5, u32::MAX] {
            let with = ended(entries);
            for (now, error) in [
                (END - 1, RaffleError::RaffleNotEnded),
                (END, RaffleError::RaffleHasEntries),
                (i64::MAX, RaffleError::RaffleHasEntries),
            ] {
                let mut raffle = with.clone();
                assert_error(raffle.reclaim_prize(EscrowKind::Token, now), error);
                assert_eq!(raffle, with, "{entries}: {now}");
            }
            // Its draw opens instead.
            let mut raffle = with;
            raffle
                .request_draw(
                    &address(),
                    &clock(END, 512_345_678),
                    Answered::No,
                    Some(SLOT_HASH),
                )
                .unwrap();
        }
    }

    /// Spec E-S1, E-S2: a prize that its winner hasn't claimed goes back from
    /// its claim expiry on, to the second. Until then it is the winner's, and
    /// nobody takes it back. The raffle is Settled with its prize out, and
    /// keeps its winner: only the events tell this reclaim from a claim.
    #[test]
    fn an_unclaimed_prize_returns_from_its_claim_expiry() {
        let drawn = drawn();

        for now in [DRAWN_AT, EXPIRY - 1] {
            let mut raffle = drawn.clone();
            assert_error(
                raffle.reclaim_prize(EscrowKind::Token, now),
                RaffleError::ClaimWindowOpen,
            );
            assert_eq!(raffle, drawn, "{now}");
        }
        for now in [EXPIRY, EXPIRY + 1, i64::MAX] {
            let mut raffle = drawn.clone();
            raffle.reclaim_prize(EscrowKind::Token, now).unwrap();

            assert_eq!(
                raffle,
                Raffle {
                    state: RaffleState::Settled.into(),
                    prize_out: true,
                    ..drawn.clone()
                },
                "{now}"
            );
            assert_eq!(raffle.winner, key(21));
        }
    }

    /// Claim expiry ends the claim where the reclaim begins: at every second
    /// around it, exactly one of the two goes through.
    #[test]
    fn claim_expiry_ends_the_claim_where_the_reclaim_begins() {
        for now in EXPIRY - 2..=EXPIRY + 2 {
            let claimed = drawn()
                .claim_prize(EscrowKind::Token, &key(21), now)
                .is_ok();
            let reclaimed = drawn().reclaim_prize(EscrowKind::Token, now).is_ok();

            assert_ne!(claimed, reclaimed, "{now}");
            assert_eq!(claimed, now < EXPIRY, "{now}");
        }
    }

    /// Spec E-A1, E-D5: a cancelled raffle's prize goes back at any time,
    /// after a cancel before the request and after the break-glass cancel
    /// alike. The raffle stays Cancelled with its reason, and its prize is
    /// out.
    #[test]
    fn a_cancelled_raffles_prize_returns_and_it_stays_cancelled() {
        let mut before_the_request = ended(5);
        before_the_request
            .cancel(CancelReason::Other.into(), END - DAY, false)
            .unwrap();
        let mut stuck = drawing(5);
        stuck
            .cancel(CancelReason::DrawStuck.into(), STUCK_AT, false)
            .unwrap();

        for cancelled in [before_the_request, stuck] {
            for now in [STUCK_AT, STUCK_AT + 365 * DAY, i64::MAX] {
                let mut raffle = cancelled.clone();
                raffle.reclaim_prize(EscrowKind::Token, now).unwrap();

                assert_eq!(
                    raffle,
                    Raffle {
                        prize_out: true,
                        ..cancelled.clone()
                    },
                    "{now}"
                );
                assert_eq!(raffle.state().unwrap(), RaffleState::Cancelled);
            }
        }
    }

    /// A prize leaves escrow once (prize escrow §6). Once it is claimed or
    /// reclaimed, a reclaim finds it out, whatever the raffle's state:
    /// Settled, or still Cancelled. A claim finds the raffle past its draw.
    #[test]
    fn a_prize_leaves_escrow_once() {
        let mut claimed = drawn();
        claimed
            .claim_prize(EscrowKind::Token, &key(21), DRAWN_AT)
            .unwrap();
        let mut expired = drawn();
        expired.reclaim_prize(EscrowKind::Token, EXPIRY).unwrap();
        let mut empty = ended(0);
        empty.reclaim_prize(EscrowKind::Token, END).unwrap();
        let mut cancelled = ended(5);
        cancelled
            .cancel(CancelReason::Other.into(), END, false)
            .unwrap();
        cancelled.reclaim_prize(EscrowKind::Token, END).unwrap();

        for out in [claimed, expired, empty, cancelled] {
            assert!(out.prize_out);
            let mut raffle = out.clone();
            assert_error(
                raffle.reclaim_prize(EscrowKind::Token, i64::MAX),
                RaffleError::PrizeOut,
            );
            assert_error(
                raffle.claim_prize(EscrowKind::Token, &key(21), DRAWN_AT),
                RaffleError::InvalidTransition,
            );
            assert_eq!(raffle, out);
        }
    }

    /// A raffle that is Drawing has randomness in flight: its prize waits for
    /// the draw, or for the break-glass cancel, however long that takes. A
    /// raffle that is Settled without its prize out is one that no
    /// instruction writes, and nor is a state byte the program doesn't know.
    #[test]
    fn a_drawing_raffle_keeps_its_prize() {
        let drawing = drawing(5);
        for now in [END, STUCK_AT, i64::MAX] {
            let mut raffle = drawing.clone();
            assert_error(
                raffle.reclaim_prize(EscrowKind::Token, now),
                RaffleError::InvalidTransition,
            );
            assert_eq!(raffle, drawing, "{now}");
        }

        for (state, error) in [
            (
                u8::from(RaffleState::Settled),
                RaffleError::InvalidTransition,
            ),
            (9, RaffleError::InvalidRaffleState),
        ] {
            let mut raffle = Raffle { state, ..ended(0) };
            assert_error(raffle.reclaim_prize(EscrowKind::Token, END), error);
            assert!(!raffle.prize_out, "{state}");
        }
    }

    /// The escrow, the prize, the state and then what the state asks: a
    /// reclaim with several of them wrong gets the error of the first.
    #[test]
    fn a_reclaims_checks_come_in_their_order() {
        let mut raffle = Raffle {
            prize_out: true,
            state: RaffleState::Drawing.into(),
            ..ended(5)
        };

        assert_error(
            raffle.reclaim_prize(EscrowKind::Core, NOW),
            RaffleError::EscrowKindMismatch,
        );
        assert_error(
            raffle.reclaim_prize(EscrowKind::Token, NOW),
            RaffleError::PrizeOut,
        );
        raffle.prize_out = false;
        assert_error(
            raffle.reclaim_prize(EscrowKind::Token, NOW),
            RaffleError::InvalidTransition,
        );
        raffle.state = RaffleState::Active.into();
        assert_error(
            raffle.reclaim_prize(EscrowKind::Token, NOW),
            RaffleError::RaffleNotEnded,
        );
        assert_error(
            raffle.reclaim_prize(EscrowKind::Token, END),
            RaffleError::RaffleHasEntries,
        );
        assert_eq!(raffle, ended(5));
        raffle.total_entries = 0;
        raffle.reclaim_prize(EscrowKind::Token, END).unwrap();
    }

    // The closes of the entry accounts.

    /// When a raffle drawn at `DRAWN_AT` that is still Drawn lets its entry
    /// accounts close: its backstop, the grace after its claim expiry.
    const BACKSTOP: i64 = EXPIRY + CLOSE_GRACE_SECS;

    /// A raffle in each terminal state, each way it gets there, with 5 entry
    /// accounts open, as `ended` counts them: the winner's claim, the reclaim
    /// at claim expiry, the cancel before the request and the break-glass
    /// cancel. A raffle that settles without an entry has no entry account,
    /// and is among them with its count at zero.
    fn terminal() -> [Raffle; 5] {
        let mut claimed = drawn();
        claimed
            .claim_prize(EscrowKind::Token, &key(21), DRAWN_AT)
            .unwrap();
        let mut expired = drawn();
        expired.reclaim_prize(EscrowKind::Token, EXPIRY).unwrap();
        let mut empty = ended(0);
        empty.reclaim_prize(EscrowKind::Token, END).unwrap();
        let mut cancelled = ended(5);
        cancelled
            .cancel(CancelReason::Other.into(), END - DAY, false)
            .unwrap();
        let mut stuck = drawing(5);
        stuck
            .cancel(CancelReason::DrawStuck.into(), STUCK_AT, false)
            .unwrap();
        [claimed, expired, empty, cancelled, stuck]
    }

    /// Spec §9, R2: a raffle that is Settled or Cancelled lets its entry
    /// accounts close at once, and at any time after, whichever way it got
    /// there. A close takes what it closed off the raffle's count, and
    /// nothing else of the raffle changes: a Drawn raffle that settled keeps
    /// its winner, and a cancelled one its reason.
    #[test]
    fn a_settled_or_cancelled_raffle_lets_its_entry_accounts_close_at_once() {
        for raffle in terminal() {
            assert!(raffle.state().unwrap().is_terminal());
            let open = raffle.open_entry_accounts;
            for now in [NOW, END, DRAWN_AT, BACKSTOP, i64::MAX] {
                raffle.require_closable(now).unwrap();

                let mut closed = raffle.clone();
                let some = open.min(2);
                closed.close_entry_accounts(some, now).unwrap();
                assert_eq!(
                    closed,
                    Raffle {
                        open_entry_accounts: open - some,
                        ..raffle.clone()
                    },
                    "{:?}: {now}",
                    raffle.state()
                );
            }
        }
    }

    /// Spec E-S8: a raffle that is still Drawn lets its entry accounts close
    /// from its backstop on, to the second: `CLOSE_GRACE_SECS` after its
    /// claim expiry, 60 days after the draw, whatever became of its prize.
    /// Before that a close is too early, and leaves the raffle as it was.
    /// From then on the raffle stays Drawn: its prize stays in escrow, and
    /// its reclaim stays open.
    #[test]
    fn a_drawn_raffle_lets_its_entry_accounts_close_from_its_backstop() {
        assert_eq!(CLOSE_GRACE_SECS, 30 * DAY);
        assert_eq!(BACKSTOP, DRAWN_AT + 60 * DAY);
        let drawn = drawn();
        assert_eq!(drawn.backstop_at(), Some(BACKSTOP));

        for now in [DRAWN_AT, EXPIRY - 1, EXPIRY, EXPIRY + 1, BACKSTOP - 1] {
            assert_error(drawn.require_closable(now), RaffleError::CloseTooEarly);
            let mut raffle = drawn.clone();
            assert_error(
                raffle.close_entry_accounts(1, now),
                RaffleError::CloseTooEarly,
            );
            assert_eq!(raffle, drawn, "{now}");
        }
        for now in [BACKSTOP, BACKSTOP + 1, i64::MAX] {
            drawn.require_closable(now).unwrap();
            let mut raffle = drawn.clone();
            raffle.close_entry_accounts(5, now).unwrap();
            assert_eq!(
                raffle,
                Raffle {
                    open_entry_accounts: 0,
                    ..drawn.clone()
                },
                "{now}"
            );
            // Still Drawn, and its prize still goes back to its creator.
            raffle.reclaim_prize(EscrowKind::Token, now).unwrap();
            assert_eq!(raffle.state().unwrap(), RaffleState::Settled);
        }
    }

    /// Prize escrow §6: the backstop counts from the draw, and not from the
    /// raffle's end. A raffle drawn a week after its end lets its entry
    /// accounts close a week later than one drawn at once, to the second.
    #[test]
    fn the_backstop_counts_from_the_draw_and_not_from_the_end() {
        let late = Raffle {
            drawn_at: DRAWN_AT + 7 * DAY,
            ..drawn()
        };
        let backstop = BACKSTOP + 7 * DAY;
        assert_eq!(late.backstop_at(), Some(backstop));

        for now in [BACKSTOP, backstop - 1] {
            assert_error(late.require_closable(now), RaffleError::CloseTooEarly);
        }
        late.require_closable(backstop).unwrap();
    }

    /// Spec E-S6: a raffle that is Active or Drawing keeps its entry
    /// accounts, however long it waits: a live raffle, one that has ended
    /// and whose draw nobody requested, and one whose draw is stuck past the
    /// break-glass delay without a cancel. Each close is too early, and
    /// leaves the raffle as it was. A state byte the program doesn't know is
    /// no state at all.
    #[test]
    fn an_active_or_drawing_raffle_keeps_its_entry_accounts() {
        for (raffle, times) in [
            (ended(5), [NOW, END, END + 365 * DAY, i64::MAX]),
            (drawing(5), [END, STUCK_AT, STUCK_AT + 365 * DAY, i64::MAX]),
        ] {
            for now in times {
                assert_error(raffle.require_closable(now), RaffleError::CloseTooEarly);
                let mut closed = raffle.clone();
                assert_error(
                    closed.close_entry_accounts(1, now),
                    RaffleError::CloseTooEarly,
                );
                assert_eq!(closed, raffle, "{now}");
            }
        }

        for state in [9, u8::MAX] {
            let unknown = Raffle {
                state,
                ..terminal()[0].clone()
            };
            assert_error(
                unknown.require_closable(i64::MAX),
                RaffleError::InvalidRaffleState,
            );
        }
    }

    /// The count comes down by what each close closed, in as many closes as
    /// it takes, to zero. It doesn't go below: a close that counts more than
    /// the raffle has open, which no instruction makes, stops it at zero and
    /// refunds all the same (spec §2, Invariant 1).
    #[test]
    fn a_close_takes_its_accounts_off_the_count_and_stops_at_zero() {
        let [settled, ..] = terminal();
        assert_eq!(settled.open_entry_accounts, 5);
        let mut raffle = settled.clone();

        raffle.close_entry_accounts(2, END).unwrap();
        assert_eq!(raffle.open_entry_accounts, 3);
        raffle.close_entry_accounts(3, END).unwrap();
        assert_eq!(raffle.open_entry_accounts, 0);
        for more in [1, u32::MAX] {
            raffle.close_entry_accounts(more, END).unwrap();
            assert_eq!(
                raffle,
                Raffle {
                    open_entry_accounts: 0,
                    ..settled.clone()
                }
            );
        }

        // The most a raffle counts, in one close.
        let mut full = Raffle {
            open_entry_accounts: u32::MAX,
            ..settled
        };
        full.close_entry_accounts(u32::MAX, END).unwrap();
        assert_eq!(full.open_entry_accounts, 0);
    }

    // The close of a raffle.

    /// `terminal`'s raffles as a close finds them once everything before it
    /// has run: the prize out, a cancelled raffle's by its reclaim, and every
    /// entry account closed.
    fn over() -> [Raffle; 5] {
        terminal().map(|mut raffle| {
            if !raffle.prize_out {
                raffle.reclaim_prize(EscrowKind::Token, i64::MAX).unwrap();
            }
            raffle
                .close_entry_accounts(raffle.open_entry_accounts, i64::MAX)
                .unwrap();
            raffle
        })
    }

    /// Spec §9, E-S9: every way a raffle ends lets it close, once its prize
    /// is out and its entry accounts are closed. The winner's claim, the
    /// reclaim at claim expiry and without an entry settle a raffle with its
    /// prize out, and a cancelled raffle has it out once it is reclaimed.
    /// Each closes by the instruction of its own escrow, whichever it is.
    #[test]
    fn a_settled_or_cancelled_raffle_closes_once_its_prize_and_entry_accounts_are_out() {
        for (way, raffle) in terminal().into_iter().enumerate() {
            let cancelled = raffle.state().unwrap() == RaffleState::Cancelled;
            assert_eq!(raffle.prize_out, !cancelled, "{way}");
            // Each check that stands in the way, in turn.
            let mut raffle = raffle;
            if cancelled {
                assert_error(
                    raffle.close_raffle(EscrowKind::Token),
                    RaffleError::PrizeInEscrow,
                );
                raffle.reclaim_prize(EscrowKind::Token, STUCK_AT).unwrap();
            }
            if raffle.open_entry_accounts > 0 {
                assert_error(
                    raffle.close_raffle(EscrowKind::Token),
                    RaffleError::EntryAccountsOpen,
                );
                raffle.close_entry_accounts(5, STUCK_AT).unwrap();
            }
            for &kind in EscrowKind::ALL {
                escrowed_as(kind, raffle.clone())
                    .close_raffle(kind)
                    .unwrap();
            }
        }
        // `over` gets each there the same way.
        for raffle in over() {
            raffle.close_raffle(EscrowKind::Token).unwrap();
        }
    }

    /// Spec E-S9, the issue's acceptance: a raffle that isn't over doesn't
    /// close, however long it waits. One that is Active takes entries or has
    /// its draw or its reclaim to come, without an entry too, and one that is
    /// Drawing has its draw in flight, also past the break-glass delay. One
    /// that is Drawn still has its prize for its winner or its creator. Nor
    /// does a raffle close in one of those states with its prize out and no
    /// entry account open, which no instruction writes. A state byte the
    /// program doesn't know is no state at all.
    #[test]
    fn a_raffle_that_is_not_over_does_not_close() {
        for raffle in [ended(5), ended(0), drawing(5), drawn()] {
            assert!(!raffle.state().unwrap().is_terminal());
            for raffle in [
                raffle.clone(),
                Raffle {
                    prize_out: true,
                    open_entry_accounts: 0,
                    ..raffle
                },
            ] {
                assert_error(
                    raffle.close_raffle(EscrowKind::Token),
                    RaffleError::RaffleNotOver,
                );
            }
        }

        for state in [9, u8::MAX] {
            let unknown = Raffle {
                state,
                ..over()[0].clone()
            };
            assert_error(
                unknown.close_raffle(EscrowKind::Token),
                RaffleError::InvalidRaffleState,
            );
        }
    }

    /// Spec E-S8, E-S9: a raffle whose prize can't move stays Drawn, and
    /// doesn't close. Its entry accounts close at its backstop, and the raffle
    /// still waits for its prize. Once the block lifts, its reclaim settles
    /// it, and then it closes: the creator, and not the entrants, waits for
    /// the prize.
    #[test]
    fn a_raffle_whose_prize_never_moves_never_closes() {
        let mut raffle = drawn();
        raffle.close_entry_accounts(5, BACKSTOP).unwrap();
        assert_eq!(raffle.open_entry_accounts, 0);
        assert_error(
            raffle.close_raffle(EscrowKind::Token),
            RaffleError::RaffleNotOver,
        );

        raffle.reclaim_prize(EscrowKind::Token, BACKSTOP).unwrap();
        raffle.close_raffle(EscrowKind::Token).unwrap();
    }

    /// Prize escrow §6: a cancelled raffle holds its prize until it is
    /// reclaimed, and doesn't close before, also with no entry account open:
    /// a Core asset left on a closed Raffle could never be signed out. A
    /// raffle that is Settled without its prize out is one that no
    /// instruction writes, and doesn't close either.
    #[test]
    fn a_raffle_closes_only_once_its_prize_is_out() {
        let [.., cancelled, stuck] = terminal();
        for raffle in [cancelled, stuck] {
            let mut raffle = Raffle {
                open_entry_accounts: 0,
                ..raffle
            };
            for &kind in EscrowKind::ALL {
                assert_error(
                    escrowed_as(kind, raffle.clone()).close_raffle(kind),
                    RaffleError::PrizeInEscrow,
                );
            }
            raffle.reclaim_prize(EscrowKind::Token, STUCK_AT).unwrap();
            assert_eq!(raffle.state().unwrap(), RaffleState::Cancelled);
            raffle.close_raffle(EscrowKind::Token).unwrap();
        }

        let settled = Raffle {
            prize_out: false,
            ..over()[0].clone()
        };
        assert_eq!(settled.state().unwrap(), RaffleState::Settled);
        assert_error(
            settled.close_raffle(EscrowKind::Token),
            RaffleError::PrizeInEscrow,
        );
    }

    /// Spec E-S9: a raffle closes once every entry account is closed, and not
    /// while one is open, however many: an entry account that outlived its
    /// Raffle could never refund.
    #[test]
    fn a_raffle_with_an_entry_account_open_does_not_close() {
        let [settled, ..] = over();
        for open in [1, 5, u32::MAX] {
            let mut raffle = Raffle {
                open_entry_accounts: open,
                ..settled.clone()
            };
            assert_error(
                raffle.close_raffle(EscrowKind::Token),
                RaffleError::EntryAccountsOpen,
            );
            raffle.close_entry_accounts(open, END).unwrap();
            raffle.close_raffle(EscrowKind::Token).unwrap();
        }
    }

    /// Each instruction closes the raffles of its own escrow: a token's close
    /// no Core asset's raffle, and a Core asset's no token's, whose escrow it
    /// would leave behind. A byte that is no escrow kind is refused as that.
    #[test]
    fn a_raffle_closes_by_the_instruction_of_its_escrow() {
        for (escrowed, asked) in [
            (EscrowKind::Token, EscrowKind::Core),
            (EscrowKind::Core, EscrowKind::Token),
        ] {
            for raffle in over() {
                assert_error(
                    escrowed_as(escrowed, raffle).close_raffle(asked),
                    RaffleError::EscrowKindMismatch,
                );
            }
        }

        let unknown = Raffle {
            escrow_kind: 2,
            ..over()[0].clone()
        };
        for &kind in EscrowKind::ALL {
            assert_error(unknown.close_raffle(kind), RaffleError::InvalidEscrowKind);
        }
    }

    /// The escrow, the state, the prize and then the entry accounts: a close
    /// with several of them wrong gets the error of the first.
    #[test]
    fn a_closes_checks_come_in_their_order() {
        let mut raffle = Raffle {
            escrow_kind: EscrowKind::Core.into(),
            prize_out: false,
            ..drawn()
        };
        assert_eq!(raffle.open_entry_accounts, 5);

        assert_error(
            raffle.close_raffle(EscrowKind::Token),
            RaffleError::EscrowKindMismatch,
        );
        assert_error(
            raffle.close_raffle(EscrowKind::Core),
            RaffleError::RaffleNotOver,
        );
        raffle.state = RaffleState::Cancelled.into();
        assert_error(
            raffle.close_raffle(EscrowKind::Core),
            RaffleError::PrizeInEscrow,
        );
        raffle.prize_out = true;
        assert_error(
            raffle.close_raffle(EscrowKind::Core),
            RaffleError::EntryAccountsOpen,
        );
        raffle.open_entry_accounts = 0;
        raffle.close_raffle(EscrowKind::Core).unwrap();
    }

    #[test]
    fn an_active_raffle_is_live_until_end_ts_and_ended_from_it() {
        let raffle = raffle_in(RaffleState::Active, 1_000);

        assert!(raffle.is_live(999));
        assert!(!raffle.has_ended(999));
        // `end_ts` itself is already too late to enter.
        assert!(!raffle.is_live(1_000));
        assert!(raffle.has_ended(1_000));
        assert!(raffle.has_ended(1_000 + 365 * DAY));
    }

    #[test]
    fn only_an_active_raffle_is_live_or_ended() {
        for &state in RaffleState::ALL {
            if state == RaffleState::Active {
                continue;
            }
            let raffle = raffle_in(state, 1_000);

            assert!(!raffle.is_live(999), "{state:?}");
            assert!(!raffle.has_ended(1_000), "{state:?}");
        }
    }

    #[test]
    fn the_claim_window_and_the_backstop_count_from_drawn_at() {
        let raffle = Raffle {
            // The draw finished a week after the raffle ended.
            drawn_at: 1_000 + 7 * DAY,
            ..raffle_in(RaffleState::Drawn, 1_000)
        };

        assert_eq!(raffle.claim_expires_at(), Some(1_000 + 37 * DAY));
        assert_eq!(raffle.backstop_at(), Some(1_000 + 67 * DAY));
    }

    /// With `drawn_at` still zero, a deadline computed anyway would lie in
    /// 1970: every clock would be past it, and a guard written as
    /// `now >= deadline` would open on raffles that were never drawn.
    #[test]
    fn only_a_drawn_raffle_has_a_claim_window_or_a_backstop() {
        for &state in RaffleState::ALL {
            let never_drawn = Raffle {
                drawn_at: 0,
                ..raffle_in(state, 1_000)
            };
            let drawn_before = Raffle {
                drawn_at: 2_000,
                ..raffle_in(state, 1_000)
            };

            for raffle in [never_drawn, drawn_before] {
                let is_drawn = state == RaffleState::Drawn;
                assert_eq!(raffle.claim_expires_at().is_some(), is_drawn, "{state:?}");
                assert_eq!(raffle.backstop_at().is_some(), is_drawn, "{state:?}");
            }
        }
    }

    #[test]
    fn the_deadlines_saturate_instead_of_overflowing() {
        let raffle = Raffle {
            drawn_at: i64::MAX - 1,
            ..raffle_in(RaffleState::Drawn, 1_000)
        };

        assert_eq!(raffle.claim_expires_at(), Some(i64::MAX));
        assert_eq!(raffle.backstop_at(), Some(i64::MAX));
    }

    #[test]
    fn raffle_address_derives_from_the_creator_and_the_nonce() {
        let creator = Pubkey::new_from_array([7; 32]);

        assert_eq!(
            Raffle::find_address(&creator, 0x0102),
            Pubkey::find_program_address(
                &[b"raffle", creator.as_ref(), &[2, 1, 0, 0, 0, 0, 0, 0]],
                &crate::ID
            )
        );
        assert_ne!(
            Raffle::find_address(&creator, 1).0,
            Raffle::find_address(&creator, 2).0
        );
    }

    #[test]
    fn vault_address_derives_from_the_raffle() {
        let raffle = Pubkey::new_from_array([7; 32]);

        assert_eq!(
            Raffle::find_vault_address(&raffle),
            Pubkey::find_program_address(&[b"vault", raffle.as_ref()], &crate::ID)
        );
    }

    #[test]
    fn escrow_is_the_raffles_associated_token_account() {
        let raffle = Pubkey::new_from_array([7; 32]);
        let mint = Pubkey::new_from_array([8; 32]);

        assert_eq!(
            Raffle::escrow_address(&raffle, &mint),
            Pubkey::find_program_address(
                &[
                    raffle.as_ref(),
                    anchor_spl::token::ID.as_ref(),
                    mint.as_ref()
                ],
                &anchor_spl::associated_token::ID
            )
            .0
        );
    }
}
