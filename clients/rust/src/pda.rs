//! The program's addresses: section 2 of docs/account-model.md, the event
//! authority of docs/events.md, and the accounts of other programs that an
//! instruction takes at a derived address: the ProgramData account for
//! `init_config`, a mint's Token Metadata account, for `create_raffle`'s
//! prize and for an NFT of a claim, the associated token account that a
//! token prize goes to, and the VRF provider's two for `request_draw`. Each
//! returns the address with its bump.
//!
//! The seed prefixes are the IDL's constants. The program's tests check every
//! function here against the program's own.

use {
    crate::{constants, ID},
    anchor_lang::prelude::Pubkey,
};

/// The classic SPL Token program: every token prize is under it.
const TOKEN_PROGRAM: Pubkey = Pubkey::from_str_const("TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA");
const ASSOCIATED_TOKEN_PROGRAM: Pubkey =
    Pubkey::from_str_const("ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL");
/// The loader every upgradeable program is deployed under.
const UPGRADEABLE_LOADER: Pubkey =
    Pubkey::from_str_const("BPFLoaderUpgradeab1e11111111111111111111111");
/// Metaplex Token Metadata, which keeps a mint's metadata account.
const TOKEN_METADATA_PROGRAM: Pubkey =
    Pubkey::from_str_const("metaqbxxUerdq28cj1RbAWkYQm3ybzjb6a8bt518x1s");
/// ORAO VRF, which a draw's randomness comes from: at the same address on
/// devnet and on mainnet.
const VRF_PROGRAM: Pubkey = Pubkey::from_str_const("VRFzZoJdhFWL8rkvu87LpKM3RbcVezpMEc6X5GVDr7y");

/// `Config`, the singleton.
pub fn config() -> (Pubkey, u8) {
    Pubkey::find_program_address(&[constants::CONFIG_SEED], &ID)
}

/// The `CreatorEntry` of `wallet`.
pub fn creator_entry(wallet: &Pubkey) -> (Pubkey, u8) {
    Pubkey::find_program_address(&[constants::CREATOR_SEED, wallet.as_ref()], &ID)
}

/// The `PrizeEntry` of `address`, of one `PrizeKind`: its byte.
pub fn prize_entry(kind: u8, address: &Pubkey) -> (Pubkey, u8) {
    Pubkey::find_program_address(&[constants::PRIZE_SEED, &[kind], address.as_ref()], &ID)
}

/// The `Raffle` that `creator` creates with `nonce`.
pub fn raffle(creator: &Pubkey, nonce: u64) -> (Pubkey, u8) {
    Pubkey::find_program_address(
        &[
            constants::RAFFLE_SEED,
            creator.as_ref(),
            &nonce.to_le_bytes(),
        ],
        &ID,
    )
}

/// The draw-fee vault of `raffle`.
pub fn vault(raffle: &Pubkey) -> (Pubkey, u8) {
    Pubkey::find_program_address(&[constants::VAULT_SEED, raffle.as_ref()], &ID)
}

/// The `EntryPosition` of `wallet` in `raffle`: `claim_entries` takes it as
/// `entry_position`, and creates it with the wallet's first claim.
pub fn entry_position(raffle: &Pubkey, wallet: &Pubkey) -> (Pubkey, u8) {
    Pubkey::find_program_address(
        &[constants::POSITION_SEED, raffle.as_ref(), wallet.as_ref()],
        &ID,
    )
}

/// The `EntryReceipt` of `nft` in `raffle`: `nft` is a Token Metadata mint or
/// a Core asset. `claim_entries` takes it after the NFT's own accounts,
/// writable, and creates it: an NFT whose receipt exists is entered in the
/// raffle (docs/instructions.md).
pub fn entry_receipt(raffle: &Pubkey, nft: &Pubkey) -> (Pubkey, u8) {
    Pubkey::find_program_address(
        &[constants::RECEIPT_SEED, raffle.as_ref(), nft.as_ref()],
        &ID,
    )
}

/// The escrow of a token prize: the associated token account of `raffle` for
/// `prize_mint`, under the classic Token program. A Core prize has none: the
/// Raffle owns the asset, and `raffle` is the address to look for as its
/// owner.
pub fn token_escrow(raffle: &Pubkey, prize_mint: &Pubkey) -> (Pubkey, u8) {
    token_account(raffle, prize_mint)
}

/// The associated token account of `owner` for `mint`, under the classic
/// Token program: where a token prize goes out of escrow. `claim_prize`
/// takes the winner's as `winner_token`, and `reclaim_prize` the raffle's
/// creator's as `creator_token`, and each creates it unless it exists
/// (docs/instructions.md).
pub fn token_account(owner: &Pubkey, mint: &Pubkey) -> (Pubkey, u8) {
    Pubkey::find_program_address(
        &[owner.as_ref(), TOKEN_PROGRAM.as_ref(), mint.as_ref()],
        &ASSOCIATED_TOKEN_PROGRAM,
    )
}

/// Token Metadata's account for `mint`: `create_raffle` takes it as
/// `prize_metadata` when a `Collection` entry admits the prize, to read what
/// collection the prize is of. `claim_entries` takes it for each Token
/// Metadata NFT, after the wallet's token account, to read whether the NFT
/// meets its membership rule (docs/instructions.md).
pub fn token_metadata(mint: &Pubkey) -> (Pubkey, u8) {
    Pubkey::find_program_address(
        &[b"metadata", TOKEN_METADATA_PROGRAM.as_ref(), mint.as_ref()],
        &TOKEN_METADATA_PROGRAM,
    )
}

/// The VRF provider's network state, ORAO's settings: `request_draw` takes
/// it as `vrf_network_state`. Its data names ORAO's treasury, which the
/// instruction takes as `vrf_treasury`: the 32 bytes from offset 40.
pub fn vrf_network_state() -> (Pubkey, u8) {
    Pubkey::find_program_address(&[b"orao-vrf-network-configuration"], &VRF_PROGRAM)
}

/// The VRF provider's request account for `seed`, a draw's seed as
/// [`crate::draw_seed`] makes it: `request_draw` takes it as `vrf_request`,
/// writable, and ORAO creates it there. The randomness is in it once ORAO's
/// authorities have answered (docs/instructions.md).
pub fn vrf_request(seed: &[u8; 32]) -> (Pubkey, u8) {
    Pubkey::find_program_address(&[b"orao-vrf-randomness-request", seed], &VRF_PROGRAM)
}

/// The event authority: the one account of every event instruction.
pub fn event_authority() -> (Pubkey, u8) {
    Pubkey::find_program_address(&[b"__event_authority"], &ID)
}

/// The program's ProgramData account, which holds its upgrade authority:
/// `init_config` takes it to check its signer (docs/instructions.md).
pub fn program_data() -> (Pubkey, u8) {
    Pubkey::find_program_address(&[ID.as_ref()], &UPGRADEABLE_LOADER)
}
