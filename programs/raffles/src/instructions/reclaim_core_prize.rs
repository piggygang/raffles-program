use {
    super::{
        claim_core_prize::{pay_out_asset, AssetTransfer},
        create_core_raffle::MplCore,
    },
    crate::{
        constants::RAFFLE_SEED,
        events::PrizeReclaimed,
        state::{EscrowKind, Raffle},
    },
    anchor_lang::prelude::*,
};

#[event_cpi]
#[derive(Accounts)]
pub struct ReclaimCorePrize<'info> {
    /// Asks for the prize's return: anyone. It signs mpl-core's transfer as
    /// its payer.
    #[account(mut)]
    pub caller: Signer<'info>,
    /// The raffle whose prize goes back. Its seeds are its own creator and
    /// nonce, so the account is a raffle at the address its create gave it.
    #[account(
        mut,
        seeds = [RAFFLE_SEED, raffle.creator.as_ref(), &raffle.nonce.to_le_bytes()],
        bump = raffle.bump,
    )]
    pub raffle: Box<Account<'info, Raffle>>,
    /// The raffle's creator, which comes to own the asset again.
    /// CHECK: The raffle's own `creator`, which mpl-core only names as the new owner.
    #[account(address = raffle.creator)]
    pub creator: UncheckedAccount<'info>,
    /// The prize: the Core asset that the raffle names, which the Raffle
    /// owns.
    /// CHECK: The raffle's own `prize_mint`, which mpl-core then moves or fails.
    #[account(mut, address = raffle.prize_mint)]
    pub prize_asset: UncheckedAccount<'info>,
    /// The collection that the asset names now, if it names one.
    /// CHECK: mpl-core checks it against the asset.
    pub prize_collection: Option<UncheckedAccount<'info>>,
    pub mpl_core_program: Program<'info, MplCore>,
    pub system_program: Program<'info, System>,
}

/// `reclaim_prize` for a prize that is a Metaplex Core asset (spec D22). Open
/// to anyone, also while the program is paused, like it.
///
/// It makes the raffle's creator the asset's owner again, and nobody else
/// (spec D21): once the raffle has ended without an entry, once the winner's
/// claim window has closed, or once the authority has cancelled the raffle.
/// `Raffle::reclaim_prize` checks it all, as for a token.
///
/// The collection, and the accounts after the instruction's own, are what
/// they are to `claim_core_prize`: the collection the asset names now, and
/// whatever mpl-core needs to hear its oracles.
pub fn handle_reclaim_core_prize<'info>(
    ctx: Context<'info, ReclaimCorePrize<'info>>,
) -> Result<()> {
    let accounts = &mut *ctx.accounts;
    let raffle_key = accounts.raffle.key();
    accounts
        .raffle
        .reclaim_prize(EscrowKind::Core, Clock::get()?.unix_timestamp)?;

    pay_out_asset(
        &accounts.raffle,
        AssetTransfer {
            mpl_core_program: &accounts.mpl_core_program,
            asset: &accounts.prize_asset,
            collection: accounts.prize_collection.as_ref(),
            payer: &accounts.caller,
            system_program: &accounts.system_program,
        },
        &accounts.creator,
        ctx.remaining_accounts,
    )?;

    let raffle = &accounts.raffle;
    let reclaimed = PrizeReclaimed {
        raffle: raffle_key,
        creator: raffle.creator,
        caller: accounts.caller.key(),
        state: raffle.state,
        prize_mint: raffle.prize_mint,
        // An asset is one of a kind.
        amount: 1,
    };
    emit_cpi!(reclaimed);
    Ok(())
}
