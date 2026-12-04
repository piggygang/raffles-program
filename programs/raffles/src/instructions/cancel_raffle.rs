use {
    crate::{
        constants::{CONFIG_SEED, RAFFLE_SEED},
        error::RaffleError,
        events::RaffleCancelled,
        instructions::request_draw::latest_request_answered,
        state::{Config, Raffle},
    },
    anchor_lang::prelude::*,
};

#[event_cpi]
#[derive(Accounts)]
pub struct CancelRaffle<'info> {
    pub authority: Signer<'info>,
    #[account(
        seeds = [CONFIG_SEED],
        bump = config.bump,
        has_one = authority @ RaffleError::Unauthorized,
    )]
    pub config: Box<Account<'info, Config>>,
    /// The raffle to cancel. Its seeds are its own creator and nonce, so the
    /// account is a raffle at the address its create gave it.
    #[account(
        mut,
        seeds = [RAFFLE_SEED, raffle.creator.as_ref(), &raffle.nonce.to_le_bytes()],
        bump = raffle.bump,
    )]
    pub raffle: Box<Account<'info, Raffle>>,
    /// The VRF provider's request account for the raffle's latest seed, for
    /// a raffle that is Drawing: the break-glass cancel finds it unanswered.
    /// A raffle whose draw isn't requested yet needs none.
    /// CHECK: For a raffle that is Drawing, the handler checks its address and reads it with ORAO's own type.
    pub vrf_request: Option<UncheckedAccount<'info>>,
}

/// The authority's, and open under a pause like every instruction of the
/// authority (spec §10).
///
/// It cancels a raffle for `reason`, a `CancelReason`, which the raffle
/// keeps: the raffle is Cancelled, and its entries are void (spec E-A1). The
/// prize stays in escrow until `reclaim_prize` returns it to the creator, and
/// the entry accounts close for the wallets that paid for them.
///
/// The cancel window is the time before the draw is requested, live or ended
/// (spec E-A1, E-D7), and for a raffle that is Drawing the break-glass cancel
/// (spec D15, E-D5): once its first request is `BREAK_GLASS_DELAY_SECS` old,
/// for the reason `DrawStuck`, and while ORAO hasn't answered its latest
/// request. An answer that is out stands: anyone records its winner with
/// `fulfill_draw`, the pause or not, so the authority never drops a winner
/// that it has seen. `Raffle::cancel` checks all of it.
pub fn handle_cancel_raffle(ctx: Context<CancelRaffle>, reason: u8) -> Result<()> {
    let accounts = &mut *ctx.accounts;
    let raffle_key = accounts.raffle.key();
    let raffle = &mut accounts.raffle;
    let now = Clock::get()?.unix_timestamp;
    // The break-glass cancel asks ORAO's account whether the latest request
    // is answered. A cancel before the request reads nothing there.
    let answered = match raffle.stuck_seed(now)? {
        None => false,
        Some(seed) => latest_request_answered(accounts.vrf_request.as_ref(), &seed, "vrf_request")?,
    };
    raffle.cancel(reason, now, answered)?;

    let cancelled = RaffleCancelled {
        raffle: raffle_key,
        authority: accounts.authority.key(),
        cancel_reason: raffle.cancel_reason,
    };
    emit_cpi!(cancelled);
    Ok(())
}
