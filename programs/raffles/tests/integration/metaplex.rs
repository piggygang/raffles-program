//! The mainnet fixtures load and execute under LiteSVM's mainnet feature set.
//! The builders here make what the other tests need from them, the way the
//! fixture set does (scripts/fixtures): a collection's NFT and the NFTs of
//! that collection, a token, a Core collection and a Core asset. The payer
//! holds what they mint, is the authority of each, and `give` hands a token
//! on.

use {
    crate::harness::{fixture_account, Test},
    anchor_lang::{
        prelude::Pubkey,
        solana_program::{
            instruction::Instruction, program_option::COption, program_pack::Pack,
            system_instruction,
        },
    },
    anchor_spl::{
        associated_token::{self, get_associated_token_address},
        metadata::mpl_token_metadata::{
            self,
            accounts::{MasterEdition, Metadata, TokenRecord},
            instructions::{
                BurnV1Builder, CreateV1Builder, MintNewEditionFromMasterEditionViaTokenBuilder,
                MintV1Builder, VerifyCollectionV1Builder,
            },
            types::{
                Collection, CollectionDetails, MintNewEditionFromMasterEditionViaTokenArgs,
                PrintSupply, TokenStandard,
            },
        },
        token::spl_token,
    },
    mpl_core::{
        accounts::{BaseAssetV1, BaseCollectionV1},
        instructions::{
            AddCollectionExternalPluginAdapterV1Builder, AddCollectionPluginV1Builder,
            AddExternalPluginAdapterV1Builder, AddPluginV1Builder,
            BurnV1Builder as CoreBurnV1Builder, CreateCollectionV2Builder, CreateV2Builder,
            TransferV1Builder, UpdateCollectionPluginV1Builder, UpdatePluginV1Builder,
        },
        types::{
            Creator, ExternalPluginAdapterInitInfo, Key, Plugin, PluginAuthority,
            PluginAuthorityPair, Royalties, RuleSet,
        },
    },
    solana_account::Account,
    solana_keypair::Keypair,
    solana_signer::Signer,
};

const URI: &str = "https://example.com/nft.json";

/// Token Metadata's `CreateV1` for `mint`, a new mint under the payer's
/// authority. It creates the mint's account as well.
fn create_v1(test: &Test, mint: &Keypair, name: &str) -> CreateV1Builder {
    let payer = test.payer.pubkey();
    let mut create = CreateV1Builder::new();
    create
        .metadata(Metadata::find_pda(&mint.pubkey()).0)
        .mint(mint.pubkey(), true)
        .authority(payer)
        .payer(payer)
        .update_authority(payer, true)
        .spl_token_program(Some(anchor_spl::token::ID))
        .name(name.into())
        .uri(URI.into())
        .seller_fee_basis_points(0);
    create
}

/// Token Metadata's `MintV1`: `amount` of `mint` to the payer's associated
/// token account, which it creates. An NFT's one token goes through its
/// master edition.
fn mint_v1(test: &Test, mint: Pubkey, master_edition: Option<Pubkey>, amount: u64) -> Instruction {
    let payer = test.payer.pubkey();
    mint_v1_to(test, mint, master_edition, payer, amount).instruction()
}

/// `MintV1` to the associated token account of `owner`.
fn mint_v1_to(
    test: &Test,
    mint: Pubkey,
    master_edition: Option<Pubkey>,
    owner: Pubkey,
    amount: u64,
) -> MintV1Builder {
    let payer = test.payer.pubkey();
    let mut mint_to = MintV1Builder::new();
    mint_to
        .token(get_associated_token_address(&owner, &mint))
        .token_owner(Some(owner))
        .metadata(Metadata::find_pda(&mint).0)
        .master_edition(master_edition)
        .mint(mint)
        .authority(payer)
        .payer(payer)
        .spl_token_program(anchor_spl::token::ID)
        .spl_ata_program(associated_token::ID)
        .amount(amount);
    mint_to
}

