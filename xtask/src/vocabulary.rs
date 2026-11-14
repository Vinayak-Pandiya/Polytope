//! `cargo xtask lint-vocabulary` -- PLAN.md A4.
//!
//! "Chunk" is the 1024 m unit; the 32 m unit is a "section" (CLAUDE.md
//! invariant 15). Rejects identifiers containing `chunk` in the mesh and voxel
//! crates, where "section" is almost always what was meant. Crude by design:
//! a hand-written scan that skips comments and string literals.
//!
//! Escape hatch: a line containing `// vocabulary: chunk` is exempt.

use std::path::Path;

use anyhow::{Result, bail};
use walkdir::WalkDir;

const CRATES: [&str; 2] = ["crates/polytope-mesh/src", "crates/polytope-voxel/src"];
const MARKER: &str = "// vocabulary: chunk";

/// `(line, identifier)` for each offending identifier, 1-based lines.
fn scan(src: &str) -> Vec<(usize, String)> {
    let c: Vec<char> = src.chars().collect();
    let (mut i, mut line) = (0, 1);
    let mut found = Vec::new();
    while i < c.len() {
        let ch = c[i];
        let next = c.get(i + 1).copied();
        if ch == '\n' {
            line += 1;
            i += 1;
        } else if ch == '/' && next == Some('/') {
            while i < c.len() && c[i] != '\n' {
                i += 1;
            }
        } else if ch == '/' && next == Some('*') {
            // Rust block comments nest.
            let mut depth = 0;
            while i < c.len() {
                if c[i] == '/' && c.get(i + 1) == Some(&'*') {
                    depth += 1;
                    i += 2;
                } else if c[i] == '*' && c.get(i + 1) == Some(&'/') {
                    depth -= 1;
                    i += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    line += usize::from(c[i] == '\n');
                    i += 1;
                }
            }
        } else if ch == '"' {
            i += 1;
            while i < c.len() && c[i] != '"' {
                if c[i] == '\\' {
                    i += 1;
                }
                line += usize::from(c.get(i) == Some(&'\n'));
                i += 1;
            }
            i += 1;
        } else if ch == '\'' {
            // Char literal ('"', '\n') versus lifetime ('a).
            if next == Some('\\') {
                i += 2;
                while i < c.len() && c[i] != '\'' {
                    i += 1;
                }
                i += 1;
            } else if c.get(i + 2) == Some(&'\'') {
                i += 3;
            } else {
                i += 1;
            }
        } else if ch.is_alphabetic() || ch == '_' {
            let start = i;
            while i < c.len() && (c[i].is_alphanumeric() || c[i] == '_') {
                i += 1;
            }
            let ident: String = c[start..i].iter().collect();
            if ident.to_lowercase().contains("chunk") {
                found.push((line, ident));
            }
        } else {
            i += 1;
        }
    }
    found
}

/// Findings for one file's text, already formatted, marker lines exempt.
fn check(path: &str, src: &str) -> Vec<String> {
    let lines: Vec<&str> = src.lines().collect();
    scan(src)
        .into_iter()
        .filter(|(l, _)| !lines.get(l - 1).is_some_and(|t| t.contains(MARKER)))
        .map(|(l, id)| {
            format!(
                "{path}:{l}: identifier `{id}` contains \"chunk\" -- the 32 m unit is a section \
                 (CLAUDE.md invariant 15). If this really is the 1024 m chunk, mark the line \
                 `{MARKER}`."
            )
        })
        .collect()
}

pub fn run(root: &Path) -> Result<()> {
    let mut findings = Vec::new();
    for dir in CRATES {
        for entry in WalkDir::new(root.join(dir)).sort_by_file_name() {
            let entry = entry?;
            if entry.path().extension().is_some_and(|e| e == "rs") {
                let rel = entry.path().strip_prefix(root).unwrap_or(entry.path());
                let rel = rel.to_string_lossy().replace('\\', "/");
                findings.extend(check(&rel, &std::fs::read_to_string(entry.path())?));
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
        scan(src).into_iter().map(|(_, i)| i).collect()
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

    #[test]
    fn section_is_fine() {
        assert!(idents("struct SectionMesh; const SECTION_BITS: u8 = 5;").is_empty());
    }

    #[test]
    fn marker_allows_line() {
        let ok = "struct ChunkRoot; // vocabulary: chunk\n";
        assert!(check("f.rs", ok).is_empty());
        assert_eq!(check("f.rs", "struct ChunkRoot;\n").len(), 1);
    }

    #[test]
    fn line_numbers_survive_comments_and_strings() {
        let src = "/* a\nb */\nlet s = \"x\ny\";\nfn chunky() {}\n";
        assert_eq!(scan(src), [(5, "chunky".to_string())]);
        let msg = &check("p.rs", src)[0];
        assert!(msg.starts_with("p.rs:5: identifier `chunky` contains \"chunk\""));
    }

    #[test]
    fn workspace_is_clean() {
        run(&crate::buildenv::repo_root()).unwrap();
    }
}
