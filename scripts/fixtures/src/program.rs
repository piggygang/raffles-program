//! The raffles program on a cluster, as the fixture set uses it: the
//! `Config` whose membership rules admit the stand-ins, the creators and the
//! prizes it registers, and reading the program's accounts and events.
//! Every instruction is built with the released Rust client
//! (`clients/rust`), as a crank or an indexer builds it, and every event is
//! read with it.

use {
    crate::{
        chain::{Chain, Landed},
        keys::Keys,
        spec::{Authority, Pigs, Spec, Wallet, CORE_PRIZES, GM_PRIZES, VOUCHERS},
    },
    anyhow::{anyhow, bail, Context, Result},
    raffles_client::{
        accounts::{Config, EntryPosition, Raffle},
        anchor_lang::{
            AccountDeserialize, AnchorSerialize, Discriminator, InstructionData, ToAccountMetas,
        },
        client,
        parsers::Event,
        pda, read_event,
        types::{ConfigSettings, ConfigUpdate, MembershipRule},
        ID,
    },
    solana_account::Account,
    solana_instruction::{AccountMeta, Instruction},
    solana_keypair::Keypair,
    solana_pubkey::Pubkey,
    solana_signer::Signer,
    std::collections::HashMap,
};

/// The fixture set's settings. The cap and the Full Gang bonus are the
/// spec's. A raffle lasts a minute to thirty days: on a test cluster a run
/// shouldn't wait an hour for its draw.
pub const ENTRY_CAP: u8 = 10;
pub const FULL_GANG_BONUS: u8 = 3;
pub const MIN_DURATION: u32 = 60;
pub const MAX_DURATION: u32 = 30 * 86_400;

/// `MembershipRule.kind`: a Token Metadata NFT with the rule's verified
/// creator, update authority and symbol, or a Core asset of the rule's
/// collection.
const TM_CREATOR: u8 = 0;
const CORE_COLLECTION: u8 = 1;
/// `PrizeEntry.kind`.
pub const PRIZE_COLLECTION: u8 = 0;
pub const PRIZE_MINT: u8 = 1;
pub const PRIZE_CORE_COLLECTION: u8 = 2;

/// `Raffle.state`.
pub const ACTIVE: u8 = 0;
pub const DRAWING: u8 = 1;
pub const DRAWN: u8 = 2;
pub const SETTLED: u8 = 3;
pub const CANCELLED: u8 = 4;

/// Where an entry account names its raffle and its wallet: after its
/// discriminator and its bump, in a position and a receipt alike (account
/// model, section 4).
const ENTRY_RAFFLE: usize = 9;
const ENTRY_WALLET: usize = 41;
/// Where a receipt names its NFT.
const RECEIPT_NFT: usize = 73;
/// An `EntryReceipt`'s discriminator. The IDL has no such account: receipts
/// are a claim's remaining accounts.
const RECEIPT_DISCRIMINATOR: [u8; 8] = [0x02, 0xcd, 0xbf, 0xf2, 0x0c, 0x47, 0x87, 0x1d];

/// The creators that `config` registers: the partner that creates the
/// fixture raffles, and the GM bot.
const CREATORS: [(Wallet, &str); 2] = [
    (Wallet::Creator, "Fixture creator"),
    (Wallet::GmBot, "Fixture GM bot"),
];

/// The membership rules of the fixture set: SOL Gang's, Girl Gang's and
/// Piggy Gang's stand-ins, in the slots of their rules. The manifest lists
/// the same rules.
pub fn membership_rules(keys: &Keys) -> [MembershipRule; 3] {
    [Pigs::SolGang, Pigs::GirlGang, Pigs::PiggyGang].map(|pigs| match pigs.symbol() {
        Some(symbol) => MembershipRule {
            kind: TM_CREATOR,
            address: pigs.creator().address(keys),
            update_authority: Authority::UpdateAuthority.address(keys),
            symbol: padded(symbol),
        },
        None => MembershipRule {
            kind: CORE_COLLECTION,
            address: keys.address(&format!("collection/{}", pigs.slug())),
            update_authority: Pubkey::default(),
            symbol: [0; 10],
        },
    })
}

/// The `Config` settings of the fixture set's cluster.
pub fn settings(keys: &Keys) -> ConfigSettings {
    ConfigSettings {
        paused: false,
        membership_rules: membership_rules(keys),
        entry_cap: ENTRY_CAP,
        full_gang_bonus: FULL_GANG_BONUS,
        min_duration: MIN_DURATION,
        max_duration: MAX_DURATION,
    }
}

