//! The repository's documents, against what a reader of a public repository
//! can open. The team's issue tracker isn't public, and neither are its other
//! repositories but `.github`, so:
//!
//! - A document says what the work is in plain words ("the VRF spike", "the
//!   first devnet deploy"), never by an issue's ID or link. A code comment may
//!   still cite one.
//! - No file links into another repository of the organisation but
//!   `.github`. The spec and the designs the program follows are in `docs/`.
//! - A relative link in a document names a file of the repository.
//! - A section of the spec or of a design document that a file cites is a
//!   section of its copy in `docs/`, and no file cites a document that the
//!   repository doesn't have.

use std::path::Path;

/// The repository, every Markdown file of which is held here.
const REPOSITORY: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");

/// The organisation's repositories that a file may link to: this one, and
/// `.github`, whose profile and templates are public. The rename to
/// `piggygang/raffles` adds the new name here.
const PUBLIC_REPOSITORIES: [&str; 2] = ["raffles-program", ".github"];

/// The prefixes of the tracker's teams whose issues the documents could name:
/// the program's own, and the one the spec and its designs began under.
const TEAMS: [&str; 2] = ["PIG-", "ALG-"];

/// The spec and the design documents in `docs/`, each with the names that
/// cite it: "spec §10", "Holder-proof §4", "prize escrow §7".
const DESIGNS: [(&str, &[&str]); 5] = [
    ("spec.md", &["spec"]),
    ("holder-proof.md", &["holder-proof", "holder proof"]),
    ("prize-escrow.md", &["prize escrow"]),
    ("registries.md", &["registries"]),
    ("rules.md", &["rules"]),
];

/// Citations of documents that stay with the services and the app: the system
/// architecture, its decisions and the app's rules template.
const NOT_HERE: [&str; 4] = ["architecture §", "architecture R", "ADR-", "template §"];

/// The files under `directory` whose names end in one of `extensions`, or
/// every file for none, with what they hold. Build output, installed
/// packages, git and the hidden directories hold no documents, but
/// `.github`, whose templates are. A file that isn't UTF-8 holds no text.
fn files(directory: &Path, extensions: &[&str]) -> Vec<(String, String)> {
    let mut found = Vec::new();
    let entries = std::fs::read_dir(directory)
        .unwrap_or_else(|err| panic!("reading {}: {err}", directory.display()));
    for entry in entries {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if path.is_dir() {
            let skipped = name == "target"
                || name == "node_modules"
                || (name.starts_with('.') && name != ".github");
            if !skipped {
                found.extend(files(&path, extensions));
            }
        } else if extensions.is_empty()
            || path
                .extension()
                .is_some_and(|extension| extensions.iter().any(|wanted| extension == *wanted))
        {
            if let Ok(text) = std::fs::read_to_string(&path) {
                found.push((path.display().to_string(), text));
            }
        }
    }
    found
}

/// The Markdown files of the repository, with what they hold.
fn documents(repository: &Path) -> Vec<(String, String)> {
    files(repository, &["md"])
}

/// The repository, as a canonical path.
fn repository() -> std::path::PathBuf {
    Path::new(REPOSITORY).canonicalize().unwrap()
}

/// Whether `file` is this one, whose tests spell out what they look for.
fn is_this_file(file: &str) -> bool {
    Path::new(file).ends_with(file!())
}

/// The issues that `text` names: a tracker team's prefix with a number, or a
/// link into the tracker.
fn issues_named(text: &str) -> Vec<String> {
    let ids = TEAMS.iter().flat_map(|team| {
        text.match_indices(team).filter_map(move |(at, _)| {
            let number: String = text[at + team.len()..]
                .chars()
                .take_while(char::is_ascii_digit)
                .collect();
            (!number.is_empty()).then(|| format!("{team}{number}"))
        })
    });
    let links = text
        .match_indices("linear.app")
        .map(|(_, link)| link.to_owned());
    ids.chain(links).collect()
}

/// No Markdown file of the repository names an issue: the README, `docs/`,
/// CLAUDE.md, the fixtures' READMEs and `.github`'s templates among them.
#[test]
fn no_document_names_an_issue_of_the_tracker() {
    let repository = repository();
    let documents = documents(&repository);
    for name in [
        "README.md",
        "CLAUDE.md",
        "docs/security.md",
        "docs/spec.md",
        "docs/spikes/pig-114-vrf-on-devnet.md",
        ".github/pull_request_template.md",
    ] {
        let path = repository.join(name).display().to_string();
        assert!(
            documents.iter().any(|(file, _)| *file == path),
            "{name} isn't among the documents"
        );
    }
    for (file, text) in documents {
        let issues = issues_named(&text);
        assert!(
            issues.is_empty(),
            "{file} names {issues:?}: say what the work is instead"
        );
    }
}

