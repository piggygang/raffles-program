//! docs/security.md against the code. The checklist names, for each item,
//! the tests that show it: here each of them is found. Its table of signers
//! has to have every instruction of the IDL of record, its table of untyped
//! accounts every `UncheckedAccount` of the program's source, and its table
//! of ignored advisories what `.cargo/audit.toml` ignores. The lints and the
//! CI jobs that its items rest on have to be on. So the checklist can't miss
//! an instruction, an account or an advisory that the code gains, or cite a
//! test that is gone.

const DOCUMENT: &str = include_str!("../../../../docs/security.md");
const INSTRUCTIONS: &str = include_str!("../../../../docs/instructions.md");
const IDL: &str = include_str!("../../../../idls/raffles.json");
const WORKSPACE: &str = include_str!("../../../../Cargo.toml");
const MANIFEST: &str = include_str!("../../Cargo.toml");
const CI: &str = include_str!("../../../../.github/workflows/ci.yml");
const AUDIT: &str = include_str!("../../../../.cargo/audit.toml");

/// The modules of the integration tests.
const INTEGRATION: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/integration");
/// The program's sources, with its unit tests.
const SOURCE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/src");

/// One table of a document: the heading it is under, its header's cells,
/// and its rows' cells, each as written.
struct Table {
    heading: &'static str,
    header: Vec<&'static str>,
    rows: Vec<Vec<&'static str>>,
}

fn cells(line: &str) -> Vec<&str> {
    line.trim_matches('|').split('|').map(str::trim).collect()
}

/// Every table of `document`, in its order.
fn tables(document: &'static str) -> Vec<Table> {
    let mut tables = Vec::new();
    let mut heading = "";
    let mut lines = document.lines().peekable();
    while let Some(line) = lines.next() {
        if line.starts_with('#') {
            heading = line;
        }
        if !line.starts_with('|') {
            continue;
        }
        let header = cells(line);
        // The line under the header.
        lines.next();
        let mut rows = Vec::new();
        while let Some(row) = lines.next_if(|row| row.starts_with('|')) {
            rows.push(cells(row));
        }
        tables.push(Table {
            heading,
            header,
            rows,
        });
    }
    tables
}

/// The checklist's tables whose header starts with `first`.
fn tables_with(first: &str) -> Vec<Table> {
    let found: Vec<Table> = tables(DOCUMENT)
        .into_iter()
        .filter(|table| table.header.first() == Some(&first))
        .collect();
    assert!(!found.is_empty(), "docs/security.md has no `{first}` table");
    found
}

/// The single table whose header starts with `header`'s cells.
fn table_with(header: &[&str]) -> Table {
    let mut found: Vec<Table> = tables(DOCUMENT)
        .into_iter()
        .filter(|table| table.header.starts_with(header))
        .collect();
    assert_eq!(
        found.len(),
        1,
        "docs/security.md has one `{header:?}` table"
    );
    found.remove(0)
}

/// What a cell names in backticks, with commas between the names.
fn named(cell: &str) -> Vec<&str> {
    cell.split(", ")
        .map(|name| {
            name.strip_prefix('`')
                .and_then(|name| name.strip_suffix('`'))
                .unwrap_or_else(|| panic!("{name:?} isn't a name in backticks"))
        })
        .collect()
}

/// Whether the test that `cargo test` calls `name` exists: `<module>::<test>`
/// for a module of the integration tests, which may be nested, and
/// `<path>::tests::<test>` for a unit test of `src/<path>.rs`. Its signature
/// has `#[test]` among the attributes right above it.
fn test_exists(name: &str) -> Result<(), String> {
    let segments: Vec<&str> = name.split("::").collect();
    let (test, modules) = segments
        .split_last()
        .filter(|(_, modules)| !modules.is_empty())
        .ok_or_else(|| format!("{name} names no test"))?;
    let file = match modules {
        [path @ .., "tests"] if !path.is_empty() => format!("{SOURCE}/{}.rs", path.join("/")),
        modules => format!("{INTEGRATION}/{}.rs", modules.join("/")),
    };
    let source = std::fs::read_to_string(&file).map_err(|err| format!("{name}: {file}: {err}"))?;
    let lines: Vec<&str> = source.lines().map(str::trim_start).collect();
    let signature = format!("fn {test}() {{");
    let found = lines.iter().enumerate().any(|(at, line)| {
        *line == signature
            && lines[..at]
                .iter()
                .rev()
                .take_while(|line| line.starts_with("#["))
                .any(|line| *line == "#[test]")
    });
    found
        .then_some(())
        .ok_or_else(|| format!("{file} has no test {test}"))
}

