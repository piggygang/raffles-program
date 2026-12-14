use {
    anchor_lang::{
        prelude::{Clock, ProgramData, Pubkey, SlotHashes},
        solana_program::{
            instruction::{error::InstructionError, AccountMeta, Instruction},
            program_pack::Pack,
            system_program,
            sysvar::SysvarId,
        },
        AccountDeserialize, AccountSerialize, AnchorDeserialize, Discriminator, Event,
        InstructionData, ToAccountMetas,
    },
    anchor_spl::{
        associated_token::{self, get_associated_token_address},
        metadata::mpl_token_metadata,
        token::spl_token,
    },
    base64::{engine::general_purpose::STANDARD as BASE64, Engine},
    litesvm::{
        types::{FailedTransactionMetadata, TransactionMetadata},
        LiteSVM,
    },
    raffles::{
        constants::{
            DRAW_FEE_REQUESTS, MAX_DESCRIPTION_LEN, MAX_RULES_URI_LEN, MAX_TITLE_LEN, PROGRAM_DATA,
            VRF_REQUEST_FEE_LAMPORTS, VRF_REQUEST_SPACE,
        },
        state::{
            Config, ConfigSettings, ConfigUpdate, CreatorEntry, EntryPosition, EntryReceipt,
            MembershipRule, PrizeEntry, PrizeKind, Raffle, RaffleTerms, RuleKind,
        },
    },
    raffles_client::{pda, EVENT_TAG},
    solana_account::Account,
    solana_keypair::Keypair,
    solana_message::{Message, VersionedMessage},
    solana_signer::Signer,
    solana_transaction::{versioned::VersionedTransaction, TransactionError},
    std::{
        collections::BTreeMap,
        sync::{Arc, Mutex},
    },
};

/// Written by `anchor build`; the tests never build the program themselves.
const RAFFLES_SO: &str = concat!(env!("CARGO_TARGET_TMPDIR"), "/../deploy/raffles.so");
/// The accounts that `scripts/dump-fixtures.sh` and
/// `scripts/dump-orao-fixtures.sh` wrote, and the programs of other projects
/// that `scripts/fetch-programs.sh` fetched.
pub const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures");

