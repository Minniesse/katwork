#[path = "../crates/katwork/tests/support/docx_guard.rs"]
mod docx_guard;

use std::{env, path::PathBuf};

fn main() {
    let root = env::current_dir().unwrap().canonicalize().unwrap();
    let mut args = env::args_os().skip(1);
    let target = root.join(args.next().expect("missing target directory"));
    let build_root = root.join(args.next().expect("missing build root"));
    let entries: Vec<_> = args.map(PathBuf::from).collect();
    assert!(!entries.is_empty(), "missing expected crate roots");
    docx_guard::check_compiled_sources(&root, &build_root, &target, &entries);
    println!("DOCX reader guard passed for {}", target.display());
}