/// The prizes that `config` allowlists, one of each kind the fixture set
/// has: the prize token by its mint, the two certified collections, and the
/// Core collection of prizes. Each with its `PrizeKind` and its name.
pub fn prizes(keys: &Keys, spec: &Spec) -> [(u8, Pubkey, &'static str); 4] {
    [
        (PRIZE_MINT, keys.address(&spec.token.label), spec.token.name),
        (
            PRIZE_COLLECTION,
            keys.address(&format!("mint/{}", GM_PRIZES.slug)),
            GM_PRIZES.name,
        ),
        (
            PRIZE_COLLECTION,
            keys.address(&format!("mint/{}", VOUCHERS.slug)),
            VOUCHERS.name,
        ),
        (
            PRIZE_CORE_COLLECTION,
            keys.address(&format!("collection/{}", CORE_PRIZES.0)),
            CORE_PRIZES.1,
        ),
    ]
}

fn padded<const N: usize>(text: &str) -> [u8; N] {
    let mut padded = [0; N];
    padded[..text.len()].copy_from_slice(text.as_bytes());
    padded
}

/// Brings the program's `Config` and its registries to the fixture set's:
///
/// - `Config`, which only the program's upgrade authority creates, with the
///   fixture set's settings
/// - the admin wallet as its authority, which the upgrade authority hands
///   over in two steps
/// - the settings, which the admin puts back where they differ
/// - the creator and the GM bot in the Creator Registry, and a prize of each
///   kind on the Prize Allowlist
///
/// What is already so is left alone: a rerun sends nothing. The upgrade
/// authority is needed only while `Config` is missing or still its.
pub async fn config(
    reader: &Chain,
    keys: &Keys,
    spec: &Spec,
    upgrade_authority: Option<&Keypair>,
) -> Result<()> {
    let admin = Wallet::Admin.keypair(keys);
    let wanted = settings(keys);

    let config = match read_config(reader).await? {
        Some(config) => config,
        None => {
            let authority = upgrade_authority.context(
                "the program has no Config yet, and only its upgrade authority creates one: pass \
                 --upgrade-authority",
            )?;
            let on_chain = program_upgrade_authority(reader).await?;
            if on_chain != Some(authority.pubkey()) {
                bail!(
                    "the program's upgrade authority is {}, not {}",
                    on_chain.map_or_else(|| "none".to_owned(), |key| key.to_string()),
                    authority.pubkey()
                );
            }
            let landed = send(reader, authority, init_config(authority.pubkey(), wanted)).await?;
            let initialized = event!(landed, ConfigInitialized)?;
            println!(
                "init_config, by the upgrade authority {}  {}",
                initialized.authority, landed.signature
            );
            read_config(reader)
                .await?
                .context("Config is still missing after init_config")?
        }
    };

    if config.authority != admin.pubkey() {
        if config.pending_authority != admin.pubkey() {
            let authority = upgrade_authority
                .filter(|key| key.pubkey() == config.authority)
                .with_context(|| {
                    format!(
                        "Config's authority is {}: neither the admin wallet {} nor the upgrade \
                         authority given. Only it hands Config over",
                        config.authority,
                        admin.pubkey()
                    )
                })?;
            let landed = send(
                reader,
                authority,
                set_authority(authority.pubkey(), admin.pubkey()),
            )
            .await?;
            event!(landed, AuthorityProposed)?;
            println!("set_authority: the admin wallet  {}", landed.signature);
        }
        let landed = send(reader, &admin, accept_authority(admin.pubkey())).await?;
        event!(landed, AuthorityAccepted)?;
        println!(
            "accept_authority, by the admin wallet  {}",
            landed.signature
        );
    }

    let (changed, changes) = update(&settings_of(&config), &wanted);
    if !changes.is_empty() {
        let landed = send(reader, &admin, update_config(admin.pubkey(), changed)).await?;
        event!(landed, ConfigUpdated)?;
        println!(
            "update_config: {}  {}",
            changes.join(", "),
            landed.signature
        );
    }

    let creators: Vec<(Wallet, &str, Pubkey)> = CREATORS
        .iter()
        .map(|&(wallet, label)| (wallet, label, pda::creator_entry(&wallet.address(keys)).0))
        .collect();
    let prizes = prizes(keys, spec);
    let entries: Vec<Pubkey> = creators
        .iter()
        .map(|&(_, _, entry)| entry)
        .chain(
            prizes
                .iter()
                .map(|(kind, address, _)| pda::prize_entry(*kind, address).0),
        )
        .collect();
    let existing = owned(reader, &entries).await?;
    for (wallet, label, entry) in creators {
        if !existing.contains_key(&entry) {
            let landed = send(
                reader,
                &admin,
                creator_add(admin.pubkey(), wallet.address(keys), padded(label)),
            )
            .await?;
            event!(landed, CreatorAdded)?;
            println!("creator_add: {}  {}", wallet.label(), landed.signature);
        }
    }
    for (kind, address, name) in prizes {
        if !existing.contains_key(&pda::prize_entry(kind, &address).0) {
            let landed = send(reader, &admin, allowlist_add(admin.pubkey(), kind, address)).await?;
            event!(landed, PrizeAllowlisted)?;
            println!("allowlist_add: {name}  {}", landed.signature);
        }
    }

    let config = read_config(reader).await?.context("Config is gone")?;
    if config.authority != admin.pubkey() || !update(&settings_of(&config), &wanted).1.is_empty() {
        bail!("Config still isn't the fixture set's");
    }
    println!(
        "The program's Config is the fixture set's, with the admin wallet {} as its authority.",
        admin.pubkey()
    );
    Ok(())
}

/// The settings `config` has.
fn settings_of(config: &Config) -> ConfigSettings {
    ConfigSettings {
        paused: config.paused,
        membership_rules: config.membership_rules,
        entry_cap: config.entry_cap,
        full_gang_bonus: config.full_gang_bonus,
        min_duration: config.min_duration,
        max_duration: config.max_duration,
    }
}

/// What `update_config` takes to turn `current` into `wanted`, and the
/// names of the settings it changes: none when they are the same.
fn update(current: &ConfigSettings, wanted: &ConfigSettings) -> (ConfigUpdate, Vec<&'static str>) {
    fn changed<T: AnchorSerialize + Copy>(
        name: &'static str,
        current: &T,
        wanted: &T,
        changes: &mut Vec<&'static str>,
    ) -> Option<T> {
        (!same(current, wanted)).then(|| {
            changes.push(name);
            *wanted
        })
    }
    let mut changes = Vec::new();
    let update = ConfigUpdate {
        paused: changed("paused", &current.paused, &wanted.paused, &mut changes),
        membership_rules: changed(
            "membership_rules",
            &current.membership_rules,
            &wanted.membership_rules,
            &mut changes,
        ),
        entry_cap: changed(
            "entry_cap",
            &current.entry_cap,
            &wanted.entry_cap,
            &mut changes,
        ),
        full_gang_bonus: changed(
            "full_gang_bonus",
            &current.full_gang_bonus,
            &wanted.full_gang_bonus,
            &mut changes,
        ),
        min_duration: changed(
            "min_duration",
            &current.min_duration,
            &wanted.min_duration,
            &mut changes,
        ),
        max_duration: changed(
            "max_duration",
            &current.max_duration,
            &wanted.max_duration,
            &mut changes,
        ),
    };
    (update, changes)
}

/// Whether two values of the client's types are the same: the generated
/// types compare no other way than by their Borsh.
pub fn same<T: AnchorSerialize>(one: &T, other: &T) -> bool {
    bytes(one) == bytes(other)
}

fn bytes<T: AnchorSerialize>(value: &T) -> Vec<u8> {
    let mut bytes = Vec::new();
    value
        .serialize(&mut bytes)
        .unwrap_or_else(|err| unreachable!("Borsh into a Vec: {err}"));
    bytes
}

/// The program's upgrade authority, from its ProgramData account: `None`
/// for a program that can no longer be upgraded.
async fn program_upgrade_authority(chain: &Chain) -> Result<Option<Pubkey>> {
    let address = pda::program_data().0;
    let account = chain
        .accounts(&[address])
        .await?
        .remove(&address)
        .context("the raffles program isn't deployed on this cluster")?;
    // The loader's ProgramData: its variant as a u32, the slot of the last
    // deploy, then the authority as an option.
    match account.data.get(12..45) {
        Some([1, authority @ ..]) => Ok(Some(Pubkey::new_from_array(
            authority
                .try_into()
                .context("a ProgramData account cut short")?,
        ))),
        Some([0, ..]) => Ok(None),
        _ => bail!("{address} isn't the program's ProgramData"),
    }
}

/// The accounts at `addresses` that are the program's. Anybody can send
/// lamports to an address before the program has an account there: that leaves
/// an account of the system program's, over which the program still creates its
/// own. What the program owns at an address derived for a kind of account is
/// that kind of account.
pub async fn owned(chain: &Chain, addresses: &[Pubkey]) -> Result<HashMap<Pubkey, Account>> {
    let mut accounts = chain.accounts(addresses).await?;
    accounts.retain(|_, account| account.owner == ID);
    Ok(accounts)
}

/// `Config`, or `None` before `init_config`.
pub async fn read_config(chain: &Chain) -> Result<Option<Config>> {
    let address = pda::config().0;
    owned(chain, &[address])
        .await?
        .remove(&address)
        .map(|account| {
            Config::try_deserialize(&mut account.data.as_slice())
                .map_err(|err| anyhow!("{address} isn't the program's Config: {err}"))
        })
        .transpose()
}

/// The raffle at `address`, or `None` while there is none: before its
/// create, and after its close.
pub async fn read_raffle(chain: &Chain, address: &Pubkey) -> Result<Option<Raffle>> {
    owned(chain, &[*address])
        .await?
        .remove(address)
        .map(|account| {
            Raffle::try_deserialize(&mut account.data.as_slice())
                .map_err(|err| anyhow!("{address} isn't a raffle: {err}"))
        })
        .transpose()
}

/// An entry account of a raffle: a wallet's position, or an NFT's receipt.
pub struct EntryAccount {
    pub address: Pubkey,
    /// The wallet that paid its rent, which its close refunds.
    pub wallet: Pubkey,
    pub entry: Entry,
}

/// What an entry account holds.
pub enum Entry {
    /// A wallet's position: its entries, as ranges.
    Position(EntryPosition),
    /// The receipt of an NFT that the wallet entered.
    Receipt { nft: Pubkey },
}

/// The raffle's entry accounts, its positions first: the program's accounts
/// with the raffle at offset 9, told apart by their discriminators.
pub async fn entry_accounts(chain: &Chain, raffle: &Pubkey) -> Result<Vec<EntryAccount>> {
    let key = |data: &[u8], at: usize| {
        data.get(at..at + 32)
            .and_then(|bytes| <[u8; 32]>::try_from(bytes).ok())
            .map(Pubkey::new_from_array)
    };
    let mut found = Vec::new();
    for (address, account) in chain
        .program_accounts(&ID, ENTRY_RAFFLE, raffle.as_ref())
        .await?
    {
        let data = account.data.as_slice();
        let entry = if data.starts_with(EntryPosition::DISCRIMINATOR) {
            Entry::Position(
                EntryPosition::try_deserialize(&mut &data[..])
                    .map_err(|err| anyhow!("{address} isn't a position: {err}"))?,
            )
        } else if data.starts_with(&RECEIPT_DISCRIMINATOR) {
            Entry::Receipt {
                nft: key(data, RECEIPT_NFT)
                    .with_context(|| format!("{address} is too short for a receipt"))?,
            }
        } else {
            continue;
        };
        found.push(EntryAccount {
            address,
            wallet: key(data, ENTRY_WALLET)
                .with_context(|| format!("{address} is too short for its wallet"))?,
            entry,
        });
    }
    found.sort_by_key(|account| {
        (
            matches!(account.entry, Entry::Receipt { .. }),
            account.address,
        )
    });
    Ok(found)
}

/// Whether `position` has a range that holds the entry `index`.
pub fn holds_entry(position: &EntryPosition, index: u32) -> bool {
    position
        .ranges
        .iter()
        .take(usize::from(position.range_count))
        .any(|range| {
            index
                .checked_sub(range.start)
                .is_some_and(|offset| offset < u32::from(range.count))
        })
}

/// Lands `instruction`, paid for and signed by `payer`, and reads it back
/// through `reader`, whose reads then come from its slot on.
pub async fn send(reader: &Chain, payer: &Keypair, instruction: Instruction) -> Result<Landed> {
    let signature = reader.paid_by(payer).send(&[instruction], &[]).await?;
    reader.landed(&signature).await
}

/// As `send`, for an instruction that holds only for a while: `build` makes it
/// anew for each attempt. Returns what the one that landed was made from too.
pub async fn send_built<T>(
    reader: &Chain,
    payer: &Keypair,
    build: impl AsyncFn() -> Result<(Instruction, T)>,
) -> Result<(Landed, T)> {
    let (signature, made_from) = reader
        .paid_by(payer)
        .send_built(&[], async || {
            let (instruction, made_from) = build().await?;
            Ok((vec![instruction], made_from))
        })
        .await?;
    Ok((reader.landed(&signature).await?, made_from))
}

/// The program's events in `landed`, in the order it emitted them: the
/// data of its inner instructions that start with the event tag, which the
/// client reads. An event the client doesn't know is an error: the program
/// on the cluster is a later one than the client.
pub fn events(landed: &Landed) -> Result<Vec<Event>> {
    landed
        .inner_instructions
        .iter()
        .filter(|(program, _)| *program == ID)
        .filter_map(|(_, data)| read_event(data))
        .map(|event| {
            event.map_err(|err| {
                anyhow!(
                    "{} emitted an event this client doesn't know: {err}",
                    landed.signature
                )
            })
        })
        .collect()
}

/// The one event of `landed` that `pick` takes, which `name` names.
pub fn one_event<T>(
    landed: &Landed,
    name: &str,
    pick: impl FnMut(Event) -> Option<T>,
) -> Result<T> {
    let mut found: Vec<T> = events(landed)?.into_iter().filter_map(pick).collect();
    match (found.pop(), found.is_empty()) {
        (Some(event), true) => Ok(event),
        (Some(_), false) => bail!("{} emitted more than one {name}", landed.signature),
        (None, _) => bail!("{} emitted no {name}", landed.signature),
    }
}

/// The one event of a kind that a landed transaction emitted, such as
/// `event!(landed, WinnerDrawn)`.
macro_rules! event {
    ($landed:expr, $name:ident) => {
        $crate::program::one_event(&$landed, stringify!($name), |event| match event {
            raffles_client::parsers::Event::$name(event) => Some(event),
            _ => None,
        })
    };
}
pub(crate) use event;

/// One of the program's instructions, from the client's accounts and
/// arguments.
fn instruction(accounts: &impl ToAccountMetas, args: &impl InstructionData) -> Instruction {
    Instruction::new_with_bytes(ID, &args.data(), accounts.to_account_metas(None))
}

const SYSTEM_PROGRAM: Pubkey = solana_system_interface::program::ID;
const TOKEN_PROGRAM: Pubkey = spl_token_interface::ID;
const ASSOCIATED_TOKEN_PROGRAM: Pubkey = spl_associated_token_account_interface::program::ID;

fn event_authority() -> Pubkey {
    pda::event_authority().0
}

pub fn init_config(authority: Pubkey, settings: ConfigSettings) -> Instruction {
    instruction(
        &client::accounts::InitConfig {
            authority,
            config: pda::config().0,
            program_data: pda::program_data().0,
            system_program: SYSTEM_PROGRAM,
            event_authority: event_authority(),
            program: ID,
        },
        &client::args::InitConfig { settings },
    )
}

pub fn set_authority(authority: Pubkey, new_authority: Pubkey) -> Instruction {
    instruction(
        &client::accounts::SetAuthority {
            authority,
            config: pda::config().0,
            event_authority: event_authority(),
            program: ID,
        },
        &client::args::SetAuthority { new_authority },
    )
}

pub fn accept_authority(new_authority: Pubkey) -> Instruction {
    instruction(
        &client::accounts::AcceptAuthority {
            new_authority,
            config: pda::config().0,
            event_authority: event_authority(),
            program: ID,
        },
        &client::args::AcceptAuthority {},
    )
}

pub fn update_config(authority: Pubkey, update: ConfigUpdate) -> Instruction {
    instruction(
        &client::accounts::UpdateConfig {
            authority,
            config: pda::config().0,
            event_authority: event_authority(),
            program: ID,
        },
        &client::args::UpdateConfig { update },
    )
}

pub fn creator_add(authority: Pubkey, wallet: Pubkey, label: [u8; 32]) -> Instruction {
    instruction(
        &client::accounts::CreatorAdd {
            authority,
            config: pda::config().0,
            creator_entry: pda::creator_entry(&wallet).0,
            system_program: SYSTEM_PROGRAM,
            event_authority: event_authority(),
            program: ID,
        },
        &client::args::CreatorAdd { wallet, label },
    )
}

pub fn allowlist_add(authority: Pubkey, kind: u8, address: Pubkey) -> Instruction {
    instruction(
        &client::accounts::AllowlistAdd {
            authority,
            config: pda::config().0,
            prize_entry: pda::prize_entry(kind, &address).0,
            prize: address,
            system_program: SYSTEM_PROGRAM,
            event_authority: event_authority(),
            program: ID,
        },
        &client::args::AllowlistAdd { kind, address },
    )
}

/// A raffle of a token prize, which a registered creator creates: the
/// prize's entry admits it by its mint, so the create reads no metadata.
pub fn create_raffle(
    creator: Pubkey,
    nonce: u64,
    prize_mint: Pubkey,
    prize_amount: u64,
    terms: raffles_client::types::RaffleTerms,
) -> Instruction {
    let raffle = pda::raffle(&creator, nonce).0;
    instruction(
        &client::accounts::CreateRaffle {
            creator,
            config: pda::config().0,
            creator_entry: Some(pda::creator_entry(&creator).0),
            prize_entry: pda::prize_entry(PRIZE_MINT, &prize_mint).0,
            raffle,
            vault: pda::vault(&raffle).0,
            prize_mint,
            prize_metadata: None,
            creator_token: pda::token_account(&creator, &prize_mint).0,
            escrow: pda::token_escrow(&raffle, &prize_mint).0,
            token_program: TOKEN_PROGRAM,
            associated_token_program: ASSOCIATED_TOKEN_PROGRAM,
            system_program: SYSTEM_PROGRAM,
            event_authority: event_authority(),
            program: ID,
        },
        &client::args::CreateRaffle {
            nonce,
            prize_amount,
            terms,
        },
    )
}

/// An NFT that a claim enters: the place of its rule among the raffle's
/// three, the NFT itself, which its receipt derives from, and its accounts
/// that the claim takes.
pub struct Nft {
    pub rule_index: u8,
    pub nft: Pubkey,
    pub accounts: Vec<Pubkey>,
}

impl Nft {
    /// A Token Metadata pig: the holder's token account, then the mint's
    /// metadata.
    pub fn token(rule_index: u8, holder: &Pubkey, mint: &Pubkey) -> Self {
        Self {
            rule_index,
            nft: *mint,
            accounts: vec![
                pda::token_account(holder, mint).0,
                pda::token_metadata(mint).0,
            ],
        }
    }

    /// A Core pig: the asset alone.
    pub fn asset(rule_index: u8, asset: &Pubkey) -> Self {
        Self {
            rule_index,
            nft: *asset,
            accounts: vec![*asset],
        }
    }
}

/// `wallet`'s claim of `nfts` in `raffle`: each NFT's accounts after the
/// instruction's own, then its receipt, writable.
pub fn claim_entries(wallet: Pubkey, raffle: Pubkey, nfts: &[Nft]) -> Instruction {
    let mut claim = instruction(
        &client::accounts::ClaimEntries {
            wallet,
            config: pda::config().0,
            raffle,
            entry_position: pda::entry_position(&raffle, &wallet).0,
            system_program: SYSTEM_PROGRAM,
            event_authority: event_authority(),
            program: ID,
        },
        &client::args::ClaimEntries {
            rule_indexes: nfts.iter().map(|nft| nft.rule_index).collect(),
        },
    );
    for nft in nfts {
        claim.accounts.extend(
            nft.accounts
                .iter()
                .map(|&address| AccountMeta::new_readonly(address, false)),
        );
        claim.accounts.push(AccountMeta::new(
            pda::entry_receipt(&raffle, &nft.nft).0,
            false,
        ));
    }
    claim
}

/// A draw request for `raffle`, for the seed of `slot`'s hash. A later
/// request names the latest one's seed as `previous`.
pub fn request_draw(
    raffle: Pubkey,
    slot: u64,
    seed: &[u8; 32],
    vrf_treasury: Pubkey,
    previous: Option<&[u8; 32]>,
) -> Instruction {
    instruction(
        &client::accounts::RequestDraw {
            config: pda::config().0,
            raffle,
            vault: pda::vault(&raffle).0,
            slot_hashes: crate::chain::SLOT_HASHES_SYSVAR,
            vrf_network_state: pda::vrf_network_state().0,
            vrf_treasury,
            vrf_previous_request: previous.map(|seed| pda::vrf_request(seed).0),
            vrf_request: pda::vrf_request(seed).0,
            vrf_program: orao_solana_vrf::ID,
            system_program: SYSTEM_PROGRAM,
            event_authority: event_authority(),
            program: ID,
        },
        &client::args::RequestDraw { slot },
    )
}

/// The record of `raffle`'s winner: ORAO's answer to its seed, and the
/// position that holds the winning entry.
pub fn fulfill_draw(raffle: Pubkey, seed: &[u8; 32], entry_position: Pubkey) -> Instruction {
    instruction(
        &client::accounts::FulfillDraw {
            raffle,
            vrf_request: pda::vrf_request(seed).0,
            entry_position,
            event_authority: event_authority(),
            program: ID,
        },
        &client::args::FulfillDraw {},
    )
}

/// The winner's claim of a token prize, into its associated token account.
pub fn claim_prize(winner: Pubkey, raffle: Pubkey, prize_mint: Pubkey) -> Instruction {
    instruction(
        &client::accounts::ClaimPrize {
            winner,
            raffle,
            prize_mint,
            escrow: pda::token_escrow(&raffle, &prize_mint).0,
            winner_token: pda::token_account(&winner, &prize_mint).0,
            token_program: TOKEN_PROGRAM,
            associated_token_program: ASSOCIATED_TOKEN_PROGRAM,
            system_program: SYSTEM_PROGRAM,
            event_authority: event_authority(),
            program: ID,
        },
        &client::args::ClaimPrize {},
    )
}

/// The return of a token prize that has no winner to the raffle's creator,
/// which anybody asks for.
pub fn reclaim_prize(
    caller: Pubkey,
    raffle: Pubkey,
    creator: Pubkey,
    prize_mint: Pubkey,
) -> Instruction {
    instruction(
        &client::accounts::ReclaimPrize {
            caller,
            raffle,
            creator,
            prize_mint,
            escrow: pda::token_escrow(&raffle, &prize_mint).0,
            creator_token: pda::token_account(&creator, &prize_mint).0,
            token_program: TOKEN_PROGRAM,
            associated_token_program: ASSOCIATED_TOKEN_PROGRAM,
            system_program: SYSTEM_PROGRAM,
            event_authority: event_authority(),
            program: ID,
        },
        &client::args::ReclaimPrize {},
    )
}

/// The close of `entries`, each followed by its wallet, both writable.
pub fn close_entry_accounts(raffle: Pubkey, entries: &[&EntryAccount]) -> Instruction {
    let mut close = instruction(
        &client::accounts::CloseEntryAccounts {
            raffle,
            event_authority: event_authority(),
            program: ID,
        },
        &client::args::CloseEntryAccounts {},
    );
    for entry in entries {
        close.accounts.push(AccountMeta::new(entry.address, false));
        close.accounts.push(AccountMeta::new(entry.wallet, false));
    }
    close
}

/// The close of a token prize's raffle, with its escrow and its vault.
pub fn close_raffle(raffle: Pubkey, creator: Pubkey, prize_mint: Pubkey) -> Instruction {
    instruction(
        &client::accounts::CloseRaffle {
            raffle,
            creator,
            vault: pda::vault(&raffle).0,
            prize_mint,
            escrow: pda::token_escrow(&raffle, &prize_mint).0,
            token_program: TOKEN_PROGRAM,
            system_program: SYSTEM_PROGRAM,
            event_authority: event_authority(),
            program: ID,
        },
        &client::args::CloseRaffle {},
    )
}

#[cfg(test)]
mod tests {
    use {
        super::*,
        crate::{output, Cluster},
        raffles_client::types::EntryRange,
        serde_json::{json, Value},
        solana_rpc_client::mock_sender::MocksMap,
        solana_rpc_client_api::request::RpcRequest,
    };

    /// `config` sets the rules that the manifest gives the indexer and the
    /// tests.
    #[test]
    fn the_config_has_the_manifests_membership_rules() {
        let keys = Keys::localnet();
        let manifest = output::manifest(Cluster::Localnet, &keys, &Spec::new());
        let rules: Vec<Value> = membership_rules(&keys)
            .iter()
            .enumerate()
            .map(|(slot, rule)| {
                let symbol = String::from_utf8(rule.symbol.to_vec()).unwrap();
                let symbol = symbol.trim_end_matches('\0');
                let core = rule.kind == CORE_COLLECTION;
                json!({
                    "slot": slot,
                    "kind": rule.kind,
                    "address": rule.address.to_string(),
                    "update_authority": (!core).then(|| rule.update_authority.to_string()),
                    "symbol": (!core).then_some(symbol),
                })
            })
            .collect();
        let listed: Vec<Value> = manifest["membership_rules"]
            .as_array()
            .unwrap()
            .iter()
            .map(|rule| {
                let mut rule = rule.clone();
                rule.as_object_mut().unwrap().remove("collection");
                rule
            })
            .collect();
        assert_eq!(rules, listed);
    }

    #[test]
    fn an_update_names_what_differs_and_nothing_else() {
        let keys = Keys::localnet();
        let wanted = settings(&keys);
        let (_, changes) = update(&wanted, &wanted);
        assert!(changes.is_empty());

        let mut current = settings(&keys);
        current.paused = true;
        current.min_duration = 3_600;
        current.membership_rules[2].address = Pubkey::new_from_array([9; 32]);
        let (update, changes) = update(&current, &wanted);
        assert_eq!(changes, ["paused", "membership_rules", "min_duration"]);
        assert_eq!(update.paused, Some(false));
        assert_eq!(update.min_duration, Some(MIN_DURATION));
        assert_eq!(
            update.membership_rules.map(|rules| bytes(&rules)),
            Some(bytes(&wanted.membership_rules))
        );
        assert!(update.entry_cap.is_none());
        assert!(update.full_gang_bonus.is_none());
        assert!(update.max_duration.is_none());
    }

    /// Somebody sent lamports to the first address: `config` still has to
    /// register the creator there, and `read_config` to find no Config.
    #[tokio::test]
    async fn an_address_that_only_has_lamports_is_not_the_programs() -> Result<()> {
        let account = |owner: &Pubkey| {
            json!({
                "lamports": 1_000_000,
                "data": ["", "base64"],
                "owner": owner.to_string(),
                "executable": false,
                "rentEpoch": 0,
                "space": 0,
            })
        };
        let accounts = |accounts: Value| json!({ "context": { "slot": 1 }, "value": accounts });
        let mut mocks = MocksMap::default();
        mocks.insert(
            RpcRequest::GetMultipleAccounts,
            accounts(json!([account(&SYSTEM_PROGRAM), account(&ID), null])),
        );
        mocks.insert(
            RpcRequest::GetMultipleAccounts,
            accounts(json!([account(&SYSTEM_PROGRAM)])),
        );
        let chain = Chain::mock(mocks, None);
        let addresses = [1, 2, 3].map(|byte| Pubkey::new_from_array([byte; 32]));
        let found = owned(&chain, &addresses).await?;
        assert_eq!(found.keys().collect::<Vec<_>>(), [&addresses[1]]);
        assert!(read_config(&chain).await?.is_none());
        Ok(())
    }

    #[test]
    fn the_receipt_discriminator_is_anchors() {
        let hash = solana_sha256_hasher::hashv(&[b"account:EntryReceipt"]).to_bytes();
        assert_eq!(RECEIPT_DISCRIMINATOR, hash[..8]);
    }

    #[test]
    fn a_position_holds_the_entries_of_its_ranges() {
        let mut ranges = [EntryRange { start: 0, count: 0 }; 11];
        ranges[0] = EntryRange { start: 2, count: 3 };
        ranges[1] = EntryRange { start: 9, count: 1 };
        // Past `range_count`: not the position's.
        ranges[2] = EntryRange {
            start: 20,
            count: 5,
        };
        let position = EntryPosition {
            bump: 255,
            raffle: Pubkey::new_from_array([1; 32]),
            wallet: Pubkey::new_from_array([2; 32]),
            entries_claimed: 4,
            collections_seen: 1,
            bonus_awarded: false,
            range_count: 2,
            ranges,
        };
        let held: Vec<u32> = (0..30)
            .filter(|&index| holds_entry(&position, index))
            .collect();
        assert_eq!(held, [2, 3, 4, 9]);
    }

    /// A claim's accounts: the instruction's own, then each NFT's, then its
    /// receipt, as the program reads them.
    #[test]
    fn a_claim_appends_each_nfts_accounts_and_receipt() {
        let (wallet, raffle) = (Pubkey::new_unique(), Pubkey::new_unique());
        let (mint, asset) = (Pubkey::new_unique(), Pubkey::new_unique());
        let claim = claim_entries(
            wallet,
            raffle,
            &[Nft::token(0, &wallet, &mint), Nft::asset(2, &asset)],
        );
        let own = claim.accounts.len() - 5;
        let tail: Vec<(Pubkey, bool)> = claim.accounts[own..]
            .iter()
            .map(|meta| (meta.pubkey, meta.is_writable))
            .collect();
        assert_eq!(
            tail,
            [
                (pda::token_account(&wallet, &mint).0, false),
                (pda::token_metadata(&mint).0, false),
                (pda::entry_receipt(&raffle, &mint).0, true),
                (asset, false),
                (pda::entry_receipt(&raffle, &asset).0, true),
            ]
        );
        assert_eq!(claim.accounts[0].pubkey, wallet);
        assert!(claim.accounts[0].is_signer);
    }
}
