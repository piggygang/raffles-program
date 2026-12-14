//! PiggyGang Raffles: free holder-rewards raffles with escrowed prizes and
//! an ORAO VRF draw. All authoritative raffle state lives here.

// The unit tests may index, compute and match freely: the workspace lints
// that forbid it are for program code, and so is the pedantic group. The
// build without `cfg(test)` holds the program's code to all of them.
#![cfg_attr(
    test,
    allow(
        clippy::pedantic,
        clippy::arithmetic_side_effects,
        clippy::indexing_slicing,
        clippy::wildcard_enum_match_arm
    )
)]

pub mod constants;
pub mod error;
pub mod events;
pub mod instructions;
pub mod state;
pub mod vrf;

use anchor_lang::prelude::*;

pub use instructions::*;
use state::{ConfigSettings, ConfigUpdate, CreatorEntry, RaffleTerms};

declare_id!("RAFA9shRkA8Q9h2bSzCHGtaXNTE39yHV8DtxdguSsYM");

#[program]
pub mod raffles {
    // Anchor's own way in: the handlers name every accounts struct.
    #[allow(clippy::wildcard_imports)]
    use super::*;

    /// Creates `Config` with `settings`. Only the program's upgrade authority
    /// can, and it becomes the config's authority.
    pub fn init_config(ctx: Context<InitConfig>, settings: ConfigSettings) -> Result<()> {
        instructions::init_config::handle_init_config(ctx, settings)
    }

    /// Changes the settings that `update` names, the pause flag among them,
    /// and leaves the others as they are. A raffle keeps the settings it
    /// copied when it was created.
    pub fn update_config(ctx: Context<UpdateConfig>, update: ConfigUpdate) -> Result<()> {
        instructions::update_config::handle_update_config(ctx, update)
    }

    /// Proposes `new_authority` as the config's authority, in place of any
    /// earlier proposal. The zero address withdraws the proposal. The
    /// authority doesn't change until `new_authority` signs
    /// `accept_authority`.
    pub fn set_authority(ctx: Context<SetAuthority>, new_authority: Pubkey) -> Result<()> {
        instructions::set_authority::handle_set_authority(ctx, new_authority)
    }

    /// Makes the proposed authority the config's authority. It has to sign.
    pub fn accept_authority(ctx: Context<AcceptAuthority>) -> Result<()> {
        instructions::accept_authority::handle_accept_authority(ctx)
    }

    /// Adds `wallet` to the Creator Registry: it may create raffles from here
    /// on. `label` says whose it is: 1 to 32 bytes of UTF-8, padded with zero
    /// bytes. A project's name, never personal data.
    pub fn creator_add(
        ctx: Context<CreatorAdd>,
        wallet: Pubkey,
        label: [u8; CreatorEntry::LABEL_LEN],
    ) -> Result<()> {
        instructions::creator_add::handle_creator_add(ctx, wallet, label)
    }

    /// Removes `wallet` from the Creator Registry: it creates no further
    /// raffle. The ones it created run on.
    pub fn creator_remove(ctx: Context<CreatorRemove>, wallet: Pubkey) -> Result<()> {
        instructions::creator_remove::handle_creator_remove(ctx, wallet)
    }

    /// Adds an entry to the Prize Allowlist. `kind` is a `PrizeKind`, and
    /// says how `address` is read: 0 a certified collection's mint, 1 a
    /// single mint, 2 a Core collection. What the entry admits may be a
    /// raffle's prize from here on.
    pub fn allowlist_add(ctx: Context<AllowlistAdd>, kind: u8, address: Pubkey) -> Result<()> {
        instructions::allowlist_add::handle_allowlist_add(ctx, kind, address)
    }

    /// Removes the Prize Allowlist's entry for `kind` and `address`: it
    /// admits no further prize. A prize that another entry admits can still
    /// be raffled, and the raffles that hold a prize it admitted run on.
    pub fn allowlist_remove(
        ctx: Context<AllowlistRemove>,
        kind: u8,
        address: Pubkey,
    ) -> Result<()> {
        instructions::allowlist_remove::handle_allowlist_remove(ctx, kind, address)
    }

