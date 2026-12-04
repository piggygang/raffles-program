use {
    crate::{
        constants::{CONFIG_SEED, RAFFLE_SEED},
        error::RaffleError,
        events::EntriesClaimed,
        state::{Config, EntryRange, Raffle, RuleKind},
    },
    anchor_lang::prelude::*,
};

#[event_cpi]
#[derive(Accounts)]
pub struct ClaimEntries<'info> {
    /// Claims the entries: the wallet that holds every NFT of the claim.
    pub wallet: Signer<'info>,
    #[account(seeds = [CONFIG_SEED], bump = config.bump)]
    pub config: Box<Account<'info, Config>>,
    /// The raffle to enter. Its seeds are its own creator and nonce, so the
    /// account is a raffle at the address its create gave it.
    #[account(
        seeds = [RAFFLE_SEED, raffle.creator.as_ref(), &raffle.nonce.to_le_bytes()],
        bump = raffle.bump,
    )]
    pub raffle: Box<Account<'info, Raffle>>,
}

/// Blocked while the program is paused (spec §10), and open only while the
/// raffle is live: Active, and before its `end_ts` (spec E-E6).
///
/// A claim is a batch of NFTs. `rule_indexes` has one byte per NFT: the place
/// of the membership rule it is claimed under, among the three that the
/// raffle copied from `Config` when it was created (spec D14, D19). The NFTs'
/// own accounts follow the instruction's, in the order of `rule_indexes`
/// (PIG-133 §6). Which accounts an NFT brings depends on the kind of its
/// rule:
///
/// - `TmCreator`: the wallet's token account for the NFT, then the NFT's
///   Token Metadata account. The mint isn't passed: the rule reads nothing of
///   it, and the token account names it.
/// - `CoreCollection`: the asset, which is the NFT. Its collection isn't
///   passed: the asset names it, and nothing of the collection's own account
///   is read.
///
/// Each NFT is checked against its own rule and no other: the claim says
/// which rule, so nothing is searched. An NFT that fails its rule fails the
/// whole claim, and so does a claim whose accounts don't come out even with
/// its NFTs (spec §6).
///
/// The rules are the raffle's own copy. Nothing of `Config` but the pause
/// flag is read, so a change of the rules reaches no raffle that exists
/// (spec E-A2).
///
/// This is `claim_entries` as far as PIG-84 and PIG-143 take it: it proves
/// each NFT, a Token Metadata NFT or a Core asset, and enters none. The
/// receipt that makes an NFT enter a raffle once, the wallet's position with
/// its cap and its entry ranges, and the creator's exclusion are PIG-144, and
/// the Full Gang bonus is PIG-145. Until they land a claim writes nothing,
/// and its event says so: it names no NFT, and a range of no entries.
pub fn handle_claim_entries<'info>(
    ctx: Context<'info, ClaimEntries<'info>>,
    rule_indexes: Vec<u8>,
) -> Result<()> {
    let raffle = &ctx.accounts.raffle;
    ctx.accounts.config.require_not_paused()?;
    require!(
        raffle.is_live(Clock::get()?.unix_timestamp),
        RaffleError::RaffleNotLive
    );
    require!(!rule_indexes.is_empty(), RaffleError::EmptyClaim);

    let wallet = ctx.accounts.wallet.key();
    let mut accounts = ctx.remaining_accounts.iter();
    for &rule_index in &rule_indexes {
        let rule = raffle
            .membership_rules
            .get(usize::from(rule_index))
            .ok_or(RaffleError::InvalidRuleIndex)?;
        match rule.kind()? {
            RuleKind::TmCreator => {
                let (token, metadata) =
                    (next_account(&mut accounts)?, next_account(&mut accounts)?);
                // The mint this returns is the NFT. Its receipt derives from
                // it, and the event names it, once a claim enters what it
                // proves (PIG-144).
                rule.admits_token(
                    &wallet,
                    (token.owner, &token.try_borrow_data()?),
                    (metadata.owner, &metadata.try_borrow_data()?),
                )?;
            }
            RuleKind::CoreCollection => {
                let asset = next_account(&mut accounts)?;
                // The asset's address is the NFT, as a token's mint is: what
                // its receipt derives from and what the event names
                // (PIG-144).
                rule.admits_asset(&wallet, (asset.owner, &asset.try_borrow_data()?))?;
            }
        }
    }
    require!(
        accounts.next().is_none(),
        RaffleError::ClaimAccountsLeftOver
    );

    // Nothing is entered yet (PIG-144), and the event says what was entered:
    // no NFT, since none has a receipt, and an empty range where the next
    // entry would start. No position has a field to report.
    emit_cpi!(EntriesClaimed {
        raffle: raffle.key(),
        wallet,
        range: EntryRange {
            start: raffle.total_entries,
            count: 0,
        },
        bonus_entries: 0,
        entries_claimed: 0,
        collections_seen: 0,
        bonus_awarded: false,
        total_entries: raffle.total_entries,
        nfts: Vec::new(),
    });
    Ok(())
}

/// The next of the accounts that a claim's NFTs bring. A claim that runs out
/// of them is short of an account, like an instruction without one of its
/// own, and gets Anchor's error for that.
fn next_account<'a, 'info>(
    accounts: &mut impl Iterator<Item = &'a AccountInfo<'info>>,
) -> Result<&'a AccountInfo<'info>>
where
    'info: 'a,
{
    accounts
        .next()
        .ok_or_else(|| error!(ErrorCode::AccountNotEnoughKeys))
}