/// `CreateV1` for an NFT: `mint` gets a master edition, which lets no second
/// token be minted and no edition be printed.
fn create_nft(test: &Test, mint: &Keypair, name: &str) -> CreateV1Builder {
    let mut create = create_v1(test, mint, name);
    create
        .master_edition(Some(MasterEdition::find_pda(&mint.pubkey()).0))
        .token_standard(TokenStandard::NonFungible)
        .print_supply(PrintSupply::Zero);
    create
}

/// The NFT of a Metaplex Certified Collection, minted to the payer: what a
/// `Collection` prize entry names by its mint. Returns the mint.
pub fn collection_nft(test: &mut Test) -> Pubkey {
    let mint = Keypair::new();
    let master_edition = MasterEdition::find_pda(&mint.pubkey()).0;
    let create = create_nft(test, &mint, "Test GM Prizes")
        .collection_details(CollectionDetails::V1 { size: 0 })
        .instruction();
    let mint_to = mint_v1(test, mint.pubkey(), Some(master_edition), 1);
    test.send(&[create, mint_to], &[&mint]);
    mint.pubkey()
}

/// An NFT in no collection, minted to the payer: a 1/1, which a `Mint` prize
/// entry lists by itself. Returns the mint.
pub fn nft(test: &mut Test) -> Pubkey {
    let mint = Keypair::new();
    let master_edition = MasterEdition::find_pda(&mint.pubkey()).0;
    let create = create_nft(test, &mint, "Test 1/1").instruction();
    let mint_to = mint_v1(test, mint.pubkey(), Some(master_edition), 1);
    test.send(&[create, mint_to], &[&mint]);
    mint.pubkey()
}

/// The collection's update authority, the payer, verifies `mint` into
/// `collection`: Token Metadata then sets the flag in the mint's metadata.
fn verify_collection(test: &Test, mint: Pubkey, collection: Pubkey) -> Instruction {
    VerifyCollectionV1Builder::new()
        .authority(test.payer.pubkey())
        .metadata(Metadata::find_pda(&mint).0)
        .collection_mint(collection)
        .collection_metadata(Some(Metadata::find_pda(&collection).0))
        .collection_master_edition(Some(MasterEdition::find_pda(&collection).0))
        .instruction()
}

/// An NFT whose metadata names `collection`, minted to the payer. It is of
/// the collection once the collection has verified it, which `verified`
/// asks for. Without that it is what anyone can mint: a look-alike that
/// writes the collection's key into its own metadata. Returns the mint.
pub fn collection_item(test: &mut Test, collection: Pubkey, verified: bool) -> Pubkey {
    let mint = Keypair::new();
    let master_edition = MasterEdition::find_pda(&mint.pubkey()).0;
    let create = create_nft(test, &mint, "Test GM Prize #1")
        .collection(Collection {
            verified: false,
            key: collection,
        })
        .instruction();
    let mut instructions = vec![
        create,
        mint_v1(test, mint.pubkey(), Some(master_edition), 1),
    ];
    if verified {
        instructions.push(verify_collection(test, mint.pubkey(), collection));
    }
    test.send(&instructions, &[&mint]);
    mint.pubkey()
}

/// How many editions `printable_collection_item` lets its holder print.
pub const PRINT_SUPPLY: u64 = 5;

/// An NFT that `collection` has verified, and that can be printed: its
/// master edition allows `PRINT_SUPPLY` editions. Minted to the payer.
/// Returns the mint.
pub fn printable_collection_item(test: &mut Test, collection: Pubkey) -> Pubkey {
    let mint = Keypair::new();
    let master_edition = MasterEdition::find_pda(&mint.pubkey()).0;
    let create = create_v1(test, &mint, "Test GM Print")
        .master_edition(Some(master_edition))
        .token_standard(TokenStandard::NonFungible)
        .print_supply(PrintSupply::Limited(PRINT_SUPPLY))
        .collection(Collection {
            verified: false,
            key: collection,
        })
        .instruction();
    let instructions = [
        create,
        mint_v1(test, mint.pubkey(), Some(master_edition), 1),
        verify_collection(test, mint.pubkey(), collection),
    ];
    test.send(&instructions, &[&mint]);
    mint.pubkey()
}