/// What the check above rests on: an issue is found by its ID or its link,
/// and a spike's file name or a branch name's pattern is no issue.
#[test]
fn an_issue_is_found_by_its_id_or_its_link() {
    assert_eq!(
        issues_named("as PIG-114 §3 has it, and PIG-80's cases"),
        ["PIG-114", "PIG-80"]
    );
    assert_eq!(issues_named("issue **ALG-578**"), ["ALG-578"]);
    assert_eq!(
        issues_named("https://linear.app/piggygang/issue/PIG-237"),
        ["PIG-237", "linear.app"]
    );
    assert!(issues_named(
        "[VRF spike](spikes/pig-114-vrf-on-devnet.md), `feature/pig-NNN-<slug>`, PIG-"
    )
    .is_empty());
}

/// The organisation's repositories that `text` links to, by name: each
/// `github.com/piggygang/<name>`, and each raw file of one.
fn repositories_linked(text: &str) -> Vec<String> {
    ["github.com/piggygang/", "githubusercontent.com/piggygang/"]
        .iter()
        .flat_map(|host| {
            text.match_indices(host).map(move |(at, _)| {
                let name: String = text[at + host.len()..]
                    .chars()
                    .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
                    .collect();
                name.strip_suffix(".git").unwrap_or(&name).to_owned()
            })
        })
        .collect()
}

/// Every file of the repository links only into this repository and
/// `.github`: no document sends a reader into a private one, and the README
/// explains the program without leaving the repository.
#[test]
fn no_file_links_into_a_private_repository() {
    let files = files(&repository(), &[]);
    // The check reads code and manifests too, not only the documents.
    for name in ["README.md", "Cargo.toml", "package.json", "idl-drift.sh"] {
        assert!(
            files.iter().any(|(file, _)| file.ends_with(name)),
            "{name} isn't among the files"
        );
    }
    assert!(files.iter().any(|(file, _)| is_this_file(file)));
    for (file, text) in files.iter().filter(|(file, _)| !is_this_file(file)) {
        for name in repositories_linked(text) {
            assert!(
                PUBLIC_REPOSITORIES.contains(&name.as_str()),
                "{file} links to piggygang/{name}, which isn't public: link to \
                 a copy in this repository instead"
            );
        }
    }
}

/// What the check above rests on: a repository is named up to the end of
/// its name, and the organisation itself is no repository.
#[test]
fn a_repository_is_found_by_its_name() {
    // The private link comes in two pieces, so that a search of the
    // repository for one finds none.
    assert_eq!(
        repositories_linked(concat!(
            "[spec](https://github.com/",
            "piggygang/applications/blob/main/docs/x.md), \
             git clone https://github.com/piggygang/raffles-program.git, \
             https://raw.githubusercontent.com/piggygang/raffles-program/v1/idls, \
             https://github.com/piggygang/.github and https://github.com/piggygang"
        )),
        [
            "applications",
            "raffles-program",
            ".github",
            "raffles-program"
        ]
    );
}

/// The targets of the Markdown links in `text`, as written: each `](…)`, up
/// to the title that may follow the target, and without the angle brackets
/// that may enclose it.
fn link_targets(text: &str) -> Vec<&str> {
    text.match_indices("](")
        .filter_map(|(at, _)| {
            let rest = &text[at + 2..];
            // A target in angle brackets may hold spaces and parentheses, but
            // no line break.
            match rest.strip_prefix('<') {
                Some(enclosed) => enclosed
                    .find('>')
                    .map(|end| &enclosed[..end])
                    .filter(|target| !target.contains('\n')),
                None => rest[..rest.find(')')?].split_whitespace().next(),
            }
        })
        .collect()
}

/// Whether a link's target is a file of the repository: no scheme, no
/// anchor alone, and no variable that a release fills in.
fn is_relative(target: &str) -> bool {
    !(target.contains("://")
        || target.starts_with('#')
        || target.starts_with("mailto:")
        || target.contains("${"))
}

/// Every relative link of a document names a file or a directory of the
/// repository, from the document's own directory: the design documents link
/// each other in `docs/`, and nothing links to a file that moved or that the
/// repository doesn't have.
#[test]
fn every_relative_link_names_a_file_of_the_repository() {
    let repository = repository();
    let documents = documents(&repository);
    let mut checked = 0;
    for (file, text) in &documents {
        let directory = Path::new(file).parent().unwrap();
        for target in link_targets(text).into_iter().filter(|t| is_relative(t)) {
            let path = target.split('#').next().unwrap();
            if path.is_empty() {
                continue;
            }
            let resolved = directory
                .join(path)
                .canonicalize()
                .unwrap_or_else(|err| panic!("{file} links to {target}, which isn't there: {err}"));
            assert!(
                resolved.starts_with(&repository),
                "{file} links to {target}, outside the repository"
            );
            checked += 1;
        }
    }
    // The design documents' links to each other are among them.
    assert!(checked > 100, "only {checked} relative links");
}