/// Every test that the checklist names exists: in the `Tests` column of an
/// item's table and of the tables of signers and untyped accounts, and in the
/// table of the fuzz tests.
#[test]
fn every_test_the_checklist_names_exists() {
    let mut names = Vec::new();
    for table in tables(DOCUMENT) {
        if table.header.last() == Some(&"Tests") {
            for row in &table.rows {
                let cell = row.last().unwrap();
                assert!(!cell.is_empty(), "{}: {row:?} names no test", table.heading);
                names.extend(named(cell));
            }
        }
        if table.header.first() == Some(&"Test") {
            names.extend(table.rows.iter().flat_map(|row| named(row[0])));
        }
    }
    assert!(names.len() > 100, "{} tests", names.len());

    let missing: Vec<String> = names
        .iter()
        .filter_map(|name| test_exists(name).err())
        .collect();
    assert!(missing.is_empty(), "{missing:#?}");
}

/// Section 3's table of signers has a row for each instruction of the IDL of
/// record, once, in the order of docs/instructions.md, section 2.
#[test]
fn the_document_has_every_instruction_of_the_idl_in_its_order() {
    let documented: Vec<&str> = table_with(&["Instruction", "Who signs"])
        .rows
        .iter()
        .map(|row| named(row[0])[0])
        .collect();

    let idl: serde_json::Value = serde_json::from_str(IDL).unwrap();
    let mut in_idl: Vec<&str> = idl["instructions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|instruction| instruction["name"].as_str().unwrap())
        .collect();
    in_idl.sort_unstable();
    let mut sorted = documented.clone();
    sorted.sort_unstable();
    assert_eq!(sorted, in_idl);

    let listed: Vec<&str> = tables(INSTRUCTIONS)
        .into_iter()
        .find(|table| table.heading == "## 2. The instructions")
        .unwrap()
        .rows
        .iter()
        .map(|row| named(row[0])[0])
        .collect();
    assert_eq!(documented, listed);
}

/// The `UncheckedAccount`s of the accounts structs under `src/instructions`:
/// the instruction, by its file's name, and the account.
fn untyped_accounts() -> Vec<(String, String)> {
    let mut found = Vec::new();
    let directory = format!("{SOURCE}/instructions");
    for entry in std::fs::read_dir(&directory).unwrap() {
        let path = entry.unwrap().path();
        let instruction = path.file_stem().unwrap().to_str().unwrap().to_owned();
        let source = std::fs::read_to_string(&path).unwrap();
        for line in source.lines().map(str::trim) {
            let Some(field) = line.strip_prefix("pub ") else {
                continue;
            };
            let Some((account, ty)) = field.split_once(": ") else {
                continue;
            };
            if [
                "UncheckedAccount<'info>,",
                "Option<UncheckedAccount<'info>>,",
            ]
            .contains(&ty)
            {
                found.push((instruction.clone(), account.to_owned()));
            }
        }
    }
    found.sort_unstable();
    found
}

/// Section 4's table of untyped accounts has a row for each `UncheckedAccount`
/// of the program's accounts structs, once, and for nothing else.
#[test]
fn the_document_has_every_untyped_account_of_the_source_once() {
    let mut documented: Vec<(String, String)> = table_with(&["Instruction", "Account"])
        .rows
        .iter()
        .map(|row| (named(row[0])[0].to_owned(), named(row[1])[0].to_owned()))
        .collect();
    documented.sort_unstable();

    let in_source = untyped_accounts();
    assert_eq!(in_source.len(), 21, "{in_source:#?}");
    assert_eq!(documented, in_source);
}

/// The items of each area are numbered from 1, in order, and no ID is used
/// twice.
#[test]
fn each_areas_items_are_numbered_in_order() {
    let mut areas: Vec<(&str, u32)> = Vec::new();
    for table in tables_with("Item") {
        for row in &table.rows {
            let (prefix, number) = row[0]
                .split_once('-')
                .unwrap_or_else(|| panic!("{:?} isn't an item's ID", row[0]));
            let number: u32 = number.parse().unwrap();
            match areas.iter_mut().find(|(area, _)| *area == prefix) {
                Some((_, last)) => {
                    assert_eq!(number, *last + 1, "{}", row[0]);
                    *last = number;
                }
                None => {
                    assert_eq!(number, 1, "{}", row[0]);
                    areas.push((prefix, number));
                }
            }
        }
    }
    let prefixes: Vec<&str> = areas.iter().map(|(area, _)| *area).collect();
    assert_eq!(
        prefixes,
        ["SIG", "OWN", "PDA", "CLS", "ARI", "CPI", "REM", "OTH"]
    );
}

/// Section 11 lists each advisory that `.cargo/audit.toml` ignores, and no
/// other.
#[test]
fn the_document_lists_every_advisory_that_cargo_audit_ignores() {
    let mut ignored: Vec<&str> = AUDIT
        .lines()
        .map(str::trim)
        .filter_map(|line| line.strip_prefix('"')?.strip_suffix("\","))
        .collect();
    let mut documented: Vec<&str> = table_with(&["Advisory"])
        .rows
        .iter()
        .map(|row| row[0])
        .collect();
    ignored.sort_unstable();
    documented.sort_unstable();

    assert!(!ignored.is_empty());
    assert!(ignored.iter().all(|id| id.starts_with("RUSTSEC-")));
    assert_eq!(documented, ignored);
}

/// What ARI-4, OTH-4, OTH-5 and OTH-10 rest on: the workspace's lints, which
/// the program takes, the release build's overflow checks, Clippy in CI with
/// every warning an error, the tests in CI, and `cargo audit` on all three
/// lockfiles. The pedantic lints allowed are the five that section 11 counts.
#[test]
fn the_lints_and_the_jobs_that_the_checklist_rests_on_are_on() {
    for line in [
        "unsafe_code = \"deny\"",
        "pedantic = { level = \"warn\", priority = -1 }",
        "unwrap_used = \"warn\"",
        "expect_used = \"warn\"",
        "panic = \"warn\"",
        "arithmetic_side_effects = \"warn\"",
        "indexing_slicing = \"warn\"",
        "wildcard_enum_match_arm = \"warn\"",
        "cast_possible_truncation = \"warn\"",
        "cast_possible_wrap = \"warn\"",
        "cast_sign_loss = \"warn\"",
        "float_arithmetic = \"warn\"",
        "overflow-checks = true",
    ] {
        assert!(
            WORKSPACE.lines().any(|found| found == line),
            "Cargo.toml has no `{line}`"
        );
    }
    let allowed = WORKSPACE
        .lines()
        .filter(|line| line.ends_with("= \"allow\""))
        .count();
    assert_eq!(allowed, 5);
    assert!(DOCUMENT.contains("Five pedantic lints that don't fit an Anchor program"));
    assert!(MANIFEST.contains("[lints]\nworkspace = true"));

    for step in [
        "cargo clippy --workspace --all-targets -- -D warnings",
        "cargo test --workspace",
        "for lock in Cargo.lock clients/rust/Cargo.lock scripts/fixtures/Cargo.lock; do",
        "cargo audit --file \"$lock\"",
        "cargo install cargo-audit --version \"$CARGO_AUDIT_VERSION\" --locked",
    ] {
        assert!(CI.contains(step), "ci.yml has no `{step}`");
    }
    assert!(AUDIT.contains("deny = [\"unsound\"]"));
}