/// `holder`, which holds the NFT `original`, prints edition `number` of it
/// for itself. It pays for the print and is the only one to sign: neither
/// the NFT's update authority nor its collection's has a say. Returns the
/// print's mint.
pub fn print_edition(test: &mut Test, holder: &Keypair, original: Pubkey, number: u64) -> Pubkey {
    let owner = holder.pubkey();
    let mint = Keypair::new();
    let space = spl_token::state::Mint::LEN;
    let token = get_associated_token_address(&owner, &mint.pubkey());
    // The print's own mint, with its one token: Token Metadata takes it over.
    let prepare = [
        system_instruction::create_account(
            &owner,
            &mint.pubkey(),
            test.svm.minimum_balance_for_rent_exemption(space),
            u64::try_from(space).unwrap(),
            &spl_token::ID,
        ),
        spl_token::instruction::initialize_mint2(
            &spl_token::ID,
            &mint.pubkey(),
            &owner,
            Some(&owner),
            0,
        )
        .unwrap(),
        associated_token::spl_associated_token_account::instruction::create_associated_token_account_idempotent(
            &owner,
            &owner,
            &mint.pubkey(),
            &spl_token::ID,
        ),
        spl_token::instruction::mint_to(&spl_token::ID, &mint.pubkey(), &token, &owner, &[], 1)
            .unwrap(),
    ];
    test.send(&prepare, &[holder, &mint]);

    // Token Metadata marks the editions it has printed 248 to an account.
    let marker = (number / 248).to_string();
    let (edition_marker, _) = Pubkey::find_program_address(
        &[
            Metadata::PREFIX,
            mpl_token_metadata::ID.as_ref(),
            original.as_ref(),
            b"edition",
            marker.as_bytes(),
        ],
        &mpl_token_metadata::ID,
    );
    let print = MintNewEditionFromMasterEditionViaTokenBuilder::new()
        .new_metadata(Metadata::find_pda(&mint.pubkey()).0)
        .new_edition(MasterEdition::find_pda(&mint.pubkey()).0)
        .master_edition(MasterEdition::find_pda(&original).0)
        .new_mint(mint.pubkey())
        .edition_mark_pda(edition_marker)
        .new_mint_authority(owner)
        .payer(owner)
        .token_account_owner(owner)
        .token_account(get_associated_token_address(&owner, &original))
        .new_metadata_update_authority(owner)
        .metadata(Metadata::find_pda(&original).0)
        .mint_new_edition_from_master_edition_via_token_args(
            MintNewEditionFromMasterEditionViaTokenArgs { edition: number },
        )
        .instruction();
    // The harness's payer pays the fee, and signs nothing of the print.
    assert!(print
        .accounts
        .iter()
        .all(|meta| !meta.is_signer || meta.pubkey == owner));
    test.send(&[print], &[holder]);
    mint.pubkey()
}

/// The Token Metadata of `mint`, as Token Metadata reads it.
pub fn metadata(test: &Test, mint: &Pubkey) -> Metadata {
    let account = test.svm.get_account(&Metadata::find_pda(mint).0).unwrap();
    assert_eq!(account.owner, mpl_token_metadata::ID);
    Metadata::safe_deserialize(&account.data).unwrap()
}

/// `owner` burns its NFT `mint`, of `collection`. Token Metadata closes the
/// token account and the edition, and keeps the metadata account as one byte.
pub fn burn_nft(test: &mut Test, mint: Pubkey, owner: &Keypair, collection: Pubkey) {
    let burn = BurnV1Builder::new()
        .authority(owner.pubkey())
        .collection_metadata(Some(Metadata::find_pda(&collection).0))
        .metadata(Metadata::find_pda(&mint).0)
        .edition(Some(MasterEdition::find_pda(&mint).0))
        .mint(mint)
        .token(get_associated_token_address(&owner.pubkey(), &mint))
        .spl_token_program(spl_token::ID)
        .amount(1)
        .instruction();
    test.send(&[burn], &[owner]);
}

/// What `collection_asset` mints to the payer.
pub const ASSET_SUPPLY: u64 = 5;

