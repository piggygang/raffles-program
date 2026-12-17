//! docs/edge-cases.md against the code. The document takes every row of spec
//! §11 in the spec's order, and names the tests that show what the program
//! does in it. Here each test it names is found in its module, and its doc
//! comment has to cite the row. So a row can't lose its tests unless the
//! document says so, and a test can't drift away from the row it shows.
//!
//! The spec is `docs/spec.md`. `ROWS` lists its rows part by part, and a test
//! holds them to the spec's own §11.

use std::path::Path;

const DOCUMENT: &str = include_str!("../../../../docs/edge-cases.md");
/// The spec, whose §11 has the rows.
const SPEC: &str = include_str!("../../../../docs/spec.md");

/// The modules of the integration tests.
const INTEGRATION: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/integration");
/// The program's sources, with its unit tests.
const SOURCE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/src");
/// The repository, whose documents cite the spec's rows too.
const REPOSITORY: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");

/// Spec 1.6 §11, part by part: the section of the document that takes the
/// part, the prefix of its rows, and how many it has. A spec revision that
/// adds a row adds it here, and to the document with its tests.
const ROWS: [(&str, &str, u8); 6] = [
    ("## 2. Creation", "E-C", 10),
    ("## 3. Entry and claiming", "E-E", 16),
    ("## 4. End and draw", "E-D", 10),
    ("## 5. Settlement", "E-S", 11),
    ("## 6. Cancel, admin and config", "E-A", 6),
    ("## 7. Infrastructure and app", "E-I", 7),
];

/// The rows that the program has no part in: the document names no test for
/// them, and says `None`.
const NOT_THE_PROGRAMS: [&str; 1] = ["E-I5"];

/// The section with the original plan's own cases: the happy path, and its
/// adversarial cases.
const CASES: &str = "## 8. The original plan's cases";

/// Every row of the spec, in its order.
fn rows() -> Vec<String> {
    ROWS.iter()
        .flat_map(|&(_, prefix, count)| (1..=count).map(move |row| format!("{prefix}{row}")))
        .collect()
}

/// The cells of a line of a table, as written.
fn cells(line: &str) -> Vec<&str> {
    line.trim_matches('|').split('|').map(str::trim).collect()
}

/// The rows of the table under the heading `heading` of the document, each
/// as its cells, as written. The section ends at the next heading of its
/// level.
fn table(heading: &str) -> Vec<Vec<&'static str>> {
    let rows: Vec<Vec<&str>> = DOCUMENT
        .lines()
        .skip_while(|line| *line != heading)
        .skip(1)
        .take_while(|line| !line.starts_with("## "))
        .filter(|line| line.starts_with('|'))
        // The header and the line under it.
        .skip(2)
        .map(cells)
        .collect();
    assert!(
        !rows.is_empty(),
        "docs/edge-cases.md has no table under `{heading}`"
    );
    rows
}

/// The tests that a cell names, each in backticks, with commas between
/// them. `None` names none.
fn tests_in(cell: &str) -> Vec<&str> {
    if cell == "None" {
        return Vec::new();
    }
    cell.split(", ")
        .map(|test| {
            test.strip_prefix('`')
                .and_then(|test| test.strip_suffix('`'))
                .unwrap_or_else(|| panic!("{test} isn't a test's name in backticks"))
        })
        .collect()
}

/// The doc comment of the test that `cargo test` calls `name`, as one line:
/// `<module>::<test>` for a module of the integration tests, and
/// `<path>::tests::<test>` for a unit test of the program, in `src/<path>.rs`.
/// Panics where there is no such test.
fn doc_comment(name: &str) -> String {
    let segments: Vec<&str> = name.split("::").collect();
    let (test, modules) = segments.split_last().unwrap();
    let file = match modules {
        [module] => format!("{INTEGRATION}/{module}.rs"),
        [path @ .., "tests"] if !path.is_empty() => format!("{SOURCE}/{}.rs", path.join("/")),
        _ => panic!("{name} names no test"),
    };
    let source = std::fs::read_to_string(&file)
        .unwrap_or_else(|err| panic!("{name}: reading {file}: {err}"));
    let lines: Vec<&str> = source.lines().map(str::trim_start).collect();
    let signature = format!("fn {test}() {{");
    lines
        .iter()
        .enumerate()
        .filter(|(_, line)| **line == signature)
        .find_map(|(at, _)| {
            let above = &lines[..at];
            let attributes = above
                .iter()
                .rev()
                .take_while(|line| line.starts_with("#["))
                .count();
            let (doc, attributes) = above.split_at(above.len() - attributes);
            attributes.contains(&"#[test]").then(|| {
                let mut doc: Vec<&str> = doc
                    .iter()
                    .rev()
                    .take_while(|line| line.starts_with("///"))
                    .map(|line| line.trim_start_matches('/').trim())
                    .collect();
                doc.reverse();
                doc.join(" ")
            })
        })
        .unwrap_or_else(|| panic!("{file} has no test {test}"))
}

