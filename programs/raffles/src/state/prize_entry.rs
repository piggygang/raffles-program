use {
    crate::{constants::PRIZE_SEED, error::RaffleError},
    anchor_lang::{prelude::*, solana_program::program_pack::Pack},
    anchor_spl::{metadata::mpl_token_metadata::types::Collection, token::spl_token},
    mpl_core::{
        accounts::{BaseAssetV1, BaseCollectionV1, PluginHeaderV1, PluginRegistryV1},
        types::{Key, PluginType, UpdateAuthority},
    },
};

byte_enum! {
    /// What a `PrizeEntry` admits as a prize (registries §3). Byte 3 is kept
    /// for a single Core asset.
    pub enum PrizeKind, InvalidPrizeKind {
        /// A Metaplex Certified Collection, named by its collection mint: any
        /// NFT whose Token Metadata collection is that mint, verified.
        Collection = 0,
        /// One classic SPL Token mint: a single NFT or a fungible token.
        Mint = 1,
        /// A Metaplex Core collection: any asset whose update authority is
        /// that collection (spec D22).
        CoreCollection = 2,
    }
}

impl PrizeKind {
    /// Whether the account at an entry's address is what this kind names:
    /// `owner` is the program that owns it, and `data` what it holds.
    /// `allowlist_add` checks it, so that a pasted wallet, a token account or
    /// a Token-2022 mint never becomes an entry (registries §4).
    ///
    /// - `Collection` and `Mint`: a mint of the classic SPL Token program,
    ///   initialized. A collection's mint is an NFT's, so it has no decimals.
    /// - `CoreCollection`: an account of mpl-core that it keys as a
    ///   collection.
    ///
    /// That is all the program can tell. Whether a `Collection`'s mint is a
    /// Metaplex Certified Collection, and whether any of them is worth giving
    /// away, the authority vouches for.
    pub fn fits(self, owner: &Pubkey, data: &[u8]) -> bool {
        // `unpack` takes exactly a mint's bytes, with its initialized flag
        // set: a token account is longer.
        let mint = || {
            (*owner == spl_token::ID)
                .then(|| spl_token::state::Mint::unpack(data).ok())
                .flatten()
        };
        match self {
            Self::Collection => mint().is_some_and(|mint| mint.decimals == 0),
            Self::Mint => mint().is_some(),
            Self::CoreCollection => {
                *owner == mpl_core::ID && data.first() == Some(&(Key::CollectionV1 as u8))
            }
        }
    }
}

/// An asset, or a collection of them, that may be a raffle's prize. The Prize
/// Allowlist is the set of these accounts (registries §3): an entry existing
/// is the permission, so `allowlist_add` creates one and `allowlist_remove`
/// closes it.
///
/// Only a create reads an entry, and a raffle keeps no reference to one, so
/// delisting a prize never touches a raffle that already holds it.
#[account]
#[derive(Debug, PartialEq, Eq, InitSpace)]
pub struct PrizeEntry {
    pub bump: u8,
    /// A [`PrizeKind`]. It is a seed too, so an address can have one entry
    /// per kind and each says what it admits.
    pub kind: u8,
    /// What the entry admits, read according to `kind`. Also a seed.
    pub address: Pubkey,
    /// Cluster time of `allowlist_add`.
    pub added_at: i64,
    /// Zero. Room for a per-prize policy.
    pub _reserved: [u8; 32],
}

impl PrizeEntry {
    pub const SPACE: usize = 8 + Self::INIT_SPACE;

    pub fn kind(&self) -> Result<PrizeKind> {
        PrizeKind::try_from(self.kind)
    }

    pub fn find_address(kind: PrizeKind, address: &Pubkey) -> (Pubkey, u8) {
        Pubkey::find_program_address(&[PRIZE_SEED, &[kind.into()], address.as_ref()], &crate::ID)
    }

    /// The entry `allowlist_add` writes. The caller has checked that the
    /// account at `address` fits `kind`.
    pub fn new(bump: u8, kind: PrizeKind, address: Pubkey, added_at: i64) -> Self {
        Self {
            bump,
            kind: kind.into(),
            address,
            added_at,
            _reserved: [0; 32],
        }
    }

    /// Whether the entry admits a token as a prize, which `create_raffle`
    /// requires of the entry it is given (registries §5). The token is
    /// `mint`, with the `decimals` and the `supply` the Token program has for
    /// it. `collection` is what the mint's Token Metadata names as its
    /// collection, with that collection's verification, and `None` when it
    /// names none. Only a `Collection` entry reads it.
    ///
    /// - `Mint`: that mint, and no other. Whether it is an NFT or a fungible
    ///   token is the authority's call when it lists the mint.
    /// - `Collection`: an NFT of that collection. Its metadata names the
    ///   collection with the verified flag set, and the mint is an NFT's:
    ///   one token, no decimals.
    /// - `CoreCollection`: no token. It admits Core assets, which have no
    ///   mint: `admits_asset`.
    ///
    /// A key that anyone can write into their own metadata is no membership,
    /// so an unverified collection has its own error: it tells a look-alike
    /// from a prize of another collection.
    ///
    /// The flag is Token Metadata's word, and the whole of what is asked.
    /// It sets the flag when the collection's authority verifies an NFT, and
    /// copies it onto each edition printed from one. So a print of a verified
    /// NFT is admitted like the NFT itself.
    pub fn admits_token(
        &self,
        mint: &Pubkey,
        decimals: u8,
        supply: u64,
        collection: Option<&Collection>,
    ) -> Result<()> {
        match self.kind()? {
            PrizeKind::Mint => {
                require_keys_eq!(self.address, *mint, RaffleError::PrizeNotAllowlisted);
            }
            PrizeKind::Collection => {
                let collection = collection.ok_or(RaffleError::PrizeNotAllowlisted)?;
                require_keys_eq!(
                    self.address,
                    collection.key,
                    RaffleError::PrizeNotAllowlisted
                );
                require!(collection.verified, RaffleError::PrizeCollectionUnverified);
                require!(decimals == 0 && supply == 1, RaffleError::PrizeNotNft);
            }
            PrizeKind::CoreCollection => return err!(RaffleError::PrizeNotAllowlisted),
        }
        Ok(())
    }

