//! The repository's Markdown against the team's issue tracker. The
//! repository is public and the tracker isn't, so a document says what the
//! work is in plain words ("the VRF spike", "the first devnet deploy"), never
//! by an issue's ID or link, which a reader couldn't open. A code comment may
//! still cite one.

use std::path::Path;

/// The repository, every Markdown file of which is held here.
const REPOSITORY: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");

/// The Markdown files under `directory`, with what they hold. Build output,
/// installed packages and hidden directories hold no documents, but
/// `.github`, whose templates are.
fn documents(directory: &Path) -> Vec<(String, String)> {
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
                found.extend(documents(&path));
            }
        } else if path.extension().is_some_and(|extension| extension == "md") {
            let text = std::fs::read_to_string(&path).unwrap();
            found.push((path.display().to_string(), text));
        }
    }
    found
}

/// The issues that `text` names: the tracker team's prefix with a number, or
/// a link into the tracker.
fn issues_named(text: &str) -> Vec<String> {
    let ids = text.match_indices("PIG-").filter_map(|(at, _)| {
        let number: String = text[at + 4..]
            .chars()
            .take_while(char::is_ascii_digit)
            .collect();
        (!number.is_empty()).then(|| format!("PIG-{number}"))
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
    let repository = Path::new(REPOSITORY).canonicalize().unwrap();
    let documents = documents(&repository);
    for name in [
        "README.md",
        "CLAUDE.md",
        "docs/security.md",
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
    assert_eq!(
        issues_named("https://linear.app/piggygang/issue/PIG-237"),
        ["PIG-237", "linear.app"]
    );
    assert!(issues_named(
        "[VRF spike](spikes/pig-114-vrf-on-devnet.md), `feature/pig-NNN-<slug>`, PIG-"
    )
    .is_empty());
}
