//! `cargo xtask lint-vocabulary` -- PLAN.md A4.
//!
//! "Chunk" is the 1024 m unit; the 32 m unit is a "section" (CLAUDE.md
//! invariant 15). Rejects identifiers containing `chunk` in the mesh and voxel
//! crates, where "section" is almost always what was meant. Crude by design:
//! any identifier token containing `chunk`, outside comments and literals.
//!
//! Escape hatch: a line containing `// vocabulary: chunk` is exempt.

use std::path::Path;

use anyhow::{Context, Result, bail};
use proc_macro2::{TokenStream, TokenTree};
use walkdir::WalkDir;

const CRATES: [&str; 2] = ["crates/polytope-mesh/src", "crates/polytope-voxel/src"];
const MARKER: &str = "// vocabulary: chunk";

/// Slice and iterator APIs from std and rayon; not our vocabulary.
const STD_NAMES: [&str; 12] = [
    "as_chunks",
    "as_chunks_mut",
    "chunks",
    "chunks_mut",
    "chunks_exact",
    "chunks_exact_mut",
    "rchunks",
    "rchunks_mut",
    "par_chunks",
    "par_chunks_mut",
    "Chunks",
    "ChunksExact",
];

/// `(line, identifier)` for each offending identifier, 1-based lines.
/// Tokenized by proc-macro2, so comments and every literal form are skipped
/// by the real lexer rather than by hand.
fn scan(src: &str) -> Result<Vec<(usize, String)>> {
    fn walk(tokens: TokenStream, found: &mut Vec<(usize, String)>) {
        for t in tokens {
            match t {
                TokenTree::Group(g) => walk(g.stream(), found),
                TokenTree::Ident(i) => {
                    let name = i.to_string();
                    if name.to_lowercase().contains("chunk") && !STD_NAMES.contains(&name.as_str())
                    {
                        found.push((i.span().start().line, name));
                    }
                }
                _ => {}
            }
        }
    }
    let tokens: TokenStream = src
        .parse()
        .map_err(|e| anyhow::anyhow!("cannot tokenize: {e}"))?;
    let mut found = Vec::new();
    walk(tokens, &mut found);
    Ok(found)
}

/// Findings for one file's text, already formatted, marker lines exempt.
fn check(path: &str, src: &str) -> Result<Vec<String>> {
    let lines: Vec<&str> = src.lines().collect();
    Ok(scan(src)
        .with_context(|| path.to_string())?
        .into_iter()
        .filter(|(l, _)| !lines.get(l - 1).is_some_and(|t| t.contains(MARKER)))
        .map(|(l, id)| {
            format!(
                "{path}:{l}: identifier `{id}` contains \"chunk\" -- the 32 m unit is a section \
                 (CLAUDE.md invariant 15). If this really is the 1024 m chunk, mark the line \
                 `{MARKER}`."
            )
        })
        .collect())
}

pub fn run(root: &Path) -> Result<()> {
    let mut findings = Vec::new();
    for dir in CRATES {
        for entry in WalkDir::new(root.join(dir)).sort_by_file_name() {
            let entry = entry?;
            if entry.path().extension().is_some_and(|e| e == "rs") {
                let rel = entry.path().strip_prefix(root).unwrap_or(entry.path());
                let rel = rel.to_string_lossy().replace('\\', "/");
                findings.extend(check(&rel, &std::fs::read_to_string(entry.path())?)?);
            }
        }
    }
    for f in &findings {
        eprintln!("{f}");
    }
    if !findings.is_empty() {
        bail!("lint-vocabulary found {} problem(s)", findings.len());
    }
    println!("lint-vocabulary ok");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn idents(src: &str) -> Vec<String> {
        scan(src).unwrap().into_iter().map(|(_, i)| i).collect()
    }

    #[test]
    fn flags_identifier_forms() {
        let src = "struct ChunkMesh; const CHUNK_BITS: u8 = 5; fn chunk_size(chunk: u8) {}";
        assert_eq!(
            idents(src),
            ["ChunkMesh", "CHUNK_BITS", "chunk_size", "chunk"]
        );
    }

    #[test]
    fn ignores_comments_and_strings() {
        let src = "// chunk\n/// chunk docs\n//! chunk\n/* chunk /* nested chunk */ chunk */\n\
                   let s = \"chunk \\\" chunk\"; let q = '\"'; let l: &'a u8;\n";
        assert!(idents(src).is_empty());
    }

    /// Literals with odd quotes used to desynchronise a hand-written scanner
    /// and hide every later offender in the file.
    #[test]
    fn offender_after_awkward_literals_is_still_found() {
        for lit in [
            r##"r#"say "hi"#"##,
            r#"r"C:\""#,
            r#"['\'', '"']"#,
            r#"b"\"""#,
        ] {
            let src =
                format!("const D: _ = {lit};\nfn real_chunk<'a>() {{}}\nconst X: &str = \"end\";");
            assert_eq!(
                scan(&src).unwrap(),
                [(2, "real_chunk".to_string())],
                "{lit}"
            );
        }
    }

    #[test]
    fn std_slice_apis_are_not_flagged() {
        assert!(idents("fn f(d: &[u8]) { d.chunks_exact(32); d.chunks(4); }").is_empty());
        assert_eq!(
            idents("let num_chunks = 1; let r#chunk = 2;"),
            ["num_chunks", "r#chunk"]
        );
    }

    #[test]
    fn section_is_fine() {
        assert!(idents("struct SectionMesh; const SECTION_BITS: u8 = 5;").is_empty());
    }

    #[test]
    fn marker_allows_line() {
        let ok = "struct ChunkRoot; // vocabulary: chunk\n";
        assert!(check("f.rs", ok).unwrap().is_empty());
        assert_eq!(check("f.rs", "struct ChunkRoot;\n").unwrap().len(), 1);
    }

    #[test]
    fn line_numbers_survive_comments_and_strings() {
        let src = "/* a\nb */\nlet s = \"x\ny\";\nfn chunky() {}\n";
        assert_eq!(scan(src).unwrap(), [(5, "chunky".to_string())]);
        let msg = &check("p.rs", src).unwrap()[0];
        assert!(msg.starts_with("p.rs:5: identifier `chunky` contains \"chunk\""));
    }

    #[test]
    fn workspace_is_clean() {
        run(&crate::buildenv::repo_root()).unwrap();
    }
}