    /// Creates a raffle, escrows its prize and pays for its draw. The prize
    /// is `prize_amount` base units of the prize mint, which an entry of the
    /// Prize Allowlist has to admit. The creator is the authority, or a
    /// wallet of the Creator Registry. `nonce` is the creator's own number
    /// for the raffle: with the creator it makes the raffle's address, so a
    /// creator uses each one once at a time. `terms` are the creator's, as
    /// its rules document states them: when the raffle ends, its entry cap,
    /// the Full Gang bonus and its title, with the document's hash and URI
    /// and the organizer's description. They are checked against the config,
    /// and not against the document, which the program can't read. The
    /// raffle keeps the config's membership rules, bonus and duration bounds
    /// as they are at that moment.
    pub fn create_raffle(
        ctx: Context<CreateRaffle>,
        nonce: u64,
        prize_amount: u64,
        terms: RaffleTerms,
    ) -> Result<()> {
        instructions::create_raffle::handle_create_raffle(ctx, nonce, prize_amount, terms)
    }

    /// Creates a raffle of a Metaplex Core asset: `create_raffle` for a prize
    /// that has no mint. The prize is the asset among the accounts, one of
    /// the Core collection that an entry of the Prize Allowlist names, and
    /// the Raffle itself comes to own it. Neither the asset nor its
    /// collection may have a permanent delegate or an external plugin, which
    /// could move, burn or freeze the asset there. `nonce` and `terms` are
    /// what they are to `create_raffle`, and so is everything else about the
    /// raffle.
    pub fn create_core_raffle(
        ctx: Context<CreateCoreRaffle>,
        nonce: u64,
        terms: RaffleTerms,
    ) -> Result<()> {
        instructions::create_core_raffle::handle_create_core_raffle(ctx, nonce, terms)
    }

