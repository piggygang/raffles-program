use {
    crate::{
        constants::{POSITION_SEED, RAFFLE_SEED},
        events::WinnerDrawn,
        state::{EntryPosition, Raffle},
        vrf,
    },
    anchor_lang::prelude::*,
};

#[event_cpi]
#[derive(Accounts)]
pub struct FulfillDraw<'info> {
    /// The raffle whose draw the VRF provider has answered. Its seeds are its
    /// own creator and nonce, so the account is a raffle at the address its
    /// create gave it.
    #[account(
        mut,
        seeds = [RAFFLE_SEED, raffle.creator.as_ref(), &raffle.nonce.to_le_bytes()],
        bump = raffle.bump,
    )]
    pub raffle: Box<Account<'info, Raffle>>,
    /// The VRF provider's request account for the raffle's latest seed: the
    /// answer is in it.
    /// CHECK: The handler checks its address, and reads it with ORAO's own type.
    pub vrf_request: UncheckedAccount<'info>,
    /// The winner's position: the one whose ranges hold the winning entry.
    /// Its seeds are this raffle and its own wallet, so it is a position in
    /// this raffle.
    #[account(
        seeds = [POSITION_SEED, raffle.key().as_ref(), entry_position.wallet.as_ref()],
        bump = entry_position.bump,
    )]
    pub entry_position: Box<Account<'info, EntryPosition>>,
}

/// Open to anyone, also while the program is paused: no account signs, and
/// whoever sends it pays its transaction's fee and nothing else (spec E-D2).
///
/// It records the winner of a raffle that is Drawing, from the VRF provider's
/// answer to its latest request, and moves the raffle to Drawn (spec §8). The
/// provider is ORAO (PIG-114): its request account for the raffle's
/// `vrf_seed` holds the randomness once a quorum of its authorities has
/// answered, and the program reads it there, and in no other account.
///
/// The winning entry is the first 8 bytes of the randomness as a
/// little-endian `u64`, modulo the raffle's `total_entries`, which are final
/// since the request (`Raffle::winner_index`). The caller passes the position
/// that holds it: the one of the raffle's positions whose ranges contain the
/// index, and only that one passes (spec E-D6, R18). Its wallet is the
/// winner, and the claim window counts from now. `Raffle::draw_winner` checks
/// the state, the answer and the position, and writes them.
///
/// A pause doesn't block it. The answer exists from the moment ORAO's
/// authorities give it, and anyone can read it: an answer that is out should
/// stand, and nobody, the authority included, should be able to hold it back
/// until a cancel (docs/instructions.md, section 5).
pub fn handle_fulfill_draw(ctx: Context<FulfillDraw>) -> Result<()> {
    let accounts = &mut *ctx.accounts;
    let raffle_key = accounts.raffle.key();
    let raffle = &mut accounts.raffle;

    // The request account is the latest seed's, and nothing else: an account
    // at another address is a malformed instruction, like one of the
    // instruction's own accounts that isn't where its seeds put it, and gets
    // Anchor's error for that, which names the account. A raffle that isn't
    // Drawing waits for no answer, and fails first.
    let seed = raffle.awaited_seed()?;
    let request = &accounts.vrf_request;
    let (address, _) = vrf::find_request_address(&seed);
    if request.key() != address {
        return Err(Error::from(ErrorCode::ConstraintSeeds)
            .with_account_name("vrf_request")
            .with_pubkeys((request.key(), address)));
    }
    let randomness = vrf::fulfilled_randomness(request.owner, &request.try_borrow_data()?);
    raffle.draw_winner(
        &raffle_key,
        randomness,
        &accounts.entry_position,
        Clock::get()?.unix_timestamp,
    )?;

    let drawn = WinnerDrawn {
        raffle: raffle_key,
        winner: raffle.winner,
        winner_index: raffle.winner_index,
        total_entries: raffle.total_entries,
        drawn_at: raffle.drawn_at,
        vrf_request: address,
        vrf_randomness: raffle.vrf_randomness,
    };
    emit_cpi!(drawn);
    Ok(())
}
