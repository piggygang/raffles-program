use {
    crate::{
        constants::{CONFIG_SEED, RAFFLE_SEED, VAULT_SEED},
        error::RaffleError,
        events::DrawRequested,
        state::{Answered, Config, Raffle},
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
    /// The VRF provider's request account for the raffle's latest seed, for
    /// a raffle that is Drawing: the request that this one replaces, which
    /// none of the provider's authorities may have answered. A first request
    /// needs none.
    /// CHECK: For a raffle that is Drawing, the handler checks its address and reads it with ORAO's own type.
    pub vrf_previous_request: Option<UncheckedAccount<'info>>,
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
/// It requests the randomness that a raffle's winner is drawn from (spec §8).
/// The first request moves the raffle to Drawing: the raffle has ended and
/// has an entry, and its entries are final (spec E-D3). A later one asks
/// again for a raffle that is Drawing, once the retry timeout has passed
/// since the latest request and while none of ORAO's authorities has
/// answered that one (spec E-D4, security finding F-3): it takes that
/// request's account, `vrf_previous_request`, to see that.
/// `Raffle::request_draw` checks everything that a request asks of the
/// raffle.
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
/// - A request that replaces an unanswered one leaves it with ORAO. An answer
///   that comes to it later is never read: the draw takes the latest seed's
///   and no other.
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
    let clock = Clock::get()?;
    // A request that replaces another asks ORAO's account how far that one
    // is answered. A first request replaces none, and reads nothing there.
    let answered = match raffle.replaced_seed(clock.slot)? {
        None => Answered::No,
        Some(seed) => {
            let previous = latest_request(
                accounts.vrf_previous_request.as_ref(),
                &seed,
                "vrf_previous_request",
            )?;
            vrf::answered(previous.owner, &previous.try_borrow_data()?)
        }
    };
    let slot_hash = vrf::recent_slot_hash(&accounts.slot_hashes.try_borrow_data()?, slot);
    raffle.request_draw(&raffle_key, &clock, answered, slot_hash)?;

    let request = &accounts.vrf_request;
    let address = check_request_address(request, &raffle.vrf_seed, "vrf_request")?;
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

/// That `request` is the VRF provider's request account for `seed`: at the
/// address that `vrf::find_request_address` gives, which the program derives
/// itself, and nowhere else. The address.
///
/// An account at another address is a malformed instruction, like one of the
/// instruction's own accounts that isn't where its seeds put it, and gets
/// Anchor's error for that, which names it as `name`. `request_draw`,
/// `fulfill_draw` and `cancel_raffle` take every request account through
/// here.
pub(crate) fn check_request_address(
    request: &AccountInfo,
    seed: &[u8; 32],
    name: &str,
) -> Result<Pubkey> {
    let (address, _) = vrf::find_request_address(seed);
    if request.key() != address {
        return Err(Error::from(ErrorCode::ConstraintSeeds)
            .with_account_name(name)
            .with_pubkeys((request.key(), address)));
    }
    Ok(address)
}

/// The VRF provider's account for the raffle's latest request, whose seed is
/// `seed`: `request`, which an instruction takes as the optional account
/// `name` for a raffle that is Drawing, at the seed's address
/// (`check_request_address`).
///
/// An instruction that needs the account and isn't passed it is malformed,
/// like one without an account that its row requires, and gets Anchor's
/// error for a missing optional account, which names it.
pub(crate) fn latest_request<'a, 'info>(
    request: Option<&'a UncheckedAccount<'info>>,
    seed: &[u8; 32],
    name: &str,
) -> Result<&'a UncheckedAccount<'info>> {
    let request = request
        .ok_or_else(|| Error::from(ErrorCode::ConstraintAccountIsNone).with_account_name(name))?;
    check_request_address(request, seed, name)?;
    Ok(request)
}

/// Whether a quorum of the VRF provider's authorities has answered the
/// raffle's latest request, whose seed is `seed`: read from `request`, the
/// provider's account for the seed, which an instruction takes as the
/// optional account `name` for a raffle that is Drawing (`latest_request`).
/// It is unanswered while the account is no fulfilled request of ORAO's
/// (`vrf::fulfilled_randomness`), whatever answers short of a quorum it
/// holds: the break-glass cancel reads it so. A later request reads further,
/// with `vrf::answered`.
pub(crate) fn latest_request_answered(
    request: Option<&UncheckedAccount>,
    seed: &[u8; 32],
    name: &str,
) -> Result<bool> {
    let request = latest_request(request, seed, name)?;
    Ok(vrf::fulfilled_randomness(request.owner, &request.try_borrow_data()?).is_some())
}