/// A fungible asset that `collection` has verified, `ASSET_SUPPLY` of it
/// minted to the payer: of the collection, without decimals like an NFT, and
/// no NFT. Returns the mint.
pub fn collection_asset(test: &mut Test, collection: Pubkey) -> Pubkey {
    let mint = Keypair::new();
    let create = create_v1(test, &mint, "Test GM Tickets")
        .token_standard(TokenStandard::FungibleAsset)
        .decimals(0)
        .collection(Collection {
            verified: false,
            key: collection,
        })
        .instruction();
    let mint_to = mint_v1(test, mint.pubkey(), None, ASSET_SUPPLY);
    let verify = verify_collection(test, mint.pubkey(), collection);
    test.send(&[create, mint_to, verify], &[&mint]);
    mint.pubkey()
}

/// A programmable NFT, minted to `owner`. Token Metadata keeps its token
/// account frozen, so only Token Metadata's own transfer moves it. Returns
/// the mint.
pub fn programmable_nft(test: &mut Test, owner: Pubkey) -> Pubkey {
    let mint = Keypair::new();
    let master_edition = MasterEdition::find_pda(&mint.pubkey()).0;
    let token = get_associated_token_address(&owner, &mint.pubkey());
    let mut create = create_v1(test, &mint, "Test programmable NFT");
    let create = create
        .master_edition(Some(master_edition))
        .token_standard(TokenStandard::ProgrammableNonFungible)
        .print_supply(PrintSupply::Zero)
        .instruction();
    let mint_to = mint_v1_to(test, mint.pubkey(), Some(master_edition), owner, 1)
        .token_record(Some(TokenRecord::find_pda(&mint.pubkey(), &token).0))
        .instruction();
    test.send(&[create, mint_to], &[&mint]);
    mint.pubkey()
}

/// A token of the Token program alone, without Token Metadata, with `amount`
/// minted to the payer: what a token is whose issuer never registered it
/// with Metaplex. The payer can mint more of it and freeze its accounts.
/// Returns the mint.
pub fn plain_token(test: &mut Test, decimals: u8, amount: u64) -> Pubkey {
    let payer = test.payer.pubkey();
    let mint = Keypair::new();
    let space = spl_token::state::Mint::LEN;
    let instructions = [
        system_instruction::create_account(
            &payer,
            &mint.pubkey(),
            test.svm.minimum_balance_for_rent_exemption(space),
            u64::try_from(space).unwrap(),
            &spl_token::ID,
        ),
        spl_token::instruction::initialize_mint2(
            &spl_token::ID,
            &mint.pubkey(),
            &payer,
            Some(&payer),
            decimals,
        )
        .unwrap(),
        create_associated_token_account(test, &mint.pubkey(), &payer),
        spl_token::instruction::mint_to(
            &spl_token::ID,
            &mint.pubkey(),
            &get_associated_token_address(&payer, &mint.pubkey()),
            &payer,
            &[],
            amount,
        )
        .unwrap(),
    ];
    test.send(&instructions, &[&mint]);
    mint.pubkey()
}

/// Wraps `lamports` of the payer's SOL for `owner`: they become that many
/// tokens of the native mint in the owner's associated token account. Returns
/// the native mint.
///
/// A cluster has the native mint from its first block. LiteSVM starts
/// without it, so it is put there as the Token program keeps it: nine
/// decimals, and no authority that could mint or freeze.
pub fn wrapped_sol(test: &mut Test, owner: Pubkey, lamports: u64) -> Pubkey {
    let native = spl_token::native_mint::ID;
    if test.svm.get_account(&native).is_none() {
        let mut data = vec![0; spl_token::state::Mint::LEN];
        spl_token::state::Mint {
            mint_authority: COption::None,
            supply: 0,
            decimals: spl_token::native_mint::DECIMALS,
            is_initialized: true,
            freeze_authority: COption::None,
        }
        .pack_into_slice(&mut data);
        let account = Account {
            lamports: test.svm.minimum_balance_for_rent_exemption(data.len()),
            data,
            owner: spl_token::ID,
            executable: false,
            rent_epoch: 0,
        };
        test.svm.set_account(native, account).unwrap();
    }
    let payer = test.payer.pubkey();
    let token = get_associated_token_address(&owner, &native);
    let instructions = [
        create_associated_token_account(test, &native, &owner),
        system_instruction::transfer(&payer, &token, lamports),
        spl_token::instruction::sync_native(&spl_token::ID, &token).unwrap(),
    ];
    test.send(&instructions, &[]);
    native
}