    /// Whether the entry admits a Core asset as a prize, which
    /// `create_core_raffle` requires of the entry it is given (prize escrow
    /// §4). `asset` is the account in the prize's place and `collection` the
    /// one at the entry's address: of each, the program that owns it and the
    /// data it holds.
    ///
    /// Only a `CoreCollection` entry admits an asset: the other kinds name a
    /// mint, and an asset has none. It admits an asset of mpl-core's whose
    /// update authority is the entry's collection. A compressed asset isn't
    /// one: its account holds a hash, and no update authority to read.
    ///
    /// Neither the asset nor the collection may have a plugin that reaches
    /// the asset while the Raffle owns it (spec E-C10):
    ///
    /// - a permanent transfer, burn or freeze delegate: its authority takes,
    ///   destroys or locks the asset, whoever owns it
    /// - an external plugin, of any kind: another program's say, or an
    ///   oracle's, in what happens to the asset
    ///
    /// mpl-core takes a permanent delegate only where it creates an asset or
    /// a collection, and moves no asset into a collection that has one. So
    /// an asset without them at the create has none for as long as the
    /// raffle holds it (prize escrow §3).
    ///
    /// mpl-core is upgradeable, and can come to write what this build can't
    /// read: a plugin or an authority of a kind it doesn't know. Such a
    /// plugin could be of either kind above, so it is refused like them.
    ///
    /// `collection` is the account at `self.address`: the accounts'
    /// constraint has checked the address, and `allowlist_add` that a
    /// collection of mpl-core's was there. That is read again here, with its
    /// plugins.
    pub fn admits_asset(
        &self,
        asset: (&Pubkey, &[u8]),
        collection: (&Pubkey, &[u8]),
    ) -> Result<()> {
        require!(
            self.kind()? == PrizeKind::CoreCollection,
            RaffleError::PrizeNotAllowlisted
        );
        let (base, asset_plugins) = core_record::<BaseAssetV1>(Key::AssetV1, asset)
            .ok_or(RaffleError::PrizeNotAllowlisted)?;
        require!(
            base.update_authority == UpdateAuthority::Collection(self.address),
            RaffleError::PrizeNotAllowlisted
        );
        let (_, collection_plugins) =
            core_record::<BaseCollectionV1>(Key::CollectionV1, collection)
                .ok_or(RaffleError::PrizeNotAllowlisted)?;

        // Both are read before either is judged: a plugin the program can't
        // read comes before one it refuses, whichever account has it.
        let plugins = [
            CorePlugins::read(asset.1, asset_plugins)?,
            CorePlugins::read(collection.1, collection_plugins)?,
        ];
        require!(
            !plugins.iter().any(|of| of.permanent_delegate),
            RaffleError::PrizePermanentDelegate
        );
        require!(
            !plugins.iter().any(|of| of.external),
            RaffleError::PrizeExternalPlugin
        );
        Ok(())
    }
}

/// The base record of an account of mpl-core's that it keys as `key`, an
/// asset's or a collection's, and what follows the record in the account's
/// data. `None` when the account isn't mpl-core's, has another key, or
/// doesn't read as the record.
fn core_record<'a, T: AnchorDeserialize>(
    key: Key,
    (owner, data): (&Pubkey, &'a [u8]),
) -> Option<(T, &'a [u8])> {
    if *owner != mpl_core::ID || data.first() != Some(&(key as u8)) {
        return None;
    }
    let mut rest = data;
    let record = T::deserialize(&mut rest).ok()?;
    Some((record, rest))
}

/// What `PrizeEntry::admits_asset` asks of the plugins of a Core asset or of
/// its collection.
#[derive(Debug, Default, PartialEq, Eq)]
struct CorePlugins {
    /// A `PermanentTransferDelegate`, a `PermanentBurnDelegate` or a
    /// `PermanentFreezeDelegate`.
    permanent_delegate: bool,
    /// An external plugin adapter, of any kind.
    external: bool,
}

impl CorePlugins {
    /// The plugins of an account of mpl-core's. `data` is the whole of the
    /// account's, and `after_record` what follows its base record there: the
    /// plugin header, or nothing.
    ///
    /// mpl-core lists an account's plugins in a registry at the offset the
    /// header gives. This reads the registry with mpl-core's own types, and
    /// no plugin's data. A registry that they don't read fails with
    /// `PrizeUnknownPlugin`: one with a plugin or an authority of a kind
    /// this build doesn't know, or bytes that are no registry at all.
    ///
    /// What follows the registry isn't read. mpl-core leaves bytes there
    /// when a registry gets shorter, as it does when a transfer takes a
    /// delegate's address out of it.
    fn read(data: &[u8], mut after_record: &[u8]) -> Result<Self> {
        // An account without plugins ends with its base record.
        if after_record.is_empty() {
            return Ok(Self::default());
        }
        let registry = PluginHeaderV1::deserialize(&mut after_record)
            .ok()
            .filter(|header| header.key == Key::PluginHeaderV1)
            .and_then(|header| usize::try_from(header.plugin_registry_offset).ok())
            .and_then(|offset| data.get(offset..))
            .and_then(|registry| PluginRegistryV1::from_bytes(registry).ok())
            .filter(|registry| registry.key == Key::PluginRegistryV1)
            .ok_or(RaffleError::PrizeUnknownPlugin)?;
        Ok(Self {
            permanent_delegate: registry
                .registry
                .iter()
                .any(|record| reaches_an_escrowed_asset(&record.plugin_type)),
            external: !registry.external_registry.is_empty(),
        })
    }
}