/// Loads `file`, a program of another project among the fixtures, at `id`.
/// The repository doesn't commit those: `scripts/fetch-programs.sh` dumps
/// each from the cluster that runs it, and `programs.json` pins its address
/// and the SHA-256 of the build that the tests were written against. A
/// program that isn't there, or is another build, fails the test with what
/// to run. A run checks each program once: hashing it again for every test,
/// unoptimized, would cost the suite seconds.
pub fn load_program(svm: &mut LiteSVM, id: Pubkey, file: &'static str) {
    type Checked = BTreeMap<(Pubkey, &'static str), Arc<[u8]>>;
    static CHECKED: Mutex<Checked> = Mutex::new(BTreeMap::new());
    // No test panics holding the lock: one that did would fail all the others.
    let checked = CHECKED.lock().unwrap().get(&(id, file)).cloned();
    let program = checked.unwrap_or_else(|| {
        let program: Arc<[u8]> = pinned_program(id, file).into();
        CHECKED
            .lock()
            .unwrap()
            .insert((id, file), Arc::clone(&program));
        program
    });
    svm.add_program(id, &program)
        .unwrap_or_else(|err| panic!("loading {file}: {err}"));
}

/// The bytes of `file`, once they are the build that `programs.json` pins at
/// `id`.
fn pinned_program(id: Pubkey, file: &str) -> Vec<u8> {
    let pins = std::fs::read_to_string(format!("{FIXTURES}/programs.json")).unwrap();
    let pins: serde_json::Value = serde_json::from_str(&pins).unwrap();
    let pin = &pins[file];
    assert!(pin.is_object(), "programs.json pins no {file}");
    assert_eq!(
        pin["program"].as_str(),
        Some(id.to_string().as_str()),
        "programs.json pins {file} at another address"
    );

    let path = format!("{FIXTURES}/{file}");
    let program = std::fs::read(&path)
        .unwrap_or_else(|err| panic!("reading {path} ({err}); run scripts/fetch-programs.sh"));
    let sha256: String = solana_sha256_hasher::hash(&program)
        .to_bytes()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    assert_eq!(
        Some(sha256.as_str()),
        pin["sha256"].as_str(),
        "{path} isn't the build that programs.json pins; run scripts/fetch-programs.sh"
    );
    program
}

/// A mainnet account among the fixtures, `{name}.json`, as
/// `scripts/dump-fixtures.sh` wrote it with `solana account --output json`:
/// its address there, and the account.
pub fn fixture_account(name: &str) -> (Pubkey, Account) {
    dumped_account(&format!("{FIXTURES}/{name}.json"))
}

/// The account in the file at `path`, in the form `solana account --output
/// json` writes one: its address on the cluster it was read from, and the
/// account.
pub fn dumped_account(path: &str) -> (Pubkey, Account) {
    let json = std::fs::read_to_string(path).unwrap_or_else(|err| panic!("reading {path}: {err}"));
    let json: serde_json::Value = serde_json::from_str(&json).unwrap();
    let account = &json["account"];
    let data = BASE64.decode(account["data"][0].as_str().unwrap()).unwrap();
    (
        json["pubkey"].as_str().unwrap().parse().unwrap(),
        Account {
            lamports: account["lamports"].as_u64().unwrap(),
            data,
            owner: account["owner"].as_str().unwrap().parse().unwrap(),
            executable: account["executable"].as_bool().unwrap(),
            rent_epoch: account["rentEpoch"].as_u64().unwrap(),
        },
    )
}

pub const LAMPORTS_PER_SOL: u64 = 1_000_000_000;

/// The most bytes a cluster takes as one transaction: what fits a packet.
/// `Test::try_send` holds every transaction of the tests to it.
pub const MAX_TRANSACTION_BYTES: usize = 1232;

/// What `find_program_address` costs for every address it tries after the
/// first: it tries the bump 255 first, and half of all addresses need a
/// further try. A transaction's compute therefore varies from one run of a
/// test to the next, with the keys the run made. A test that holds compute
/// to a figure takes these units out first, by the bumps of the addresses
/// that the transaction searched for.
pub const UNITS_PER_TRY: u64 = 1_500;

/// The upgradeable loader's ProgramData account starts with this many bytes:
/// the variant, the slot of the last deploy and the upgrade authority. The
/// program's bytes follow.
const PROGRAM_DATA_HEADER: usize = 45;

/// A fresh LiteSVM with the raffles program at its declared address, the
/// Metaplex programs, a funded payer, and a deployer that holds the program's
/// upgrade authority.
pub struct Test {
    pub svm: LiteSVM,
    /// Pays every transaction's fee, and signs each one.
    pub payer: Keypair,
    /// The program's upgrade authority, as a deploy leaves it: the one key
    /// `init_config` takes.
    pub deployer: Keypair,
}

impl Test {
    pub fn new() -> Self {
        let mut svm = LiteSVM::new();
        svm.add_program_from_file(raffles::ID, RAFFLES_SO)
            .unwrap_or_else(|err| panic!("loading {RAFFLES_SO} ({err}); run `anchor build` first"));
        load_program(&mut svm, mpl_token_metadata::ID, "mpl_token_metadata.so");
        load_program(&mut svm, mpl_core::ID, "mpl_core.so");

        let (payer, deployer) = (Keypair::new(), Keypair::new());
        for key in [&payer, &deployer] {
            svm.airdrop(&key.pubkey(), 10 * LAMPORTS_PER_SOL).unwrap();
        }
        let mut test = Self {
            svm,
            payer,
            deployer,
        };
        test.set_upgrade_authority(Some(test.deployer.pubkey()));
        test
    }

    /// Makes `authority` the program's upgrade authority, or the program
    /// immutable with `None`. LiteSVM loads a program under the upgradeable
    /// loader without an authority; a deploy leaves the deployer's.
    pub fn set_upgrade_authority(&mut self, authority: Option<Pubkey>) {
        let mut account = self.svm.get_account(&PROGRAM_DATA).unwrap();
        // `UpgradeableLoaderState::ProgramData`, as bincode writes it: the
        // variant's index, the slot, then the authority as an option.
        let mut header = [0; PROGRAM_DATA_HEADER];
        header[..4].copy_from_slice(&3_u32.to_le_bytes());
        header[4..12].copy_from_slice(&account.data[4..12]);
        if let Some(authority) = authority {
            header[12] = 1;
            header[13..].copy_from_slice(authority.as_ref());
        }
        account.data[..PROGRAM_DATA_HEADER].copy_from_slice(&header);
        self.svm.set_account(PROGRAM_DATA, account).unwrap();

        // The program reads the account the way this does.
        let account = self.svm.get_account(&PROGRAM_DATA).unwrap();
        let program_data = ProgramData::try_deserialize(&mut account.data.as_slice()).unwrap();
        assert_eq!(program_data.upgrade_authority_address, authority);
    }

    /// Sends `instructions` paid for by the payer and also signed by
    /// `signers`. Panics with the program logs if the transaction fails.
    pub fn send(&mut self, instructions: &[Instruction], signers: &[&Keypair]) -> Sent {
        self.try_send(instructions, signers)
            .unwrap_or_else(|failed| panic!("{}\n{}", failed.err, failed.meta.pretty_logs()))
    }

    /// `send`, for a transaction that may fail: the error comes back with the
    /// logs. It is boxed, because LiteSVM's is a few hundred bytes.
    pub fn try_send(
        &mut self,
        instructions: &[Instruction],
        signers: &[&Keypair],
    ) -> Result<Sent, Box<FailedTransactionMetadata>> {
        // A fresh blockhash, so that a test can send the same transaction
        // twice: the second would otherwise be the first one again.
        self.svm.expire_blockhash();
        let message = Message::new_with_blockhash(
            instructions,
            Some(&self.payer.pubkey()),
            &self.svm.latest_blockhash(),
        );
        let account_keys = message.account_keys.clone();
        // The payer signs once, also where a caller names it among `signers`:
        // a helper that takes whoever has to sign may be given the payer.
        let payer = self.payer.pubkey();
        let signers: Vec<&Keypair> = std::iter::once(&self.payer)
            .chain(
                signers
                    .iter()
                    .copied()
                    .filter(|signer| signer.pubkey() != payer),
            )
            .collect();
        // LiteSVM takes a transaction of any size, and a cluster doesn't.
        let bytes = wire_size(&message);
        assert!(
            bytes <= MAX_TRANSACTION_BYTES,
            "a transaction of {bytes} bytes: a cluster takes {MAX_TRANSACTION_BYTES}"
        );
        let transaction =
            VersionedTransaction::try_new(VersionedMessage::Legacy(message), &signers).unwrap();
        match self.svm.send_transaction(transaction) {
            Ok(meta) => Ok(Sent { meta, account_keys }),
            Err(failed) => Err(Box::new(failed)),
        }
    }

    /// `try_send` for a transaction that has to fail, with the program error
    /// it failed with: the number of a `RaffleError` or of one of Anchor's.
    pub fn send_err(&mut self, instructions: &[Instruction], signers: &[&Keypair]) -> u32 {
        match self.try_send(instructions, signers) {
            Ok(sent) => panic!("the transaction went through:\n{}", sent.meta.pretty_logs()),
            Err(failed) => custom_error(&failed),
        }
    }

    /// The program's account at `address`, or `None` while the program has
    /// none there: the address may hold lamports that someone sent, and no
    /// account of ours.
    fn account<T: AccountDeserialize>(&self, address: &Pubkey) -> Option<T> {
        let account = self.svm.get_account(address)?;
        (account.owner == raffles::ID)
            .then(|| T::try_deserialize(&mut account.data.as_slice()).unwrap())
    }

    /// `Config`, or `None` before `init_config`.
    pub fn try_config(&self) -> Option<Config> {
        self.account(&pda::config().0)
    }

    pub fn config(&self) -> Config {
        self.try_config().expect("no Config: init_config first")
    }

    /// The Creator Registry's entry for `wallet`, or `None` when it has none.
    pub fn creator_entry(&self, wallet: &Pubkey) -> Option<CreatorEntry> {
        self.account(&pda::creator_entry(wallet).0)
    }

    /// The Prize Allowlist's entry for `kind` and `address`, or `None` when
    /// it has none.
    pub fn prize_entry(&self, kind: PrizeKind, address: &Pubkey) -> Option<PrizeEntry> {
        self.account(&pda::prize_entry(kind.into(), address).0)
    }

    /// The raffle at `address`, or `None` when there is none.
    pub fn raffle(&self, address: &Pubkey) -> Option<Raffle> {
        self.account(address)
    }

    /// The position of `wallet` in `raffle`, or `None` while it has none.
    pub fn entry_position(&self, raffle: &Pubkey, wallet: &Pubkey) -> Option<EntryPosition> {
        self.account(&pda::entry_position(raffle, wallet).0)
    }

    /// The receipt of `nft` in `raffle`, or `None` while it has none.
    pub fn entry_receipt(&self, raffle: &Pubkey, nft: &Pubkey) -> Option<EntryReceipt> {
        self.account(&pda::entry_receipt(raffle, nft).0)
    }

    /// The token account at `address` as the Token program holds it, or
    /// `None` when it holds none there.
    pub fn token_account(&self, address: &Pubkey) -> Option<spl_token::state::Account> {
        let account = self.svm.get_account(address)?;
        (account.owner == spl_token::ID)
            .then(|| spl_token::state::Account::unpack(&account.data).unwrap())
    }

    /// The tokens in the token account at `address`: none without one.
    pub fn tokens(&self, address: &Pubkey) -> u64 {
        self.token_account(address)
            .map_or(0, |account| account.amount)
    }

    pub fn lamports(&self, address: &Pubkey) -> u64 {
        self.svm
            .get_account(address)
            .map_or(0, |account| account.lamports)
    }

    /// A funded key that holds no authority of any kind.
    pub fn stranger(&mut self) -> Keypair {
        let key = Keypair::new();
        self.svm.airdrop(&key.pubkey(), LAMPORTS_PER_SOL).unwrap();
        key
    }

    /// Sets the cluster time, which an entry records when it is added, and
    /// which a raffle's end is counted from.
    pub fn set_time(&mut self, unix_timestamp: i64) {
        let mut clock: Clock = self.svm.get_sysvar();
        clock.unix_timestamp = unix_timestamp;
        self.svm.set_sysvar(&clock);
    }

    /// The cluster time: zero until a test sets it.
    pub fn now(&self) -> i64 {
        self.svm.get_sysvar::<Clock>().unix_timestamp
    }

    /// The slot that a transaction sent now runs in.
    pub fn slot(&self) -> u64 {
        self.svm.get_sysvar::<Clock>().slot
    }

    /// Runs the chain on by `blocks` blocks, as a cluster makes them: each
    /// ends its slot with a hash, which the SlotHashes sysvar has from the
    /// next slot on, for as long as it is one of the 512 newest. The cluster
    /// time stays where it is: a test sets that by itself.
    ///
    /// LiteSVM makes no blocks. Its sysvar starts with one entry, for the
    /// very slot a transaction runs in, which no cluster's has: the first
    /// block here replaces it.
    pub fn make_blocks(&mut self, blocks: u64) {
        self.make_blocks_with_skips(blocks, 0);
    }

    /// `make_blocks`, on a chain whose leaders miss slots: after each block
    /// `skipped` slots pass in which none is made, and which have no hash.
    pub fn make_blocks_with_skips(&mut self, blocks: u64, skipped: u64) {
        let mut slot_hashes: SlotHashes = self.svm.get_sysvar();
        let mut clock: Clock = self.svm.get_sysvar();
        for _ in 0..blocks {
            // A hash of its own for every block.
            let hash = solana_sha256_hasher::hashv(&[b"block", &clock.slot.to_le_bytes()]);
            slot_hashes.add(clock.slot, hash);
            clock.slot += 1 + skipped;
        }
        self.svm.set_sysvar(&slot_hashes);
        self.svm.set_sysvar(&clock);
    }

    /// The slots that have a hash, from the newest down: what a client reads
    /// from the SlotHashes sysvar before it names one in `request_draw`.
    pub fn hashed_slots(&self) -> Vec<u64> {
        self.svm
            .get_sysvar::<SlotHashes>()
            .slot_hashes()
            .iter()
            .map(|(slot, _)| *slot)
            .collect()
    }

    /// The hash of `slot` as the SlotHashes sysvar has it, or `None` when it
    /// has none: the slot is too old, hasn't ended, or had no block.
    pub fn slot_hash(&self, slot: u64) -> Option<[u8; 32]> {
        self.svm
            .get_sysvar::<SlotHashes>()
            .get(&slot)
            .map(|hash| hash.to_bytes())
    }

    /// The draw fee a create moves into its raffle's vault at this VM's rent
    /// (docs/account-model.md, section 3): what three requests cost while
    /// all of them are pending, and the least the vault itself may hold.
    pub fn draw_fee(&self) -> u64 {
        let rent = |space| self.svm.minimum_balance_for_rent_exemption(space);
        u64::from(DRAW_FEE_REQUESTS)
            * (VRF_REQUEST_FEE_LAMPORTS + rent(usize::from(VRF_REQUEST_SPACE)))
            + rent(0)
    }

    /// An account of the program's, away from the config's seed, that reads
    /// as the config with `authority` as its authority and as the successor.
    /// No instruction creates such an account: an instruction that took it
    /// for the config would hand `authority` the program.
    pub fn forged_config(&mut self, authority: Pubkey) -> Pubkey {
        let mut account = self.svm.get_account(&pda::config().0).unwrap();
        let mut data = Vec::new();
        Config {
            authority,
            pending_authority: authority,
            ..self.config()
        }
        .try_serialize(&mut data)
        .unwrap();
        account.data = data;
        let address = Keypair::new().pubkey();
        self.svm.set_account(address, account).unwrap();
        address
    }

    /// `init_config` with `settings`, signed by the deployer.
    pub fn init_config(&mut self, settings: ConfigSettings) -> Sent {
        let deployer = self.deployer.insecure_clone();
        self.send(&[init_config(deployer.pubkey(), settings)], &[&deployer])
    }
}

/// The bytes of the transaction that carries `message`, as it goes over the
/// wire: a signature for each signer, then the message. Lengths are one byte
/// up to 127, and two from there on.
pub fn wire_size(message: &Message) -> usize {
    let length = |count: usize| if count < 0x80 { 1 } else { 2 };
    let signatures = usize::from(message.header.num_required_signatures);
    let keys = message.account_keys.len();
    let instructions: usize = message
        .instructions
        .iter()
        .map(|instruction| {
            let (accounts, data) = (instruction.accounts.len(), instruction.data.len());
            // The program's index, then the accounts and the data.
            1 + length(accounts) + accounts + length(data) + data
        })
        .sum();
    // The signatures, the header, the keys, the blockhash, the instructions.
    (length(signatures) + 64 * signatures)
        + 3
        + (length(keys) + 32 * keys)
        + 32
        + (length(message.instructions.len()) + instructions)
}

/// The seed that the fuzz tests make their cases from, unless
/// `PROPTEST_RNG_SEED` gives another: the program's unit tests have the same.
const FUZZ_SEED: u64 = 148;

/// How a fuzz test runs (docs/security.md, section 9): `cases` cases made up
/// from a fixed seed, so that every run tries the same ones, in CI as on a
/// laptop, and a failure shows again. `PROPTEST_CASES` and
/// `PROPTEST_RNG_SEED` replace either, for a longer run or other cases. A
/// failure is shrunk to its smallest case, which the test prints, and isn't
/// written to a file.
pub fn fuzz_config(cases: u32) -> proptest::test_runner::Config {
    use proptest::test_runner::{Config, RngSeed};
    let mut config = Config::default();
    if std::env::var_os("PROPTEST_CASES").is_none() {
        config.cases = cases;
    }
    if std::env::var_os("PROPTEST_RNG_SEED").is_none() {
        config.rng_seed = RngSeed::Fixed(FUZZ_SEED);
    }
    config.failure_persistence = None;
    config
}

/// `1232` as the documents write it: `1,232`.
pub fn grouped(number: usize) -> String {
    let digits = number.to_string();
    match digits.len() {
        0..=3 => digits,
        length => format!("{},{}", &digits[..length - 3], &digits[length - 3..]),
    }
}

/// A transaction that went through.
#[derive(Debug)]
pub struct Sent {
    pub meta: TransactionMetadata,
    /// The transaction's accounts, which its inner instructions name by
    /// index.
    account_keys: Vec<Pubkey>,
}

/// An event as a reader finds it (docs/events.md, section 1): an inner
/// instruction of the raffles program whose data starts with the event tag,
/// and whose one account is the event authority.
pub struct Emitted {
    /// 2 under an instruction a wallet sent, 3 under one a Squads vault ran.
    pub stack_height: u8,
    /// The event: its discriminator, then its fields.
    pub data: Vec<u8>,
}

impl Sent {
    /// Every event the transaction emitted, in order.
    pub fn events(&self) -> Vec<Emitted> {
        let (event_authority, _) = pda::event_authority();
        self.meta
            .inner_instructions
            .iter()
            .flatten()
            .filter_map(|inner| {
                let instruction = &inner.instruction;
                let program = self.account_keys[usize::from(instruction.program_id_index)];
                let data = instruction.data.strip_prefix(EVENT_TAG)?;
                if program != raffles::ID {
                    return None;
                }
                let accounts: Vec<Pubkey> = instruction
                    .accounts
                    .iter()
                    .map(|&index| self.account_keys[usize::from(index)])
                    .collect();
                assert_eq!(accounts, [event_authority], "an event's accounts");
                Some(Emitted {
                    stack_height: inner.stack_height,
                    data: data.to_vec(),
                })
            })
            .collect()
    }

    /// The transaction's one event, which has to be an `E`: an instruction
    /// emits exactly one.
    pub fn event<E: Event + Discriminator + AnchorDeserialize>(&self) -> E {
        let events = self.events();
        let [event] = events.as_slice() else {
            panic!(
                "{} events, not one:\n{}",
                events.len(),
                self.meta.pretty_logs()
            );
        };
        decode_event(&event.data)
    }
}

/// `data` as the event `E`: its discriminator, then exactly its fields.
pub fn decode_event<E: Event + Discriminator + AnchorDeserialize>(data: &[u8]) -> E {
    let fields = data
        .strip_prefix(E::DISCRIMINATOR)
        .unwrap_or_else(|| panic!("not a {}", std::any::type_name::<E>()));
    E::try_from_slice(fields).unwrap()
}

/// The custom error of a failed transaction's instruction.
pub fn custom_error(failed: &FailedTransactionMetadata) -> u32 {
    match &failed.err {
        TransactionError::InstructionError(_, InstructionError::Custom(code)) => *code,
        other => panic!(
            "no program error, but {other:?}\n{}",
            failed.meta.pretty_logs()
        ),
    }
}

/// The account that a failed transaction's error names, by its name in the
/// instruction's accounts. `None` when the error names no account, or comes
/// from another program. An error's number alone doesn't say which account
/// it is about.
pub fn failed_account(failed: &FailedTransactionMetadata) -> Option<String> {
    failed.meta.logs.iter().find_map(|line| {
        let (_, rest) = line.split_once("AnchorError caused by account: ")?;
        Some(rest.split_once(". Error Code:")?.0.to_owned())
    })
}

/// The program a failed transaction failed in. An error passes up through
/// every program that called the one it started in, and each logs it on the
/// way: the first to log is where it started. Programs number their errors
/// from the same 6000, so the number alone doesn't say whose it is.
pub fn failed_program(failed: &FailedTransactionMetadata) -> Pubkey {
    failed
        .meta
        .logs
        .iter()
        .find_map(|line| {
            let (program, _) = line.strip_prefix("Program ")?.split_once(" failed: ")?;
            program.parse().ok()
        })
        .unwrap_or_else(|| {
            panic!(
                "no program logged a failure:\n{}",
                failed.meta.pretty_logs()
            )
        })
}

/// Settings like mainnet's (holder-proof §5), with rule addresses that differ
/// by `seed`: two symbols under one creator and update authority, a Core
/// collection, and the spec's cap, bonus and bounds (D1, D2, D4).
pub fn settings(seed: u8) -> ConfigSettings {
    let key = |byte: u8| Pubkey::new_from_array([seed.wrapping_add(byte); 32]);
    let tm_rule = |symbol: &[u8; 3]| {
        let mut padded = [0; MembershipRule::SYMBOL_LEN];
        padded[..3].copy_from_slice(symbol);
        MembershipRule {
            kind: RuleKind::TmCreator.into(),
            address: key(1),
            update_authority: key(2),
            symbol: padded,
        }
    };
    ConfigSettings {
        paused: false,
        membership_rules: [
            tm_rule(b"PSG"),
            tm_rule(b"PGG"),
            MembershipRule {
                kind: RuleKind::CoreCollection.into(),
                address: key(3),
                ..MembershipRule::default()
            },
        ],
        entry_cap: 10,
        full_gang_bonus: 3,
        min_duration: 3_600,
        max_duration: 2_592_000,
    }
}

/// Membership rules for Piggies that a test can make (`metaplex::piggy`): SOL
/// Gang and Girl Gang as two symbols under `creator`, which a test holds the
/// key of, and under `update_authority`, with a Core collection for Piggy
/// Gang. Mainnet's have this shape (holder-proof §5).
pub fn piggy_rules(
    creator: Pubkey,
    update_authority: Pubkey,
    collection: Pubkey,
) -> [MembershipRule; 3] {
    let tm_rule = |symbol: &[u8; 3]| {
        let mut padded = [0; MembershipRule::SYMBOL_LEN];
        padded[..3].copy_from_slice(symbol);
        MembershipRule {
            kind: RuleKind::TmCreator.into(),
            address: creator,
            update_authority,
            symbol: padded,
        }
    };
    [
        tm_rule(b"PSG"),
        tm_rule(b"PGG"),
        MembershipRule {
            kind: RuleKind::CoreCollection.into(),
            address: collection,
            ..MembershipRule::default()
        },
    ]
}

/// The places of the three rules, which a claim names each NFT's rule by:
/// bit `i` of a position's `collections_seen` is rule `i`.
pub const SOL_GANG: u8 = 0;
pub const GIRL_GANG: u8 = 1;
pub const PIGGY_GANG: u8 = 2;

/// Mainnet's membership rules: the values `init_config` takes there
/// (holder-proof §5, PIG-175).
pub fn mainnet_rules() -> [MembershipRule; 3] {
    piggy_rules(
        Pubkey::from_str_const("Pigv3gFWLWJL8QwrFBkdZLe1RYzNJTSJPGEUNVimJjh"),
        Pubkey::from_str_const("7NsngNMtXJNdHgeK4znQDZ5xVzT2nkGoGRGhMWApejCV"),
        Pubkey::from_str_const("J3nHgSDJj6CPj2ypuDWNuvuiYii965RcSmFAPQVDWA18"),
    )
}

/// Terms that `settings` admit for a raffle created at `now`: a week, the
/// config's own cap and bonus, and a rules document where the generators
/// publish one (rules §2). A test changes what it is about.
pub fn terms(now: i64) -> RaffleTerms {
    RaffleTerms {
        end_ts: now + 7 * 86_400,
        entry_cap: 10,
        full_gang_bonus: 3,
        rules_hash: [9; 32],
        rules_uri: "ar://bNbA3TEQVL60xlgCcqdz4ZPHFZ711cZ3hmkpGttDt_U".into(),
        title: "Piggy Gang #4521".into(),
        description: "Hold a Piggy, win a Piggy.".into(),
    }
}

/// `terms` with every string at its longest: what the largest create has in
/// its data.
pub fn longest_terms(now: i64) -> RaffleTerms {
    RaffleTerms {
        rules_uri: "u".repeat(usize::from(MAX_RULES_URI_LEN)),
        title: "t".repeat(usize::from(MAX_TITLE_LEN)),
        description: "d".repeat(usize::from(MAX_DESCRIPTION_LEN)),
        ..terms(now)
    }
}

/// `text` as a `CreatorEntry`'s label: padded with zero bytes.
pub fn label(text: &str) -> [u8; CreatorEntry::LABEL_LEN] {
    let mut label = [0; CreatorEntry::LABEL_LEN];
    label[..text.len()].copy_from_slice(text.as_bytes());
    label
}

// The instructions, as a client builds them. Every one that emits takes the
// event authority and the program last (docs/events.md, section 1).

pub fn init_config(authority: Pubkey, settings: ConfigSettings) -> Instruction {
    Instruction::new_with_bytes(
        raffles::ID,
        &raffles::instruction::InitConfig { settings }.data(),
        raffles::accounts::InitConfig {
            authority,
            config: pda::config().0,
            program_data: pda::program_data().0,
            system_program: system_program::ID,
            event_authority: pda::event_authority().0,
            program: raffles::ID,
        }
        .to_account_metas(None),
    )
}

pub fn update_config(authority: Pubkey, update: ConfigUpdate) -> Instruction {
    Instruction::new_with_bytes(
        raffles::ID,
        &raffles::instruction::UpdateConfig { update }.data(),
        raffles::accounts::UpdateConfig {
            authority,
            config: pda::config().0,
            event_authority: pda::event_authority().0,
            program: raffles::ID,
        }
        .to_account_metas(None),
    )
}

pub fn set_authority(authority: Pubkey, new_authority: Pubkey) -> Instruction {
    Instruction::new_with_bytes(
        raffles::ID,
        &raffles::instruction::SetAuthority { new_authority }.data(),
        raffles::accounts::SetAuthority {
            authority,
            config: pda::config().0,
            event_authority: pda::event_authority().0,
            program: raffles::ID,
        }
        .to_account_metas(None),
    )
}

pub fn accept_authority(new_authority: Pubkey) -> Instruction {
    Instruction::new_with_bytes(
        raffles::ID,
        &raffles::instruction::AcceptAuthority {}.data(),
        raffles::accounts::AcceptAuthority {
            new_authority,
            config: pda::config().0,
            event_authority: pda::event_authority().0,
            program: raffles::ID,
        }
        .to_account_metas(None),
    )
}

pub fn creator_add(
    authority: Pubkey,
    wallet: Pubkey,
    label: [u8; CreatorEntry::LABEL_LEN],
) -> Instruction {
    Instruction::new_with_bytes(
        raffles::ID,
        &raffles::instruction::CreatorAdd { wallet, label }.data(),
        raffles::accounts::CreatorAdd {
            authority,
            config: pda::config().0,
            creator_entry: pda::creator_entry(&wallet).0,
            system_program: system_program::ID,
            event_authority: pda::event_authority().0,
            program: raffles::ID,
        }
        .to_account_metas(None),
    )
}

pub fn creator_remove(authority: Pubkey, wallet: Pubkey) -> Instruction {
    Instruction::new_with_bytes(
        raffles::ID,
        &raffles::instruction::CreatorRemove { wallet }.data(),
        raffles::accounts::CreatorRemove {
            authority,
            config: pda::config().0,
            creator_entry: pda::creator_entry(&wallet).0,
            event_authority: pda::event_authority().0,
            program: raffles::ID,
        }
        .to_account_metas(None),
    )
}

/// `kind` is a `PrizeKind`, or a byte that is none.
pub fn allowlist_add(authority: Pubkey, kind: impl Into<u8>, address: Pubkey) -> Instruction {
    let kind = kind.into();
    Instruction::new_with_bytes(
        raffles::ID,
        &raffles::instruction::AllowlistAdd { kind, address }.data(),
        raffles::accounts::AllowlistAdd {
            authority,
            config: pda::config().0,
            prize_entry: pda::prize_entry(kind, &address).0,
            prize: address,
            system_program: system_program::ID,
            event_authority: pda::event_authority().0,
            program: raffles::ID,
        }
        .to_account_metas(None),
    )
}

pub fn allowlist_remove(authority: Pubkey, kind: impl Into<u8>, address: Pubkey) -> Instruction {
    let kind = kind.into();
    Instruction::new_with_bytes(
        raffles::ID,
        &raffles::instruction::AllowlistRemove { kind, address }.data(),
        raffles::accounts::AllowlistRemove {
            authority,
            config: pda::config().0,
            prize_entry: pda::prize_entry(kind, &address).0,
            event_authority: pda::event_authority().0,
            program: raffles::ID,
        }
        .to_account_metas(None),
    )
}

/// The accounts of a `create_raffle` by `creator` with `nonce`, as a client
/// that follows the IDL places them. The prize is `prize_mint`, out of the
/// creator's associated token account, and the entry for `kind` and `address`
/// admits it.
///
/// The two optional accounts are both there: the creator's entry, which the
/// authority leaves out, and the prize's metadata, which only a `Collection`
/// entry reads. The vault is the raffle's own. A test changes what it is
/// about.
pub fn create_raffle_accounts(
    creator: Pubkey,
    nonce: u64,
    prize_mint: Pubkey,
    kind: PrizeKind,
    address: Pubkey,
) -> raffles::accounts::CreateRaffle {
    let (raffle, _) = pda::raffle(&creator, nonce);
    raffles::accounts::CreateRaffle {
        creator,
        config: pda::config().0,
        creator_entry: Some(pda::creator_entry(&creator).0),
        prize_entry: pda::prize_entry(kind.into(), &address).0,
        raffle,
        vault: pda::vault(&raffle).0,
        prize_mint,
        prize_metadata: Some(pda::token_metadata(&prize_mint).0),
        creator_token: get_associated_token_address(&creator, &prize_mint),
        escrow: pda::token_escrow(&raffle, &prize_mint).0,
        token_program: spl_token::ID,
        associated_token_program: associated_token::ID,
        system_program: system_program::ID,
        event_authority: pda::event_authority().0,
        program: raffles::ID,
    }
}

/// `nonce` is a seed of `accounts.raffle`, so it is the one the accounts were
/// derived with.
pub fn create_raffle(
    accounts: &raffles::accounts::CreateRaffle,
    nonce: u64,
    prize_amount: u64,
    terms: &RaffleTerms,
) -> Instruction {
    Instruction::new_with_bytes(
        raffles::ID,
        &raffles::instruction::CreateRaffle {
            nonce,
            prize_amount,
            terms: terms.clone(),
        }
        .data(),
        accounts.to_account_metas(None),
    )
}

/// The accounts of a `create_core_raffle` by `creator` with `nonce`, as a
/// client that follows the IDL places them. The prize is the Core asset
/// `prize_asset`, and the `CoreCollection` entry for `collection` admits it.
///
/// The creator's entry is there, which the authority leaves out, and the
/// vault is the raffle's own. A test changes what it is about.
pub fn create_core_raffle_accounts(
    creator: Pubkey,
    nonce: u64,
    prize_asset: Pubkey,
    collection: Pubkey,
) -> raffles::accounts::CreateCoreRaffle {
    let (raffle, _) = pda::raffle(&creator, nonce);
    raffles::accounts::CreateCoreRaffle {
        creator,
        config: pda::config().0,
        creator_entry: Some(pda::creator_entry(&creator).0),
        prize_entry: pda::prize_entry(PrizeKind::CoreCollection.into(), &collection).0,
        raffle,
        vault: pda::vault(&raffle).0,
        prize_asset,
        prize_collection: collection,
        mpl_core_program: mpl_core::ID,
        system_program: system_program::ID,
        event_authority: pda::event_authority().0,
        program: raffles::ID,
    }
}

/// `nonce` is a seed of `accounts.raffle`, so it is the one the accounts were
/// derived with.
pub fn create_core_raffle(
    accounts: &raffles::accounts::CreateCoreRaffle,
    nonce: u64,
    terms: &RaffleTerms,
) -> Instruction {
    Instruction::new_with_bytes(
        raffles::ID,
        &raffles::instruction::CreateCoreRaffle {
            nonce,
            terms: terms.clone(),
        }
        .data(),
        accounts.to_account_metas(None),
    )
}

/// One NFT of a claim: the rule it is claimed under, and the accounts it
/// brings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Nft {
    /// The place of its membership rule among the raffle's three.
    pub rule_index: u8,
    /// The NFT itself, which its receipt derives from: a Token Metadata
    /// NFT's mint, or a Core asset's own address.
    pub mint: Pubkey,
    /// Its own accounts, which follow the instruction's in the order of the
    /// claim's NFTs. Its receipt comes after them: `claim_entries` places
    /// that one, at the address of the raffle and `mint`.
    pub accounts: Vec<Pubkey>,
}

