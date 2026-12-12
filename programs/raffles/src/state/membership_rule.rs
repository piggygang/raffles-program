use {
    super::is_padded_text,
    crate::error::RaffleError,
    anchor_lang::{prelude::*, solana_program::program_pack::Pack},
    anchor_spl::{
        metadata::mpl_token_metadata::{
            self,
            types::{Key, TokenStandard},
        },
        token::spl_token,
    },
    mpl_core::{
        accounts::PluginHeaderV1,
        types::{Key as CoreKey, PluginAuthority, PluginType, RegistryRecord, UpdateAuthority},
    },
};

byte_enum! {
    /// How a `MembershipRule` recognises a Piggy (holder-proof §4). Byte 2 is
    /// kept for a rule on a certified Token Metadata collection.
    pub enum RuleKind, InvalidRuleKind {
        /// A Token Metadata NFT with the rule's creator verified, and the
        /// rule's update authority and symbol.
        TmCreator = 0,
        /// A Metaplex Core asset whose update authority is the rule's
        /// collection.
        CoreCollection = 1,
    }
}

/// The test that makes an NFT a Piggy of one collection (spec D19).
///
/// A flat record of 75 bytes rather than a Rust enum, whose Borsh size would
/// vary: `Config` and every `Raffle` hold three, and stay fixed-size.
#[derive(
    AnchorSerialize, AnchorDeserialize, Clone, Copy, Debug, Default, PartialEq, Eq, InitSpace,
)]
pub struct MembershipRule {
    /// A [`RuleKind`].
    pub kind: u8,
    /// `TmCreator`: the verified creator. `CoreCollection`: the collection.
    pub address: Pubkey,
    /// `TmCreator`: the metadata update authority. `CoreCollection`: zero.
    pub update_authority: Pubkey,
    /// `TmCreator`: the symbol, padded with zero bytes. `CoreCollection`:
    /// zero.
    pub symbol: [u8; MembershipRule::SYMBOL_LEN],
}

impl MembershipRule {
    /// Token Metadata's longest symbol.
    pub const SYMBOL_LEN: usize = 10;

    pub fn kind(&self) -> Result<RuleKind> {
        RuleKind::try_from(self.kind)
    }

    /// What a rule has to pass before `Config` takes it (holder-proof §5).
    /// The program can't tell whether the addresses are the Piggy
    /// collections: the authority vouches for that.
    ///
    /// - The kind is one the program knows, and the address isn't zero.
    /// - `TmCreator`: an update authority, and a symbol Token Metadata could
    ///   hold, written the one way a claim compares it.
    /// - `CoreCollection`: neither. A field the kind doesn't read stays zero,
    ///   so two rules that admit the same NFTs are the same bytes.
    pub fn validate(&self) -> Result<()> {
        let kind = self.kind()?;
        require!(
            self.address != Pubkey::default(),
            RaffleError::InvalidRuleAddress
        );
        match kind {
            RuleKind::TmCreator => {
                require!(
                    self.update_authority != Pubkey::default(),
                    RaffleError::InvalidRuleUpdateAuthority
                );
                // Token Metadata's symbol is a string, so anything else could
                // never match an NFT.
                require!(is_padded_text(&self.symbol), RaffleError::InvalidRuleSymbol);
            }
            RuleKind::CoreCollection => {
                require!(
                    self.update_authority == Pubkey::default(),
                    RaffleError::InvalidRuleUpdateAuthority
                );
                require!(
                    self.symbol == [0; Self::SYMBOL_LEN],
                    RaffleError::InvalidRuleSymbol
                );
            }
        }
        Ok(())
    }

    /// Whether the rule admits an NFT of Token Metadata's as a Piggy that
    /// `holder` holds, which `claim_entries` requires of each NFT claimed
    /// under a `TmCreator` rule (holder-proof §4). `token` is the account in
    /// the place of the holder's token account and `metadata` the one in the
    /// place of the NFT's metadata: of each, the program that owns it and the
    /// data it holds. Returns the NFT's mint, which the token account names:
    /// a claim isn't passed the mint itself.
    ///
    /// - The holder holds the NFT: `token` is a token account of the classic
    ///   Token program, `holder`'s own, with exactly one token in it.
    /// - And controls it alone: the account isn't frozen, and no delegate can
    ///   move the token. An NFT that is listed or staked that way stays in
    ///   its owner's account, and still doesn't count (spec §6, E-E4).
    /// - The metadata is that mint's: an account of Token Metadata's that it
    ///   keys as a metadata account, and that names the mint. Token Metadata
    ///   creates a mint's metadata at one address and writes the mint into
    ///   it, so those three bind the account to the mint without deriving
    ///   the address.
    /// - The rule holds: the metadata's update authority is the rule's, its
    ///   symbol is the rule's, and one of its creators is the rule's,
    ///   verified.
    /// - The NFT is no print of another.
    ///
    /// Only the verified flag takes the creator's signature. The update
    /// authority and the symbol tell that creator's collections apart: a
    /// look-alike has both for the asking, and fails on the flag.
    ///
    /// A print is the one NFT that has the flag without the signature. Token
    /// Metadata copies an NFT's creators, verified or not, onto every edition
    /// that its holder prints from it, and takes any address as the print's
    /// update authority. So a print of a Piggy would have all that the rule
    /// asks, under a mint of its own. Token Metadata gives every print the
    /// token standard of an edition, which is what refuses it here. Whether
    /// a Piggy can be printed at all is then no question the program has to
    /// ask.
    ///
    /// Nothing else of the metadata is read. No Piggy has a collection, 5,024
    /// of them have no token standard, which is no edition's, and their
    /// accounts come in two sizes (holder-proof §3).
    ///
    /// Only a `TmCreator` rule admits a token. A `CoreCollection` rule names
    /// a collection of Core assets, which have neither a token account nor
    /// Token Metadata.
    pub fn admits_token(
        &self,
        holder: &Pubkey,
        token: (&Pubkey, &[u8]),
        metadata: (&Pubkey, &[u8]),
    ) -> Result<Pubkey> {
        require!(
            self.kind()? == RuleKind::TmCreator,
            RaffleError::MembershipRuleNotMet
        );

        // `unpack` takes exactly a token account's bytes, with a state other
        // than uninitialized: a mint is shorter, and a Token-2022 account
        // another program's.
        let (token_program, token_data) = token;
        let token = (*token_program == spl_token::ID)
            .then(|| spl_token::state::Account::unpack(token_data).ok())
            .flatten()
            .ok_or(RaffleError::InvalidTokenAccount)?;
        require_keys_eq!(token.owner, *holder, RaffleError::NftNotHeld);
        require_eq!(token.amount, 1, RaffleError::NftNotHeld);
        // A delegate without an allowance moves nothing.
        require!(
            !token.is_frozen() && (token.delegate.is_none() || token.delegated_amount == 0),
            RaffleError::NftDelegatedOrFrozen
        );

        let (metadata_program, metadata_data) = metadata;
        let metadata = (*metadata_program == mpl_token_metadata::ID)
            .then(|| MetadataPrefix::read(metadata_data))
            .flatten()
            .filter(|metadata| metadata.mint == token.mint.as_ref())
            .ok_or(RaffleError::InvalidNftMetadata)?;
        require!(
            metadata.update_authority == self.update_authority.as_ref()
                && without_padding(metadata.symbol) == without_padding(&self.symbol)
                && metadata.has_verified_creator(&self.address)
                && !metadata.is_print(),
            RaffleError::MembershipRuleNotMet
        );
        Ok(token.mint)
    }

    /// Whether the rule admits an asset of Metaplex Core's as a Piggy that
    /// `holder` holds, which `claim_entries` requires of each NFT claimed
    /// under a `CoreCollection` rule (holder-proof §4). `asset` is the
    /// account in the asset's place: the program that owns it and the data
    /// it holds. Nothing comes back: the asset's address is the NFT.
    ///
    /// - The account is an asset: mpl-core's, under the key of one, with its
    ///   whole base record. A compressed asset isn't one: its account holds
    ///   a hash, and nothing to read.
    /// - The holder holds it: the asset's owner is `holder`.
    /// - And controls it alone: the asset isn't frozen, and no delegate can
    ///   move it. An asset that is listed or staked that way stays its
    ///   owner's, and still doesn't count (spec §6, E-E4).
    /// - The rule holds: the asset's update authority is the rule's
    ///   collection. mpl-core writes that only with the signature of the
    ///   collection's own update authority, or of an update delegate that
    ///   the collection names, as Token Metadata sets a creator's verified
    ///   flag only with the creator's.
    ///
    /// Frozen and delegated are what the asset's own plugins say
    /// ([`AssetControl`]). A plugin that this build can't read could say
    /// either, so it refuses the asset, with an error of its own: mpl-core is
    /// upgradeable, and can come to write a plugin of a kind that the crate
    /// here doesn't have.
    ///
    /// The asset's account is the whole of what is read. Its collection
    /// isn't among a claim's accounts, so a permanent freeze or transfer
    /// delegate that a collection holds over every asset of it isn't seen.
    /// Whoever names a collection in a rule vouches for that too: mpl-core
    /// takes such a delegate only where it creates a collection.
    ///
    /// Only a `CoreCollection` rule admits an asset. A `TmCreator` rule
    /// names a creator of Token Metadata NFTs, and an asset has no metadata
    /// account for one to verify.
    pub fn admits_asset(&self, holder: &Pubkey, asset: (&Pubkey, &[u8])) -> Result<()> {
        require!(
            self.kind()? == RuleKind::CoreCollection,
            RaffleError::MembershipRuleNotMet
        );

        let (program, data) = asset;
        let asset = (*program == mpl_core::ID)
            .then(|| CoreAsset::read(data))
            .flatten()
            .ok_or(RaffleError::InvalidCoreAsset)?;
        require!(asset.owner == holder.as_ref(), RaffleError::NftNotHeld);
        let control = asset.control().ok_or(RaffleError::NftUnknownPlugin)?;
        require!(
            !control.frozen && !control.delegated,
            RaffleError::NftDelegatedOrFrozen
        );
        require!(
            asset.update_authority == UpdateAuthority::Collection(self.address),
            RaffleError::MembershipRuleNotMet
        );
        Ok(())
    }
}

/// What a `TmCreator` rule reads of a Token Metadata account: its fields up
/// to and including `token_standard`, where Borsh has them (holder-proof
/// §4).
///
/// The fields are read where the lengths before them put them, and not at
/// fixed offsets: every Piggy's strings are padded to their longest today,
/// and Token Metadata doesn't promise that a later update keeps the padding.
/// Nothing after `token_standard` is read, so whatever Token Metadata holds
/// there can't matter.
///
/// Each field is a slice of the account's own data. Nothing is copied or
/// allocated, so a length that the data doesn't back is a failed read, and
/// never a request for memory.
struct MetadataPrefix<'a> {
    update_authority: &'a [u8],
    mint: &'a [u8],
    /// As Token Metadata holds it: with or without zero bytes at its end.
    symbol: &'a [u8],
    /// The creators one after the other, `CREATOR_LEN` bytes each.
    creators: &'a [u8],
    /// A `TokenStandard`'s byte. Metadata from before Token Metadata had
    /// token standards has none: zero bytes are where the field came to be.
    token_standard: Option<u8>,
}

impl<'a> MetadataPrefix<'a> {
    /// A creator: its address, its verified flag and its share.
    const CREATOR_LEN: usize = 34;

    /// `data` as a metadata account's. `None` unless it starts with the key
    /// of one and holds every field through `token_standard` whole.
    ///
    /// Token Metadata keeps the metadata account of a burned NFT as a single
    /// byte, and owns accounts of other kinds, each with a key of its own.
    /// None of them reads as metadata.
    fn read(data: &'a [u8]) -> Option<Self> {
        let mut rest = data;
        if take(&mut rest, 1)? != [Key::MetadataV1 as u8] {
            return None;
        }
        let update_authority = take(&mut rest, 32)?;
        let mint = take(&mut rest, 32)?;
        let _name = take_prefixed(&mut rest)?;
        let symbol = take_prefixed(&mut rest)?;
        let _uri = take_prefixed(&mut rest)?;
        let _seller_fee_basis_points = take(&mut rest, 2)?;
        // An option is one byte, 0 for none and 1 for a value. The list is
        // its count, then the creators.
        let creators = match take(&mut rest, 1)? {
            [0] => &[],
            [1] => {
                let count = take_len(&mut rest)?;
                take(&mut rest, count.checked_mul(Self::CREATOR_LEN)?)?
            }
            _ => return None,
        };
        let _primary_sale_happened = take(&mut rest, 1)?;
        let _is_mutable = take(&mut rest, 1)?;
        let _edition_nonce = take_option(&mut rest)?;
        let token_standard = take_option(&mut rest)?;
        Some(Self {
            update_authority,
            mint,
            symbol,
            creators,
            token_standard,
        })
    }

    /// Whether `creator` is among the creators with its verified flag set,
    /// at whatever place. Token Metadata sets the flag only with that
    /// creator's signature.
    fn has_verified_creator(&self, creator: &Pubkey) -> bool {
        self.creators.chunks_exact(Self::CREATOR_LEN).any(|entry| {
            let (address, rest) = entry.split_at(32);
            address == creator.as_ref() && rest.first() == Some(&1)
        })
    }

    /// Whether the NFT is a print: an edition that the holder of another NFT
    /// printed from it. Token Metadata gives a print the token standard of
    /// an edition when it creates one, and has no instruction that takes it
    /// off again.
    fn is_print(&self) -> bool {
        const EDITIONS: [u8; 2] = [
            TokenStandard::NonFungibleEdition as u8,
            TokenStandard::ProgrammableNonFungibleEdition as u8,
        ];
        self.token_standard
            .is_some_and(|standard| EDITIONS.contains(&standard))
    }
}

/// What a `CoreCollection` rule reads of a Core asset's account: its base
/// record, and where its plugins are (holder-proof §4).
///
/// The record is read in place, like a metadata account. mpl-core's own type
/// for it holds the asset's name and its URI as strings, and would allocate
/// both at the lengths the account gives. The owner and the update authority
/// are where holder-proof §4 has them: the owner in the 32 bytes after the
/// key, and the update authority after it.
struct CoreAsset<'a> {
    owner: &'a [u8],
    update_authority: UpdateAuthority,
    /// The account's data whole: mpl-core counts a plugin's offset, and the
    /// registry's, from its start.
    data: &'a [u8],
    /// What follows the base record: the plugin header, or nothing.
    plugins: &'a [u8],
}

impl<'a> CoreAsset<'a> {
    /// `data` as an asset's. `None` unless it starts with the key of one and
    /// holds the base record whole.
    ///
    /// mpl-core keeps the account of a burned asset as a single byte, the key
    /// of nothing, and owns accounts of other kinds, each with a key of its
    /// own: a collection, and a compressed asset, which is a hash. None of
    /// them reads as an asset.
    fn read(data: &'a [u8]) -> Option<Self> {
        let mut rest = data;
        if take(&mut rest, 1)? != [CoreKey::AssetV1 as u8] {
            return None;
        }
        let owner = take(&mut rest, 32)?;
        // An update authority is its kind's byte, and an address unless it is
        // nobody's. It has no length in it, so mpl-core's own type allocates
        // nothing for it, nor for the sequence number here, nor for the
        // plugin header and a registry's record below.
        let update_authority = UpdateAuthority::deserialize(&mut rest).ok()?;
        let _name = take_prefixed(&mut rest)?;
        let _uri = take_prefixed(&mut rest)?;
        let _seq = Option::<u64>::deserialize(&mut rest).ok()?;
        Some(Self {
            owner,
            update_authority,
            data,
            plugins: rest,
        })
    }

