//! Every SQL literal Haven hands `rusqlite`'s `execute`, `prepare`,
//! `prepare_cached` or `query_row` holds one statement: they refuse a second
//! at runtime (`MultipleStatement`), so one compiles and fails on a device.
//! A single trailing `;` is allowed; several statements go through
//! `execute_batch`.
//!
//! A source scan over every Rust file of both shipped crates. A `u64` or
//! `usize` bind needs no scan: it does not compile without the opt-in
//! `fallible_uint` feature, which Haven does not enable.

use std::path::Path;

const SINGLE_STATEMENT_CALLS: [&str; 4] =
    [".execute(", ".prepare(", ".prepare_cached(", ".query_row("];

/// The string literal starting at `at` (a `"…"` or raw `r#"…"#` literal), or
/// `None` when the argument is not a literal.
fn literal_at(source: &str, at: usize) -> Option<&str> {
    let rest = &source[at..];
    if let Some(body) = rest.strip_prefix('"') {
        let mut escaped = false;
        for (i, c) in body.char_indices() {
            match (escaped, c) {
                (true, _) => escaped = false,
                (false, '\\') => escaped = true,
                (false, '"') => return Some(&body[..i]),
                _ => {}
            }
        }
        return None;
    }
    let raw = rest.strip_prefix('r')?;
    let hashes = raw.len() - raw.trim_start_matches('#').len();
    let open = format!("{}\"", "#".repeat(hashes));
    let body = raw.strip_prefix(open.as_str())?;
    let close = format!("\"{}", "#".repeat(hashes));
    body.find(close.as_str()).map(|end| &body[..end])
}

/// Every `(file, line, literal)` that carries more than one statement.
fn multi_statement_literals(files: &[(String, String)]) -> Vec<(String, usize, String)> {
    let mut found = Vec::new();
    for (name, source) in files {
        for call in SINGLE_STATEMENT_CALLS {
            for (at, _) in source.match_indices(call) {
                let arg = at + call.len();
                let arg = arg + source[arg..].len() - source[arg..].trim_start().len();
                let Some(literal) = literal_at(source, arg) else {
                    continue;
                };
                let statement = literal.trim();
                let statement = statement.strip_suffix(';').unwrap_or(statement);
                if statement.contains(';') {
                    let line = source[..at].matches('\n').count() + 1;
                    found.push((name.clone(), line, literal.to_owned()));
                }
            }
        }
    }
    found
}

/// Every `.rs` file under `dir`, with its text.
fn rust_files(dir: &Path, found: &mut Vec<(String, String)>) {
    for entry in std::fs::read_dir(dir).expect("read a source directory") {
        let path = entry.expect("a directory entry").path();
        if path.is_dir() {
            rust_files(&path, found);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            let source = std::fs::read_to_string(&path).expect("read a source file");
            found.push((path.display().to_string(), source));
        }
    }
}

#[test]
fn haven_sqlite_statements_are_single_and_sign_typed() {
    let core = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    rust_files(&core.join("src"), &mut files);
    rust_files(&core.join("../haven/rust_builder/src"), &mut files);
    // Each store Haven keeps is among what was read, and calls SQLite there.
    for store in ["circle/storage.rs", "tiles/storage.rs", "mls/storage.rs"] {
        let scanned = files.iter().any(|(name, source)| {
            name.ends_with(store)
                && SINGLE_STATEMENT_CALLS
                    .iter()
                    .any(|call| source.contains(call))
        });
        assert!(scanned, "anti-vacuity: no SQL call was read in {store}");
    }

    let violations = multi_statement_literals(&files);
    assert!(
        violations.is_empty(),
        "rusqlite refuses a second statement in these calls at runtime; use \
         `execute_batch`: {violations:?}"
    );
}

#[test]
fn the_scan_catches_a_second_statement_in_every_literal_form() {
    let planted = [
        (
            "plain",
            r#"conn.execute("DELETE FROM a; DELETE FROM b", [])?;"#.to_owned(),
        ),
        (
            "raw",
            "conn.prepare(r#\"SELECT 1; SELECT 2\"#)?;".to_owned(),
        ),
        (
            "multi-line",
            "conn.query_row(\n    \"SELECT x FROM t;\n     DROP TABLE t\",\n    [],\n    |r| r.get(0),\n)?;"
                .to_owned(),
        ),
    ];
    for (form, source) in &planted {
        assert_eq!(
            multi_statement_literals(&[("planted.rs".to_owned(), source.clone())]).len(),
            1,
            "the {form} literal must be caught"
        );
    }
    let fine = r#"conn.execute("DELETE FROM a;", [])?; conn.execute_batch("A; B;")?;"#.to_owned();
    assert!(
        multi_statement_literals(&[("fine.rs".to_owned(), fine)]).is_empty(),
        "one trailing `;` and `execute_batch` are not violations"
    );
}