/// Whether a plugin of `plugin_type` can reach an asset while the Raffle owns
/// it: a permanent transfer, burn or freeze delegate, whose authority takes,
/// destroys or locks the asset, whoever owns it (spec E-C10).
///
/// Every type is named, so that a newer `mpl-core` crate's new one fails the
/// build until it is put on one side or the other.
fn reaches_an_escrowed_asset(plugin_type: &PluginType) -> bool {
    match plugin_type {
        PluginType::PermanentTransferDelegate
        | PluginType::PermanentBurnDelegate
        | PluginType::PermanentFreezeDelegate => true,
        // An owner's delegate has no power once the asset moves: mpl-core
        // hands it to the new owner, and the Raffle grants nothing (prize
        // escrow §3). The update authority's plugins change what the asset
        // says, or hold its transfer back, as a token's issuer can freeze an
        // escrow (spec E-S10).
        PluginType::Royalties
        | PluginType::FreezeDelegate
        | PluginType::BurnDelegate
        | PluginType::TransferDelegate
        | PluginType::UpdateDelegate
        | PluginType::Attributes
        | PluginType::Edition
        | PluginType::MasterEdition
        | PluginType::AddBlocker
        | PluginType::ImmutableMetadata
        | PluginType::VerifiedCreators
        | PluginType::Autograph
        | PluginType::BubblegumV2
        | PluginType::FreezeExecute
        | PluginType::PermanentFreezeExecute
        | PluginType::Groups => false,
    }
}

#[cfg(test)]
mod tests {
    use {
        super::*,
        crate::state::testing::{assert_enum, assert_error, assert_layout, field, key},
        anchor_lang::solana_program::{program_option::COption, system_program},
        mpl_core::types::{
            ExternalCheckResult, ExternalPluginAdapterType, ExternalRegistryRecord,
            HookableLifecycleEvent, PluginAuthority, RegistryRecord,
        },
    };

    const NOW: i64 = 1_794_000_000;

    /// The entry of `kind` for the address `key(1)`.
    fn entry(kind: PrizeKind) -> PrizeEntry {
        PrizeEntry::new(252, kind, key(1), NOW)
    }

    /// What a mint's metadata names as its collection.
    fn collection(key: Pubkey, verified: bool) -> Collection {
        Collection { verified, key }
    }

    /// A mint's account data, as the Token program packs it.
    fn mint(decimals: u8, is_initialized: bool) -> Vec<u8> {
        let mut data = vec![0; spl_token::state::Mint::LEN];
        spl_token::state::Mint {
            mint_authority: COption::Some(key(1)),
            supply: 1,
            decimals,
            is_initialized,
            freeze_authority: COption::None,
        }
        .pack_into_slice(&mut data);
        data
    }

    /// A token account's data: the token program's too, and no mint.
    fn token_account() -> Vec<u8> {
        let mut data = vec![0; spl_token::state::Account::LEN];
        spl_token::state::Account {
            mint: key(1),
            owner: key(2),
            amount: 1,
            state: spl_token::state::AccountState::Initialized,
            ..spl_token::state::Account::default()
        }
        .pack_into_slice(&mut data);
        data
    }

    /// The start of an mpl-core account: its key, then what the key heads.
    fn core(key: Key) -> Vec<u8> {
        let mut data = vec![key as u8];
        data.extend([7; 64]);
        data
    }

    /// What neither `Collection` nor `Mint` names: a wallet, an address with
    /// nothing at it, what the token program owns that isn't an initialized
    /// mint, and a mint's bytes under any other program.
    fn fits_no_token_kind() -> Vec<(Pubkey, Vec<u8>)> {
        let mut too_long = mint(0, true);
        too_long.push(0);
        vec![
            (system_program::ID, Vec::new()),
            (spl_token::ID, Vec::new()),
            (spl_token::ID, mint(0, false)),
            (spl_token::ID, token_account()),
            (spl_token::ID, mint(0, true)[..81].to_vec()),
            (spl_token::ID, too_long),
            // Token-2022 keeps a plain mint in the same bytes (registries
            // RD10).
            (anchor_spl::token_2022::ID, mint(0, true)),
            (mpl_core::ID, mint(0, true)),
            (mpl_core::ID, core(Key::CollectionV1)),
        ]
    }

    #[test]
    fn prize_entry_serializes_to_the_registries_layout() {
        let entry = PrizeEntry {
            bump: 252,
            kind: PrizeKind::CoreCollection.into(),
            address: Pubkey::new_from_array([1; 32]),
            added_at: 1_794_000_000,
            _reserved: [0; 32],
        };

        assert_layout(
            "PrizeEntry",
            &entry,
            &[
                field!(entry.bump: u8),
                field!(entry.kind: u8),
                field!(entry.address: Pubkey),
                field!(entry.added_at: i64),
                field!(entry._reserved: [u8; 32]),
            ],
            PrizeEntry::SPACE,
        );
        // The size the registries design fixes.
        assert_eq!(PrizeEntry::SPACE, 82);
        assert_eq!(entry.kind().unwrap(), PrizeKind::CoreCollection);
    }

