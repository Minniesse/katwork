use std::{
    collections::BTreeSet,
    fs, io,
    path::{Path, PathBuf},
};

/// The docx-rs items KatWork may use: the document builder only. docx-rs's reader
/// (`read_docx`, `read_xml` and the rest, re-exported at its root) goes through zip 8.6's read
/// code, whose advisories `deny.toml` ignores on the strength of this test.
const DOCX_RS_BUILDER: &[&str] = &[
    "AbstractNumbering",
    "Docx",
    "IndentLevel",
    "Level",
    "LevelJc",
    "LevelOverride",
    "LevelText",
    "NumberFormat",
    "Numbering",
    "NumberingId",
    "Paragraph",
    "Run",
    "RunFonts",
    "SpecialIndentType",
    "Start",
    "Style",
    "StyleType",
    "Table",
    "TableCell",
    "TableRow",
    "VertAlignType",
];

/// docx-rs's reader functions, which no KatWork source may name in any form (clippy's
/// `disallowed-methods` also bans them, following renames and re-exports).
pub(super) const DOCX_RS_READERS: &[&str] = &[
    "read_docx",
    "read_docx_with_options",
    "read_xml",
    "read_zip",
    "read_document_rels",
    "extract_xml_package_parts",
];

/// `source` with every comment removed and every string and character literal emptied, so a
/// name inside one is neither found nor hidden.
pub(super) fn code_only(source: &str) -> String {
    let chars: Vec<char> = source.chars().collect();
    let ident = |c: char| c.is_alphanumeric() || c == '_';
    let mut out = String::with_capacity(source.len());
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied();
        if c == '/' && next == Some('/') {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
        } else if c == '/' && next == Some('*') {
            let mut depth = 0;
            while i < chars.len() {
                if chars[i] == '/' && chars.get(i + 1) == Some(&'*') {
                    depth += 1;
                    i += 2;
                } else if chars[i] == '*' && chars.get(i + 1) == Some(&'/') {
                    depth -= 1;
                    i += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    i += 1;
                }
            }
            out.push(' ');
        } else if c == 'r' && matches!(next, Some('"' | '#')) && {
            // `r` starts a raw string alone or after a `b` or `c` prefix (br"..", cr#".."#).
            let mut before = out.chars().rev();
            match before.next() {
                Some('b' | 'c') => !before.next().is_some_and(ident),
                last => !last.is_some_and(ident),
            }
        } {
            // A raw string: r"..", r#".."#, and so on.
            let mut hashes = 0;
            let mut j = i + 1;
            while chars.get(j) == Some(&'#') {
                hashes += 1;
                j += 1;
            }
            if chars.get(j) != Some(&'"') {
                out.push(c);
                i += 1;
                continue;
            }
            j += 1;
            loop {
                if j >= chars.len() {
                    break;
                }
                if chars[j] == '"' && (1..=hashes).all(|h| chars.get(j + h) == Some(&'#')) {
                    j += 1 + hashes;
                    break;
                }
                j += 1;
            }
            out.push_str("\"\"");
            i = j;
        } else if c == '"' {
            i += 1;
            while i < chars.len() && chars[i] != '"' {
                i += if chars[i] == '\\' { 2 } else { 1 };
            }
            i += 1;
            out.push_str("\"\"");
        } else if c == '\'' && (next == Some('\\') || chars.get(i + 2) == Some(&'\'')) {
            // A character literal; `'a` alone is a lifetime.
            i += 1;
            while i < chars.len() && chars[i] != '\'' {
                i += if chars[i] == '\\' { 2 } else { 1 };
            }
            i += 1;
            out.push_str("' '");
        } else {
            out.push(c);
            i += 1;
        }
    }
    out
}

/// Every whole-word occurrence of `word` in `code`, as byte offsets.
pub(super) fn word_at(code: &str, word: &str) -> Vec<usize> {
    let ident = |c: char| c.is_alphanumeric() || c == '_';
    code.match_indices(word)
        .map(|(at, _)| at)
        .filter(|&at| {
            !code[..at].chars().next_back().is_some_and(ident)
                && !code[at + word.len()..].chars().next().is_some_and(ident)
        })
        .collect()
}