/// Creates the associated token account of `owner` for `mint`, at the
/// payer's cost, unless it exists. `owner` is any address: a wallet, or a
/// program's, such as a Squads vault or a raffle.
pub fn create_associated_token_account(test: &Test, mint: &Pubkey, owner: &Pubkey) -> Instruction {
    associated_token::spl_associated_token_account::instruction::create_associated_token_account_idempotent(
        &test.payer.pubkey(),
        owner,
        mint,
        &spl_token::ID,
    )
}

/// A token account of `owner` for `mint` that isn't the associated one: at an
/// address of its own, and empty. Returns the address.
pub fn other_token_account(test: &mut Test, mint: Pubkey, owner: Pubkey) -> Pubkey {
    let payer = test.payer.pubkey();
    let account = Keypair::new();
    let space = spl_token::state::Account::LEN;
    let instructions = [
        system_instruction::create_account(
            &payer,
            &account.pubkey(),
            test.svm.minimum_balance_for_rent_exemption(space),
            u64::try_from(space).unwrap(),
            &spl_token::ID,
        ),
        spl_token::instruction::initialize_account3(
            &spl_token::ID,
            &account.pubkey(),
            &mint,
            &owner,
        )
        .unwrap(),
    ];
    test.send(&instructions, &[&account]);
    account.pubkey()
}

/// Moves `amount` of `mint` from the payer to the token account at `to`.
pub fn send_tokens(test: &mut Test, mint: Pubkey, to: Pubkey, amount: u64) {
    let payer = test.payer.pubkey();
    let transfer = spl_token::instruction::transfer_checked(
        &spl_token::ID,
        &get_associated_token_address(&payer, &mint),
        &mint,
        &to,
        &payer,
        &[],
        amount,
        self::mint(test, &mint).decimals,
    )
    .unwrap();
    test.send(&[transfer], &[]);
}

/// Moves `amount` of `mint` from the payer to the associated token account
/// of `owner`, which it creates.
pub fn give(test: &mut Test, mint: Pubkey, owner: Pubkey, amount: u64) {
    let create = create_associated_token_account(test, &mint, &owner);
    test.send(&[create], &[]);
    send_tokens(
        test,
        mint,
        get_associated_token_address(&owner, &mint),
        amount,
    );
}

/// The payer, as the mint's freeze authority, freezes the token account at
/// `account`: nothing moves in or out of it from then on.
pub fn freeze(test: &mut Test, mint: Pubkey, account: Pubkey) {
    let payer = test.payer.pubkey();
    let freeze =
        spl_token::instruction::freeze_account(&spl_token::ID, &account, &mint, &payer, &[])
            .unwrap();
    test.send(&[freeze], &[]);
}

/// What `token` mints to the payer, in base units.
const TOKEN_SUPPLY: u64 = 1_000_000_000;

/// A fungible token with `decimals` and Token Metadata, like the fixture
/// set's prize token, with `TOKEN_SUPPLY` minted to the payer. Returns the
/// mint.
pub fn token(test: &mut Test, decimals: u8) -> Pubkey {
    let mint = Keypair::new();
    let create = create_v1(test, &mint, "Test Prize Token")
        .symbol("TPRZ".into())
        .token_standard(TokenStandard::Fungible)
        .decimals(decimals)
        .instruction();
    let mint_to = mint_v1(test, mint.pubkey(), None, TOKEN_SUPPLY);
    test.send(&[create, mint_to], &[&mint]);
    mint.pubkey()
}

/// The one plugin Piggy Gang's collection has: `Royalties`, 5% to one
/// creator. Mainnet's has no rule set (prize escrow §3), and `rule_set` is
/// what a test gives it instead.
pub fn royalties(test: &Test, rule_set: RuleSet) -> PluginAuthorityPair {
    PluginAuthorityPair {
        plugin: Plugin::Royalties(Royalties {
            basis_points: 500,
            creators: vec![Creator {
                address: test.payer.pubkey(),
                percentage: 100,
            }],
            rule_set,
        }),
        authority: None,
    }
}