    /// What the asset's own plugins say of who controls it. `None` when they
    /// don't read: a header or a registry that isn't one, a plugin or an
    /// authority of a kind that the `mpl-core` crate doesn't have, or a
    /// freeze delegate whose data isn't one's.
    ///
    /// mpl-core lists an asset's plugins in a registry, at the offset its
    /// plugin header gives: for each its type, who holds it, and where its
    /// data is. Each record is read with mpl-core's own type, one after the
    /// other where the account has them. The external plugins that the
    /// registry lists after those aren't read, and neither is what follows
    /// the registry: mpl-core leaves bytes there when a registry gets
    /// shorter.
    ///
    /// The header is followed by the plugins' data, and their data by the
    /// registry. A registry or a freeze delegate's data that the account has
    /// anywhere else doesn't read either.
    fn control(&self) -> Option<AssetControl> {
        let mut control = AssetControl::default();
        // An asset without plugins ends with its base record.
        if self.plugins.is_empty() {
            return Some(control);
        }
        let mut after_header = self.plugins;
        let header = PluginHeaderV1::deserialize(&mut after_header)
            .ok()
            .filter(|header| header.key == CoreKey::PluginHeaderV1)?;
        let plugins_at = self.data.len().checked_sub(after_header.len())?;
        let registry_at = usize::try_from(header.plugin_registry_offset)
            .ok()
            .filter(|&at| at >= plugins_at)?;
        let mut registry = self.data.get(registry_at..)?;
        if take(&mut registry, 1)? != [CoreKey::PluginRegistryV1 as u8] {
            return None;
        }
        for _ in 0..take_len(&mut registry)? {
            let record = RegistryRecord::deserialize(&mut registry).ok()?;
            // Every type is named, so that a newer `mpl-core` crate's new one
            // fails the build until it is put on one side or the other.
            match record.plugin_type {
                PluginType::FreezeDelegate | PluginType::PermanentFreezeDelegate => {
                    control.frozen |= self.has_frozen(&record, plugins_at..registry_at)?;
                }
                // The owner's to hand out, and to take back. In the owner's
                // own hands, or in nobody's, it moves the asset for nobody
                // else.
                PluginType::TransferDelegate => {
                    control.delegated |= match record.authority {
                        PluginAuthority::UpdateAuthority | PluginAuthority::Address { .. } => true,
                        PluginAuthority::None | PluginAuthority::Owner => false,
                    };
                }
                // The update authority's to hand out, and to take back: from
                // the owner's hands too, which it then moves the asset
                // without. Only in nobody's hands is it out of everyone's.
                PluginType::PermanentTransferDelegate => {
                    control.delegated |= record.authority != PluginAuthority::None;
                }
                // Neither freezes the asset nor moves it (`AssetControl`).
                PluginType::Royalties
                | PluginType::BurnDelegate
                | PluginType::UpdateDelegate
                | PluginType::Attributes
                | PluginType::PermanentBurnDelegate
                | PluginType::Edition
                | PluginType::MasterEdition
                | PluginType::AddBlocker
                | PluginType::ImmutableMetadata
                | PluginType::VerifiedCreators
                | PluginType::Autograph
                | PluginType::BubblegumV2
                | PluginType::FreezeExecute
                | PluginType::PermanentFreezeExecute
                | PluginType::Groups => {}
            }
        }
        Some(control)
    }

    /// Whether the freeze delegate that `record` lists has frozen the asset.
    /// `None` unless its data is where the record says, among the plugins'
    /// data at `plugins`: the type's byte, as mpl-core writes it in front of
    /// every plugin's data, then the flag, which is all that either freeze
    /// delegate holds.
    fn has_frozen(
        &self,
        record: &RegistryRecord,
        plugins: core::ops::Range<usize>,
    ) -> Option<bool> {
        let at = usize::try_from(record.offset)
            .ok()
            .filter(|at| plugins.contains(at))?;
        let mut plugin = self.data.get(at..plugins.end)?;
        if take(&mut plugin, 1)? != [record.plugin_type.clone() as u8] {
            return None;
        }
        bool::deserialize(&mut plugin).ok()
    }
}

/// What `MembershipRule::admits_asset` asks of a Core asset's own plugins:
/// whether its owner controls the asset alone (spec §6, E-E4).
///
/// Every other plugin is no obstacle. A burn delegate destroys an asset and
/// moves none, and a freeze delegate that hasn't frozen the asset locks
/// nothing yet. What the update authority holds, such as the asset's
/// attributes, changes what the asset says, and not who has it.
#[derive(Debug, Default, PartialEq, Eq)]
struct AssetControl {
    /// A `FreezeDelegate` or a `PermanentFreezeDelegate` has frozen the
    /// asset: its owner doesn't move it, nor does a delegate the owner
    /// named, until whoever holds the plugin thaws it. A staked asset is
    /// this, and so is a listed one.
    frozen: bool,
    /// Somebody else moves the asset without its owner, or can come to. A
    /// `TransferDelegate` is in the hands of an address or of the update
    /// authority: a listed asset has the marketplace there. Or the asset has
    /// a `PermanentTransferDelegate` in anybody's hands at all: the update
    /// authority takes that plugin back from whoever holds it, the owner
    /// included.
    delegated: bool,
}

/// The next `len` bytes of `rest`, which then starts after them. `None` when
/// `rest` is shorter.
fn take<'a>(rest: &mut &'a [u8], len: usize) -> Option<&'a [u8]> {
    let (taken, after) = rest.split_at_checked(len)?;
    *rest = after;
    Some(taken)
}

/// The length Borsh puts in front of a string or a list: a `u32`.
fn take_len(rest: &mut &[u8]) -> Option<usize> {
    let bytes = take(rest, 4)?.first_chunk::<4>()?;
    usize::try_from(u32::from_le_bytes(*bytes)).ok()
}

/// A string as Borsh writes it: its length, then that many bytes.
fn take_prefixed<'a>(rest: &mut &'a [u8]) -> Option<&'a [u8]> {
    let len = take_len(rest)?;
    take(rest, len)
}

/// An optional byte as Borsh writes it: 0 for none, or 1 and then the byte.
/// `None` when `rest` starts with neither.
// The outer option is the read, and the inner one Borsh's.
#[allow(clippy::option_option)]
fn take_option(rest: &mut &[u8]) -> Option<Option<u8>> {
    match take(rest, 1)? {
        [0] => Some(None),
        [1] => take(rest, 1)?.first().copied().map(Some),
        _ => None,
    }
}