/// What the check above rests on: a link's target is read up to its `)`, and
/// only a target in the repository is relative.
#[test]
fn a_link_is_read_to_its_end() {
    assert_eq!(
        link_targets(
            "[spec](spec.md) §4, [x](https://x.y/z) and [r](#a), \
             [d](missing.md \"Design\"), [s](<my spec.md> \"Spec\"), \
             [g](<missing(copy).md>), [e]("
        ),
        [
            "spec.md",
            "https://x.y/z",
            "#a",
            "missing.md",
            "my spec.md",
            "missing(copy).md"
        ]
    );
    assert!(is_relative("../../docs/holder-proof.md#4--the-rule"));
    assert!(!is_relative("${REPOSITORY}/blob/${TAG}/docs/releases.md"));
    assert!(!is_relative("https://github.com/piggygang/raffles-program"));
}

/// A citation of a design document: the document's file, and what is cited
/// in it, as written ("§7c", "D14", "RD5").
#[derive(Debug, PartialEq)]
struct Citation {
    document: &'static str,
    cited: String,
}

/// The citations of the design documents in `text`: a document's name, then
/// a section ("spec §10", "registries §7c", "Holder-proof §4"), a decision
/// ("spec D14", "registries RD5") or a finding ("spec R2"); or a link to one,
/// then a section ("[prize escrow design](prize-escrow.md) §7"). A name ends a
/// word only where no letter or digit comes before it, so "subspec" is none.
fn citations(text: &str) -> Vec<Citation> {
    // ASCII lowercase keeps every byte where it was.
    let lower = text.to_ascii_lowercase();
    let mut found = Vec::new();
    for (document, names) in DESIGNS {
        let mut starts: Vec<usize> = Vec::new();
        for name in names {
            for (at, _) in lower.match_indices(name) {
                let before = lower[..at].chars().next_back();
                if !before.is_some_and(char::is_alphanumeric) {
                    starts.push(at + name.len());
                }
            }
        }
        let link = format!("{document}) ");
        starts.extend(
            lower
                .match_indices(&link)
                .map(|(at, _)| at + link.len() - 1),
        );
        for start in starts {
            let rest = &text[start..];
            let rest = rest.strip_prefix(" design").unwrap_or(rest);
            let Some(rest) = rest.strip_prefix(' ') else {
                continue;
            };
            // A group cites each of its members: "§4 to §6", "§3, §4 and §7c".
            let mut next = Some(rest);
            while let Some((cited, after)) = next.and_then(|rest| cited_at(document, rest)) {
                found.push(Citation { document, cited });
                next = [", and ", ", ", " and ", " or ", " to ", "–"]
                    .iter()
                    .find_map(|joint| after.strip_prefix(joint));
            }
        }
    }
    found
}

/// The section, decision or finding of `document` that `rest` starts with,
/// as written ("§7c", "D14", "RD5"), and what follows it.
fn cited_at<'a>(document: &str, rest: &'a str) -> Option<(String, &'a str)> {
    let kind = if rest.starts_with('§') {
        "§"
    } else if document == "registries.md" && rest.starts_with("RD") {
        "RD"
    } else if document == "spec.md" && (rest.starts_with('D') || rest.starts_with('R')) {
        &rest[..1]
    } else {
        return None;
    };
    let after = &rest[kind.len()..];
    let digits = after.chars().take_while(char::is_ascii_digit).count();
    if digits == 0 {
        return None;
    }
    // A letter is a subsection only where the word ends: "§7c", "§7c's", but
    // not "§2 and".
    let letter = after[digits..]
        .chars()
        .next()
        .filter(|c| kind == "§" && c.is_ascii_lowercase())
        .filter(|_| {
            !after[digits + 1..]
                .chars()
                .next()
                .is_some_and(char::is_alphanumeric)
        })
        .map_or(0, char::len_utf8);
    let end = kind.len() + digits + letter;
    Some((rest[..end].to_owned(), &rest[end..]))
}