/// Whether `text` cites `reference`, a row or a section of the spec: as
/// itself, and not as the start of another. "E-E16" doesn't cite E-E1.
fn cites(text: &str, reference: &str) -> bool {
    text.match_indices(reference).any(|(at, _)| {
        let before = text[..at].chars().next_back();
        let after = text[at + reference.len()..].chars().next();
        !before.is_some_and(char::is_alphanumeric) && !after.is_some_and(|c| c.is_ascii_digit())
    })
}

/// The rows that `text` cites: each `E-`, a capital letter and digits that
/// doesn't follow a letter or a digit.
fn cited_rows(text: &str) -> Vec<String> {
    text.match_indices("E-")
        .filter(|(at, _)| {
            !text[..*at]
                .chars()
                .next_back()
                .is_some_and(char::is_alphanumeric)
        })
        .filter_map(|(at, _)| {
            let rest = &text[at + 2..];
            let letter = rest.chars().next().filter(char::is_ascii_uppercase)?;
            let digits: String = rest[1..].chars().take_while(char::is_ascii_digit).collect();
            (!digits.is_empty()).then(|| format!("E-{letter}{digits}"))
        })
        .collect()
}

/// The files under `directory` whose names end in `extension`, with what
/// they hold.
fn files(directory: &Path, extension: &str) -> Vec<(String, String)> {
    let mut found = Vec::new();
    let entries = std::fs::read_dir(directory)
        .unwrap_or_else(|err| panic!("reading {}: {err}", directory.display()));
    for entry in entries {
        let path = entry.unwrap().path();
        if path.is_dir() {
            found.extend(files(&path, extension));
        } else if path.extension().is_some_and(|found| found == extension) {
            let text = std::fs::read_to_string(&path).unwrap();
            found.push((path.display().to_string(), text));
        }
    }
    found
}

/// The rows of spec §11, in its order, part by part: each part's heading,
/// and the first cell of each line of its table that is a row.
fn spec_rows() -> Vec<(&'static str, Vec<&'static str>)> {
    let mut parts: Vec<(&str, Vec<&str>)> = Vec::new();
    for line in SPEC
        .lines()
        .skip_while(|line| !line.starts_with("## §11 — "))
        .skip(1)
        .take_while(|line| !line.starts_with("## "))
    {
        if let Some(heading) = line.strip_prefix("### ") {
            parts.push((heading, Vec::new()));
        } else if line.starts_with('|') {
            let cell = cells(line)[0];
            if cited_rows(cell) == [cell] {
                let (heading, rows) = parts
                    .last_mut()
                    .unwrap_or_else(|| panic!("spec §11: {cell} comes before a part"));
                assert!(!heading.is_empty());
                rows.push(cell);
            }
        }
    }
    parts
}

/// `ROWS` is spec §11: the same parts in its order, each with the rows the
/// spec gives it, numbered from 1 with none left out. A revision of the spec
/// that adds, moves or removes a row fails here until `ROWS` and the
/// document follow it.
#[test]
fn the_rows_are_the_specs() {
    let parts = spec_rows();
    assert_eq!(parts.len(), ROWS.len(), "spec §11's parts: {parts:?}");
    for ((part, rows), (heading, prefix, count)) in parts.iter().zip(ROWS) {
        let expected: Vec<String> = (1..=count).map(|row| format!("{prefix}{row}")).collect();
        assert_eq!(rows, &expected, "spec §11, {part}, for `{heading}`");
    }
    let all: Vec<&str> = parts.iter().flat_map(|(_, rows)| rows.clone()).collect();
    assert_eq!(all, rows());
}

