//! PDA seed prefixes, the timers the spec fixes, the limits that size the
//! accounts and the arguments, what the draw fee is made of, and the one
//! address the program reads that isn't its own. `#[constant]` also publishes
//! a value in the IDL, which knows no `usize`, so what clients need has a
//! sized type.

use anchor_lang::{prelude::*, solana_program::bpf_loader_upgradeable};

// Seed prefixes. Each kind of address has its own, and none begins another, so
// no two kinds can ever derive the same address.

/// `Config`, the singleton: `[CONFIG_SEED]`.
#[constant]
pub const CONFIG_SEED: &[u8] = b"config";

/// A `CreatorEntry`: `[CREATOR_SEED, wallet]`.
#[constant]
pub const CREATOR_SEED: &[u8] = b"creator";

/// A `PrizeEntry`: `[PRIZE_SEED, [kind], address]`.
#[constant]
pub const PRIZE_SEED: &[u8] = b"prize";

/// A `Raffle`: `[RAFFLE_SEED, creator, nonce]`, the nonce as a little-endian
/// `u64`.
#[constant]
pub const RAFFLE_SEED: &[u8] = b"raffle";

/// A raffle's draw-fee vault, a system account without data:
/// `[VAULT_SEED, raffle]`.
#[constant]
pub const VAULT_SEED: &[u8] = b"vault";

/// An `EntryPosition`: `[POSITION_SEED, raffle, wallet]`.
#[constant]
pub const POSITION_SEED: &[u8] = b"position";

/// An `EntryReceipt`: `[RECEIPT_SEED, raffle, nft]`, the NFT being a Token
/// Metadata mint or a Core asset.
#[constant]
pub const RECEIPT_SEED: &[u8] = b"receipt";

/// The program's ProgramData account: where the upgradeable loader keeps the
/// program's upgrade authority, the one key `init_config` takes. The loader
/// puts it at `[program id]` under its own address, so it is known here
/// without a derivation at run time.
pub const PROGRAM_DATA: Pubkey = {
    let (address, _bump) = anchor_lang::derive_program_address(
        &[&crate::ID_CONST.to_bytes()],
        &bpf_loader_upgradeable::ID.to_bytes(),
    );
    Pubkey::new_from_array(address)
};

// Timers. They are constants rather than `Config` values so that none can
// change under a raffle that is already running.

const DAY_SECS: i64 = 24 * 60 * 60;

/// How long the winner has to claim the prize, counted from
/// `Raffle::drawn_at` (spec D5).
#[constant]
pub const CLAIM_WINDOW_SECS: i64 = 30 * DAY_SECS;

/// How long after the claim window a Drawn raffle's entry accounts become
/// closeable, whatever happened to the prize (spec E-S8).
#[constant]
pub const CLOSE_GRACE_SECS: i64 = 30 * DAY_SECS;

/// How long a raffle has to sit in Drawing before the admin may cancel it,
/// counted from `Raffle::draw_requested_at` (spec D15, E-D5).
#[constant]
pub const BREAK_GLASS_DELAY_SECS: i64 = 7 * DAY_SECS;

// Limits.

/// Membership rules in `Config` and on every raffle: one per Piggy collection.
pub const MEMBERSHIP_RULE_COUNT: usize = 3;

/// `EntryPosition::collections_seen` once an NFT of every membership rule is
/// entered: the Full Gang set.
#[constant]
pub const FULL_GANG: u8 = (1 << MEMBERSHIP_RULE_COUNT) - 1;

/// The highest per-wallet entry cap `Config` may hold; spec D1 sets 10. An
/// `EntryPosition` is sized for it, so a higher cap needs a program upgrade.
#[constant]
pub const MAX_ENTRY_CAP: u8 = 10;

/// Entry ranges an `EntryPosition` holds. Only a claim that adds entries adds
/// a range: at most one per entry under the cap, plus one claim that adds only
/// the Full Gang bonus.
pub const MAX_ENTRY_RANGES: usize = MAX_ENTRY_CAP as usize + 1;

/// The longest `Raffle::rules_uri`, in bytes (rules design §3).
#[constant]
pub const MAX_RULES_URI_LEN: u8 = 96;

/// The longest `Raffle::title`, in bytes.
#[constant]
pub const MAX_TITLE_LEN: u8 = 64;

/// The longest description `create_raffle` takes, in bytes. No account keeps
/// it: it is in the instruction's data and in `RaffleCreated`. The largest
/// create still has to fit a Squads vault transaction with it.
#[constant]
pub const MAX_DESCRIPTION_LEN: u8 = 100;

// The draw fee: what a creator puts into its raffle's vault at create
// (`Raffle::draw_fee`). The provider is ORAO VRF (PIG-114).

/// Randomness requests the draw fee pays for: the first, and the re-requests
/// after it. A re-request is made while the request before it is still
/// pending, so the fee covers this many at once, at the rent of the create.
#[constant]
pub const DRAW_FEE_REQUESTS: u8 = 3;

/// What the draw fee holds for the provider's own fee, per request: ORAO's on
/// mainnet. Devnet's is lower.
#[constant]
pub const VRF_REQUEST_FEE_LAMPORTS: u64 = 500_000;

/// Bytes of the provider's request account while it is pending. The vault
/// pays its rent with each request, and has most of it back once the request
/// is fulfilled.
#[constant]
pub const VRF_REQUEST_SPACE: u16 = 749;