    #[test]
    fn prize_kind_bytes_are_stable() {
        // 3 is kept for a single Core asset, and isn't valid yet.
        assert_enum("PrizeKind", PrizeKind::ALL, &[0, 1, 2]);
    }

    #[test]
    fn prize_entry_address_derives_from_the_kind_and_the_address() {
        let address = Pubkey::new_from_array([7; 32]);
        let (collection, _) = PrizeEntry::find_address(PrizeKind::Collection, &address);
        let (mint, _) = PrizeEntry::find_address(PrizeKind::Mint, &address);

        assert_eq!(
            collection,
            Pubkey::find_program_address(&[b"prize", &[0], address.as_ref()], &crate::ID).0
        );
        assert_eq!(
            mint,
            Pubkey::find_program_address(&[b"prize", &[1], address.as_ref()], &crate::ID).0
        );
        assert_ne!(collection, mint);
    }

    #[test]
    fn a_new_entry_holds_what_it_is_given_and_nothing_reserved() {
        for &kind in PrizeKind::ALL {
            let entry = PrizeEntry::new(252, kind, key(1), 1_794_000_000);

            assert_eq!(
                entry,
                PrizeEntry {
                    bump: 252,
                    kind: kind.into(),
                    address: key(1),
                    added_at: 1_794_000_000,
                    _reserved: [0; 32],
                }
            );
            assert_eq!(entry.kind().unwrap(), kind);
        }
    }

    /// A single NFT, or a fungible token: SOL prizes are wSOL, with nine
    /// decimals.
    #[test]
    fn a_mint_entry_names_any_initialized_mint_of_the_token_program() {
        for decimals in [0, 6, 9, u8::MAX] {
            assert!(
                PrizeKind::Mint.fits(&spl_token::ID, &mint(decimals, true)),
                "{decimals}"
            );
        }
        for (owner, data) in fits_no_token_kind() {
            assert!(!PrizeKind::Mint.fits(&owner, &data), "{owner} {data:?}");
        }
    }

    /// A collection is named by its collection NFT's mint, and an NFT's mint
    /// has no decimals.
    #[test]
    fn a_collection_entry_names_a_mint_without_decimals() {
        assert!(PrizeKind::Collection.fits(&spl_token::ID, &mint(0, true)));

        for decimals in [1, 6, 9, u8::MAX] {
            assert!(
                !PrizeKind::Collection.fits(&spl_token::ID, &mint(decimals, true)),
                "{decimals}"
            );
        }
        for (owner, data) in fits_no_token_kind() {
            assert!(
                !PrizeKind::Collection.fits(&owner, &data),
                "{owner} {data:?}"
            );
        }
    }

    #[test]
    fn a_core_collection_entry_names_a_collection_of_mpl_core() {
        assert!(PrizeKind::CoreCollection.fits(&mpl_core::ID, &core(Key::CollectionV1)));

        // An asset of the collection isn't the collection, nor is any other
        // account mpl-core keeps.
        for other in [
            Key::Uninitialized,
            Key::AssetV1,
            Key::HashedAssetV1,
            Key::PluginHeaderV1,
            Key::PluginRegistryV1,
            Key::GroupV1,
        ] {
            assert!(
                !PrizeKind::CoreCollection.fits(&mpl_core::ID, &core(other)),
                "{other:?}"
            );
        }
        // A collection's bytes under another program, an account without
        // data, and a mint.
        for (owner, data) in [
            (spl_token::ID, core(Key::CollectionV1)),
            (system_program::ID, core(Key::CollectionV1)),
            (mpl_core::ID, Vec::new()),
            (system_program::ID, Vec::new()),
            (spl_token::ID, mint(0, true)),
        ] {
            assert!(
                !PrizeKind::CoreCollection.fits(&owner, &data),
                "{owner} {data:?}"
            );
        }
    }

    /// A `Mint` entry is for one mint: a 1/1, or a token of any decimals and
    /// supply, in any amount. What its metadata says doesn't matter.
    #[test]
    fn a_mint_entry_admits_its_mint_and_no_other() {
        let entry = entry(PrizeKind::Mint);

        for (decimals, supply) in [(0, 1), (0, 5_000), (6, 1_000_000_000), (9, u64::MAX)] {
            for collection in [None, Some(collection(key(2), true))] {
                entry
                    .admits_token(&key(1), decimals, supply, collection.as_ref())
                    .unwrap();
            }
        }
        // Another mint, even one whose verified collection is the entry's
        // address: a `Mint` entry isn't a collection's.
        for collection in [None, Some(collection(key(1), true))] {
            assert_error(
                entry.admits_token(&key(3), 0, 1, collection.as_ref()),
                RaffleError::PrizeNotAllowlisted,
            );
        }
    }

    #[test]
    fn a_collection_entry_admits_a_verified_nft_of_its_collection() {
        let entry = entry(PrizeKind::Collection);

        // Any mint, as long as its metadata names the collection, verified.
        for mint in [key(2), key(3)] {
            entry
                .admits_token(&mint, 0, 1, Some(&collection(key(1), true)))
                .unwrap();
        }
    }

    #[test]
    fn a_collection_entry_refuses_what_is_not_of_its_collection() {
        let entry = entry(PrizeKind::Collection);

        // No collection, and another one's NFT, verified or not.
        for collection in [
            None,
            Some(collection(key(4), true)),
            Some(collection(key(4), false)),
        ] {
            assert_error(
                entry.admits_token(&key(2), 0, 1, collection.as_ref()),
                RaffleError::PrizeNotAllowlisted,
            );
        }
        // The collection's own NFT is named by the entry, and is in no
        // collection itself: the entry admits the members, not the mint.
        assert_error(
            entry.admits_token(&key(1), 0, 1, None),
            RaffleError::PrizeNotAllowlisted,
        );
    }