/// `plugin` under the authority mpl-core gives it by default: the owner for
/// an owner's plugin, the update authority for every other.
pub fn plugin(plugin: Plugin) -> PluginAuthorityPair {
    PluginAuthorityPair {
        plugin,
        authority: None,
    }
}

/// `plugin` in the hands of `delegate`.
pub fn delegated(plugin: Plugin, delegate: Pubkey) -> PluginAuthorityPair {
    PluginAuthorityPair {
        plugin,
        authority: Some(PluginAuthority::Address { address: delegate }),
    }
}

/// A Core collection with Piggy Gang's one plugin: Royalties without a rule
/// set (prize escrow §3).
pub fn core_collection(test: &mut Test) -> Pubkey {
    let royalties = royalties(test, RuleSet::None);
    core_collection_with(test, vec![royalties], Vec::new())
}

/// A Core collection with `plugins` of mpl-core's own and `external` ones.
/// The payer is its update authority, as of everything the builders make.
pub fn core_collection_with(
    test: &mut Test,
    plugins: Vec<PluginAuthorityPair>,
    external: Vec<ExternalPluginAdapterInitInfo>,
) -> Pubkey {
    let collection = Keypair::new();
    let instruction = CreateCollectionV2Builder::new()
        .collection(collection.pubkey())
        .payer(test.payer.pubkey())
        .name("Test Core Prizes".into())
        .uri(URI.into())
        .plugins(plugins)
        .external_plugin_adapters(external)
        .instruction();
    test.send(&[instruction], &[&collection]);
    collection.pubkey()
}

/// A Core asset that the payer owns, in no collection.
pub fn core_asset(test: &mut Test) -> Pubkey {
    let asset = Keypair::new();
    let instruction = CreateV2Builder::new()
        .asset(asset.pubkey())
        .payer(test.payer.pubkey())
        .name("Test asset".into())
        .uri(URI.into())
        .instruction();
    test.send(&[instruction], &[&asset]);
    asset.pubkey()
}

/// An asset of `collection` in `owner`'s hands, without a plugin of its own:
/// what every Piggy Gang pig is (prize escrow §3). The collection's update
/// authority, the payer, signs it in.
pub fn core_collection_asset(test: &mut Test, collection: Pubkey, owner: Pubkey) -> Pubkey {
    core_collection_asset_with(test, collection, owner, Vec::new(), Vec::new())
}

/// An asset of `collection` in `owner`'s hands, with `plugins` of mpl-core's
/// own and `external` ones.
pub fn core_collection_asset_with(
    test: &mut Test,
    collection: Pubkey,
    owner: Pubkey,
    plugins: Vec<PluginAuthorityPair>,
    external: Vec<ExternalPluginAdapterInitInfo>,
) -> Pubkey {
    let payer = test.payer.pubkey();
    let asset = Keypair::new();
    let instruction = CreateV2Builder::new()
        .asset(asset.pubkey())
        .collection(Some(collection))
        .authority(Some(payer))
        .payer(payer)
        .owner(Some(owner))
        .name("Test Core Prize #1".into())
        .uri(URI.into())
        .plugins(plugins)
        .external_plugin_adapters(external)
        .instruction();
    test.send(&[instruction], &[&asset]);
    asset.pubkey()
}

/// Piggy Gang as mainnet has it, among the fixtures: the collection, and one
/// pig of it, #2369 (prize escrow §3). Both go into the VM at their mainnet
/// addresses, byte for byte, but for the pig's owner: nobody here can sign
/// for the wallet that holds it on mainnet, so `owner` holds the clone.
/// Returns the collection and the pig.
pub fn mainnet_pig(test: &mut Test, owner: Pubkey) -> (Pubkey, Pubkey) {
    let (collection, account) = fixture_account("piggy_gang_collection");
    test.svm.set_account(collection, account).unwrap();
    let (pig, mut account) = fixture_account("piggy_gang_asset");
    // An asset's owner is the 32 bytes after its key.
    account.data[1..33].copy_from_slice(owner.as_ref());
    test.svm.set_account(pig, account).unwrap();
    (collection, pig)
}