/// Why `code` uses docx-rs beyond the builder types, if it does: every `docx_rs` must be
/// followed directly by `::` and an allowed type, or by `::{..}` listing allowed types (each
/// optionally renamed with `as`), with no nested braces.
pub(super) fn docx_rs_misuse(code: &str) -> Option<String> {
    let ident = |c: char| c.is_alphanumeric() || c == '_';
    for at in word_at(code, "docx_rs") {
        let Some(rest) = code[at + "docx_rs".len()..].strip_prefix("::") else {
            return Some("`docx_rs` not followed directly by `::`".into());
        };
        if let Some(list) = rest.strip_prefix('{') {
            let Some(end) = list.find('}') else {
                return Some("an unclosed `docx_rs::{`".into());
            };
            let list = &list[..end];
            if list.contains('{') {
                return Some("nested braces in a `docx_rs::{..}` list".into());
            }
            for item in list.split(',').map(str::trim).filter(|i| !i.is_empty()) {
                let words: Vec<&str> = item.split_whitespace().collect();
                let ok = match words.as_slice() {
                    [name] => DOCX_RS_BUILDER.contains(name),
                    [name, "as", alias] => {
                        DOCX_RS_BUILDER.contains(name) && alias.chars().all(ident)
                    }
                    _ => false,
                };
                if !ok {
                    return Some(format!("`docx_rs::{{{item}}}`"));
                }
            }
        } else {
            let name: String = rest.chars().take_while(|&c| ident(c)).collect();
            if !DOCX_RS_BUILDER.contains(&name.as_str()) {
                return Some(format!("`docx_rs::{name}`"));
            }
        }
    }
    None
}

/// Returns whether this source uses the DOCX builder. All other uses fail.
pub(super) fn check_docx_rs_names(relative: &Path, source: &str) -> bool {
    let code = code_only(source);
    assert!(
        word_at(&code, "katwork_docx_builder").is_empty()
            || relative == Path::new("crates/katwork/src/docs/write_docx.rs"),
        "only the DOCX writer may use katwork-docx-builder: {}",
        relative.display()
    );
    for reader in DOCX_RS_READERS {
        assert!(
            word_at(&code, reader).is_empty(),
            "{} names docx-rs's reader `{reader}`",
            relative.display()
        );
    }
    if word_at(&code, "docx_rs").is_empty() {
        return false;
    }
    if let Some(why) = docx_rs_misuse(&code) {
        panic!(
            "{} uses docx-rs beyond its builder: {why}",
            relative.display()
        );
    }
    assert_eq!(
        relative,
        Path::new("crates/katwork-docx-builder/src/lib.rs"),
        "only the DOCX builder crate may use docx-rs"
    );
    true
}

/// Rustc writes an empty rule for each input after the output rules. Those rules
/// preserve spaces in paths and distinguish rustc dep-info from Cargo's flattened
/// artifact dep-info.
pub(super) fn compiled_inputs_for_build(
    root: &Path,
    build_root: &Path,
    target: &Path,
) -> io::Result<BTreeSet<PathBuf>> {
    fn visit(
        build_root: &Path,
        source_dirs: &[PathBuf],
        dir: &Path,
        inputs: &mut BTreeSet<PathBuf>,
    ) -> io::Result<()> {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let path = entry.path();
            if entry.file_type()?.is_dir() {
                visit(build_root, source_dirs, &path, inputs)?;
            } else if path.extension().is_some_and(|ext| ext == "d") {
                let info = fs::read_to_string(&path)?;
                let deps: Vec<_> = info
                    .lines()
                    .filter(|line| !line.starts_with("# env-dep:"))
                    .filter_map(|line| line.strip_suffix(':'))
                    .map(|file| build_root.join(file.replace(r"\ ", " ")))
                    .collect();
                // Clippy may list its configuration before the crate root.
                if deps
                    .iter()
                    .any(|file| source_dirs.iter().any(|dir| file.starts_with(dir)))
                {
                    inputs.extend(deps);
                }
            }
        }
        Ok(())
    }

    let source_dirs = [
        root.join("crates"),
        root.join("fuzz/../crates"),
        root.join("fuzz/fuzz_targets"),
    ];
    let mut inputs = BTreeSet::new();
    visit(build_root, &source_dirs, target, &mut inputs)?;
    Ok(inputs)
}

pub(super) fn check_compiled_sources(
    root: &Path,
    build_root: &Path,
    target: &Path,
    entries: &[PathBuf],
) {
    let inputs = compiled_inputs_for_build(root, build_root, target)
        .unwrap_or_else(|err| panic!("cannot read dep-info in {}: {err}", target.display()));
    let mut saw_builder = false;
    let mut scanned = BTreeSet::new();
    for path in inputs {
        let path = path.canonicalize().unwrap_or_else(|err| {
            panic!(
                "dep-info input {}: {err}; rebuild in a clean target directory",
                path.display()
            )
        });
        let relative = path.strip_prefix(root).unwrap_or(&path);
        if !scanned.insert(path.clone()) {
            continue;
        }
        let bytes = fs::read(&path)
            .unwrap_or_else(|err| panic!("dep-info input {}: {err}", relative.display()));
        // Dep-info also lists data from include_bytes! and include_str!. Rust
        // modules must be UTF-8 and may use any extension.
        if let Ok(source) = std::str::from_utf8(&bytes) {
            saw_builder |= check_docx_rs_names(relative, source);
        }
    }
    for entry in entries {
        assert!(
            scanned.contains(&root.join(entry)),
            "no dep-info for {} in {}; build this target first",
            entry.display(),
            target.display()
        );
    }
    assert!(saw_builder, "dep-info includes the DOCX builder");
}