    /// Anyone can write a collection's key into the metadata of a mint of
    /// their own. Token Metadata sets the flag, and not on a holder's word.
    #[test]
    fn a_collection_entry_refuses_a_look_alike_that_the_collection_has_not_verified() {
        let entry = entry(PrizeKind::Collection);

        assert_error(
            entry.admits_token(&key(2), 0, 1, Some(&collection(key(1), false))),
            RaffleError::PrizeCollectionUnverified,
        );
    }

    /// A collection can verify a fungible asset too. An NFT's mint has one
    /// token and no decimals.
    #[test]
    fn a_collection_entry_admits_only_an_nft() {
        let entry = entry(PrizeKind::Collection);
        let verified = collection(key(1), true);

        for (decimals, supply) in [(0, 0), (0, 2), (0, 5_000), (6, 1), (9, 1_000_000_000)] {
            assert_error(
                entry.admits_token(&key(2), decimals, supply, Some(&verified)),
                RaffleError::PrizeNotNft,
            );
        }
        // The membership comes first: what isn't of the collection is
        // refused as that, whatever its mint is.
        assert_error(
            entry.admits_token(&key(2), 6, 5_000, None),
            RaffleError::PrizeNotAllowlisted,
        );
        assert_error(
            entry.admits_token(&key(2), 6, 5_000, Some(&collection(key(1), false))),
            RaffleError::PrizeCollectionUnverified,
        );
    }

    /// A Core collection's assets have no mint, so its entry admits no
    /// token: not even one that names it in every way a token can.
    #[test]
    fn a_core_collection_entry_admits_no_token() {
        let entry = entry(PrizeKind::CoreCollection);

        for collection in [None, Some(collection(key(1), true))] {
            for mint in [key(1), key(2)] {
                assert_error(
                    entry.admits_token(&mint, 0, 1, collection.as_ref()),
                    RaffleError::PrizeNotAllowlisted,
                );
            }
        }
    }

    /// An entry holds a kind the program knows: `allowlist_add` writes no
    /// other. One that didn't would admit nothing.
    #[test]
    fn an_entry_of_an_unknown_kind_admits_nothing() {
        let entry = PrizeEntry {
            kind: 3,
            ..entry(PrizeKind::Mint)
        };

        assert_error(
            entry.admits_token(&key(1), 0, 1, Some(&collection(key(1), true))),
            RaffleError::InvalidPrizeKind,
        );
    }

    /// mpl-core writes an account's key as its first byte: Borsh's index of
    /// the variant, which is what the check compares.
    #[test]
    fn mpl_core_keys_a_collection_as_five() {
        assert_eq!(Key::CollectionV1 as u8, 5);
        assert_eq!(Key::AssetV1 as u8, 1);
    }

    // Core prizes.

    /// The plugins that reach an asset whoever owns it (spec E-C10).
    const PERMANENT_DELEGATES: [PluginType; 3] = [
        PluginType::PermanentTransferDelegate,
        PluginType::PermanentBurnDelegate,
        PluginType::PermanentFreezeDelegate,
    ];

    /// Every other plugin mpl-core 0.12 has. The update authority's, such as
    /// `Royalties`, stay with it, and the owner's, such as a
    /// `TransferDelegate`, pass to the Raffle with the asset (prize escrow
    /// §3, §5).
    const OTHER_PLUGINS: [PluginType; 16] = [
        PluginType::Royalties,
        PluginType::FreezeDelegate,
        PluginType::BurnDelegate,
        PluginType::TransferDelegate,
        PluginType::UpdateDelegate,
        PluginType::Attributes,
        PluginType::Edition,
        PluginType::MasterEdition,
        PluginType::AddBlocker,
        PluginType::ImmutableMetadata,
        PluginType::VerifiedCreators,
        PluginType::Autograph,
        PluginType::BubblegumV2,
        PluginType::FreezeExecute,
        PluginType::PermanentFreezeExecute,
        PluginType::Groups,
    ];

    const EXTERNAL_PLUGINS: [ExternalPluginAdapterType; 7] = [
        ExternalPluginAdapterType::LifecycleHook,
        ExternalPluginAdapterType::Oracle,
        ExternalPluginAdapterType::AppData,
        ExternalPluginAdapterType::LinkedLifecycleHook,
        ExternalPluginAdapterType::LinkedAppData,
        ExternalPluginAdapterType::DataSection,
        ExternalPluginAdapterType::AgentIdentity,
    ];

    /// The base record of an asset with `update_authority`, as mpl-core
    /// writes it: an asset without plugins is this and nothing more.
    fn asset(update_authority: UpdateAuthority) -> Vec<u8> {
        let mut data = Vec::new();
        BaseAssetV1 {
            key: Key::AssetV1,
            owner: key(9),
            update_authority,
            name: "Piggy Gang #2369".into(),
            uri: "https://example.com/2369.json".into(),
            seq: None,
        }
        .serialize(&mut data)
        .unwrap();
        data
    }

    /// An asset of the collection `key(1)`, which the entries here name.
    fn pig() -> Vec<u8> {
        asset(UpdateAuthority::Collection(key(1)))
    }

    /// A collection's base record.
    fn core_collection() -> Vec<u8> {
        let mut data = Vec::new();
        BaseCollectionV1 {
            key: Key::CollectionV1,
            update_authority: key(8),
            name: "Piggy Gang".into(),
            uri: "https://example.com/collection.json".into(),
            num_minted: 745,
            current_size: 745,
        }
        .serialize(&mut data)
        .unwrap();
        data
    }