impl Nft {
    /// A Token Metadata NFT, `mint`, as its holder claims with it: the
    /// holder's associated token account, then the mint's metadata. The
    /// claim isn't passed the mint.
    pub fn token(rule_index: u8, holder: &Pubkey, mint: &Pubkey) -> Self {
        Self {
            rule_index,
            mint: *mint,
            accounts: vec![
                get_associated_token_address(holder, mint),
                pda::token_metadata(mint).0,
            ],
        }
    }

    /// A Core asset as its owner claims with it: the asset, and nothing
    /// else. The claim isn't passed its collection.
    pub fn asset(rule_index: u8, asset: &Pubkey) -> Self {
        Self {
            rule_index,
            mint: *asset,
            accounts: vec![*asset],
        }
    }
}

/// How many accounts `claim_entries` has of its own: each NFT's accounts
/// follow them.
pub const CLAIM_ACCOUNTS: usize = 7;

/// `claim_entries` by `wallet` in `raffle`, with `nfts`: one rule index each
/// in the data, and each one's accounts after the instruction's own, which
/// the IDL doesn't list. An NFT's own accounts are read, and its receipt,
/// which the claim creates, comes after them and is writable. None of them
/// signs.
///
/// The wallet's position is at the address of the raffle and the wallet, as
/// a client that follows the IDL places it.
pub fn claim_entries(wallet: Pubkey, raffle: Pubkey, nfts: &[Nft]) -> Instruction {
    let mut accounts = raffles::accounts::ClaimEntries {
        wallet,
        config: pda::config().0,
        raffle,
        entry_position: pda::entry_position(&raffle, &wallet).0,
        system_program: system_program::ID,
        event_authority: pda::event_authority().0,
        program: raffles::ID,
    }
    .to_account_metas(None);
    assert_eq!(accounts.len(), CLAIM_ACCOUNTS);
    for nft in nfts {
        accounts.extend(
            nft.accounts
                .iter()
                .map(|&address| AccountMeta::new_readonly(address, false)),
        );
        let (receipt, _) = pda::entry_receipt(&raffle, &nft.mint);
        accounts.push(AccountMeta::new(receipt, false));
    }
    Instruction::new_with_bytes(
        raffles::ID,
        &raffles::instruction::ClaimEntries {
            rule_indexes: nfts.iter().map(|nft| nft.rule_index).collect(),
        }
        .data(),
        accounts,
    )
}