/// The Core asset at `address` as mpl-core reads it, its plugins included.
pub fn core_asset_at(test: &Test, address: &Pubkey) -> Box<mpl_core::Asset> {
    let account = test.svm.get_account(address).unwrap();
    assert_eq!(account.owner, mpl_core::ID);
    mpl_core::Asset::deserialize(&account.data).unwrap()
}

/// Who owns the Core asset at `address`.
pub fn core_owner(test: &Test, address: &Pubkey) -> Pubkey {
    core_asset_at(test, address).base.owner
}

/// mpl-core's `TransferV1`: `authority` moves `asset`, of `collection`, to
/// `new_owner`. The payer pays, as for every instruction here.
pub fn core_transfer(
    test: &Test,
    asset: Pubkey,
    collection: Pubkey,
    authority: Pubkey,
    new_owner: Pubkey,
) -> Instruction {
    TransferV1Builder::new()
        .asset(asset)
        .collection(Some(collection))
        .payer(test.payer.pubkey())
        .authority(Some(authority))
        .new_owner(new_owner)
        .instruction()
}

/// mpl-core's `BurnV1`: `authority` destroys `asset`, of `collection`.
pub fn core_burn(test: &Test, asset: Pubkey, collection: Pubkey, authority: Pubkey) -> Instruction {
    CoreBurnV1Builder::new()
        .asset(asset)
        .collection(Some(collection))
        .payer(test.payer.pubkey())
        .authority(Some(authority))
        .instruction()
}

/// mpl-core's `AddPluginV1`: `authority` gives `asset`, of `collection`, a
/// plugin. An owner's plugin takes the owner, every other the update
/// authority.
pub fn core_add_plugin(
    test: &Test,
    asset: Pubkey,
    collection: Pubkey,
    authority: Pubkey,
    plugin: PluginAuthorityPair,
) -> Instruction {
    let mut add = AddPluginV1Builder::new();
    add.asset(asset)
        .collection(Some(collection))
        .payer(test.payer.pubkey())
        .authority(Some(authority))
        .plugin(plugin.plugin);
    if let Some(init_authority) = plugin.authority {
        add.init_authority(init_authority);
    }
    add.instruction()
}

/// mpl-core's `UpdatePluginV1`: `authority` writes `plugin` over the one of
/// its kind that `asset` has. Freezing is this.
pub fn core_update_plugin(
    test: &Test,
    asset: Pubkey,
    collection: Pubkey,
    authority: Pubkey,
    plugin: Plugin,
) -> Instruction {
    UpdatePluginV1Builder::new()
        .asset(asset)
        .collection(Some(collection))
        .payer(test.payer.pubkey())
        .authority(Some(authority))
        .plugin(plugin)
        .instruction()
}

/// mpl-core's `AddCollectionPluginV1`, by the collection's update authority,
/// the payer.
pub fn core_add_collection_plugin(
    test: &Test,
    collection: Pubkey,
    plugin: PluginAuthorityPair,
) -> Instruction {
    let mut add = AddCollectionPluginV1Builder::new();
    add.collection(collection)
        .payer(test.payer.pubkey())
        .plugin(plugin.plugin);
    if let Some(init_authority) = plugin.authority {
        add.init_authority(init_authority);
    }
    add.instruction()
}

/// mpl-core's `UpdateCollectionPluginV1`: the collection's update authority,
/// the payer, writes `plugin` over the one of its kind that the collection
/// has. A new rule set for its royalties is this.
pub fn core_update_collection_plugin(
    test: &Test,
    collection: Pubkey,
    plugin: Plugin,
) -> Instruction {
    UpdateCollectionPluginV1Builder::new()
        .collection(collection)
        .payer(test.payer.pubkey())
        .plugin(plugin)
        .instruction()
}

/// mpl-core's `AddExternalPluginAdapterV1`, by the update authority of the
/// asset's collection, the payer.
pub fn core_add_external_plugin(
    test: &Test,
    asset: Pubkey,
    collection: Pubkey,
    external: ExternalPluginAdapterInitInfo,
) -> Instruction {
    AddExternalPluginAdapterV1Builder::new()
        .asset(asset)
        .collection(Some(collection))
        .payer(test.payer.pubkey())
        .init_info(external)
        .instruction()
}