    /// `base` with plugins, as mpl-core lays an account out: after the base
    /// record the header, the plugins' own data, and last the registry that
    /// lists them, the external ones apart. A byte stands for each plugin's
    /// data, which the check doesn't read.
    fn with_plugins(
        mut data: Vec<u8>,
        plugins: &[PluginType],
        external: &[ExternalPluginAdapterType],
    ) -> Vec<u8> {
        let plugins_at = data.len() + PluginHeaderV1::LEN;
        let external_at = plugins_at + plugins.len();
        let registry_at = external_at + external.len();
        let offset = |at: usize| u64::try_from(at).unwrap();
        PluginHeaderV1 {
            key: Key::PluginHeaderV1,
            plugin_registry_offset: offset(registry_at),
        }
        .serialize(&mut data)
        .unwrap();
        data.resize(registry_at, 0xee);
        PluginRegistryV1 {
            key: Key::PluginRegistryV1,
            registry: plugins
                .iter()
                .enumerate()
                .map(|(index, plugin_type)| RegistryRecord {
                    plugin_type: plugin_type.clone(),
                    authority: PluginAuthority::UpdateAuthority,
                    offset: offset(plugins_at + index),
                })
                .collect(),
            external_registry: external
                .iter()
                .enumerate()
                .map(|(index, plugin_type)| ExternalRegistryRecord {
                    plugin_type: plugin_type.clone(),
                    authority: PluginAuthority::Address { address: key(7) },
                    // It may reject a transfer.
                    lifecycle_checks: Some(vec![(
                        HookableLifecycleEvent::Transfer,
                        ExternalCheckResult { flags: 4 },
                    )]),
                    offset: offset(external_at + index),
                    data_offset: None,
                    data_len: None,
                })
                .collect(),
        }
        .serialize(&mut data)
        .unwrap();
        data
    }

    /// Where `with_plugins` put the registry: the offset its header gives.
    fn registry_offset(base: &[u8], data: &[u8]) -> usize {
        let header = PluginHeaderV1::from_bytes(&data[base.len()..]).unwrap();
        usize::try_from(header.plugin_registry_offset).unwrap()
    }

    /// Whether the `CoreCollection` entry for `key(1)` admits an account
    /// with `asset` as its data, next to a collection with `collection` as
    /// its: both of mpl-core's.
    fn admits(asset: &[u8], collection: &[u8]) -> Result<()> {
        entry(PrizeKind::CoreCollection)
            .admits_asset((&mpl_core::ID, asset), (&mpl_core::ID, collection))
    }

    /// Piggy Gang as mainnet has it: no asset has a plugin, and the
    /// collection has `Royalties` and no other (prize escrow §3).
    #[test]
    fn a_core_collection_entry_admits_an_asset_of_its_collection() {
        let royalties = with_plugins(core_collection(), &[PluginType::Royalties], &[]);

        admits(&pig(), &core_collection()).unwrap();
        admits(&pig(), &royalties).unwrap();
        // An asset that had plugins and has none left keeps its header and
        // an empty registry.
        admits(&with_plugins(pig(), &[], &[]), &royalties).unwrap();
        // mpl-core leaves bytes behind a registry that got shorter, as one
        // does when a transfer takes a delegate's address out of it. They
        // are no plugin's, and aren't read.
        let mut with_a_remainder = with_plugins(pig(), &[PluginType::TransferDelegate], &[]);
        with_a_remainder.extend([PluginType::PermanentTransferDelegate as u8; 64]);
        admits(&with_a_remainder, &royalties).unwrap();
        // The owner doesn't matter here: mpl-core moves the asset for its
        // owner, or doesn't.
        let mut held_by_another = pig();
        held_by_another[1..33].copy_from_slice(key(3).as_ref());
        admits(&held_by_another, &royalties).unwrap();
    }

    /// The other kinds name a mint. An asset isn't one, and has none: not
    /// even when the entry's address is its collection's.
    #[test]
    fn only_a_core_collection_entry_admits_an_asset() {
        for kind in [PrizeKind::Collection, PrizeKind::Mint] {
            for asset in [pig(), asset(UpdateAuthority::Address(key(1)))] {
                assert_error(
                    entry(kind)
                        .admits_asset((&mpl_core::ID, &asset), (&mpl_core::ID, &core_collection())),
                    RaffleError::PrizeNotAllowlisted,
                );
            }
        }
        let unknown = PrizeEntry {
            kind: 3,
            ..entry(PrizeKind::CoreCollection)
        };
        assert_error(
            unknown.admits_asset((&mpl_core::ID, &pig()), (&mpl_core::ID, &core_collection())),
            RaffleError::InvalidPrizeKind,
        );
    }

    /// An asset is of the collection that its update authority names: mpl-core
    /// writes that only with the collection's own authority. One under
    /// another collection, under an address or under nobody isn't the
    /// entry's, whatever else it says.
    #[test]
    fn a_core_collection_entry_refuses_what_is_not_of_its_collection() {
        for update_authority in [
            UpdateAuthority::Collection(key(2)),
            // The collection's own address, as a plain update authority.
            UpdateAuthority::Address(key(1)),
            UpdateAuthority::None,
        ] {
            assert_error(
                admits(&asset(update_authority), &core_collection()),
                RaffleError::PrizeNotAllowlisted,
            );
        }
    }

