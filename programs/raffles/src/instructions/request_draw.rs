use {
    crate::{
        constants::{CONFIG_SEED, RAFFLE_SEED, VAULT_SEED},
        error::RaffleError,
        events::DrawRequested,
        state::{Config, Raffle},
        vrf,
    },
    anchor_lang::{prelude::*, solana_program::sysvar::SysvarId, system_program},
};

#[event_cpi]
#[derive(Accounts)]
pub struct RequestDraw<'info> {
    #[account(seeds = [CONFIG_SEED], bump = config.bump)]
    pub config: Box<Account<'info, Config>>,
    /// The raffle to draw. Its seeds are its own creator and nonce, so the
    /// account is a raffle at the address its create gave it.
    #[account(
        mut,
        seeds = [RAFFLE_SEED, raffle.creator.as_ref(), &raffle.nonce.to_le_bytes()],
        bump = raffle.bump,
    )]
    pub raffle: Box<Account<'info, Raffle>>,
    /// The raffle's draw-fee vault, which its creator funded at the create.
    /// It pays the VRF provider's fee and the rent of the request account,
    /// and is where the rent that a fulfilled request no longer needs comes
    /// back to.
    #[account(mut, seeds = [VAULT_SEED, raffle.key().as_ref()], bump = raffle.vault_bump)]
    pub vault: SystemAccount<'info>,
    /// The SlotHashes sysvar, which has the hash of the slot that the
    /// request names.
    /// CHECK: The sysvar's own address, and read in place.
    #[account(address = SlotHashes::id())]
    pub slot_hashes: UncheckedAccount<'info>,
    /// The VRF provider's network state: ORAO's settings, with its fee and
    /// its treasury. ORAO counts the request in it.
    /// CHECK: ORAO's own account, at its one address.
    #[account(mut, address = vrf::NETWORK_STATE)]
    pub vrf_network_state: UncheckedAccount<'info>,
    /// The VRF provider's treasury, which the fee goes to: the one that its
    /// network state names.
    /// CHECK: ORAO checks it against its network state.
    #[account(mut)]
    pub vrf_treasury: UncheckedAccount<'info>,
    /// The VRF provider's request account for the request's seed: ORAO
    /// creates it here, and its authorities put the randomness into it.
    /// CHECK: The handler checks its address and that nothing is there yet.
    #[account(mut)]
    pub vrf_request: UncheckedAccount<'info>,
    pub vrf_program: Program<'info, vrf::VrfProgram>,
    pub system_program: Program<'info, System>,
}

/// Blocked while the program is paused (spec §10), and open to anyone: no
/// account signs. Whoever sends it pays its transaction's fee and nothing
/// else (spec R14, E-D2).
///
/// It requests the randomness that a raffle's winner is drawn from, and moves
/// the raffle to Drawing: its entries are final (spec §8, E-D3). The raffle
/// has ended and has an entry, which `Raffle::request_draw` checks, with
/// everything else that a request asks of the raffle.
///
/// The request is ORAO's (PIG-114): an account at the address of a seed,
/// which ORAO's authorities answer. The seed is the raffle's own for this
/// request, and mixes in the hash of the slot that `slot` names, one of the
/// recent ones that the SlotHashes sysvar has (`Raffle::draw_seed`).
///
/// - The slot's hash is no randomness. It is there so that the seed didn't
///   exist until that slot ended: nobody could ask ORAO for it earlier, or
///   work out an answer to it while its hash was still to come.
/// - The caller names the slot, because the request account is at the seed's
///   address and a transaction lists its accounts before it runs. A caller
///   never knows the hash of the slot before the one it lands in.
/// - The request account has to be new, so the raffle is only ever bound to
///   randomness that doesn't exist yet. A seed that somebody asked ORAO for
///   first is refused: what ORAO answered there may be known, and a caller
///   who knew it could choose between this seed and the next slot's. The
///   next request names another slot, and has another seed.
///
/// The raffle's vault pays: ORAO's fee, and the rent of the request account.
/// The program signs for it. A vault that can't pay fails the request whole,
/// the raffle stays as it was, and a later request goes through once the
/// vault holds enough (docs/instructions.md, section 9).
pub fn handle_request_draw(ctx: Context<RequestDraw>, slot: u64) -> Result<()> {
    let accounts = &mut *ctx.accounts;
    accounts.config.require_not_paused()?;

    let raffle_key = accounts.raffle.key();
    let raffle = &mut accounts.raffle;
    let slot_hash = vrf::recent_slot_hash(&accounts.slot_hashes.try_borrow_data()?, slot);
    raffle.request_draw(&raffle_key, &Clock::get()?, slot_hash)?;

    // The request account is the seed's, and nothing else: an account at
    // another address is a malformed instruction, like one of the
    // instruction's own accounts that isn't where its seeds put it, and gets
    // Anchor's error for that, which names the account.
    let request = &accounts.vrf_request;
    let (address, _) = vrf::find_request_address(&raffle.vrf_seed);
    if request.key() != address {
        return Err(Error::from(ErrorCode::ConstraintSeeds)
            .with_account_name("vrf_request")
            .with_pubkeys((request.key(), address)));
    }
    // Only ORAO signs for the address, so nothing but a request can have
    // become of it. Lamports that someone sent there are no request.
    require!(
        *request.owner == system_program::ID,
        RaffleError::VrfRequestExists
    );

    vrf::request(
        vrf::RequestAccounts {
            payer: accounts.vault.to_account_info(),
            network_state: accounts.vrf_network_state.to_account_info(),
            treasury: accounts.vrf_treasury.to_account_info(),
            request: request.to_account_info(),
            system_program: accounts.system_program.to_account_info(),
        },
        &[VAULT_SEED, raffle_key.as_ref(), &[raffle.vault_bump]],
        raffle.vrf_seed,
    )?;

    let requested = DrawRequested {
        raffle: raffle_key,
        total_entries: raffle.total_entries,
        draw_requested_at: raffle.draw_requested_at,
        vrf_requests: raffle.vrf_requests,
        vrf_requested_slot: raffle.vrf_requested_slot,
        vrf_seed: raffle.vrf_seed,
        vrf_request: address,
    };
    emit_cpi!(requested);
    Ok(())
}