/// The accounts of a raffle's first `request_draw`, as a client that follows
/// the IDL places them: the raffle's own vault, the SlotHashes sysvar, and
/// ORAO's network state and program at their fixed addresses. The caller
/// gives the two that the IDL doesn't place: ORAO's treasury, which its
/// network state names, and the request account, at ORAO's address for the
/// request's seed. A first request replaces none, and passes no previous
/// one. A test changes what it is about.
pub fn request_draw_accounts(
    raffle: Pubkey,
    vrf_treasury: Pubkey,
    vrf_request: Pubkey,
) -> raffles::accounts::RequestDraw {
    raffles::accounts::RequestDraw {
        config: pda::config().0,
        raffle,
        vault: pda::vault(&raffle).0,
        slot_hashes: SlotHashes::id(),
        vrf_network_state: raffles::vrf::NETWORK_STATE,
        vrf_treasury,
        vrf_previous_request: None,
        vrf_request,
        vrf_program: orao_solana_vrf::ID,
        system_program: system_program::ID,
        event_authority: pda::event_authority().0,
        program: raffles::ID,
    }
}

/// `slot` is the recent slot whose hash the request's seed mixes in: the
/// one that `accounts.vrf_request` was derived with.
pub fn request_draw(accounts: &raffles::accounts::RequestDraw, slot: u64) -> Instruction {
    Instruction::new_with_bytes(
        raffles::ID,
        &raffles::instruction::RequestDraw { slot }.data(),
        accounts.to_account_metas(None),
    )
}