/// mpl-core's `AddCollectionExternalPluginAdapterV1`, by the collection's
/// update authority, the payer.
pub fn core_add_collection_external_plugin(
    test: &Test,
    collection: Pubkey,
    external: ExternalPluginAdapterInitInfo,
) -> Instruction {
    AddCollectionExternalPluginAdapterV1Builder::new()
        .collection(collection)
        .payer(test.payer.pubkey())
        .init_info(external)
        .instruction()
}

/// The mint at `address`, as the Token program holds it.
pub fn mint(test: &Test, address: &Pubkey) -> spl_token::state::Mint {
    let account = test.svm.get_account(address).unwrap();
    assert_eq!(account.owner, spl_token::ID);
    spl_token::state::Mint::unpack(&account.data).unwrap()
}

/// What the payer holds of `mint`, in its associated token account.
fn held(test: &Test, mint: &Pubkey) -> u64 {
    let address = get_associated_token_address(&test.payer.pubkey(), mint);
    let account = test.svm.get_account(&address).unwrap();
    assert_eq!(account.owner, spl_token::ID);
    spl_token::state::Account::unpack(&account.data)
        .unwrap()
        .amount
}

#[test]
fn token_metadata_creates_an_nft() {
    let mut test = Test::new();

    let nft = collection_nft(&mut test);

    let account = test.svm.get_account(&Metadata::find_pda(&nft).0).unwrap();
    assert_eq!(account.owner, mpl_token_metadata::ID);
    let metadata = Metadata::from_bytes(&account.data).unwrap();
    assert_eq!(metadata.mint, nft);
    assert!(metadata.collection_details.is_some());
    // One token, which the payer holds, and no more to come: the master
    // edition is the mint's authority.
    let mint = mint(&test, &nft);
    assert_eq!((mint.decimals, mint.supply), (0, 1));
    assert_eq!(
        mint.mint_authority,
        Some(MasterEdition::find_pda(&nft).0).into()
    );
    assert_eq!(held(&test, &nft), 1);
}

/// The payer signs every transaction of a test. A helper that takes whoever
/// has to sign may be given the payer, and names it a second time: the
/// harness signs for it once, where a transaction would refuse two.
#[test]
fn the_payer_signs_once_where_a_helper_names_it_too() {
    let mut test = Test::new();
    let payer = test.payer.insecure_clone();
    let collection = collection_nft(&mut test);
    // The payer holds what the builders mint.
    let item = collection_item(&mut test, collection, true);
    assert_eq!(held(&test, &item), 1);

    burn_nft(&mut test, item, &payer, collection);

    assert_eq!(mint(&test, &item).supply, 0);
}

#[test]
fn token_metadata_creates_a_token() {
    let mut test = Test::new();

    let token = token(&mut test, 6);

    let account = test.svm.get_account(&Metadata::find_pda(&token).0).unwrap();
    assert_eq!(account.owner, mpl_token_metadata::ID);
    let mint = mint(&test, &token);
    assert_eq!((mint.decimals, mint.supply), (6, TOKEN_SUPPLY));
    assert_eq!(held(&test, &token), TOKEN_SUPPLY);
}

#[test]
fn mpl_core_creates_a_collection() {
    let mut test = Test::new();

    let collection = core_collection(&mut test);

    let account = test.svm.get_account(&collection).unwrap();
    assert_eq!(account.owner, mpl_core::ID);
    let base = BaseCollectionV1::from_bytes(&account.data).unwrap();
    assert_eq!(base.key, Key::CollectionV1);
    assert_eq!(base.update_authority, test.payer.pubkey());
}

#[test]
fn mpl_core_creates_an_asset() {
    let mut test = Test::new();

    let asset = core_asset(&mut test);

    let account = test.svm.get_account(&asset).unwrap();
    assert_eq!(account.owner, mpl_core::ID);
    assert_eq!(
        BaseAssetV1::from_bytes(&account.data).unwrap().owner,
        test.payer.pubkey()
    );
}