    /// The prize is an asset as mpl-core keeps one, uncompressed: its
    /// account, under its key, with its whole base record.
    #[test]
    fn a_core_collection_entry_admits_only_an_asset_of_mpl_core() {
        let entry = entry(PrizeKind::CoreCollection);
        let collection = core_collection();
        let admits_from = |owner: &Pubkey, asset: &[u8]| {
            entry.admits_asset((owner, asset), (&mpl_core::ID, &collection))
        };
        admits_from(&mpl_core::ID, &pig()).unwrap();

        // An asset's bytes under another program.
        for owner in [system_program::ID, spl_token::ID, crate::ID] {
            assert_error(
                admits_from(&owner, &pig()),
                RaffleError::PrizeNotAllowlisted,
            );
        }
        // Every other account mpl-core keeps: a compressed asset among them,
        // which is a hash under `HashedAssetV1`.
        for other in [
            Key::Uninitialized,
            Key::HashedAssetV1,
            Key::PluginHeaderV1,
            Key::PluginRegistryV1,
            Key::CollectionV1,
            Key::GroupV1,
        ] {
            let mut data = pig();
            data[0] = other as u8;
            assert_error(
                admits_from(&mpl_core::ID, &data),
                RaffleError::PrizeNotAllowlisted,
            );
        }
        // The collection itself isn't one of its assets.
        assert_error(
            admits_from(&mpl_core::ID, &collection),
            RaffleError::PrizeNotAllowlisted,
        );
        // No data, the key alone, and a record cut short at each of its
        // ends: one byte before the update authority's, and one before the
        // record's last.
        let whole = pig();
        for length in [0, 1, 65, whole.len() - 1] {
            assert_error(
                admits_from(&mpl_core::ID, &whole[..length]),
                RaffleError::PrizeNotAllowlisted,
            );
        }
    }

    /// `allowlist_add` took the entry's address for a collection of
    /// mpl-core's. The create reads the account again: what is there now has
    /// to be one still.
    #[test]
    fn the_entrys_collection_is_a_collection_of_mpl_core() {
        let entry = entry(PrizeKind::CoreCollection);
        let asset = pig();
        let admits_next_to = |owner: &Pubkey, collection: &[u8]| {
            entry.admits_asset((&mpl_core::ID, &asset), (owner, collection))
        };
        admits_next_to(&mpl_core::ID, &core_collection()).unwrap();

        for owner in [system_program::ID, spl_token::ID, crate::ID] {
            assert_error(
                admits_next_to(&owner, &core_collection()),
                RaffleError::PrizeNotAllowlisted,
            );
        }
        // What mpl-core leaves of an account it closed is one byte, the key
        // of nothing.
        assert_error(
            admits_next_to(&mpl_core::ID, &[Key::Uninitialized as u8]),
            RaffleError::PrizeNotAllowlisted,
        );
        // An asset in the collection's place, no data, and a record cut
        // short.
        let whole = core_collection();
        for data in [&asset[..], &[], &whole[..1], &whole[..whole.len() - 1]] {
            assert_error(
                admits_next_to(&mpl_core::ID, data),
                RaffleError::PrizeNotAllowlisted,
            );
        }
    }

    /// The plugins that leave an escrowed asset alone, on the asset and on
    /// its collection, one at a time and all at once.
    #[test]
    fn plugins_that_cannot_reach_an_escrowed_asset_are_no_obstacle() {
        for plugin in OTHER_PLUGINS {
            let plugins = [plugin];
            admits(&with_plugins(pig(), &plugins, &[]), &core_collection()).unwrap();
            admits(&pig(), &with_plugins(core_collection(), &plugins, &[])).unwrap();
        }
        admits(
            &with_plugins(pig(), &OTHER_PLUGINS, &[]),
            &with_plugins(core_collection(), &OTHER_PLUGINS, &[]),
        )
        .unwrap();
    }

    /// Spec E-C10: a permanent transfer, burn or freeze delegate on the
    /// asset or on its collection, wherever the registry lists it.
    #[test]
    fn a_permanent_delegate_refuses_the_prize() {
        for delegate in PERMANENT_DELEGATES {
            let alone = [delegate.clone()];
            let first = [delegate.clone(), PluginType::Royalties];
            let last = [PluginType::Royalties, PluginType::Attributes, delegate];
            for plugins in [&alone[..], &first[..], &last[..]] {
                assert_error(
                    admits(&with_plugins(pig(), plugins, &[]), &core_collection()),
                    RaffleError::PrizePermanentDelegate,
                );
                assert_error(
                    admits(&pig(), &with_plugins(core_collection(), plugins, &[])),
                    RaffleError::PrizePermanentDelegate,
                );
            }
        }
    }

    /// Spec E-C10: an external plugin of any kind, on the asset or on its
    /// collection, with or without plugins of mpl-core's own next to it.
    #[test]
    fn an_external_plugin_refuses_the_prize() {
        for external in EXTERNAL_PLUGINS {
            let external = [external];
            for plugins in [&[][..], &[PluginType::Royalties][..]] {
                assert_error(
                    admits(&with_plugins(pig(), plugins, &external), &core_collection()),
                    RaffleError::PrizeExternalPlugin,
                );
                assert_error(
                    admits(&pig(), &with_plugins(core_collection(), plugins, &external)),
                    RaffleError::PrizeExternalPlugin,
                );
            }
        }
    }