/// The accounts of a `fulfill_draw` for `raffle`, as a client places them:
/// the event authority and the program. The caller gives the other two,
/// which it reads off the chain: ORAO's request account for the raffle's
/// `vrf_seed`, and the position that holds the winning entry. A test changes
/// what it is about.
pub fn fulfill_draw_accounts(
    raffle: Pubkey,
    vrf_request: Pubkey,
    entry_position: Pubkey,
) -> raffles::accounts::FulfillDraw {
    raffles::accounts::FulfillDraw {
        raffle,
        vrf_request,
        entry_position,
        event_authority: pda::event_authority().0,
        program: raffles::ID,
    }
}

/// `fulfill_draw` with `accounts`. It has no argument: its data is its
/// discriminator.
pub fn fulfill_draw(accounts: &raffles::accounts::FulfillDraw) -> Instruction {
    Instruction::new_with_bytes(
        raffles::ID,
        &raffles::instruction::FulfillDraw {}.data(),
        accounts.to_account_metas(None),
    )
}

/// The accounts of a `cancel_raffle` of `raffle` by `authority`, as a client
/// places them: `Config` at its one address, and the event authority and the
/// program. `vrf_request` is ORAO's request account for the raffle's
/// `vrf_seed`, which the break-glass cancel of a raffle that is Drawing reads,
/// and `None` for a raffle whose draw isn't requested yet. A test changes
/// what it is about.
pub fn cancel_raffle_accounts(
    authority: Pubkey,
    raffle: Pubkey,
    vrf_request: Option<Pubkey>,
) -> raffles::accounts::CancelRaffle {
    raffles::accounts::CancelRaffle {
        authority,
        config: pda::config().0,
        raffle,
        vrf_request,
        event_authority: pda::event_authority().0,
        program: raffles::ID,
    }
}