#[cfg(test)]
mod tests {
    use {
        super::*,
        crate::state::testing::{assert_table, grouped, INSTRUCTIONS},
    };

    const SEEDS: [&[u8]; 7] = [
        CONFIG_SEED,
        CREATOR_SEED,
        PRIZE_SEED,
        RAFFLE_SEED,
        VAULT_SEED,
        POSITION_SEED,
        RECEIPT_SEED,
    ];

    /// The seeds of an address are hashed end to end, without separators. Two
    /// kinds of address can only hash the same bytes if one kind's prefix
    /// begins the other's.
    #[test]
    fn no_seed_prefix_begins_another() {
        for (i, prefix) in SEEDS.iter().enumerate() {
            for (j, other) in SEEDS.iter().enumerate() {
                assert!(
                    i == j || !other.starts_with(prefix),
                    "{prefix:?} begins {other:?}"
                );
            }
        }
    }

    #[test]
    fn the_program_data_address_is_the_loaders() {
        assert_eq!(
            PROGRAM_DATA,
            Pubkey::find_program_address(&[crate::ID.as_ref()], &bpf_loader_upgradeable::ID).0
        );
        assert!(
            INSTRUCTIONS.says(&format!("`{PROGRAM_DATA}`")),
            "{PROGRAM_DATA}"
        );
    }

    #[test]
    fn the_document_lists_every_address_with_its_seeds() {
        let mut rows = [
            ("`Config`", CONFIG_SEED, ""),
            ("`CreatorEntry`", CREATOR_SEED, ", wallet"),
            ("`PrizeEntry`", PRIZE_SEED, ", [kind], address"),
            ("`Raffle`", RAFFLE_SEED, ", creator, nonce"),
            ("Draw-fee vault", VAULT_SEED, ", raffle"),
            ("`EntryPosition`", POSITION_SEED, ", raffle, wallet"),
            ("`EntryReceipt`", RECEIPT_SEED, ", raffle, nft"),
        ]
        .map(|(address, prefix, rest)| {
            let prefix = std::str::from_utf8(prefix).unwrap();
            format!("| {address} | `[b\"{prefix}\"{rest}]` |")
        })
        .to_vec();
        rows.push(
            "| Token escrow | The Raffle's associated token account for `prize_mint` |".into(),
        );

        assert_table("## 2. Addresses", "", &rows);
    }

    #[test]
    fn the_document_lists_every_constant_with_its_value() {
        let rows = [
            (
                "CLAIM_WINDOW_SECS",
                u64::try_from(CLAIM_WINDOW_SECS).unwrap(),
            ),
            ("CLOSE_GRACE_SECS", u64::try_from(CLOSE_GRACE_SECS).unwrap()),
            (
                "BREAK_GLASS_DELAY_SECS",
                u64::try_from(BREAK_GLASS_DELAY_SECS).unwrap(),
            ),
            (
                "MEMBERSHIP_RULE_COUNT",
                u64::try_from(MEMBERSHIP_RULE_COUNT).unwrap(),
            ),
            ("FULL_GANG", u64::from(FULL_GANG)),
            ("MAX_ENTRY_CAP", u64::from(MAX_ENTRY_CAP)),
            ("MAX_ENTRY_RANGES", u64::try_from(MAX_ENTRY_RANGES).unwrap()),
            ("MAX_RULES_URI_LEN", u64::from(MAX_RULES_URI_LEN)),
            ("MAX_TITLE_LEN", u64::from(MAX_TITLE_LEN)),
            ("MAX_DESCRIPTION_LEN", u64::from(MAX_DESCRIPTION_LEN)),
            ("DRAW_FEE_REQUESTS", u64::from(DRAW_FEE_REQUESTS)),
            ("VRF_REQUEST_FEE_LAMPORTS", VRF_REQUEST_FEE_LAMPORTS),
            ("VRF_REQUEST_SPACE", u64::from(VRF_REQUEST_SPACE)),
        ]
        .map(|(name, value)| format!("| `{name}` | {} |", grouped(value)));

        assert_table("## 6. Constants", "", &rows);
    }

    /// The rent in the draw fee is of the account ORAO allocates for a
    /// request before it is fulfilled, its discriminator included: ORAO's own
    /// figure, which this build is held to. ORAO's fee is in its network
    /// state, a cluster's account: 500,000 lamports on mainnet when PIG-114
    /// read it.
    #[test]
    fn a_requests_space_is_what_orao_allocates_for_a_pending_request() {
        assert_eq!(
            usize::from(VRF_REQUEST_SPACE),
            8 + orao_solana_vrf::state::RandomnessV2::PENDING_SIZE
        );
    }

    #[test]
    fn the_timers_are_the_ones_the_spec_decides() {
        // D5, E-S8 and D15.
        assert_eq!(CLAIM_WINDOW_SECS, 2_592_000);
        assert_eq!(CLOSE_GRACE_SECS, 2_592_000);
        assert_eq!(BREAK_GLASS_DELAY_SECS, 604_800);
    }

    #[test]
    fn full_gang_is_one_bit_per_membership_rule() {
        assert_eq!(FULL_GANG, 0b111);
        assert_eq!(
            usize::try_from(FULL_GANG.count_ones()).unwrap(),
            MEMBERSHIP_RULE_COUNT
        );
    }
}
