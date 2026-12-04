use {
    super::claim_prize::pay_out_tokens,
    crate::{
        constants::RAFFLE_SEED,
        events::PrizeReclaimed,
        state::{EscrowKind, Raffle},
    },
    anchor_lang::prelude::*,
    anchor_spl::{
        associated_token::AssociatedToken,
        token::{Mint, Token, TokenAccount},
    },
};

#[event_cpi]
#[derive(Accounts)]
pub struct ReclaimPrize<'info> {
    /// Asks for the prize's return: anyone. It pays the rent of the
    /// creator's token account for the prize where that has none.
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
    /// The raffle's creator, which the prize goes back to.
    /// CHECK: The raffle's own `creator`, and only the owner of the account below.
    #[account(address = raffle.creator)]
    pub creator: UncheckedAccount<'info>,
    /// The prize: the mint the raffle names.
    #[account(address = raffle.prize_mint)]
    pub prize_mint: Account<'info, Mint>,
    /// The escrow: the Raffle's associated token account for the prize.
    #[account(
        mut,
        associated_token::mint = prize_mint,
        associated_token::authority = raffle,
    )]
    pub escrow: Account<'info, TokenAccount>,
    /// The creator's associated token account for the prize, where the prize
    /// goes, and nowhere else. Created here, unless it exists.
    #[account(
        init_if_needed,
        payer = caller,
        associated_token::mint = prize_mint,
        associated_token::authority = creator,
    )]
    pub creator_token: Account<'info, TokenAccount>,
    pub token_program: Program<'info, Token>,
    pub associated_token_program: Program<'info, AssociatedToken>,
    pub system_program: Program<'info, System>,
}

/// Open to anyone, also while the program is paused: funds-out is never
/// gated (spec §10, D13, D21).
///
/// It returns a raffle's prize, a token, to the raffle's creator: once the
/// raffle has ended without an entry, once the winner's claim window has
/// closed, or once the authority has cancelled the raffle (spec §9).
/// `Raffle::reclaim_prize` checks which, and that the prize is still in
/// escrow. The first two settle the raffle, and a cancelled raffle stays
/// Cancelled.
///
/// The prize goes to the creator's associated token account and to no other
/// account, whoever asks for it: the caller gains nothing by the reclaim
/// (spec E-S11). So the crank returns every prize that nobody claims, and no
/// raffle waits for its creator. A creator that closed that account has it
/// back: the caller pays its rent, which the creator recovers by closing it
/// again (prize escrow §2).
///
/// Everything in the escrow goes: the prize, and what anyone else sent to the
/// escrow on top, lamports sent to a wrapped SOL escrow included. The escrow
/// stays, empty, for `close_raffle`.
///
/// Anchor creates the creator's token account before any check here.
/// Whatever fails, the whole instruction fails with it, and nothing is left
/// behind.
pub fn handle_reclaim_prize(ctx: Context<ReclaimPrize>) -> Result<()> {
    let accounts = &mut *ctx.accounts;
    let raffle_key = accounts.raffle.key();
    accounts
        .raffle
        .reclaim_prize(EscrowKind::Token, Clock::get()?.unix_timestamp)?;

    let amount = pay_out_tokens(
        &accounts.raffle,
        &accounts.token_program,
        &mut accounts.escrow,
        &accounts.prize_mint,
        &accounts.creator_token,
    )?;

    let raffle = &accounts.raffle;
    let reclaimed = PrizeReclaimed {
        raffle: raffle_key,
        creator: raffle.creator,
        caller: accounts.caller.key(),
        state: raffle.state,
        prize_mint: raffle.prize_mint,
        amount,
    };
    emit_cpi!(reclaimed);
    Ok(())
}