/// `cancel_raffle` with `accounts`, for `reason`: a `CancelReason`, or a
/// byte that is none.
pub fn cancel_raffle(
    accounts: &raffles::accounts::CancelRaffle,
    reason: impl Into<u8>,
) -> Instruction {
    Instruction::new_with_bytes(
        raffles::ID,
        &raffles::instruction::CancelRaffle {
            reason: reason.into(),
        }
        .data(),
        accounts.to_account_metas(None),
    )
}

/// The accounts of a `claim_prize` of `raffle`'s token prize by `winner`, as
/// a client that follows the IDL places them: the escrow and the winner's
/// associated token account for `prize_mint`, the three programs, the event
/// authority and the program. The caller gives the raffle and the mint, which
/// it reads off the raffle. A test changes what it is about.
pub fn claim_prize_accounts(
    winner: Pubkey,
    raffle: Pubkey,
    prize_mint: Pubkey,
) -> raffles::accounts::ClaimPrize {
    raffles::accounts::ClaimPrize {
        winner,
        raffle,
        prize_mint,
        escrow: pda::token_escrow(&raffle, &prize_mint).0,
        winner_token: get_associated_token_address(&winner, &prize_mint),
        token_program: spl_token::ID,
        associated_token_program: associated_token::ID,
        system_program: system_program::ID,
        event_authority: pda::event_authority().0,
        program: raffles::ID,
    }
}