/// `bytes` without the zero bytes at their end: a symbol as a rule holds it
/// and as Token Metadata pads it compare as the text they are.
fn without_padding(bytes: &[u8]) -> &[u8] {
    bytes
        .iter()
        .rposition(|&byte| byte != 0)
        .and_then(|last| bytes.get(..=last))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use {
        super::*,
        crate::state::testing::{
            assert_enum, assert_error, assert_record, error_number, field, fuzz_config, key,
        },
        anchor_lang::solana_program::{program_option::COption, system_program},
        anchor_spl::{
            metadata::mpl_token_metadata::{
                accounts::Metadata,
                types::{Collection, Creator, TokenStandard},
            },
            token::spl_token::state::{Account as TokenAccount, AccountState, Mint},
        },
        mpl_core::{
            accounts::{BaseAssetV1, PluginRegistryV1},
            types::{
                BurnDelegate, ExternalCheckResult, ExternalPluginAdapterType,
                ExternalRegistryRecord, FreezeDelegate, HookableLifecycleEvent,
                PermanentBurnDelegate, PermanentFreezeDelegate, PermanentTransferDelegate, Plugin,
                TransferDelegate,
            },
            Asset, AuthorityType,
        },
        proptest::{
            prelude::{any, prop, Just, Strategy},
            prop_assert, prop_assert_eq, prop_oneof, proptest,
        },
    };

    /// A Token Metadata rule with `symbol`, padded with zero bytes.
    fn tm_rule(symbol: &[u8]) -> MembershipRule {
        let mut padded = [0; MembershipRule::SYMBOL_LEN];
        padded[..symbol.len()].copy_from_slice(symbol);
        MembershipRule {
            kind: RuleKind::TmCreator.into(),
            address: key(1),
            update_authority: key(2),
            symbol: padded,
        }
    }

    fn core_rule() -> MembershipRule {
        MembershipRule {
            kind: RuleKind::CoreCollection.into(),
            address: key(3),
            ..MembershipRule::default()
        }
    }

    #[test]
    fn the_rules_of_the_piggy_collections_are_valid() {
        tm_rule(b"PSG").validate().unwrap();
        tm_rule(b"PGG").validate().unwrap();
        core_rule().validate().unwrap();
    }

    #[test]
    fn a_rule_of_a_kind_the_program_does_not_know_is_refused() {
        // 2 is kept for the certified-collection rule, which isn't built.
        for kind in [2, 3, 255] {
            let rule = MembershipRule {
                kind,
                ..tm_rule(b"PSG")
            };

            assert_error(rule.validate(), RaffleError::InvalidRuleKind);
        }
    }

    #[test]
    fn a_rule_needs_an_address() {
        for rule in [tm_rule(b"PSG"), core_rule()] {
            let rule = MembershipRule {
                address: Pubkey::default(),
                ..rule
            };

            assert_error(rule.validate(), RaffleError::InvalidRuleAddress);
        }
    }

    #[test]
    fn a_token_metadata_rule_needs_an_update_authority() {
        let rule = MembershipRule {
            update_authority: Pubkey::default(),
            ..tm_rule(b"PSG")
        };

        assert_error(rule.validate(), RaffleError::InvalidRuleUpdateAuthority);
    }

    #[test]
    fn a_token_metadata_symbol_is_one_to_ten_bytes() {
        tm_rule(b"P").validate().unwrap();
        // Token Metadata's longest: no padding is left.
        tm_rule(b"PIGGYGANGS").validate().unwrap();
        // Two bytes each in UTF-8.
        tm_rule("ŠČŽ".as_bytes()).validate().unwrap();

        assert_error(tm_rule(b"").validate(), RaffleError::InvalidRuleSymbol);
    }

    /// A claim compares the NFT's symbol, without its trailing zero bytes,
    /// with the rule's. A rule with a zero byte inside its symbol would
    /// compare differently from how it reads.
    #[test]
    fn a_token_metadata_symbol_has_no_zero_byte_before_its_padding() {
        for symbol in [&b"\0PSG"[..], b"P\0G", b"PS\0\0G", b"\0\0\0\0\0\0\0\0\0G"] {
            assert_error(tm_rule(symbol).validate(), RaffleError::InvalidRuleSymbol);
        }
    }

    #[test]
    fn a_token_metadata_symbol_is_utf8() {
        // A lone continuation byte, and a two-byte character cut in half.
        for symbol in [&[0x80][..], &[b'P', 0xc5]] {
            assert_error(tm_rule(symbol).validate(), RaffleError::InvalidRuleSymbol);
        }
    }

    /// Otherwise two Core rules for one collection could differ in bytes the
    /// claim never reads, pass as two rules, and fill two Full Gang bits.
    #[test]
    fn a_core_rule_has_no_update_authority_and_no_symbol() {
        let with_update_authority = MembershipRule {
            update_authority: key(2),
            ..core_rule()
        };
        let with_symbol = MembershipRule {
            symbol: *b"PG\0\0\0\0\0\0\0\0",
            ..core_rule()
        };

        assert_error(
            with_update_authority.validate(),
            RaffleError::InvalidRuleUpdateAuthority,
        );
        assert_error(with_symbol.validate(), RaffleError::InvalidRuleSymbol);
    }

    #[test]
    fn membership_rule_is_the_holder_proof_layout() {
        let rule = MembershipRule {
            kind: RuleKind::TmCreator.into(),
            address: Pubkey::new_from_array([1; 32]),
            update_authority: Pubkey::new_from_array([2; 32]),
            symbol: *b"PSG\0\0\0\0\0\0\0",
        };

        assert_record(
            "MembershipRule",
            &rule,
            &[
                field!(rule.kind: u8),
                field!(rule.address: Pubkey),
                field!(rule.update_authority: Pubkey),
                field!(rule.symbol: [u8; 10]),
            ],
            MembershipRule::INIT_SPACE,
        );
        assert_eq!(MembershipRule::INIT_SPACE, 75);
    }

    #[test]
    fn rule_kind_bytes_are_stable() {
        // 2 is kept for the certified-collection rule, and isn't valid yet.
        assert_enum("RuleKind", RuleKind::ALL, &[0, 1]);
    }

    // What `admits_token` is asked about: one Piggy, the mint `MINT`, in the
    // hands of `HOLDER`. Each test changes what it is about.

    const HOLDER: Pubkey = Pubkey::new_from_array([9; 32]);
    const MINT: Pubkey = Pubkey::new_from_array([8; 32]);
    /// The size of nearly every Piggy's metadata account, and of the rest
    /// (holder-proof §3).
    const METADATA_LEN: usize = 607;
    const LONGER_METADATA_LEN: usize = 679;

    /// `text` with zero bytes up to `len`: how Token Metadata padded a name,
    /// a symbol and a URI when the Piggies were minted.
    fn padded(text: &str, len: usize) -> String {
        let mut padded = text.to_owned();
        padded.extend(std::iter::repeat_n('\0', len - text.len()));
        padded
    }

    fn creator(address: Pubkey, verified: bool, share: u8) -> Creator {
        Creator {
            address,
            verified,
            share,
        }
    }

    /// The metadata of a Piggy of `tm_rule(symbol)`, as mainnet's are
    /// (holder-proof §3): the rule's creator first, verified and without a
    /// share, then the update authority, unverified and with all of it. No
    /// collection, and every string padded.
    fn piggy(symbol: &str) -> Metadata {
        Metadata {
            key: Key::MetadataV1,
            update_authority: key(2),
            mint: MINT,
            name: padded("Piggy Sol Gang #6545", 32),
            symbol: padded(symbol, MembershipRule::SYMBOL_LEN),
            uri: padded("https://cdn.piggygang.com/meta/6545.json", 200),
            seller_fee_basis_points: 500,
            creators: Some(vec![creator(key(1), true, 0), creator(key(2), false, 100)]),
            primary_sale_happened: true,
            is_mutable: true,
            edition_nonce: Some(254),
            token_standard: Some(TokenStandard::NonFungible),
            collection: None,
            uses: None,
            collection_details: None,
            programmable_config: None,
        }
    }

    /// `metadata` as its account holds it: Borsh, then zero bytes up to the
    /// account's `len`.
    fn stored(metadata: &Metadata, len: usize) -> Vec<u8> {
        let mut data = Vec::new();
        metadata.serialize(&mut data).unwrap();
        assert!(data.len() <= len, "{} bytes", data.len());
        data.resize(len, 0);
        data
    }

    /// Where `creators` ends in the account of `metadata`.
    fn creators_end(metadata: &Metadata) -> usize {
        let creators = metadata.creators.as_ref().map_or(0, |creators| {
            4 + creators.len() * MetadataPrefix::CREATOR_LEN
        });
        (1 + 32 + 32)
            + (4 + metadata.name.len())
            + (4 + metadata.symbol.len())
            + (4 + metadata.uri.len())
            + 2
            + (1 + creators)
    }

    /// Where `token_standard` ends in the account of `metadata`: the last
    /// byte a rule reads. After the creators come two flags, then the edition
    /// nonce and the token standard, each one byte and one more for a value.
    fn prefix_len(metadata: &Metadata) -> usize {
        creators_end(metadata)
            + 2
            + (1 + usize::from(metadata.edition_nonce.is_some()))
            + (1 + usize::from(metadata.token_standard.is_some()))
    }

    /// The holder's token account for the Piggy: its one token, and nothing
    /// else about it set.
    fn held() -> TokenAccount {
        TokenAccount {
            mint: MINT,
            owner: HOLDER,
            amount: 1,
            state: AccountState::Initialized,
            ..TokenAccount::default()
        }
    }

    fn packed(account: &TokenAccount) -> Vec<u8> {
        let mut data = vec![0; TokenAccount::LEN];
        account.pack_into_slice(&mut data);
        data
    }

    /// `rule` asked about the Piggy with this token account and this
    /// metadata, each under the program that keeps such an account.
    fn admits(rule: &MembershipRule, token: &TokenAccount, metadata: &Metadata) -> Result<Pubkey> {
        rule.admits_token(
            &HOLDER,
            (&spl_token::ID, &packed(token)),
            (&mpl_token_metadata::ID, &stored(metadata, METADATA_LEN)),
        )
    }

    /// `rule` asked about the held Piggy, with `data` in the place of its
    /// metadata.
    fn admits_metadata(rule: &MembershipRule, data: &[u8]) -> Result<Pubkey> {
        rule.admits_token(
            &HOLDER,
            (&spl_token::ID, &packed(&held())),
            (&mpl_token_metadata::ID, data),
        )
    }

    #[test]
    fn a_rule_admits_a_piggy_of_its_collection_that_the_holder_holds() {
        // The mint comes back: the token account names it.
        assert_eq!(
            admits(&tm_rule(b"PSG"), &held(), &piggy("PSG")).unwrap(),
            MINT
        );
        assert_eq!(
            admits(&tm_rule(b"PGG"), &held(), &piggy("PGG")).unwrap(),
            MINT
        );
    }

    /// SOL Gang and Girl Gang share their creator and their update
    /// authority (holder-proof §5): the symbol is what puts a Piggy under
    /// one rule, and under one bit of the Full Gang set.
    #[test]
    fn the_symbol_tells_the_collections_of_one_creator_apart() {
        assert_error(
            admits(&tm_rule(b"PGG"), &held(), &piggy("PSG")),
            RaffleError::MembershipRuleNotMet,
        );
        assert_error(
            admits(&tm_rule(b"PSG"), &held(), &piggy("PGG")),
            RaffleError::MembershipRuleNotMet,
        );
    }

    /// The symbol is compared as text. Token Metadata padded it when the
    /// Piggies were minted, and doesn't promise to keep the padding
    /// (holder-proof §4).
    #[test]
    fn a_symbol_is_the_rules_with_or_without_its_padding() {
        let rule = tm_rule(b"PSG");
        for symbol in ["PSG", "PSG\0", "PSG\0\0\0\0\0\0\0"] {
            let metadata = Metadata {
                symbol: symbol.into(),
                ..piggy("PSG")
            };
            assert_eq!(
                admits(&rule, &held(), &metadata).unwrap(),
                MINT,
                "{symbol:?}"
            );
        }
        // A rule whose symbol fills all ten bytes has no padding of its own.
        let longest = Metadata {
            symbol: "PIGGYGANGS".into(),
            ..piggy("PSG")
        };
        admits(&tm_rule(b"PIGGYGANGS"), &held(), &longest).unwrap();

        // Exact, and case-sensitive: nothing but the zero bytes at the end
        // is left out.
        for symbol in [
            "", "PS", "PSGX", "psg", " PSG", "PSG ", "PSG\0X", "\0PSG", "HPSG",
        ] {
            let metadata = Metadata {
                symbol: symbol.into(),
                ..piggy("PSG")
            };
            assert_error(
                admits(&rule, &held(), &metadata),
                RaffleError::MembershipRuleNotMet,
            );
        }
        assert_error(
            admits(&tm_rule(b"PIGGYGANGS"), &held(), &piggy("PIGGYGANG")),
            RaffleError::MembershipRuleNotMet,
        );
    }

    #[test]
    fn without_padding_drops_only_the_zero_bytes_at_the_end() {
        assert_eq!(without_padding(b"PSG\0\0\0\0\0\0\0"), b"PSG");
        assert_eq!(without_padding(b"PSG"), b"PSG");
        assert_eq!(without_padding(b"P\0G\0"), b"P\0G");
        assert_eq!(without_padding(b"\0PSG"), b"\0PSG");
        assert_eq!(without_padding(b"\0\0"), b"");
        assert_eq!(without_padding(b""), b"");
    }

    /// Anyone can hand an update authority to any address, so it proves
    /// nothing by itself. It keeps the creator's other pieces out, such as
    /// Honorary Piggy 1, which is under the creator's own key (holder-proof
    /// §3).
    #[test]
    fn a_piggy_has_the_rules_update_authority() {
        let rule = tm_rule(b"PSG");
        for update_authority in [key(1), key(7), Pubkey::default()] {
            let metadata = Metadata {
                update_authority,
                ..piggy("PSG")
            };
            assert_error(
                admits(&rule, &held(), &metadata),
                RaffleError::MembershipRuleNotMet,
            );
        }
        // The Honorary: the creator verified, as its own update authority
        // and with a symbol of its own.
        let honorary = Metadata {
            update_authority: key(1),
            creators: Some(vec![creator(key(1), true, 100)]),
            ..piggy("HPSG")
        };
        assert_error(
            admits(&rule, &held(), &honorary),
            RaffleError::MembershipRuleNotMet,
        );
    }

    /// The verified flag is the one thing a look-alike can't have: Token
    /// Metadata sets it only with the creator's signature (holder-proof §4).
    #[test]
    fn a_piggy_has_the_rules_creator_verified() {
        let rule = tm_rule(b"PSG");
        let with = |creators| Metadata {
            creators,
            ..piggy("PSG")
        };
        let not_met = [
            // Named and not verified, as mainnet's #293 and #835 name it.
            Some(vec![creator(key(7), true, 100), creator(key(1), false, 0)]),
            Some(vec![creator(key(1), false, 0), creator(key(2), false, 100)]),
            // Another creator verified under the same update authority: Pig
            // Mud.
            Some(vec![creator(key(7), true, 0), creator(key(2), false, 100)]),
            // The update authority, verified as a creator, isn't the rule's
            // creator.
            Some(vec![creator(key(2), true, 100)]),
            Some(Vec::new()),
            None,
        ];
        for creators in not_met {
            assert_error(
                admits(&rule, &held(), &with(creators.clone())),
                RaffleError::MembershipRuleNotMet,
            );
        }
    }

    /// Token Metadata takes up to five creators. The rule's counts wherever
    /// it stands, and whatever its share.
    #[test]
    fn the_rules_creator_counts_at_any_place() {
        let rule = tm_rule(b"PSG");
        for place in 0..5 {
            let mut creators: Vec<Creator> = (0..5)
                .map(|other| creator(key(20 + other), true, 20))
                .collect();
            creators[place] = creator(key(1), true, 20);
            let metadata = Metadata {
                creators: Some(creators),
                ..piggy("PSG")
            };

            assert_eq!(admits(&rule, &held(), &metadata).unwrap(), MINT, "{place}");
        }
        // Its address alone, without the flag, at every place.
        let named = Metadata {
            creators: Some(vec![creator(key(1), false, 20); 5]),
            ..piggy("PSG")
        };
        assert_error(
            admits(&rule, &held(), &named),
            RaffleError::MembershipRuleNotMet,
        );
    }

    /// Spec §6: the wallet that claims holds the NFT. A token account of
    /// somebody else's is theirs to claim with, and an NFT that was sold or
    /// moved into an escrow leaves an empty account behind.
    #[test]
    fn the_holder_holds_the_nft_in_a_token_account_of_its_own() {
        let rule = tm_rule(b"PSG");
        let of_another = TokenAccount {
            owner: key(7),
            ..held()
        };
        assert_error(
            admits(&rule, &of_another, &piggy("PSG")),
            RaffleError::NftNotHeld,
        );
        // An NFT is one token. Nothing with another balance is held as one.
        for amount in [0, 2, u64::MAX] {
            let account = TokenAccount { amount, ..held() };
            assert_error(
                admits(&rule, &account, &piggy("PSG")),
                RaffleError::NftNotHeld,
            );
        }
    }

    /// Spec §6 and E-E4: an NFT that is listed, staked or lent without
    /// leaving its owner's account doesn't count. The account is then frozen,
    /// or has a delegate that can move the token.
    #[test]
    fn a_frozen_or_delegated_nft_does_not_count() {
        let rule = tm_rule(b"PSG");
        let delegated = TokenAccount {
            delegate: COption::Some(key(7)),
            delegated_amount: 1,
            ..held()
        };
        let frozen = TokenAccount {
            state: AccountState::Frozen,
            ..held()
        };
        let frozen_and_delegated = TokenAccount {
            state: AccountState::Frozen,
            ..delegated
        };
        for account in [delegated, frozen, frozen_and_delegated] {
            assert_error(
                admits(&rule, &account, &piggy("PSG")),
                RaffleError::NftDelegatedOrFrozen,
            );
        }

        // A delegate without an allowance moves nothing: the Token program
        // keeps one that was approved for zero tokens.
        let without_allowance = TokenAccount {
            delegate: COption::Some(key(7)),
            delegated_amount: 0,
            ..held()
        };
        assert_eq!(
            admits(&rule, &without_allowance, &piggy("PSG")).unwrap(),
            MINT
        );
        // Whoever may close the account can't move what it holds.
        let with_a_close_authority = TokenAccount {
            close_authority: COption::Some(key(7)),
            ..held()
        };
        admits(&rule, &with_a_close_authority, &piggy("PSG")).unwrap();
    }

    /// Holder-proof §4: the token account is one of the classic Token
    /// program's. Nothing else in its place holds an NFT, whatever its bytes
    /// say.
    #[test]
    fn only_a_token_account_of_the_classic_token_program_holds_an_nft() {
        let rule = tm_rule(b"PSG");
        let token = packed(&held());
        let uninitialized = packed(&TokenAccount {
            state: AccountState::Uninitialized,
            ..held()
        });
        let mut mint = vec![0; Mint::LEN];
        Mint {
            supply: 1,
            is_initialized: true,
            ..Mint::default()
        }
        .pack_into_slice(&mut mint);
        let mut too_long = token.clone();
        too_long.push(0);
        let no_token_account = [
            // A token account's bytes under another program: Token-2022 keeps
            // a plain one in the same bytes.
            (anchor_spl::token_2022::ID, token.clone()),
            (mpl_token_metadata::ID, token.clone()),
            (crate::ID, token.clone()),
            // An address with nothing at it, or with lamports alone.
            (system_program::ID, Vec::new()),
            // What the Token program owns that isn't a token account in use.
            (spl_token::ID, Vec::new()),
            (spl_token::ID, uninitialized),
            (spl_token::ID, mint),
            (spl_token::ID, token[..TokenAccount::LEN - 1].to_vec()),
            (spl_token::ID, too_long),
        ];
        let metadata = stored(&piggy("PSG"), METADATA_LEN);

        for (owner, data) in no_token_account {
            assert_error(
                rule.admits_token(
                    &HOLDER,
                    (&owner, &data),
                    (&mpl_token_metadata::ID, &metadata),
                ),
                RaffleError::InvalidTokenAccount,
            );
        }
    }

    /// Holder-proof §4: the metadata is Token Metadata's account for the mint
    /// that the token account names. Three things make it that, and each is
    /// checked: the program that owns it, its key, and the mint it names.
    #[test]
    fn the_metadata_is_token_metadatas_account_for_the_mint() {
        let rule = tm_rule(b"PSG");
        let metadata = stored(&piggy("PSG"), METADATA_LEN);

        // The same bytes under another program: anyone can write them.
        for owner in [crate::ID, spl_token::ID, system_program::ID] {
            assert_error(
                rule.admits_token(
                    &HOLDER,
                    (&spl_token::ID, &packed(&held())),
                    (&owner, &metadata),
                ),
                RaffleError::InvalidNftMetadata,
            );
        }
        // A Piggy's own metadata, next to the token account of another mint.
        let of_another_mint = Metadata {
            mint: key(7),
            ..piggy("PSG")
        };
        assert_error(
            admits(&rule, &held(), &of_another_mint),
            RaffleError::InvalidNftMetadata,
        );
        // An account of Token Metadata's of another kind: each has its own
        // key in its first byte. 4 is a metadata account's.
        for other in (0..=u8::MAX).filter(|&byte| byte != Key::MetadataV1 as u8) {
            let mut data = metadata.clone();
            data[0] = other;
            assert_error(
                admits_metadata(&rule, &data),
                RaffleError::InvalidNftMetadata,
            );
        }
        assert_eq!(Key::MetadataV1 as u8, 4);
        // What Token Metadata leaves of a burned NFT's metadata: one byte.
        for data in [&[0][..], &[Key::MetadataV1 as u8], &[]] {
            assert_error(
                admits_metadata(&rule, data),
                RaffleError::InvalidNftMetadata,
            );
        }
    }

    /// Holder-proof §3: a Piggy's metadata account has one of two sizes, and
    /// 5,024 Piggies have no token standard. Nothing after the token standard
    /// is read, so whatever Token Metadata holds there can't matter, and an
    /// account that ended with it would read the same.
    #[test]
    fn nothing_after_the_token_standard_is_read() {
        let rule = tm_rule(b"PSG");
        let piggy = piggy("PSG");
        let end = prefix_len(&piggy);
        let whole = stored(&piggy, METADATA_LEN);

        assert_eq!(admits_metadata(&rule, &whole).unwrap(), MINT);
        assert_eq!(
            admits_metadata(&rule, &stored(&piggy, LONGER_METADATA_LEN)).unwrap(),
            MINT
        );
        // Girl Gang's, and 24 of SOL Gang's: no token standard. And metadata
        // from before an NFT had an edition nonce: zero bytes are there.
        let without_a_standard = Metadata {
            token_standard: None,
            ..piggy.clone()
        };
        let without_a_nonce = Metadata {
            edition_nonce: None,
            ..without_a_standard.clone()
        };
        for metadata in [without_a_standard, without_a_nonce] {
            assert_eq!(admits(&rule, &held(), &metadata).unwrap(), MINT);
        }
        // Whatever the bytes after the token standard are.
        let mut garbage = whole.clone();
        garbage[end..].fill(0xff);
        assert_eq!(admits_metadata(&rule, &garbage).unwrap(), MINT);
        assert_eq!(admits_metadata(&rule, &whole[..end]).unwrap(), MINT);
    }

    /// A print has what a rule's three fields ask without the creator's
    /// signature: Token Metadata copies the creators of the NFT it is
    /// printed from, their verified flags included, and takes any address as
    /// the print's update authority. Its token standard is an edition's,
    /// which no Piggy has, and which refuses it.
    #[test]
    fn a_print_of_a_piggy_is_no_piggy() {
        let rule = tm_rule(b"PSG");
        let of_standard = |token_standard| Metadata {
            token_standard,
            ..piggy("PSG")
        };

        for edition in [
            TokenStandard::NonFungibleEdition,
            TokenStandard::ProgrammableNonFungibleEdition,
        ] {
            assert_error(
                admits(&rule, &held(), &of_standard(Some(edition))),
                RaffleError::MembershipRuleNotMet,
            );
        }
        // Every other standard is one that Token Metadata gives at a create,
        // which copies no verified flag: the rule's other parts judge those.
        for standard in [
            None,
            Some(TokenStandard::NonFungible),
            Some(TokenStandard::FungibleAsset),
            Some(TokenStandard::Fungible),
            Some(TokenStandard::ProgrammableNonFungible),
        ] {
            assert_eq!(
                admits(&rule, &held(), &of_standard(standard)).unwrap(),
                MINT
            );
        }
        // The six standards Token Metadata has, by the bytes it writes.
        assert_eq!(TokenStandard::NonFungible as u8, 0);
        assert_eq!(TokenStandard::NonFungibleEdition as u8, 3);
        assert_eq!(TokenStandard::ProgrammableNonFungibleEdition as u8, 5);
    }

    /// An account that stops before its token standard ends doesn't read as
    /// metadata, wherever it stops: no field is taken from bytes that aren't
    /// there.
    #[test]
    fn a_metadata_account_that_stops_short_is_no_metadata() {
        let rule = tm_rule(b"PSG");
        let piggy = piggy("PSG");
        let end = prefix_len(&piggy);
        let whole = stored(&piggy, METADATA_LEN);

        for len in 0..end {
            assert_error(
                admits_metadata(&rule, &whole[..len]),
                RaffleError::InvalidNftMetadata,
            );
        }
        // Without creators, a nonce or a standard, each is its one byte.
        let shortest = Metadata {
            creators: None,
            edition_nonce: None,
            token_standard: None,
            ..piggy
        };
        let end = prefix_len(&shortest);
        assert_eq!(end, creators_end(&shortest) + 4);
        let whole = stored(&shortest, METADATA_LEN);
        for len in creators_end(&shortest)..end {
            assert_error(
                admits_metadata(&rule, &whole[..len]),
                RaffleError::InvalidNftMetadata,
            );
        }
        // Whole, it is metadata without the rule's creator.
        assert_error(
            admits_metadata(&rule, &whole[..end]),
            RaffleError::MembershipRuleNotMet,
        );
    }

    /// A length is read from the account, and the account has to back it:
    /// one that points past the data is a failed read, and asks for no
    /// memory.
    #[test]
    fn a_length_that_the_data_does_not_back_is_no_metadata() {
        let rule = tm_rule(b"PSG");
        let piggy = piggy("PSG");
        let whole = stored(&piggy, METADATA_LEN);
        // Where the lengths are: of the name, the symbol, the URI and the
        // creators, with the option's byte in front of the last.
        let name = 1 + 32 + 32;
        let symbol = name + 4 + piggy.name.len();
        let uri = symbol + 4 + piggy.symbol.len();
        let option = uri + 4 + piggy.uri.len() + 2;
        let count = option + 1;

        for at in [name, symbol, uri, count] {
            for len in [u32::MAX, u32::try_from(METADATA_LEN).unwrap()] {
                let mut data = whole.clone();
                data[at..at + 4].copy_from_slice(&len.to_le_bytes());
                assert_error(
                    admits_metadata(&rule, &data),
                    RaffleError::InvalidNftMetadata,
                );
            }
        }
        // An option is none or one value: any other byte is no metadata.
        // The creators are one, and so are the edition nonce and the token
        // standard after them.
        let nonce = creators_end(&piggy) + 2;
        let standard = nonce + 2;
        assert_eq!(whole[nonce..standard + 2], [1, 254, 1, 0]);
        for at in [option, nonce, standard] {
            for tag in [2, u8::MAX] {
                let mut data = whole.clone();
                data[at] = tag;
                assert_error(
                    admits_metadata(&rule, &data),
                    RaffleError::InvalidNftMetadata,
                );
            }
        }
        // A verified flag is one: another byte there verifies nobody.
        let flag = count + 4 + 32;
        assert_eq!(whole[flag], 1);
        let mut data = whole.clone();
        data[flag] = 2;
        assert_error(
            admits_metadata(&rule, &data),
            RaffleError::MembershipRuleNotMet,
        );
    }

    /// The rule reads the account's start itself. What it reads is what
    /// Token Metadata's own type reads there, from the padded accounts of
    /// 2021 and from one without padding.
    #[test]
    fn the_rule_reads_what_token_metadatas_own_type_reads() {
        let unpadded = Metadata {
            name: "Piggy Sol Gang #6545".into(),
            symbol: "PSG".into(),
            uri: "https://cdn.piggygang.com/meta/6545.json".into(),
            ..piggy("PSG")
        };
        let five_creators = Metadata {
            creators: Some(
                (0..5)
                    .map(|place| creator(key(30 + place), place % 2 == 0, 20))
                    .collect(),
            ),
            ..piggy("PGG")
        };
        let without_creators = Metadata {
            creators: None,
            token_standard: None,
            ..piggy("PGG")
        };
        let print = Metadata {
            edition_nonce: None,
            token_standard: Some(TokenStandard::NonFungibleEdition),
            ..piggy("PSG")
        };

        for metadata in [
            piggy("PSG"),
            unpadded,
            five_creators,
            without_creators,
            print,
        ] {
            for len in [METADATA_LEN, LONGER_METADATA_LEN] {
                let data = stored(&metadata, len);
                let theirs = Metadata::safe_deserialize(&data).unwrap();
                let ours = MetadataPrefix::read(&data).unwrap();

                assert_eq!(theirs, metadata);
                assert_eq!(ours.update_authority, theirs.update_authority.as_ref());
                assert_eq!(ours.mint, theirs.mint.as_ref());
                assert_eq!(ours.symbol, theirs.symbol.as_bytes());
                assert_eq!(
                    ours.token_standard,
                    theirs.token_standard.map(|standard| standard as u8)
                );
                let creators = theirs.creators.unwrap_or_default();
                assert_eq!(
                    ours.creators.len(),
                    creators.len() * MetadataPrefix::CREATOR_LEN
                );
                for creator in &creators {
                    assert_eq!(
                        ours.has_verified_creator(&creator.address),
                        creator.verified,
                        "{creator:?}"
                    );
                }
                assert!(!ours.has_verified_creator(&key(99)));
            }
        }
    }

    /// A Core rule names a collection of Core assets, which have no token
    /// account and no Token Metadata. It admits no token, not even one whose
    /// metadata has what the rule's unused fields hold: no update authority,
    /// no symbol, and the collection's address as a verified creator.
    #[test]
    fn a_core_rule_admits_no_token() {
        let rule = core_rule();
        let shaped_like_the_rule = Metadata {
            update_authority: rule.update_authority,
            symbol: String::new(),
            creators: Some(vec![creator(rule.address, true, 100)]),
            ..piggy("PSG")
        };

        for metadata in [piggy("PSG"), shaped_like_the_rule] {
            assert_error(
                admits(&rule, &held(), &metadata),
                RaffleError::MembershipRuleNotMet,
            );
        }
        // A rule of a kind the program doesn't know admits nothing either.
        let unknown = MembershipRule {
            kind: 2,
            ..tm_rule(b"PSG")
        };
        assert_error(
            admits(&unknown, &held(), &piggy("PSG")),
            RaffleError::InvalidRuleKind,
        );
    }

    /// With everything wrong, the first check that fails says so: the token
    /// account, who holds it, who controls it, the metadata, then the rule.
    #[test]
    fn the_checks_come_in_their_order() {
        let rule = tm_rule(b"PSG");
        let token = TokenAccount {
            owner: key(7),
            amount: 0,
            state: AccountState::Frozen,
            ..held()
        };
        let metadata = Metadata {
            mint: key(7),
            ..piggy("HPSG")
        };
        let asked = |token_program: Pubkey, token: &TokenAccount, metadata: &Metadata| {
            rule.admits_token(
                &HOLDER,
                (&token_program, &packed(token)),
                (&mpl_token_metadata::ID, &stored(metadata, METADATA_LEN)),
            )
        };

        assert_error(
            asked(anchor_spl::token_2022::ID, &token, &metadata),
            RaffleError::InvalidTokenAccount,
        );
        assert_error(
            asked(spl_token::ID, &token, &metadata),
            RaffleError::NftNotHeld,
        );
        let token = TokenAccount {
            owner: HOLDER,
            amount: 1,
            ..token
        };
        assert_error(
            asked(spl_token::ID, &token, &metadata),
            RaffleError::NftDelegatedOrFrozen,
        );
        assert_error(
            asked(spl_token::ID, &held(), &metadata),
            RaffleError::InvalidNftMetadata,
        );
        let metadata = Metadata {
            mint: MINT,
            ..metadata
        };
        assert_error(
            asked(spl_token::ID, &held(), &metadata),
            RaffleError::MembershipRuleNotMet,
        );
        assert_eq!(asked(spl_token::ID, &held(), &piggy("PSG")).unwrap(), MINT);
    }

    // What `admits_asset` is asked about: one pig, an asset of the collection
    // that `core_rule` names, which `HOLDER` owns. Each test changes what it
    // is about.

    /// The collection that `core_rule` names.
    fn collection() -> Pubkey {
        core_rule().address
    }

    /// The base record of an asset as mpl-core writes it: an asset without
    /// plugins is this and nothing more.
    fn base_record(owner: Pubkey, update_authority: UpdateAuthority, seq: Option<u64>) -> Vec<u8> {
        let mut data = Vec::new();
        BaseAssetV1 {
            key: CoreKey::AssetV1,
            owner,
            update_authority,
            name: "Piggy Gang #2369".into(),
            uri: "https://example.com/2369.json".into(),
            seq,
        }
        .serialize(&mut data)
        .unwrap();
        data
    }

    /// An asset of `update_authority` that the holder owns.
    fn asset(update_authority: UpdateAuthority) -> Vec<u8> {
        base_record(HOLDER, update_authority, None)
    }

    /// The holder's pig, as mainnet has every one of them: an asset of the
    /// collection without a plugin of its own (prize escrow §3).
    fn pig() -> Vec<u8> {
        asset(UpdateAuthority::Collection(collection()))
    }

    /// One plugin of an asset's own: what the registry lists of it, and its
    /// data.
    #[derive(Clone, Debug)]
    struct Listed {
        plugin_type: PluginType,
        authority: PluginAuthority,
        data: Vec<u8>,
    }

    /// `plugin` in the hands of `authority`, with its data as mpl-core
    /// writes it.
    fn held_by(plugin: Plugin, authority: PluginAuthority) -> Listed {
        let mut data = Vec::new();
        plugin.serialize(&mut data).unwrap();
        Listed {
            plugin_type: PluginType::from(&plugin),
            authority,
            data,
        }
    }

    /// A plugin of `plugin_type` in the update authority's hands. Its type's
    /// byte stands for its data, which a claim reads nothing more of.
    fn of_type(plugin_type: PluginType) -> Listed {
        Listed {
            data: vec![plugin_type.clone() as u8],
            authority: PluginAuthority::UpdateAuthority,
            plugin_type,
        }
    }

    fn address(address: Pubkey) -> PluginAuthority {
        PluginAuthority::Address { address }
    }

    fn freeze(frozen: bool, authority: PluginAuthority) -> Listed {
        held_by(Plugin::FreezeDelegate(FreezeDelegate { frozen }), authority)
    }

    fn permanent_freeze(frozen: bool, authority: PluginAuthority) -> Listed {
        held_by(
            Plugin::PermanentFreezeDelegate(PermanentFreezeDelegate { frozen }),
            authority,
        )
    }

    fn transfer(authority: PluginAuthority) -> Listed {
        held_by(Plugin::TransferDelegate(TransferDelegate {}), authority)
    }

    fn permanent_transfer(authority: PluginAuthority) -> Listed {
        held_by(
            Plugin::PermanentTransferDelegate(PermanentTransferDelegate {}),
            authority,
        )
    }

    /// An external plugin as the registry lists one: here an oracle that may
    /// refuse a transfer.
    fn external(plugin_type: ExternalPluginAdapterType) -> ExternalRegistryRecord {
        ExternalRegistryRecord {
            plugin_type,
            authority: address(key(7)),
            lifecycle_checks: Some(vec![(
                HookableLifecycleEvent::Transfer,
                ExternalCheckResult { flags: 4 },
            )]),
            offset: 0,
            data_offset: None,
            data_len: None,
        }
    }

    /// `base` with `plugins` and the `external` ones, as mpl-core lays an
    /// account out: after the base record the header, then each plugin's
    /// data, and last the registry that lists them, the external ones apart.
    fn with_all_plugins(
        mut data: Vec<u8>,
        plugins: &[Listed],
        external: Vec<ExternalRegistryRecord>,
    ) -> Vec<u8> {
        let offset = |at: usize| u64::try_from(at).unwrap();
        let mut at = data.len() + PluginHeaderV1::LEN;
        let registry_at = at
            + plugins
                .iter()
                .map(|plugin| plugin.data.len())
                .sum::<usize>();
        PluginHeaderV1 {
            key: CoreKey::PluginHeaderV1,
            plugin_registry_offset: offset(registry_at),
        }
        .serialize(&mut data)
        .unwrap();
        let mut registry = Vec::new();
        for plugin in plugins {
            registry.push(RegistryRecord {
                plugin_type: plugin.plugin_type.clone(),
                authority: plugin.authority.clone(),
                offset: offset(at),
            });
            data.extend(&plugin.data);
            at += plugin.data.len();
        }
        PluginRegistryV1 {
            key: CoreKey::PluginRegistryV1,
            registry,
            external_registry: external,
        }
        .serialize(&mut data)
        .unwrap();
        data
    }

    /// `base` with `plugins` of mpl-core's own, and no external one.
    fn with_plugins(base: Vec<u8>, plugins: &[Listed]) -> Vec<u8> {
        with_all_plugins(base, plugins, Vec::new())
    }

    /// Where the registry of `data` is, which `with_plugins` laid out after
    /// `base`: the offset its header gives.
    fn registry_at(base: &[u8], data: &[u8]) -> usize {
        let header = PluginHeaderV1::from_bytes(&data[base.len()..]).unwrap();
        usize::try_from(header.plugin_registry_offset).unwrap()
    }

    /// `rule` asked about an account of mpl-core's that holds `data`.
    fn admits_asset(rule: &MembershipRule, data: &[u8]) -> Result<()> {
        rule.admits_asset(&HOLDER, (&mpl_core::ID, data))
    }

    /// The plugins that say who controls an asset: its two freeze delegates
    /// and its two transfer delegates (spec E-E4).
    const CONTROL_PLUGINS: [PluginType; 4] = [
        PluginType::FreezeDelegate,
        PluginType::TransferDelegate,
        PluginType::PermanentFreezeDelegate,
        PluginType::PermanentTransferDelegate,
    ];

    /// Every other plugin mpl-core 0.12 has. None of them freezes an asset or
    /// moves one.
    const OTHER_PLUGINS: [PluginType; 15] = [
        PluginType::Royalties,
        PluginType::BurnDelegate,
        PluginType::UpdateDelegate,
        PluginType::Attributes,
        PluginType::PermanentBurnDelegate,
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

    #[test]
    fn a_core_rule_admits_an_asset_of_its_collection_that_the_holder_owns() {
        let rule = core_rule();

        admits_asset(&rule, &pig()).unwrap();
        // With a sequence number, which mpl-core keeps for an asset whose
        // changes it counts.
        let numbered = base_record(HOLDER, UpdateAuthority::Collection(collection()), Some(7));
        admits_asset(&rule, &numbered).unwrap();
        // An asset that had plugins and has none left keeps its header and
        // an empty registry.
        admits_asset(&rule, &with_plugins(pig(), &[])).unwrap();
        admits_asset(&rule, &with_plugins(numbered, &[])).unwrap();
    }

    /// Holder-proof §4: an asset's key, its owner and its update authority
    /// start its account, each at one place. An indexer filters on the same
    /// bytes.
    #[test]
    fn the_owner_and_the_collection_are_where_holder_proof_has_them() {
        let rule = core_rule();
        let pig = pig();
        assert_eq!(pig[0], CoreKey::AssetV1 as u8);
        assert_eq!(pig[1..33], HOLDER.to_bytes());
        // 2 is a collection's, where 1 is a plain address's and 0 nobody's.
        assert_eq!(pig[33], 2);
        assert_eq!(pig[34..66], collection().to_bytes());

        let mut of_another = pig.clone();
        of_another[1..33].copy_from_slice(key(7).as_ref());
        assert_error(admits_asset(&rule, &of_another), RaffleError::NftNotHeld);
        let mut under_an_address = pig.clone();
        under_an_address[33] = 1;
        assert_error(
            admits_asset(&rule, &under_an_address),
            RaffleError::MembershipRuleNotMet,
        );
        let mut of_another_collection = pig;
        of_another_collection[34..66].copy_from_slice(key(7).as_ref());
        assert_error(
            admits_asset(&rule, &of_another_collection),
            RaffleError::MembershipRuleNotMet,
        );
    }

    /// Spec §6: the wallet that claims owns the asset. Somebody else's is
    /// theirs to claim with: an asset that was sold, or that a marketplace
    /// holds in escrow, names its new owner.
    #[test]
    fn the_holder_is_the_assets_owner() {
        let rule = core_rule();
        let of_the_collection = UpdateAuthority::Collection(collection());
        // Another wallet, the collection itself, and nobody.
        for owner in [key(7), collection(), Pubkey::default()] {
            assert_error(
                admits_asset(&rule, &base_record(owner, of_the_collection.clone(), None)),
                RaffleError::NftNotHeld,
            );
        }
        rule.admits_asset(
            &key(7),
            (&mpl_core::ID, &base_record(key(7), of_the_collection, None)),
        )
        .unwrap();
        // The same asset, asked about for another wallet.
        assert_error(
            rule.admits_asset(&key(7), (&mpl_core::ID, &pig())),
            RaffleError::NftNotHeld,
        );
    }

    /// Spec E-E5: an asset is of the collection that its update authority
    /// names, and mpl-core writes that only with the collection's own
    /// authority. One under another collection, under an address or under
    /// nobody is no Piggy, whatever else it says.
    #[test]
    fn a_piggy_is_an_asset_of_the_rules_collection() {
        let rule = core_rule();
        for update_authority in [
            UpdateAuthority::Collection(key(7)),
            // The collection's own address as a plain update authority,
            // which anyone can give an asset of their own.
            UpdateAuthority::Address(collection()),
            UpdateAuthority::Address(HOLDER),
            UpdateAuthority::None,
        ] {
            assert_error(
                admits_asset(&rule, &asset(update_authority)),
                RaffleError::MembershipRuleNotMet,
            );
        }
        // A rule for another collection doesn't admit the pig either.
        let other = MembershipRule {
            address: key(7),
            ..core_rule()
        };
        assert_error(
            admits_asset(&other, &pig()),
            RaffleError::MembershipRuleNotMet,
        );
    }

    /// Holder-proof §4: the asset is an account of mpl-core's under the key
    /// of an asset. Nothing else in its place is one, whatever its bytes
    /// say.
    #[test]
    fn an_asset_is_an_account_of_mpl_core_under_an_assets_key() {
        let rule = core_rule();
        let pig = pig();

        // An asset's bytes under another program: anyone can write them.
        for program in [
            system_program::ID,
            spl_token::ID,
            mpl_token_metadata::ID,
            crate::ID,
        ] {
            assert_error(
                rule.admits_asset(&HOLDER, (&program, &pig)),
                RaffleError::InvalidCoreAsset,
            );
        }
        // Every other account mpl-core keeps, each under a key of its own: a
        // compressed asset, which is a hash, and a collection among them. 1
        // is an asset's.
        for other in (0..=u8::MAX).filter(|&byte| byte != CoreKey::AssetV1 as u8) {
            let mut data = pig.clone();
            data[0] = other;
            assert_error(admits_asset(&rule, &data), RaffleError::InvalidCoreAsset);
        }
        assert_eq!(CoreKey::AssetV1 as u8, 1);
        assert_eq!(CoreKey::HashedAssetV1 as u8, 2);
        assert_eq!(CoreKey::CollectionV1 as u8, 5);
        // What mpl-core leaves of a burned asset: one byte, the key of
        // nothing. And an address with nothing at it.
        for data in [&[CoreKey::Uninitialized as u8][..], &[]] {
            assert_error(admits_asset(&rule, data), RaffleError::InvalidCoreAsset);
        }
        // An update authority of a kind mpl-core 0.12 doesn't have, and a
        // sequence number that is neither there nor not.
        for kind in [3, u8::MAX] {
            let mut data = pig.clone();
            data[33] = kind;
            assert_error(admits_asset(&rule, &data), RaffleError::InvalidCoreAsset);
        }
        let mut data = pig.clone();
        *data.last_mut().unwrap() = 2;
        assert_error(admits_asset(&rule, &data), RaffleError::InvalidCoreAsset);
    }

    /// An account that stops before its base record ends doesn't read as an
    /// asset, wherever it stops, and a length that the account doesn't back
    /// is a failed read: nothing is taken from bytes that aren't there, and
    /// no memory is asked for.
    #[test]
    fn a_base_record_that_stops_short_is_no_asset() {
        let rule = core_rule();
        for whole in [
            pig(),
            base_record(HOLDER, UpdateAuthority::Collection(collection()), Some(7)),
        ] {
            for len in 0..whole.len() {
                assert_error(
                    admits_asset(&rule, &whole[..len]),
                    RaffleError::InvalidCoreAsset,
                );
            }
        }
        // The lengths of the name and of the URI: the first follows the
        // update authority, the second the name.
        let pig = pig();
        let name = 1 + 32 + 33;
        let uri = name + 4 + "Piggy Gang #2369".len();
        for at in [name, uri] {
            for len in [u32::MAX, u32::try_from(pig.len()).unwrap()] {
                let mut data = pig.clone();
                data[at..at + 4].copy_from_slice(&len.to_le_bytes());
                assert_error(admits_asset(&rule, &data), RaffleError::InvalidCoreAsset);
            }
        }
        // An asset under an address has the same record, and one under
        // nobody is 32 bytes shorter: each is read to its own end.
        for update_authority in [UpdateAuthority::Address(key(7)), UpdateAuthority::None] {
            let whole = asset(update_authority);
            assert_error(
                admits_asset(&rule, &whole),
                RaffleError::MembershipRuleNotMet,
            );
            assert_error(
                admits_asset(&rule, &whole[..whole.len() - 1]),
                RaffleError::InvalidCoreAsset,
            );
        }
    }

    /// Spec §6 and E-E4: a frozen asset doesn't count. Staking an asset
    /// without moving it is this, and so is listing one: its owner hands the
    /// freeze delegate to a program, which freezes the asset where it is.
    #[test]
    fn a_frozen_asset_does_not_count() {
        let rule = core_rule();
        // Whoever holds the plugin: a staking program, the owner itself, the
        // update authority, or nobody any more.
        for authority in [
            address(key(7)),
            PluginAuthority::Owner,
            PluginAuthority::UpdateAuthority,
            PluginAuthority::None,
        ] {
            for frozen in [
                freeze(true, authority.clone()),
                permanent_freeze(true, authority.clone()),
            ] {
                assert_error(
                    admits_asset(&rule, &with_plugins(pig(), &[frozen])),
                    RaffleError::NftDelegatedOrFrozen,
                );
            }
            // A freeze delegate that hasn't frozen the asset locks nothing
            // yet, in whoever's hands.
            for thawed in [
                freeze(false, authority.clone()),
                permanent_freeze(false, authority.clone()),
            ] {
                admits_asset(&rule, &with_plugins(pig(), &[thawed])).unwrap();
            }
        }
        // Either of the two is enough, wherever the registry lists it.
        let either = [
            [
                freeze(true, PluginAuthority::Owner),
                permanent_freeze(false, PluginAuthority::None),
            ],
            [
                freeze(false, PluginAuthority::Owner),
                permanent_freeze(true, PluginAuthority::None),
            ],
            [
                permanent_freeze(true, PluginAuthority::None),
                freeze(false, PluginAuthority::Owner),
            ],
        ];
        for mut plugins in either.map(Vec::from) {
            plugins.insert(1, of_type(PluginType::Attributes));
            assert_error(
                admits_asset(&rule, &with_plugins(pig(), &plugins)),
                RaffleError::NftDelegatedOrFrozen,
            );
        }
    }

    /// Spec §6 and E-E4: an asset that a delegate can move doesn't count,
    /// although its owner still owns it. A listing that takes no escrow
    /// leaves the asset there, with the marketplace as its transfer
    /// delegate.
    #[test]
    fn an_asset_that_a_delegate_can_move_does_not_count() {
        let rule = core_rule();
        // An address, the owner's own among them: the registry then names a
        // delegate where it would say the owner. And the update authority,
        // which mpl-core takes as the delegate when the plugin says so.
        for authority in [
            address(key(7)),
            address(HOLDER),
            PluginAuthority::UpdateAuthority,
        ] {
            for delegated in [
                transfer(authority.clone()),
                permanent_transfer(authority.clone()),
            ] {
                assert_error(
                    admits_asset(&rule, &with_plugins(pig(), &[delegated])),
                    RaffleError::NftDelegatedOrFrozen,
                );
            }
        }
        // In its owner's hands a transfer delegate moves the asset for
        // nobody else: mpl-core leaves it there when the owner takes a
        // delegate away, and hands it to the new owner with the asset. In
        // nobody's hands it moves nothing at all.
        for authority in [PluginAuthority::Owner, PluginAuthority::None] {
            admits_asset(&rule, &with_plugins(pig(), &[transfer(authority)])).unwrap();
        }
        // A listed asset is both: delegated, and frozen by the delegate.
        let listed = [transfer(address(key(7))), freeze(true, address(key(7)))];
        assert_error(
            admits_asset(&rule, &with_plugins(pig(), &listed)),
            RaffleError::NftDelegatedOrFrozen,
        );
        // Once its owner has taken both back, it counts.
        let delisted = [
            transfer(PluginAuthority::Owner),
            freeze(false, PluginAuthority::Owner),
        ];
        admits_asset(&rule, &with_plugins(pig(), &delisted)).unwrap();
    }

    /// A permanent transfer delegate is the update authority's to hand out,
    /// and to take back from whoever holds it. In the owner's own hands it
    /// is one revoke away from the update authority's, which then moves the
    /// asset without its owner. So it counts in anybody's hands, and only in
    /// nobody's is it no obstacle: nobody takes it back from there.
    #[test]
    fn a_permanent_transfer_delegate_counts_in_anybodys_hands() {
        let rule = core_rule();
        for authority in [
            PluginAuthority::Owner,
            PluginAuthority::UpdateAuthority,
            address(key(7)),
            address(HOLDER),
        ] {
            assert_error(
                admits_asset(
                    &rule,
                    &with_plugins(pig(), &[permanent_transfer(authority.clone())]),
                ),
                RaffleError::NftDelegatedOrFrozen,
            );
            // Next to a transfer delegate that its owner holds, too,
            // whichever of the two the registry lists first.
            let after = [
                transfer(PluginAuthority::Owner),
                permanent_transfer(authority.clone()),
            ];
            let before = [
                permanent_transfer(authority),
                transfer(PluginAuthority::Owner),
            ];
            for both in [after, before] {
                assert_error(
                    admits_asset(&rule, &with_plugins(pig(), &both)),
                    RaffleError::NftDelegatedOrFrozen,
                );
            }
        }
        let inert = [permanent_transfer(PluginAuthority::None)];
        admits_asset(&rule, &with_plugins(pig(), &inert)).unwrap();

        // One delegate that can move the asset is enough, wherever the
        // registry lists it: before a plugin that moves nothing, and after.
        let first = [
            transfer(address(key(7))),
            permanent_transfer(PluginAuthority::None),
        ];
        let last = [
            permanent_transfer(PluginAuthority::None),
            transfer(address(key(7))),
        ];
        for plugins in [first, last] {
            assert_error(
                admits_asset(&rule, &with_plugins(pig(), &plugins)),
                RaffleError::NftDelegatedOrFrozen,
            );
        }
    }

    /// Every other plugin leaves a pig a pig, in whoever's hands, one at a
    /// time and all at once. A burn delegate destroys an asset and moves
    /// none: nobody else comes to hold it.
    #[test]
    fn every_other_plugin_is_no_obstacle() {
        let rule = core_rule();
        for plugin_type in OTHER_PLUGINS {
            for authority in [
                address(key(7)),
                PluginAuthority::UpdateAuthority,
                PluginAuthority::Owner,
                PluginAuthority::None,
            ] {
                let plugin = Listed {
                    authority,
                    ..of_type(plugin_type.clone())
                };
                admits_asset(&rule, &with_plugins(pig(), &[plugin])).unwrap();
            }
        }
        let all: Vec<Listed> = OTHER_PLUGINS.into_iter().map(of_type).collect();
        admits_asset(&rule, &with_plugins(pig(), &all)).unwrap();

        // The two burn delegates as mpl-core writes them, in a delegate's
        // hands.
        let burnable = [
            held_by(Plugin::BurnDelegate(BurnDelegate {}), address(key(7))),
            held_by(
                Plugin::PermanentBurnDelegate(PermanentBurnDelegate {}),
                PluginAuthority::UpdateAuthority,
            ),
        ];
        admits_asset(&rule, &with_plugins(pig(), &burnable)).unwrap();

        // Next to them, a freeze or a delegate still decides.
        let mut frozen = all;
        frozen.push(freeze(true, address(key(7))));
        assert_error(
            admits_asset(&rule, &with_plugins(pig(), &frozen)),
            RaffleError::NftDelegatedOrFrozen,
        );
    }

    /// The external plugins that an asset's registry lists aren't read: an
    /// oracle's say is in an account of its own, which no claim brings. Nor
    /// is what follows the registry, where mpl-core leaves bytes when a
    /// registry gets shorter.
    #[test]
    fn external_plugins_and_what_follows_the_registry_are_not_read() {
        let rule = core_rule();
        let oracles = vec![
            external(ExternalPluginAdapterType::Oracle),
            external(ExternalPluginAdapterType::AppData),
        ];
        let with_external = with_all_plugins(pig(), &[of_type(PluginType::Attributes)], oracles);
        admits_asset(&rule, &with_external).unwrap();

        // The asset's own plugins end four bytes before a registry without
        // external ones does: with their count.
        let whole = with_plugins(pig(), &[transfer(PluginAuthority::Owner)]);
        let own = &whole[..whole.len() - 4];
        admits_asset(&rule, own).unwrap();
        // Whatever follows them: a count that nothing backs, and bytes that
        // would read as a frozen freeze delegate's record.
        for rest in [&[0xff; 4][..], &[PluginType::FreezeDelegate as u8; 64]] {
            admits_asset(&rule, &[own, rest].concat()).unwrap();
        }
    }

    /// mpl-core is upgradeable. A plugin of a type this build doesn't know
    /// could freeze an asset or hand it to a delegate, so it refuses the
    /// asset, with an error of its own: the asset is one, and the program
    /// is what has to catch up.
    #[test]
    fn a_plugin_the_program_does_not_know_refuses_the_asset() {
        let rule = core_rule();
        let plugins = || {
            [
                of_type(PluginType::Royalties),
                of_type(PluginType::Attributes),
                of_type(PluginType::Autograph),
            ]
        };
        let base = pig();
        let whole = with_plugins(base.clone(), &plugins());
        admits_asset(&rule, &whole).unwrap();
        // Each record is a type, an authority and an offset: ten bytes here,
        // after the registry's key and its count.
        let record = |place: usize| registry_at(&base, &whole) + 5 + 10 * place;

        // The byte after the last type mpl-core 0.12 has, and the highest.
        for unknown in [PluginType::Groups as u8 + 1, u8::MAX] {
            for place in 0..plugins().len() {
                let mut data = whole.clone();
                assert_eq!(
                    data[record(place)],
                    plugins()[place].plugin_type.clone() as u8
                );
                data[record(place)] = unknown;
                assert_error(admits_asset(&rule, &data), RaffleError::NftUnknownPlugin);
            }
        }
        // An authority of a kind mpl-core 0.12 doesn't have: 3 is an
        // address's, and the last.
        for unknown in [4, u8::MAX] {
            let mut data = whole.clone();
            assert_eq!(data[record(1) + 1], 2);
            data[record(1) + 1] = unknown;
            assert_error(admits_asset(&rule, &data), RaffleError::NftUnknownPlugin);
        }
    }

    /// Whatever follows the base record has to read as mpl-core's plugins:
    /// its header, a registry where the header says, and each record of the
    /// asset's own plugins whole. Only mpl-core writes these accounts, so
    /// nothing leaves the ones here: the check is what would catch a layout
    /// this build doesn't know.
    #[test]
    fn plugins_the_program_cannot_read_refuse_the_asset() {
        let rule = core_rule();
        let base = pig();
        let whole = with_plugins(
            base.clone(),
            &[
                of_type(PluginType::Royalties),
                freeze(false, PluginAuthority::Owner),
            ],
        );
        admits_asset(&rule, &whole).unwrap();
        let registry = registry_at(&base, &whole);
        let patched = |at: usize, bytes: &[u8]| {
            let mut data = whole.clone();
            data[at..at + bytes.len()].copy_from_slice(bytes);
            data
        };
        // The header is its key, then the registry's offset.
        let offset_at = base.len() + 1;
        let past_the_end = u64::try_from(whole.len() + 1).unwrap();
        // The freeze delegate's record is the second: its offset follows its
        // type and its authority.
        let freeze_offset_at = registry + 5 + 10 + 2;
        let freeze_at = usize::try_from(u64::from_le_bytes(
            whole[freeze_offset_at..freeze_offset_at + 8]
                .try_into()
                .unwrap(),
        ))
        .unwrap();
        assert_eq!(
            whole[freeze_at..freeze_at + 2],
            [PluginType::FreezeDelegate as u8, 0]
        );
        let unreadable = [
            // Another key where the header is, and where the registry is.
            patched(base.len(), &[CoreKey::PluginRegistryV1 as u8]),
            patched(registry, &[CoreKey::PluginHeaderV1 as u8]),
            // A registry past the account's end, at its very end, and at the
            // highest offset.
            patched(offset_at, &past_the_end.to_le_bytes()),
            patched(
                offset_at,
                &u64::try_from(whole.len()).unwrap().to_le_bytes(),
            ),
            patched(offset_at, &u64::MAX.to_le_bytes()),
            // More records than the registry holds.
            patched(registry + 1, &3_u32.to_le_bytes()),
            patched(registry + 1, &u32::MAX.to_le_bytes()),
            // A freeze delegate whose data is past the account's end, or is
            // another plugin's: the royalties' here, and the other freeze
            // delegate's.
            patched(freeze_offset_at, &past_the_end.to_le_bytes()),
            patched(freeze_offset_at, &u64::MAX.to_le_bytes()),
            patched(freeze_at, &[PluginType::Royalties as u8]),
            patched(freeze_at, &[PluginType::PermanentFreezeDelegate as u8]),
            // A flag that is neither set nor not.
            patched(freeze_at + 1, &[2]),
        ];
        for data in unreadable {
            assert_error(admits_asset(&rule, &data), RaffleError::NftUnknownPlugin);
        }
        // The other way round: a permanent freeze delegate whose data is a
        // freeze delegate's.
        let mut swapped = with_plugins(
            base.clone(),
            &[permanent_freeze(false, PluginAuthority::None)],
        );
        let at = base.len() + PluginHeaderV1::LEN;
        assert_eq!(swapped[at], PluginType::PermanentFreezeDelegate as u8);
        swapped[at] = PluginType::FreezeDelegate as u8;
        assert_error(admits_asset(&rule, &swapped), RaffleError::NftUnknownPlugin);

        // Cut short anywhere after its base record and before the end of
        // its own plugins' records, which is four bytes before its own.
        for len in base.len() + 1..whole.len() - 4 {
            assert_error(
                admits_asset(&rule, &whole[..len]),
                RaffleError::NftUnknownPlugin,
            );
        }
        // An account that ends with its base record has no plugins.
        admits_asset(&rule, &whole[..base.len()]).unwrap();
    }

    /// mpl-core lays an asset's plugins out in one order: the header, each
    /// plugin's data, then the registry. A registry in front of that data,
    /// and a freeze delegate's data anywhere but there, don't read, whatever
    /// bytes the account has at the place: an asset's name and its URI are
    /// what its update authority writes.
    #[test]
    fn a_registry_and_a_plugins_data_are_where_mpl_core_puts_them() {
        let rule = core_rule();
        let record_with = |name: &str, uri: &str| {
            let mut data = Vec::new();
            BaseAssetV1 {
                key: CoreKey::AssetV1,
                owner: HOLDER,
                update_authority: UpdateAuthority::Collection(collection()),
                name: name.into(),
                uri: uri.into(),
                seq: None,
            }
            .serialize(&mut data)
            .unwrap();
            data
        };
        let offset = |at: usize| u64::try_from(at).unwrap().to_le_bytes();
        // Where an asset's name starts: after its key, its owner, its update
        // authority and the name's length.
        let name_at = 1 + 32 + 33 + 4;

        // A URI that reads as a registry without a plugin, and a header that
        // points back at it.
        let base = record_with("P", "\u{4}\0\0\0\0");
        let uri_at = name_at + 1 + 4;
        assert_eq!(
            base[uri_at..uri_at + 5],
            [CoreKey::PluginRegistryV1 as u8, 0, 0, 0, 0]
        );
        let whole = with_plugins(base.clone(), &[freeze(true, PluginAuthority::Owner)]);
        assert_error(
            admits_asset(&rule, &whole),
            RaffleError::NftDelegatedOrFrozen,
        );
        let mut data = whole.clone();
        data[base.len() + 1..base.len() + 9].copy_from_slice(&offset(uri_at));
        assert_error(admits_asset(&rule, &data), RaffleError::NftUnknownPlugin);
        // A registry inside the header itself, and right where the header
        // ends, with nothing in between: the second is an asset whose
        // plugins were all removed.
        let mut data = whole.clone();
        data[base.len() + 1..base.len() + 9].copy_from_slice(&offset(base.len() + 4));
        assert_error(admits_asset(&rule, &data), RaffleError::NftUnknownPlugin);
        admits_asset(&rule, &with_plugins(base, &[])).unwrap();

        // A name that reads as a freeze delegate that hasn't frozen the
        // asset, and a registry whose record points back at it. The asset's
        // own freeze delegate has frozen it.
        let base = record_with("\u{1}\0", "u");
        assert_eq!(
            base[name_at..name_at + 2],
            [PluginType::FreezeDelegate as u8, 0]
        );
        let whole = with_plugins(base.clone(), &[freeze(true, PluginAuthority::Owner)]);
        assert_error(
            admits_asset(&rule, &whole),
            RaffleError::NftDelegatedOrFrozen,
        );
        // Its one record's offset follows the registry's key, its count, the
        // record's type and its authority.
        let registry = registry_at(&base, &whole);
        let offset_at = registry + 5 + 2;
        let plugins_at = base.len() + PluginHeaderV1::LEN;
        assert_eq!(whole[offset_at..offset_at + 8], offset(plugins_at));
        let pointing_at = |at: usize| {
            let mut data = whole.clone();
            data[offset_at..offset_at + 8].copy_from_slice(&offset(at));
            data
        };
        assert_error(
            admits_asset(&rule, &pointing_at(name_at)),
            RaffleError::NftUnknownPlugin,
        );
        // Behind the registry, where mpl-core leaves bytes: here ones that
        // read as the same thawed delegate.
        let mut behind = pointing_at(whole.len());
        behind.extend([PluginType::FreezeDelegate as u8, 0]);
        assert_error(admits_asset(&rule, &behind), RaffleError::NftUnknownPlugin);
        // At the registry itself, and one byte in front of it: the flag
        // there is the type's own byte, and the registry's key would be its
        // flag.
        assert_eq!(whole[registry - 1], PluginType::FreezeDelegate as u8);
        for at in [registry, registry - 1] {
            assert_error(
                admits_asset(&rule, &pointing_at(at)),
                RaffleError::NftUnknownPlugin,
            );
        }
    }

    /// A registry is read whole before it is judged. A record that doesn't
    /// read refuses the asset as that, also behind a freeze or a delegate
    /// that would refuse it as theirs.
    #[test]
    fn an_assets_plugins_are_all_read_before_any_is_judged() {
        let rule = core_rule();
        let base = pig();
        let listed = [
            transfer(address(key(7))),
            freeze(true, address(key(7))),
            of_type(PluginType::Attributes),
        ];
        let whole = with_plugins(base.clone(), &listed);
        assert_error(
            admits_asset(&rule, &whole),
            RaffleError::NftDelegatedOrFrozen,
        );
        // The third record follows two that name an address: a type, the
        // authority's kind, the address and an offset each.
        let third = registry_at(&base, &whole) + 5 + 2 * (1 + 1 + 32 + 8);
        assert_eq!(whole[third], PluginType::Attributes as u8);

        // A type the program doesn't know, and a record cut short.
        let mut unknown = whole.clone();
        unknown[third] = PluginType::Groups as u8 + 1;
        assert_error(admits_asset(&rule, &unknown), RaffleError::NftUnknownPlugin);
        assert_error(
            admits_asset(&rule, &whole[..=third]),
            RaffleError::NftUnknownPlugin,
        );

        // A freeze delegate whose flag doesn't read, behind a delegate that
        // can move the asset. Its data follows the transfer delegate's one
        // byte.
        let delegated = [
            transfer(address(key(7))),
            freeze(false, PluginAuthority::Owner),
        ];
        let mut data = with_plugins(base.clone(), &delegated);
        assert_error(
            admits_asset(&rule, &data),
            RaffleError::NftDelegatedOrFrozen,
        );
        let flag = base.len() + PluginHeaderV1::LEN + 2;
        assert_eq!(data[flag - 1..=flag], [PluginType::FreezeDelegate as u8, 0]);
        data[flag] = 2;
        assert_error(admits_asset(&rule, &data), RaffleError::NftUnknownPlugin);
    }

    /// An asset's name and its URI are passed over by their lengths, and
    /// never made into strings: the rule reads neither. mpl-core's own type
    /// for the record makes both, and refuses bytes that are no text, which
    /// no asset of mpl-core's has. The frozen flag behind them is found all
    /// the same.
    #[test]
    fn an_assets_name_and_its_uri_are_passed_over_unread() {
        let rule = core_rule();
        let name_at = 1 + 32 + 33 + 4;
        let mut base = pig();
        assert_eq!(base[name_at..name_at + 5], *b"Piggy");
        base[name_at] = 0xff;
        assert!(BaseAssetV1::from_bytes(&base).is_err());

        admits_asset(&rule, &base).unwrap();
        let frozen = with_plugins(base, &[freeze(true, PluginAuthority::Owner)]);
        assert_error(
            admits_asset(&rule, &frozen),
            RaffleError::NftDelegatedOrFrozen,
        );
    }

    /// A Token Metadata rule names a creator of Token Metadata NFTs. It
    /// admits no asset, not even one that names the rule's creator as its
    /// collection, nor one under the rule's update authority.
    #[test]
    fn a_token_metadata_rule_admits_no_asset() {
        let rule = tm_rule(b"PSG");
        for update_authority in [
            UpdateAuthority::Collection(collection()),
            UpdateAuthority::Collection(rule.address),
            UpdateAuthority::Address(rule.update_authority),
        ] {
            assert_error(
                admits_asset(&rule, &asset(update_authority)),
                RaffleError::MembershipRuleNotMet,
            );
        }
        // A rule of a kind the program doesn't know admits nothing either.
        let unknown = MembershipRule {
            kind: 2,
            ..core_rule()
        };
        assert_error(admits_asset(&unknown, &pig()), RaffleError::InvalidRuleKind);
    }

    /// With everything wrong, the first check that fails says so: the
    /// asset's account, who owns it, plugins that don't read, who controls
    /// it, then the rule. The errors that a token shares come in a token's
    /// order.
    #[test]
    fn the_checks_of_an_asset_come_in_their_order() {
        let rule = core_rule();
        let stranger = UpdateAuthority::Collection(key(7));
        let listed = || [transfer(address(key(7))), freeze(true, address(key(7)))];
        // An asset of another collection, in another wallet, listed, and
        // with a plugin of a type the program doesn't know.
        let unreadable = |base: Vec<u8>| {
            let mut data = with_plugins(base.clone(), &listed());
            let at = registry_at(&base, &data) + 5;
            data[at] = u8::MAX;
            data
        };
        let theirs = base_record(key(7), stranger.clone(), None);

        assert_error(
            rule.admits_asset(&HOLDER, (&crate::ID, &unreadable(theirs.clone()))),
            RaffleError::InvalidCoreAsset,
        );
        assert_error(
            admits_asset(&rule, &unreadable(theirs)),
            RaffleError::NftNotHeld,
        );
        assert_error(
            admits_asset(&rule, &unreadable(asset(stranger.clone()))),
            RaffleError::NftUnknownPlugin,
        );
        assert_error(
            admits_asset(&rule, &with_plugins(asset(stranger.clone()), &listed())),
            RaffleError::NftDelegatedOrFrozen,
        );
        assert_error(
            admits_asset(&rule, &asset(stranger)),
            RaffleError::MembershipRuleNotMet,
        );
        admits_asset(&rule, &pig()).unwrap();
    }

    /// The rule reads an asset's account itself. What it reads is what
    /// mpl-core's own types read there: the base record, and of each plugin
    /// who holds it and whether it has frozen the asset.
    #[test]
    fn the_rule_reads_what_mpl_cores_own_types_read() {
        let records = [
            pig(),
            base_record(key(7), UpdateAuthority::Address(key(8)), Some(u64::MAX)),
            base_record(HOLDER, UpdateAuthority::None, Some(0)),
        ];
        let mut longest = Vec::new();
        BaseAssetV1 {
            key: CoreKey::AssetV1,
            owner: HOLDER,
            update_authority: UpdateAuthority::Collection(collection()),
            name: String::new(),
            uri: "u".repeat(500),
            seq: None,
        }
        .serialize(&mut longest)
        .unwrap();
        let authorities = [
            PluginAuthority::None,
            PluginAuthority::Owner,
            PluginAuthority::UpdateAuthority,
            address(key(7)),
        ];

        for base in records.into_iter().chain([longest]) {
            let theirs = BaseAssetV1::from_bytes(&base).unwrap();
            let ours = CoreAsset::read(&base).unwrap();
            assert_eq!(ours.owner, theirs.owner.as_ref());
            assert_eq!(ours.update_authority, theirs.update_authority);
            assert!(ours.plugins.is_empty());
            assert_eq!(ours.control(), Some(AssetControl::default()));

            for authority in &authorities {
                for (frozen, frozen_for_good) in
                    [(false, false), (true, false), (false, true), (true, true)]
                {
                    let data = with_plugins(
                        base.clone(),
                        &[
                            held_by(Plugin::BurnDelegate(BurnDelegate {}), address(key(9))),
                            transfer(authority.clone()),
                            freeze(frozen, authority.clone()),
                            permanent_freeze(frozen_for_good, PluginAuthority::UpdateAuthority),
                        ],
                    );
                    let theirs = Asset::deserialize(&data).unwrap().plugin_list;
                    let (transfer, freeze, permanent) = (
                        theirs.transfer_delegate.unwrap(),
                        theirs.freeze_delegate.unwrap(),
                        theirs.permanent_freeze_delegate.unwrap(),
                    );
                    let ours = CoreAsset::read(&data).unwrap();
                    assert_eq!(ours.plugins.len(), data.len() - base.len());
                    let control = ours.control().unwrap();

                    assert_eq!(
                        control.delegated,
                        matches!(
                            transfer.base.authority.authority_type,
                            AuthorityType::UpdateAuthority | AuthorityType::Address
                        ),
                        "{authority:?}"
                    );
                    assert_eq!(
                        (
                            freeze.freeze_delegate.frozen,
                            permanent.permanent_freeze_delegate.frozen
                        ),
                        (frozen, frozen_for_good)
                    );
                    assert_eq!(control.frozen, frozen || frozen_for_good);
                }
            }
        }
    }

    /// mpl-core writes a plugin's type into the registry as Borsh's index of
    /// the variant, and the same byte in front of the plugin's data: the
    /// four a claim reads, and the last type this build knows.
    #[test]
    fn mpl_core_numbers_the_plugins_a_claim_reads() {
        assert_eq!(PluginType::FreezeDelegate as u8, 1);
        assert_eq!(PluginType::TransferDelegate as u8, 3);
        assert_eq!(PluginType::PermanentFreezeDelegate as u8, 5);
        assert_eq!(PluginType::PermanentTransferDelegate as u8, 7);
        assert_eq!(PluginType::Groups as u8, 18);
        // Every type has its place in one of the two lists above.
        assert_eq!(CONTROL_PLUGINS.len() + OTHER_PLUGINS.len(), 19);
        for plugin_type in &CONTROL_PLUGINS {
            assert!(!OTHER_PLUGINS.contains(plugin_type), "{plugin_type:?}");
        }

        for (plugin, data) in [
            (freeze(true, PluginAuthority::Owner), vec![1, 1]),
            (freeze(false, PluginAuthority::Owner), vec![1, 0]),
            (permanent_freeze(true, PluginAuthority::Owner), vec![5, 1]),
            (transfer(PluginAuthority::Owner), vec![3]),
            (permanent_transfer(PluginAuthority::Owner), vec![7]),
        ] {
            assert_eq!(plugin.data, data);
            assert_eq!(plugin.data[0], plugin.plugin_type as u8);
        }
    }

    // Fuzzing (docs/security.md, section 9). A generator makes up the
    // accounts of a claim's NFT, from fields that are the rule's or not,
    // under the program that owns such an account or another, whole or cut
    // short. The proof's answer has to be what the fields say, worked out
    // here check by check, in the order that `admits_token` and
    // `admits_asset` document. Then the bytes are spoiled at random, and read
    // without a panic, and as Borsh's own derive reads them. A failure is
    // shrunk to its smallest case.

    /// The rule's creator, its update authority and a stranger: the
    /// addresses that the generator puts where an account names one.
    fn any_party() -> impl Strategy<Value = Pubkey> {
        prop_oneof![Just(key(1)), Just(key(2)), Just(key(43))]
    }

    /// Text of at most `max` bytes, with zero bytes after it up to `max` or
    /// none: how Token Metadata wrote a name, a symbol or a URI, then and now.
    fn any_padded_text(max: usize) -> impl Strategy<Value = String> {
        (prop::collection::vec(0x20_u8..0x7f, 0..=max), any::<bool>()).prop_map(
            move |(bytes, padding)| {
                let text = String::from_utf8(bytes).unwrap();
                if padding {
                    padded(&text, max)
                } else {
                    text
                }
            },
        )
    }

    /// A symbol: mostly the rule's, with zero bytes after it or none, and
    /// otherwise the other collection's, a look-alike's, or any text.
    fn any_symbol() -> impl Strategy<Value = String> {
        prop_oneof![
            4 => (3..=MembershipRule::SYMBOL_LEN).prop_map(|len| padded("PSG", len)),
            1 => Just("PGG".to_owned()),
            1 => prop::sample::select(vec!["PSGX", "psg", " PSG", "PSG\0X", "\0PSG"])
                .prop_map(str::to_owned),
            1 => any_padded_text(MembershipRule::SYMBOL_LEN)
        ]
    }

    /// Every token standard that Token Metadata has.
    fn any_token_standard() -> impl Strategy<Value = TokenStandard> {
        prop::sample::select(vec![
            TokenStandard::NonFungible,
            TokenStandard::FungibleAsset,
            TokenStandard::Fungible,
            TokenStandard::NonFungibleEdition,
            TokenStandard::ProgrammableNonFungible,
            TokenStandard::ProgrammableNonFungibleEdition,
        ])
    }

    /// Metadata of `MINT` or of another mint, under the rule's update
    /// authority or another, with up to five creators who are the rule's or
    /// not, verified or not, any token standard or none, and a collection or
    /// none.
    fn any_metadata() -> impl Strategy<Value = Metadata> {
        let creators = prop::option::of(prop::collection::vec(
            (any_party(), any::<bool>(), any::<u8>())
                .prop_map(|(address, verified, share)| creator(address, verified, share)),
            0..=5,
        ));
        (
            (
                prop_oneof![3 => Just(key(2)), 1 => Just(key(43))],
                prop_oneof![3 => Just(MINT), 1 => Just(key(40))],
            ),
            (
                any_padded_text(32),
                any_symbol(),
                any_padded_text(200),
                any::<u16>(),
            ),
            creators,
            (
                any::<bool>(),
                any::<bool>(),
                prop::option::of(any::<u8>()),
                prop::option::of(any_token_standard()),
            ),
            prop::option::of((any::<bool>(), any_party())),
        )
            .prop_map(
                |(
                    (update_authority, mint),
                    (name, symbol, uri, seller_fee_basis_points),
                    creators,
                    (primary_sale_happened, is_mutable, edition_nonce, token_standard),
                    collection,
                )| Metadata {
                    key: Key::MetadataV1,
                    update_authority,
                    mint,
                    name,
                    symbol,
                    uri,
                    seller_fee_basis_points,
                    creators,
                    primary_sale_happened,
                    is_mutable,
                    edition_nonce,
                    token_standard,
                    collection: collection.map(|(verified, key)| Collection { verified, key }),
                    uses: None,
                    collection_details: None,
                    programmable_config: None,
                },
            )
    }

    /// A token account of `MINT` or of another mint, the holder's or a
    /// stranger's, with no token, one or two, frozen, uninitialized or
    /// neither, and with a delegate or none.
    fn any_token_account() -> impl Strategy<Value = TokenAccount> {
        (
            prop_oneof![3 => Just(MINT), 1 => Just(key(40))],
            prop_oneof![3 => Just(HOLDER), 1 => Just(key(41))],
            prop_oneof![1 => Just(0_u64), 4 => Just(1), 1 => Just(2)],
            prop_oneof![
                4 => Just(AccountState::Initialized),
                1 => Just(AccountState::Frozen),
                1 => Just(AccountState::Uninitialized)
            ],
            prop::option::weighted(0.2, Just(key(42))),
            0_u64..=1,
        )
            .prop_map(|(mint, owner, amount, state, delegate, delegated_amount)| {
                TokenAccount {
                    mint,
                    owner,
                    amount,
                    state,
                    delegate: delegate.map_or(COption::None, COption::Some),
                    delegated_amount,
                    ..TokenAccount::default()
                }
            })
    }

    /// The two accounts that a claim brings for a Token Metadata NFT, as the
    /// generator makes them up.
    #[derive(Clone, Debug)]
    struct TokenNft {
        token: TokenAccount,
        /// The program that owns the token account.
        token_program: Pubkey,
        metadata: Metadata,
        /// The program that owns the metadata account.
        metadata_program: Pubkey,
        /// The metadata account's first byte, Token Metadata's key: a
        /// metadata account's mostly, and another account's otherwise.
        key: u8,
        /// The metadata account's size: one of the two that Piggies have.
        len: usize,
        /// Where the metadata account stops, when it stops short of the
        /// token standard.
        cut: Option<usize>,
    }

    impl TokenNft {
        /// The token account's data and the metadata account's.
        fn accounts(&self) -> (Vec<u8>, Vec<u8>) {
            let mut metadata = stored(&self.metadata, self.len);
            metadata[0] = self.key;
            if let Some(cut) = self.cut {
                metadata.truncate(cut);
            }
            (packed(&self.token), metadata)
        }
    }

    fn any_token_nft() -> impl Strategy<Value = TokenNft> {
        (
            any_token_account(),
            prop_oneof![5 => Just(spl_token::ID), 1 => Just(key(44))],
            any_metadata(),
            prop_oneof![5 => Just(mpl_token_metadata::ID), 1 => Just(key(45))],
            prop_oneof![
                8 => Just(Key::MetadataV1 as u8),
                1 => Just(Key::MasterEditionV2 as u8),
                1 => Just(Key::EditionV1 as u8),
                1 => Just(Key::Uninitialized as u8)
            ],
            prop_oneof![Just(METADATA_LEN), Just(LONGER_METADATA_LEN)],
            prop::option::weighted(0.1, any::<prop::sample::Index>()),
        )
            .prop_map(
                |(token, token_program, metadata, metadata_program, key, len, cut)| {
                    let cut = cut.map(|at| at.index(prefix_len(&metadata)));
                    TokenNft {
                        token,
                        token_program,
                        metadata,
                        metadata_program,
                        key,
                        len,
                        cut,
                    }
                },
            )
    }

    /// What `tm_rule(b"PSG")` says of `nft`, worked out from its fields in
    /// the order that `admits_token` checks them: the mint, or the number of
    /// the error.
    fn expected_of_token(nft: &TokenNft) -> std::result::Result<Pubkey, u32> {
        let refused = |error: RaffleError| Err(u32::from(error));
        let (rule, token, metadata) = (tm_rule(b"PSG"), &nft.token, &nft.metadata);
        if nft.token_program != spl_token::ID || token.state == AccountState::Uninitialized {
            return refused(RaffleError::InvalidTokenAccount);
        }
        if token.owner != HOLDER || token.amount != 1 {
            return refused(RaffleError::NftNotHeld);
        }
        if token.state == AccountState::Frozen
            || (token.delegate.is_some() && token.delegated_amount > 0)
        {
            return refused(RaffleError::NftDelegatedOrFrozen);
        }
        if nft.metadata_program != mpl_token_metadata::ID
            || nft.key != Key::MetadataV1 as u8
            || nft.cut.is_some()
            || metadata.mint != token.mint
        {
            return refused(RaffleError::InvalidNftMetadata);
        }
        let verified = metadata
            .creators
            .iter()
            .flatten()
            .any(|creator| creator.address == rule.address && creator.verified);
        let print = matches!(
            metadata.token_standard,
            Some(TokenStandard::NonFungibleEdition | TokenStandard::ProgrammableNonFungibleEdition)
        );
        if metadata.update_authority != rule.update_authority
            || metadata.symbol.trim_end_matches('\0') != "PSG"
            || !verified
            || print
        {
            return refused(RaffleError::MembershipRuleNotMet);
        }
        Ok(token.mint)
    }

    /// The generators make NFTs that pass and NFTs that fail at each check of
    /// the two proofs, so that the fuzz tests below try every way out of
    /// them, and none of their properties holds for want of a case.
    #[test]
    fn the_generators_reach_every_outcome_of_the_proofs() {
        use {
            proptest::{strategy::ValueTree, test_runner::TestRunner},
            std::collections::BTreeSet,
        };
        let mut runner = TestRunner::new(fuzz_config(1));
        let refused = |errors: &[RaffleError]| -> BTreeSet<std::result::Result<(), u32>> {
            errors
                .iter()
                .map(|&error| Err(u32::from(error)))
                .chain([Ok(())])
                .collect()
        };

        let tokens: BTreeSet<_> = (0..2_000)
            .map(|_| {
                let nft = any_token_nft().new_tree(&mut runner).unwrap().current();
                expected_of_token(&nft).map(|_| ())
            })
            .collect();
        let assets: BTreeSet<_> = (0..2_000)
            .map(|_| expected_of_asset(&any_core_nft().new_tree(&mut runner).unwrap().current()))
            .collect();

        assert_eq!(
            tokens,
            refused(&[
                RaffleError::InvalidTokenAccount,
                RaffleError::NftNotHeld,
                RaffleError::NftDelegatedOrFrozen,
                RaffleError::InvalidNftMetadata,
                RaffleError::MembershipRuleNotMet,
            ])
        );
        assert_eq!(
            assets,
            refused(&[
                RaffleError::InvalidCoreAsset,
                RaffleError::NftNotHeld,
                RaffleError::NftDelegatedOrFrozen,
                RaffleError::MembershipRuleNotMet,
            ])
        );
    }

    /// Spec §6, E-E4 and E-E5: a Token Metadata NFT is admitted exactly
    /// when its two accounts meet the rule, and otherwise refused with the
    /// error of the first check that they fail.
    #[test]
    fn a_token_is_admitted_exactly_when_its_accounts_meet_the_rule() {
        let rule = tm_rule(b"PSG");
        proptest!(fuzz_config(4_096), |(nft in any_token_nft())| {
            let (token, metadata) = nft.accounts();
            let admitted = rule.admits_token(
                &HOLDER,
                (&nft.token_program, &token),
                (&nft.metadata_program, &metadata),
            );
            prop_assert_eq!(error_number(admitted), expected_of_token(&nft));
        });
    }

    /// Token Metadata's account through the token standard, as Borsh lays
    /// it out, each field as raw as Borsh's derive can take it: what
    /// `MetadataPrefix` reads in place, read by Borsh instead.
    #[derive(AnchorDeserialize)]
    struct RawMetadataPrefix {
        key: u8,
        update_authority: Pubkey,
        mint: Pubkey,
        _name: Vec<u8>,
        symbol: Vec<u8>,
        _uri: Vec<u8>,
        _seller_fee_basis_points: u16,
        creators: Option<Vec<RawCreator>>,
        _primary_sale_happened: u8,
        _is_mutable: u8,
        _edition_nonce: Option<u8>,
        token_standard: Option<u8>,
    }

    #[derive(AnchorDeserialize)]
    struct RawCreator {
        address: Pubkey,
        verified: u8,
        _share: u8,
    }

    /// A few bytes of `data` replaced at random places, then the data cut at
    /// any place, or not.
    fn spoiled(
        mut data: Vec<u8>,
        spoils: Vec<(prop::sample::Index, u8)>,
        cut: Option<prop::sample::Index>,
    ) -> Vec<u8> {
        for (at, byte) in spoils {
            if !data.is_empty() {
                let at = at.index(data.len());
                data[at] = byte;
            }
        }
        if let Some(cut) = cut {
            let at = cut.index(data.len() + 1);
            data.truncate(at);
        }
        data
    }

    fn any_spoils() -> impl Strategy<Value = Vec<(prop::sample::Index, u8)>> {
        prop::collection::vec((any::<prop::sample::Index>(), any::<u8>()), 0..=4)
    }

    /// Whatever bytes are in a metadata account's place, the proof reads
    /// them without a panic, and as Borsh does: the same update authority,
    /// mint, symbol, creators and token standard, or no metadata for either.
    #[test]
    fn spoiled_metadata_reads_as_borsh_reads_it() {
        proptest!(
            fuzz_config(4_096),
            |(nft in any_token_nft(), spoils in any_spoils(), cut in prop::option::of(any::<prop::sample::Index>()))| {
                let data = spoiled(nft.accounts().1, spoils, cut);
                let ours = MetadataPrefix::read(&data);
                let theirs = RawMetadataPrefix::deserialize(&mut &data[..])
                    .ok()
                    .filter(|raw| raw.key == Key::MetadataV1 as u8);
                prop_assert_eq!(ours.is_some(), theirs.is_some());
                if let (Some(ours), Some(theirs)) = (ours, theirs) {
                    prop_assert_eq!(ours.update_authority, theirs.update_authority.as_ref());
                    prop_assert_eq!(ours.mint, theirs.mint.as_ref());
                    prop_assert_eq!(ours.symbol, &theirs.symbol[..]);
                    prop_assert_eq!(ours.token_standard, theirs.token_standard);
                    let creators = theirs.creators.unwrap_or_default();
                    prop_assert_eq!(
                        ours.creators.len(),
                        creators.len() * MetadataPrefix::CREATOR_LEN
                    );
                    for party in [key(1), key(2), key(43)] {
                        let verified = creators
                            .iter()
                            .any(|creator| creator.address == party && creator.verified == 1);
                        prop_assert_eq!(ours.has_verified_creator(&party), verified);
                    }
                }
            }
        );
    }

    /// A plugin of an asset's own as the generator makes it up: of any type
    /// that mpl-core has, in any hands, and frozen or not where it is a
    /// freeze delegate.
    #[derive(Clone, Debug)]
    struct AnyPlugin {
        plugin_type: PluginType,
        authority: PluginAuthority,
        frozen: bool,
    }

    impl AnyPlugin {
        fn listed(&self) -> Listed {
            let authority = self.authority.clone();
            match self.plugin_type {
                PluginType::FreezeDelegate => freeze(self.frozen, authority),
                PluginType::PermanentFreezeDelegate => permanent_freeze(self.frozen, authority),
                PluginType::TransferDelegate => transfer(authority),
                PluginType::PermanentTransferDelegate => permanent_transfer(authority),
                ref other => Listed {
                    authority,
                    ..of_type(other.clone())
                },
            }
        }
    }

    fn any_plugin() -> impl Strategy<Value = AnyPlugin> {
        let types: Vec<PluginType> = CONTROL_PLUGINS
            .iter()
            .chain(&OTHER_PLUGINS)
            .cloned()
            .collect();
        (
            prop::sample::select(types),
            prop_oneof![
                Just(PluginAuthority::None),
                Just(PluginAuthority::Owner),
                Just(PluginAuthority::UpdateAuthority),
                Just(address(key(7)))
            ],
            any::<bool>(),
        )
            .prop_map(|(plugin_type, authority, frozen)| AnyPlugin {
                plugin_type,
                authority,
                frozen,
            })
    }

    /// The account that a claim brings for a Core asset, as the generator
    /// makes it up.
    #[derive(Clone, Debug)]
    struct CoreNft {
        owner: Pubkey,
        update_authority: UpdateAuthority,
        name: String,
        uri: String,
        seq: Option<u64>,
        plugins: Vec<AnyPlugin>,
        /// Oracles that the registry lists after the asset's own plugins.
        external: usize,
        /// Whether the account has a plugin header and a registry where it
        /// has no plugin: mpl-core leaves them once the last one goes.
        header: bool,
        /// The program that owns the account.
        program: Pubkey,
        /// The account's first byte: an asset's key mostly, and another
        /// account's otherwise.
        key: u8,
        /// Where the account stops, when it stops short of its base record.
        cut: Option<prop::sample::Index>,
    }

    impl CoreNft {
        fn base_record(&self) -> Vec<u8> {
            let mut data = Vec::new();
            BaseAssetV1 {
                key: CoreKey::AssetV1,
                owner: self.owner,
                update_authority: self.update_authority.clone(),
                name: self.name.clone(),
                uri: self.uri.clone(),
                seq: self.seq,
            }
            .serialize(&mut data)
            .unwrap();
            data
        }

        fn data(&self) -> Vec<u8> {
            let base = self.base_record();
            let base_len = base.len();
            let listed: Vec<Listed> = self.plugins.iter().map(AnyPlugin::listed).collect();
            let mut data = if listed.is_empty() && self.external == 0 && !self.header {
                base
            } else {
                let external = (0..self.external)
                    .map(|_| external(ExternalPluginAdapterType::Oracle))
                    .collect();
                with_all_plugins(base, &listed, external)
            };
            data[0] = self.key;
            if let Some(cut) = &self.cut {
                data.truncate(cut.index(base_len));
            }
            data
        }
    }

    fn any_core_nft() -> impl Strategy<Value = CoreNft> {
        let update_authority = prop_oneof![
            4 => Just(UpdateAuthority::Collection(collection())),
            1 => Just(UpdateAuthority::Collection(key(46))),
            1 => Just(UpdateAuthority::Address(collection())),
            1 => Just(UpdateAuthority::None)
        ];
        (
            (
                prop_oneof![3 => Just(HOLDER), 1 => Just(key(41))],
                update_authority,
            ),
            (
                any_padded_text(32),
                any_padded_text(200),
                prop::option::of(any::<u64>()),
            ),
            (
                prop::collection::vec(any_plugin(), 0..=6),
                0..=2_usize,
                any::<bool>(),
            ),
            (
                prop_oneof![5 => Just(mpl_core::ID), 1 => Just(key(47))],
                prop_oneof![
                    8 => Just(CoreKey::AssetV1 as u8),
                    1 => Just(CoreKey::CollectionV1 as u8),
                    1 => Just(CoreKey::HashedAssetV1 as u8),
                    1 => Just(CoreKey::Uninitialized as u8)
                ],
                prop::option::weighted(0.1, any::<prop::sample::Index>()),
            ),
        )
            .prop_map(
                |(
                    (owner, update_authority),
                    (name, uri, seq),
                    (plugins, external, header),
                    (program, key, cut),
                )| {
                    CoreNft {
                        owner,
                        update_authority,
                        name,
                        uri,
                        seq,
                        plugins,
                        external,
                        header,
                        program,
                        key,
                        cut,
                    }
                },
            )
    }

    /// What `core_rule()` says of `nft`, worked out from its fields in the
    /// order that `admits_asset` checks them.
    fn expected_of_asset(nft: &CoreNft) -> std::result::Result<(), u32> {
        let refused = |error: RaffleError| Err(u32::from(error));
        if nft.program != mpl_core::ID || nft.key != CoreKey::AssetV1 as u8 || nft.cut.is_some() {
            return refused(RaffleError::InvalidCoreAsset);
        }
        if nft.owner != HOLDER {
            return refused(RaffleError::NftNotHeld);
        }
        let frozen = nft.plugins.iter().any(|plugin| {
            plugin.frozen
                && matches!(
                    plugin.plugin_type,
                    PluginType::FreezeDelegate | PluginType::PermanentFreezeDelegate
                )
        });
        let delegated = nft.plugins.iter().any(|plugin| match plugin.plugin_type {
            PluginType::TransferDelegate => matches!(
                plugin.authority,
                PluginAuthority::UpdateAuthority | PluginAuthority::Address { .. }
            ),
            PluginType::PermanentTransferDelegate => plugin.authority != PluginAuthority::None,
            _ => false,
        });
        if frozen || delegated {
            return refused(RaffleError::NftDelegatedOrFrozen);
        }
        if nft.update_authority != UpdateAuthority::Collection(collection()) {
            return refused(RaffleError::MembershipRuleNotMet);
        }
        Ok(())
    }

    /// Spec §6, E-E4 and E-E5: a Core asset is admitted exactly when its
    /// account meets the rule, whatever plugins it has, and otherwise refused
    /// with the error of the first check that it fails.
    #[test]
    fn an_asset_is_admitted_exactly_when_its_account_meets_the_rule() {
        let rule = core_rule();
        proptest!(fuzz_config(4_096), |(nft in any_core_nft())| {
            let admitted = rule.admits_asset(&HOLDER, (&nft.program, &nft.data()));
            prop_assert_eq!(error_number(admitted), expected_of_asset(&nft));
        });
    }

    /// A Core asset's base record as Borsh lays it out, with its strings as
    /// raw bytes: what `CoreAsset::read` reads in place, read by Borsh's
    /// derive instead.
    #[derive(AnchorDeserialize)]
    struct RawBaseRecord {
        key: u8,
        owner: Pubkey,
        update_authority: UpdateAuthority,
        _name: Vec<u8>,
        _uri: Vec<u8>,
        _seq: Option<u64>,
    }

    /// Who controls the asset in `data`, whose base record ends where
    /// `after_base` starts, by mpl-core's own types: whether a freeze
    /// delegate has frozen it, and whether a transfer delegate can move it.
    /// Each record is read with Borsh where the header and the registry put
    /// it, with offsets checked here: mpl-core's own `Asset::deserialize`
    /// slices without a check, and panics on bytes that aren't an asset.
    /// `None` where they don't read whole.
    fn their_control(data: &[u8], mut after_base: &[u8]) -> Option<(bool, bool)> {
        if after_base.is_empty() {
            return Some((false, false));
        }
        let at = |offset: u64| usize::try_from(offset).ok().and_then(|at| data.get(at..));
        let header = PluginHeaderV1::deserialize(&mut after_base).ok()?;
        let registry =
            PluginRegistryV1::deserialize(&mut at(header.plugin_registry_offset)?).ok()?;
        let (mut frozen, mut delegated) = (false, false);
        for record in &registry.registry {
            match record.plugin_type {
                PluginType::FreezeDelegate | PluginType::PermanentFreezeDelegate => {
                    frozen |= match Plugin::deserialize(&mut at(record.offset)?).ok()? {
                        Plugin::FreezeDelegate(plugin) => plugin.frozen,
                        Plugin::PermanentFreezeDelegate(plugin) => plugin.frozen,
                        _ => return None,
                    };
                }
                PluginType::TransferDelegate => {
                    delegated |= matches!(
                        record.authority,
                        PluginAuthority::UpdateAuthority | PluginAuthority::Address { .. }
                    );
                }
                PluginType::PermanentTransferDelegate => {
                    delegated |= record.authority != PluginAuthority::None;
                }
                _ => {}
            }
        }
        Some((frozen, delegated))
    }

    /// Whatever bytes are in an asset's place, the proof reads them without
    /// a panic, and reads the base record as Borsh does: the same owner and
    /// update authority, and the plugins after them, or no asset for either.
    /// Where it admits the asset, Borsh finds it the holder's and of the
    /// rule's collection, and mpl-core's own types, wherever they read its
    /// plugins whole, neither frozen nor delegated.
    #[test]
    fn a_spoiled_asset_reads_as_borsh_and_mpl_core_read_it() {
        let rule = core_rule();
        proptest!(
            fuzz_config(4_096),
            |(nft in any_core_nft(), spoils in any_spoils(), cut in prop::option::of(any::<prop::sample::Index>()))| {
                let data = spoiled(nft.data(), spoils, cut);
                let ours = CoreAsset::read(&data);
                let mut after_base = &data[..];
                let theirs = RawBaseRecord::deserialize(&mut after_base)
                    .ok()
                    .filter(|raw| raw.key == CoreKey::AssetV1 as u8);
                prop_assert_eq!(ours.is_some(), theirs.is_some());
                if let (Some(ours), Some(theirs)) = (&ours, &theirs) {
                    prop_assert_eq!(ours.owner, theirs.owner.as_ref());
                    prop_assert_eq!(&ours.update_authority, &theirs.update_authority);
                    prop_assert_eq!(ours.plugins, after_base);
                }

                if rule.admits_asset(&HOLDER, (&mpl_core::ID, &data)).is_ok() {
                    let theirs = theirs.unwrap();
                    prop_assert_eq!(theirs.owner, HOLDER);
                    prop_assert_eq!(theirs.update_authority, UpdateAuthority::Collection(collection()));
                    if let Some((frozen, delegated)) = their_control(&data, after_base) {
                        prop_assert!(!frozen && !delegated);
                    }
                }
            }
        );
    }
}