/// Sections 2 to 7 take the spec's rows, each in the section of its part,
/// and the document has each of them once and in the spec's order: a section
/// moved, or taken twice, fails here. The summary counts them.
#[test]
fn the_document_has_every_row_of_spec_11_in_its_order() {
    for (heading, prefix, count) in ROWS {
        let rows: Vec<&str> = table(heading).iter().map(|cells| cells[0]).collect();
        let expected: Vec<String> = (1..=count).map(|row| format!("{prefix}{row}")).collect();
        assert_eq!(rows, expected, "{heading}");
    }
    // The document as a whole, which `table` doesn't see: it reads the first
    // section with a heading. A line of a table takes a row when its first
    // cell is the row.
    let everywhere: Vec<&str> = DOCUMENT
        .lines()
        .filter(|line| line.starts_with('|'))
        .map(|line| cells(line)[0])
        .filter(|cell| cited_rows(cell) == [*cell])
        .collect();
    assert_eq!(everywhere, rows(), "the rows of docs/edge-cases.md");

    let total = rows().len();
    let tested = total - NOT_THE_PROGRAMS.len();
    for figure in [
        format!("its {total} rows"),
        format!("{tested} of the {total} rows"),
    ] {
        assert!(DOCUMENT.contains(&figure), "{figure}");
    }
}

/// Each row names the tests that show what the program does in it, and each
/// of them exists and cites the row in its doc comment. Only the rows that
/// the program has no part in name none.
#[test]
fn every_row_names_tests_that_cite_it() {
    for (heading, _, _) in ROWS {
        for cells in table(heading) {
            let [row, _, _, tests] = cells.as_slice() else {
                panic!("{heading}: {cells:?} isn't a row of four cells");
            };
            let tests = tests_in(tests);
            assert_eq!(
                tests.is_empty(),
                NOT_THE_PROGRAMS.contains(row),
                "{row}: {tests:?}"
            );
            for test in tests {
                let doc = doc_comment(test);
                assert!(cites(&doc, row), "{test} doesn't cite {row}: {doc}");
            }
        }
    }
}

/// Each of PIG-80's cases names tests that exist, and each of them cites one
/// of the rows the case falls under.
#[test]
fn every_case_of_the_issue_names_tests_that_cite_its_rows() {
    for cells in table(CASES) {
        let [case, rows, tests] = cells.as_slice() else {
            panic!("{CASES}: {cells:?} isn't a row of three cells");
        };
        let rows: Vec<&str> = rows.split(", ").collect();
        let tests = tests_in(tests);
        assert!(!tests.is_empty(), "{case}");
        for test in tests {
            let doc = doc_comment(test);
            assert!(
                rows.iter().any(|row| cites(&doc, row)),
                "{test} cites none of {rows:?}: {doc}"
            );
        }
    }
}

/// A row that a test, the program or a document of the repository cites is
/// a row of the spec: a typo, or a row that a revision of the spec removed,
/// is found here.
#[test]
fn every_row_cited_is_a_row_of_the_spec() {
    let rows = rows();
    let repository = Path::new(REPOSITORY).canonicalize().unwrap();
    let cited = [
        files(Path::new(INTEGRATION), "rs"),
        files(Path::new(SOURCE), "rs"),
        files(&repository.join("docs"), "md"),
        vec![(
            "README.md".to_owned(),
            std::fs::read_to_string(repository.join("README.md")).unwrap(),
        )],
    ]
    .concat();
    // The tests themselves are among them, with the document.
    assert!(cited
        .iter()
        .any(|(file, _)| file.ends_with("edge_cases.rs")));
    assert!(cited
        .iter()
        .any(|(file, _)| file.ends_with("edge-cases.md")));

    for (file, text) in cited {
        for row in cited_rows(&text) {
            assert!(rows.contains(&row), "{file} cites {row}, no row of §11");
        }
    }
}

/// What the checks above rest on: a row is cited as itself, and a cell's
/// tests are read as they are written.
#[test]
fn a_row_is_cited_as_itself() {
    assert!(cites("Spec E-E1: the cap", "E-E1"));
    assert!(cites("(spec E-E1, E-E16)", "E-E16"));
    assert!(!cites("Spec E-E16: at the cap", "E-E1"));
    assert!(!cites("Spec E-E10", "E-E1"));
    assert!(cites("Spec §7 and §9", "§9"));
    assert_eq!(
        cited_rows("Spec E-C10 and E-E1 (E-I7); TYPE-A1, E-, E-x1, E-C"),
        ["E-C10", "E-E1", "E-I7"]
    );
    assert_eq!(
        tests_in("`claim::a`, `state::raffle::tests::b`"),
        ["claim::a", "state::raffle::tests::b"]
    );
    assert!(tests_in("None").is_empty());
    assert_eq!(rows().len(), 60);
}