/// `claim_prize` with `accounts`. It has no argument: its data is its
/// discriminator.
pub fn claim_prize(accounts: &raffles::accounts::ClaimPrize) -> Instruction {
    Instruction::new_with_bytes(
        raffles::ID,
        &raffles::instruction::ClaimPrize {}.data(),
        accounts.to_account_metas(None),
    )
}

/// The accounts of a `claim_core_prize` of `raffle`'s asset, `prize_asset`,
/// by `winner`. `collection` is the one the asset names when the claim runs,
/// or `None` for an asset of no collection. A test changes what it is about.
pub fn claim_core_prize_accounts(
    winner: Pubkey,
    raffle: Pubkey,
    prize_asset: Pubkey,
    collection: Option<Pubkey>,
) -> raffles::accounts::ClaimCorePrize {
    raffles::accounts::ClaimCorePrize {
        winner,
        raffle,
        prize_asset,
        prize_collection: collection,
        mpl_core_program: mpl_core::ID,
        system_program: system_program::ID,
        event_authority: pda::event_authority().0,
        program: raffles::ID,
    }
}

/// `claim_core_prize` with `accounts`, and nothing after them.
pub fn claim_core_prize(accounts: &raffles::accounts::ClaimCorePrize) -> Instruction {
    Instruction::new_with_bytes(
        raffles::ID,
        &raffles::instruction::ClaimCorePrize {}.data(),
        accounts.to_account_metas(None),
    )
}