    /// mpl-core is upgradeable. A plugin of a type this build doesn't know
    /// could be the next permanent delegate, so it is refused, on the asset
    /// and on its collection.
    #[test]
    fn a_plugin_the_program_does_not_know_refuses_the_prize() {
        let plugins = [PluginType::Royalties, PluginType::Attributes];
        // The byte after the last type mpl-core 0.12 has, and the highest.
        for unknown in [PluginType::Groups as u8 + 1, u8::MAX] {
            // Each record is a type, an authority and an offset: ten bytes
            // here, after the registry's key and its count.
            for record in 0..plugins.len() {
                let (base, collection) = (pig(), core_collection());
                let mut asset = with_plugins(base.clone(), &plugins, &[]);
                let at = registry_offset(&base, &asset) + 5 + 10 * record;
                assert_eq!(asset[at], plugins[record].clone() as u8);
                asset[at] = unknown;
                assert_error(admits(&asset, &collection), RaffleError::PrizeUnknownPlugin);

                let mut listed = with_plugins(collection.clone(), &plugins, &[]);
                let at = registry_offset(&collection, &listed) + 5 + 10 * record;
                listed[at] = unknown;
                assert_error(admits(&base, &listed), RaffleError::PrizeUnknownPlugin);
            }
        }
    }

    /// `base` followed by bytes that don't read as mpl-core's plugins: each
    /// way a header or the registry it points to can be none.
    fn with_unreadable_plugins(base: &[u8]) -> Vec<Vec<u8>> {
        let good = with_plugins(base.to_vec(), &[PluginType::Royalties], &[]);
        let registry = registry_offset(base, &good);
        let patched = |at: usize, bytes: &[u8]| {
            let mut data = good.clone();
            data[at..at + bytes.len()].copy_from_slice(bytes);
            data
        };
        // The header is its key, then the registry's offset.
        let offset_at = base.len() + 1;
        let past_the_end = u64::try_from(good.len() + 1).unwrap();
        vec![
            // A header cut short: its key, and no offset.
            [base, &[Key::PluginHeaderV1 as u8]].concat(),
            // Another key where the header is, and where the registry is.
            patched(base.len(), &[Key::PluginRegistryV1 as u8]),
            patched(registry, &[Key::PluginHeaderV1 as u8]),
            // A registry past the account's end, and at the highest offset.
            patched(offset_at, &past_the_end.to_le_bytes()),
            patched(offset_at, &u64::MAX.to_le_bytes()),
            // A registry cut short.
            good[..good.len() - 1].to_vec(),
            // An authority of a kind mpl-core 0.12 doesn't have, in the byte
            // after the record's type.
            patched(registry + 6, &[4]),
        ]
    }

    /// Whatever follows the base record has to read as mpl-core's plugins:
    /// its header, and a registry where the header says. Only mpl-core
    /// writes these accounts, so nothing leaves the ones here: the check is
    /// what would catch a layout this build doesn't know.
    #[test]
    fn plugins_the_program_cannot_read_refuse_the_prize() {
        for asset in with_unreadable_plugins(&pig()) {
            assert_error(
                admits(&asset, &core_collection()),
                RaffleError::PrizeUnknownPlugin,
            );
        }
        for collection in with_unreadable_plugins(&core_collection()) {
            assert_error(admits(&pig(), &collection), RaffleError::PrizeUnknownPlugin);
        }
    }

    /// What isn't of the collection is refused as that, whatever plugins it
    /// has. Then come the plugins the program can't read, then a permanent
    /// delegate, then an external plugin: each on either account.
    #[test]
    fn a_core_prize_is_checked_in_one_order() {
        let delegate = [PluginType::PermanentBurnDelegate];
        let external = [ExternalPluginAdapterType::Oracle];
        let stranger = with_plugins(
            asset(UpdateAuthority::Collection(key(2))),
            &delegate,
            &external,
        );
        let unreadable = |base: Vec<u8>| {
            let mut data = with_plugins(base.clone(), &delegate, &external);
            let at = registry_offset(&base, &data) + 5;
            data[at] = u8::MAX;
            data
        };
        let with_all = |base: Vec<u8>| with_plugins(base, &delegate, &external);
        let with_delegate = |base: Vec<u8>| with_plugins(base, &delegate, &[]);
        let with_external = |base: Vec<u8>| with_plugins(base, &[], &external);

        assert_error(
            admits(&stranger, &unreadable(core_collection())),
            RaffleError::PrizeNotAllowlisted,
        );
        // On either account, next to a delegate and an external plugin on
        // the other.
        assert_error(
            admits(&unreadable(pig()), &with_all(core_collection())),
            RaffleError::PrizeUnknownPlugin,
        );
        assert_error(
            admits(&with_all(pig()), &unreadable(core_collection())),
            RaffleError::PrizeUnknownPlugin,
        );
        assert_error(
            admits(&with_all(pig()), &with_all(core_collection())),
            RaffleError::PrizePermanentDelegate,
        );
        // The delegate comes first also where the external plugin is on the
        // asset and the delegate on its collection.
        assert_error(
            admits(&with_external(pig()), &with_delegate(core_collection())),
            RaffleError::PrizePermanentDelegate,
        );
        assert_error(
            admits(&with_external(pig()), &core_collection()),
            RaffleError::PrizeExternalPlugin,
        );
        admits(&pig(), &core_collection()).unwrap();
    }

    /// mpl-core writes a plugin's type into the registry as Borsh's index of
    /// the variant. The three the check refuses, and the last it knows.
    #[test]
    fn mpl_core_numbers_the_permanent_delegates() {
        assert_eq!(PluginType::PermanentFreezeDelegate as u8, 5);
        assert_eq!(PluginType::PermanentTransferDelegate as u8, 7);
        assert_eq!(PluginType::PermanentBurnDelegate as u8, 8);
        assert_eq!(PluginType::Groups as u8, 18);
        // Every type has its place in one of the two lists above.
        assert_eq!(PERMANENT_DELEGATES.len() + OTHER_PLUGINS.len(), 19);
    }
}