    /// Claims entries in a raffle with a batch of the signer's NFTs, while
    /// the raffle is live: one entry for each, up to the raffle's entry cap,
    /// and the Full Gang bonus for the full set. `rule_indexes` names, for
    /// each NFT, the raffle's membership rule that it is claimed under, and
    /// the NFTs' accounts follow the instruction's own in that order: for a
    /// Token Metadata NFT, the signer's token account and the NFT's metadata
    /// account, and for a Metaplex Core asset, the asset. After them each NFT
    /// brings its receipt, writable: the account at `[b"receipt", raffle,
    /// nft]`, which the claim creates. Every NFT has to be the signer's, and
    /// a Piggy by its rule. A Token Metadata NFT is one with the rule's
    /// creator verified, under the rule's update authority and symbol, and
    /// as no print of another NFT. A Core asset is one of the rule's
    /// collection. An NFT that isn't fails the whole claim.
    ///
    /// An NFT that is frozen, or that a delegate can move, doesn't count. For
    /// a token that is what its token account says, and for a Core asset
    /// what the asset's own plugins say. A Core asset's collection isn't
    /// read: whoever names a collection in a membership rule vouches for
    /// what the collection's own plugins do to its assets.
    ///
    /// An NFT enters a raffle once, whoever holds it afterwards: one that
    /// has its receipt fails the claim. The signer's position in the raffle
    /// counts its entries against the raffle's entry cap, and holds the
    /// entry indexes it gained: a range for each claim that added entries.
    /// A claim with more NFTs than the signer has left under the cap fails
    /// whole, unless it is the one that completes the Full Gang set. The
    /// raffle's creator can't enter it. The signer pays the rent of the
    /// position and of the receipts, which returns to it when they are
    /// closed.
    ///
    /// The claim with which the signer has entered an NFT under each of the
    /// raffle's three membership rules completes the Full Gang set, and adds
    /// the raffle's bonus to its range, once. That claim can have more NFTs
    /// than the signer has left under the cap: each NFT past it has to be
    /// the claim's only one of a rule that the signer hasn't entered an NFT
    /// under, and gets its receipt without an entry of its own. In a raffle
    /// whose bonus is zero, such a claim at the cap adds no entry, and no
    /// range.
    pub fn claim_entries<'info>(
        ctx: Context<'info, ClaimEntries<'info>>,
        rule_indexes: Vec<u8>,
    ) -> Result<()> {
        instructions::claim_entries::handle_claim_entries(ctx, rule_indexes)
    }

    /// Requests the randomness that a raffle's winner is drawn from, and
    /// moves the raffle to Drawing: its entries are final. Anyone can send
    /// it, once the raffle has ended with at least one entry. Nothing signs
    /// but the transaction's fee payer, which pays that fee and nothing
    /// else: the raffle's vault, which its creator funded, pays the VRF
    /// provider's fee and the rent of the request account.
    ///
    /// The provider is ORAO VRF. The request is an account of ORAO's at the
    /// address of a seed, and `slot` names the recent slot whose hash the
    /// seed mixes in: one of the `VRF_SEED_SLOT_WINDOW` newest that the
    /// SlotHashes sysvar has. The seed is the sha256 of `VRF_SEED_PREFIX`,
    /// the raffle's address, the request's number as a little-endian `u32`,
    /// and that hash. The caller derives the request account from it, and
    /// passes ORAO's treasury, which ORAO's network state names.
    ///
    /// The slot's hash is no randomness: the winner is drawn from what
    /// ORAO's authorities answer for the seed. It keeps the seed from being
    /// known before that slot ended, and a request account that exists is
    /// refused, so a raffle is never bound to an answer that is already
    /// out.
    ///
    /// A raffle that is Drawing is asked for again once
    /// `VRF_RETRY_TIMEOUT_SLOTS` have passed since its latest request, and
    /// only while none of ORAO's authorities has answered that one: the
    /// caller passes its request account, the one of the raffle's
    /// `vrf_seed`, as `vrf_previous_request`. The new request's number is
    /// the raffle's `vrf_requests` plus 1, and the draw takes its answer and
    /// no earlier one. A first request passes no previous one.
    pub fn request_draw(ctx: Context<RequestDraw>, slot: u64) -> Result<()> {
        instructions::request_draw::handle_request_draw(ctx, slot)
    }

    /// Records the winner of a raffle that is Drawing, from the VRF
    /// provider's answer to its latest request, and moves the raffle to
    /// Drawn: the winner's claim window opens. Anyone can send it once the
    /// answer is there, also while the program is paused. Nothing signs but
    /// the transaction's fee payer, which pays that fee and nothing else.
    ///
    /// The answer is in ORAO's request account for the raffle's `vrf_seed`.
    /// The winning entry is the first 8 bytes of its randomness as a
    /// little-endian `u64`, modulo the raffle's `total_entries`. The caller
    /// passes the entry position whose ranges hold that index, and its
    /// wallet is the winner. Any other position fails, so the winner is the
    /// randomness's to pick, and nobody else's.
    pub fn fulfill_draw(ctx: Context<FulfillDraw>) -> Result<()> {
        instructions::fulfill_draw::handle_fulfill_draw(ctx)
    }

    /// Cancels a raffle for `reason`, a `CancelReason`, which the raffle
    /// keeps: its entries are void, and it is never drawn. Only the
    /// authority can, also while the program is paused.
    ///
    /// A raffle is cancelled before its draw is requested, for any reason
    /// but `DrawStuck` (1, 2, 3 or 255). Once its draw is requested it is
    /// cancelled only as stuck, for the reason `DrawStuck` (4):
    /// `BREAK_GLASS_DELAY_SECS` after its first request, and while ORAO
    /// hasn't answered its latest one. The caller then passes that request's
    /// account, the one of the raffle's `vrf_seed`, as `vrf_request`.
    pub fn cancel_raffle(ctx: Context<CancelRaffle>, reason: u8) -> Result<()> {
        instructions::cancel_raffle::handle_cancel_raffle(ctx, reason)
    }

    /// Pays a raffle's prize, a token, to its winner, which signs: everything
    /// in the escrow goes to the winner's associated token account, which the
    /// winner pays for where it has none, and to no other account. The raffle
    /// has to be Drawn, and the winner claims within the claim window,
    /// `CLAIM_WINDOW_SECS` after the draw. The raffle is then Settled, with
    /// its prize out. Open while the program is paused.
    pub fn claim_prize(ctx: Context<ClaimPrize>) -> Result<()> {
        instructions::claim_prize::handle_claim_prize(ctx)
    }

    /// `claim_prize` for a raffle whose prize is a Metaplex Core asset: the
    /// winner, which signs, comes to own the asset. The caller passes the
    /// collection that the asset names, if it names one, and appends what
    /// mpl-core's transfer needs besides, such as the account of an oracle
    /// on the asset or its collection. Those go to mpl-core as they are.
    pub fn claim_core_prize<'info>(ctx: Context<'info, ClaimCorePrize<'info>>) -> Result<()> {
        instructions::claim_core_prize::handle_claim_core_prize(ctx)
    }

    /// Returns a raffle's prize, a token, to its creator: everything in the
    /// escrow goes to the creator's associated token account, and to no
    /// other account, whoever signs. Anyone can, also while the program is
    /// paused: once the raffle has ended without an entry, once its
    /// winner's claim window has closed, or once it is cancelled. The first
    /// two settle the raffle, and a cancelled raffle stays Cancelled. Its
    /// prize is out either way. The signer pays the rent of the creator's
    /// token account where it has none.
    pub fn reclaim_prize(ctx: Context<ReclaimPrize>) -> Result<()> {
        instructions::reclaim_prize::handle_reclaim_prize(ctx)
    }

    /// `reclaim_prize` for a raffle whose prize is a Metaplex Core asset: the
    /// creator comes to own the asset again. The collection and any accounts
    /// after the instruction's own are what they are to `claim_core_prize`.
    pub fn reclaim_core_prize<'info>(ctx: Context<'info, ReclaimCorePrize<'info>>) -> Result<()> {
        instructions::reclaim_core_prize::handle_reclaim_core_prize(ctx)
    }

    /// Closes a batch of a raffle's entry accounts, positions and receipts,
    /// and returns each one's rent to the wallet that paid it: the one the
    /// account names, and no other. Anyone can, also while the program is
    /// paused: once the raffle is Settled or Cancelled, or once a raffle that
    /// is still Drawn has passed its backstop, `CLOSE_GRACE_SECS` after its
    /// claim expiry, whatever became of its prize.
    ///
    /// Each entry account follows the instruction's own accounts, writable,
    /// with the wallet it names right after it, writable too. The IDL lists
    /// none of them. Every lamport an account holds goes to that wallet, and
    /// the account is closed whole.
    pub fn close_entry_accounts<'info>(
        ctx: Context<'info, CloseEntryAccounts<'info>>,
    ) -> Result<()> {
        instructions::close_entry_accounts::handle_close_entry_accounts(ctx)
    }

    /// Closes a raffle whose prize is a token, with its escrow and its
    /// draw-fee vault, and pays every lamport the three hold to the raffle's
    /// creator, and to no other account: their rent, what the draw left of
    /// the fee, and what anyone sent them. Anyone can, also while the program
    /// is paused: once the raffle is Settled or Cancelled, its prize has left
    /// escrow, and its entry accounts are closed.
    ///
    /// Tokens that the escrow still holds, which somebody sent it after the
    /// prize left, are burned: the Token program closes no account that holds
    /// some. The raffle's address is free again.
    pub fn close_raffle(ctx: Context<CloseRaffle>) -> Result<()> {
        instructions::close_raffle::handle_close_raffle(ctx)
    }

    /// `close_raffle` for a raffle whose prize is a Metaplex Core asset,
    /// which has no escrow account: the Raffle and its vault close, and the
    /// creator has every lamport of both. The asset has to have left the
    /// Raffle, which nothing could sign it out of once it is closed.
    pub fn close_core_raffle(ctx: Context<CloseCoreRaffle>) -> Result<()> {
        instructions::close_core_raffle::handle_close_core_raffle(ctx)
    }
}