/// The accounts of a `reclaim_prize` of `raffle`'s token prize by `caller`,
/// as a client that follows the IDL places them: the escrow and the
/// creator's associated token account for `prize_mint`. The caller gives the
/// raffle, its creator and its mint, which it reads off the raffle. A test
/// changes what it is about.
pub fn reclaim_prize_accounts(
    caller: Pubkey,
    raffle: Pubkey,
    creator: Pubkey,
    prize_mint: Pubkey,
) -> raffles::accounts::ReclaimPrize {
    raffles::accounts::ReclaimPrize {
        caller,
        raffle,
        creator,
        prize_mint,
        escrow: pda::token_escrow(&raffle, &prize_mint).0,
        creator_token: get_associated_token_address(&creator, &prize_mint),
        token_program: spl_token::ID,
        associated_token_program: associated_token::ID,
        system_program: system_program::ID,
        event_authority: pda::event_authority().0,
        program: raffles::ID,
    }
}

/// `reclaim_prize` with `accounts`. It has no argument either.
pub fn reclaim_prize(accounts: &raffles::accounts::ReclaimPrize) -> Instruction {
    Instruction::new_with_bytes(
        raffles::ID,
        &raffles::instruction::ReclaimPrize {}.data(),
        accounts.to_account_metas(None),
    )
}

/// The accounts of a `reclaim_core_prize` of `raffle`'s asset, `prize_asset`,
/// by `caller`, for `creator`. `collection` is the one the asset names when
/// the reclaim runs, or `None`. A test changes what it is about.
pub fn reclaim_core_prize_accounts(
    caller: Pubkey,
    raffle: Pubkey,
    creator: Pubkey,
    prize_asset: Pubkey,
    collection: Option<Pubkey>,
) -> raffles::accounts::ReclaimCorePrize {
    raffles::accounts::ReclaimCorePrize {
        caller,
        raffle,
        creator,
        prize_asset,
        prize_collection: collection,
        mpl_core_program: mpl_core::ID,
        system_program: system_program::ID,
        event_authority: pda::event_authority().0,
        program: raffles::ID,
    }
}

/// `reclaim_core_prize` with `accounts`, and nothing after them.
pub fn reclaim_core_prize(accounts: &raffles::accounts::ReclaimCorePrize) -> Instruction {
    Instruction::new_with_bytes(
        raffles::ID,
        &raffles::instruction::ReclaimCorePrize {}.data(),
        accounts.to_account_metas(None),
    )
}

/// How many accounts `close_entry_accounts` has of its own: the raffle, the
/// event authority and the program. The entry accounts follow them.
pub const CLOSE_ACCOUNTS: usize = 3;

/// `close_entry_accounts` of `raffle`, for `closes`: each an entry account
/// and the wallet it names, after the instruction's own accounts, the entry
/// account writable and its wallet right after it, writable too. The IDL
/// lists neither, and nothing signs. It has no argument: its data is its
/// discriminator.
pub fn close_entry_accounts(raffle: Pubkey, closes: &[(Pubkey, Pubkey)]) -> Instruction {
    let mut accounts = raffles::accounts::CloseEntryAccounts {
        raffle,
        event_authority: pda::event_authority().0,
        program: raffles::ID,
    }
    .to_account_metas(None);
    assert_eq!(accounts.len(), CLOSE_ACCOUNTS);
    for &(entry, wallet) in closes {
        accounts.push(AccountMeta::new(entry, false));
        accounts.push(AccountMeta::new(wallet, false));
    }
    Instruction::new_with_bytes(
        raffles::ID,
        &raffles::instruction::CloseEntryAccounts {}.data(),
        accounts,
    )
}

/// The accounts of a `close_raffle` of `raffle`, whose prize is a token, as
/// a client that follows the IDL places them: the vault, which the IDL
/// derives from the raffle, the escrow, the Raffle's associated token account
/// for `prize_mint`, the two programs, the event authority and the program.
/// The caller gives the raffle, its creator and its mint, which it reads off
/// the raffle. A test changes what it is about.
pub fn close_raffle_accounts(
    raffle: Pubkey,
    creator: Pubkey,
    prize_mint: Pubkey,
) -> raffles::accounts::CloseRaffle {
    raffles::accounts::CloseRaffle {
        raffle,
        creator,
        vault: pda::vault(&raffle).0,
        prize_mint,
        escrow: pda::token_escrow(&raffle, &prize_mint).0,
        token_program: spl_token::ID,
        system_program: system_program::ID,
        event_authority: pda::event_authority().0,
        program: raffles::ID,
    }
}

/// `close_raffle` with `accounts`. It has no argument: its data is its
/// discriminator.
pub fn close_raffle(accounts: &raffles::accounts::CloseRaffle) -> Instruction {
    Instruction::new_with_bytes(
        raffles::ID,
        &raffles::instruction::CloseRaffle {}.data(),
        accounts.to_account_metas(None),
    )
}

/// The accounts of a `close_core_raffle` of `raffle`, whose prize is a Core
/// asset: the vault, the system program, the event authority and the
/// program, with the raffle and its creator from the caller. A test changes
/// what it is about.
pub fn close_core_raffle_accounts(
    raffle: Pubkey,
    creator: Pubkey,
) -> raffles::accounts::CloseCoreRaffle {
    raffles::accounts::CloseCoreRaffle {
        raffle,
        creator,
        vault: pda::vault(&raffle).0,
        system_program: system_program::ID,
        event_authority: pda::event_authority().0,
        program: raffles::ID,
    }
}

/// `close_core_raffle` with `accounts`. It has no argument either.
pub fn close_core_raffle(accounts: &raffles::accounts::CloseCoreRaffle) -> Instruction {
    Instruction::new_with_bytes(
        raffles::ID,
        &raffles::instruction::CloseCoreRaffle {}.data(),
        accounts.to_account_metas(None),
    )
}

/// The entry accounts of `wallet` in `raffle`, as a close takes them: its
/// position, then the receipt of each of `nfts`, each with the wallet.
pub fn entry_accounts(raffle: &Pubkey, wallet: &Pubkey, nfts: &[Pubkey]) -> Vec<(Pubkey, Pubkey)> {
    std::iter::once(pda::entry_position(raffle, wallet).0)
        .chain(nfts.iter().map(|nft| pda::entry_receipt(raffle, nft).0))
        .map(|entry| (entry, *wallet))
        .collect()
}