/// Whether the design document `text` has what `cited` names: a section
/// "## §N — …", a subsection "### a — …" of it, or a row of its decisions or
/// findings.
fn has(text: &str, cited: &str) -> bool {
    if let Some(section) = cited.strip_prefix('§') {
        let digits: String = section.chars().take_while(char::is_ascii_digit).collect();
        let heading = format!("## §{digits} — ");
        let mut lines = text.lines().skip_while(|line| !line.starts_with(&heading));
        if lines.next().is_none() {
            return false;
        }
        return match section[digits.len()..].chars().next() {
            None => true,
            Some(letter) => lines
                .take_while(|line| !line.starts_with("## "))
                .any(|line| line.starts_with(&format!("### {letter} — "))),
        };
    }
    // A decision or a finding is the first cell of a row, as in "| D14 |", or
    // a finding named in the text, as in "(resolves R4)".
    text.contains(&format!("| {cited} |"))
        || text.match_indices(cited).any(|(at, _)| {
            let before = text[..at].chars().next_back();
            let after = text[at + cited.len()..].chars().next();
            !before.is_some_and(char::is_alphanumeric) && !after.is_some_and(|c| c.is_ascii_digit())
        })
}

/// A section, decision or finding of the spec or of a design document that a
/// document, the program, a test or a script cites is in its copy in `docs/`:
/// the copies keep the sections they were cited by when they moved here, and
/// a citation can't name one that a revision removed. No file cites a
/// document that stayed with the services or the app.
#[test]
fn every_design_document_cited_is_here() {
    let repository = repository();
    let designs: Vec<(&str, String)> = DESIGNS
        .iter()
        .map(|(document, _)| {
            let path = repository.join("docs").join(document);
            let text = std::fs::read_to_string(&path)
                .unwrap_or_else(|err| panic!("reading {}: {err}", path.display()));
            (*document, text)
        })
        .collect();
    let files = files(&repository, &["md", "rs", "sh", "mjs", "ts", "toml"]);
    assert!(files.iter().any(|(file, _)| is_this_file(file)));
    let mut checked = 0;
    let mut wrong = Vec::new();
    for (file, text) in files.iter().filter(|(file, _)| !is_this_file(file)) {
        for citation in citations(text) {
            let (_, design) = designs
                .iter()
                .find(|(document, _)| *document == citation.document)
                .unwrap();
            if !has(design, &citation.cited) {
                wrong.push(format!(
                    "{file} cites {} {}, which docs/{} doesn't have",
                    citation.document, citation.cited, citation.document
                ));
            }
            checked += 1;
        }
        let lower = text.to_ascii_lowercase();
        for cited in NOT_HERE {
            if lower.contains(&cited.to_ascii_lowercase()) {
                wrong.push(format!(
                    "{file} cites `{cited}`, which this repository doesn't have: \
                     say what it holds instead"
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    // The program's documents cite the spec and the designs hundreds of times.
    assert!(checked > 500, "only {checked} citations");
}

/// What the check above rests on: a citation is read with its document, and
/// the sections, decisions and findings are found where a document has them.
#[test]
fn a_citation_is_read_with_its_document() {
    let cited = |text| {
        citations(text)
            .into_iter()
            .map(|citation| format!("{} {}", citation.document, citation.cited))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        cited("Spec §4 to §6, spec D14, the spec, spec R2 and subspec §3"),
        ["spec.md §4", "spec.md §6", "spec.md D14", "spec.md R2"]
    );
    assert_eq!(
        cited("registries §3, §4, §7c, and §11 Q2, spec D3 and §8, spec §3–§7 or D9"),
        [
            "spec.md D3",
            "spec.md §8",
            "spec.md §3",
            "spec.md §7",
            "spec.md D9",
            "registries.md §3",
            "registries.md §4",
            "registries.md §7c",
            "registries.md §11"
        ]
    );
    assert_eq!(
        cited("registries §7c's checklist, Registries RD5, registries §11, Q1"),
        [
            "registries.md §7c",
            "registries.md RD5",
            "registries.md §11"
        ]
    );
    assert_eq!(
        cited("Holder-proof §4, holder proof §7, prize escrow design §6, rules §5"),
        [
            "holder-proof.md §4",
            "holder-proof.md §7",
            "prize-escrow.md §6",
            "rules.md §5"
        ]
    );
    assert_eq!(
        cited("[prize escrow design](prize-escrow.md) §7, [rules](rules.md), §2 a"),
        ["prize-escrow.md §7"]
    );
    assert_eq!(
        cited("the rules template §2, rules, §2 and §3"),
        Vec::<String>::new()
    );

    let design = "## §7 — Admin flows\n\n### a — Bootstrap\n\n## §8 — X\n\n### b — Y\n\
                  | D14 | Config | (resolves R4) R14";
    assert!(has(design, "§7"));
    assert!(has(design, "§7a"));
    assert!(!has(design, "§7b"));
    assert!(!has(design, "§9"));
    assert!(has(design, "D14"));
    assert!(has(design, "R4"));
    assert!(!has(design, "R1"));
    assert!(!has(design, "D1"));
}
