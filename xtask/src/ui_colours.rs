//! `cargo xtask lint-ui-colours` -- PLAN.md G6.
//!
//! "A grep finds no colour literals in `polytope-ui`", as a check that can fail.
//! Every colour a widget draws comes from the title's `Theme`; one written in the
//! crate is one a title cannot change.
//!
//! Tokens, not text, so comments and strings do not count. Rejected in
//! `crates/polytope-ui/src`: anything reached through a colour type
//! (`Color::srgb(..)`, `Color::WHITE`, `Srgba { .. }`, `Hsla::new(..)`) and Bevy's
//! named palettes. The bare type `Color` in a field or signature is fine. Tests of
//! the crate live in `tests/`, which is not scanned: a token set is made of colours.

use std::path::Path;

use anyhow::{Context, Result, bail};
use proc_macro2::{TokenStream, TokenTree};
use walkdir::WalkDir;

const DIR: &str = "crates/polytope-ui/src";

/// Colour spaces: naming one at all means building a colour by hand.
const SPACES: [&str; 10] = [
    "Srgba",
    "LinearRgba",
    "Hsla",
    "Hsva",
    "Hwba",
    "Laba",
    "Lcha",
    "Oklaba",
    "Oklcha",
    "Xyza",
];

/// `(line, what)` for each colour value in `src`.
fn scan(src: &str) -> Result<Vec<(usize, String)>> {
    fn walk(tokens: TokenStream, found: &mut Vec<(usize, String)>) {
        let tokens: Vec<TokenTree> = tokens.into_iter().collect();
        for (i, t) in tokens.iter().enumerate() {
            match t {
                TokenTree::Group(g) => walk(g.stream(), found),
                TokenTree::Ident(id) => {
                    let name = id.to_string();
                    let path = matches!(tokens.get(i + 1), Some(TokenTree::Punct(p)) if p.as_char() == ':')
                        && matches!(tokens.get(i + 2), Some(TokenTree::Punct(p)) if p.as_char() == ':');
                    if SPACES.contains(&name.as_str())
                        || name == "palettes"
                        || (name == "Color" && path)
                    {
                        found.push((id.span().start().line, name));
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

pub fn run(root: &Path) -> Result<()> {
    let (mut files, mut findings) = (0, 0);
    for entry in WalkDir::new(root.join(DIR)).sort_by_file_name() {
        let entry = entry?;
        if entry.path().extension().is_some_and(|e| e == "rs") {
            files += 1;
            let path = entry.path().display();
            let src = std::fs::read_to_string(entry.path())?;
            for (line, what) in scan(&src).with_context(|| path.to_string())? {
                findings += 1;
                eprintln!(
                    "{path}:{line}: `{what}` is a colour value -- widgets take colours from the \
                     `Theme` tokens (PLAN.md G6)."
                );
            }
        }
    }
    if files == 0 {
        bail!("lint-ui-colours scanned nothing: no .rs file under {DIR}");
    }
    if findings > 0 {
        bail!("lint-ui-colours found {findings} problem(s)");
    }
    println!("lint-ui-colours ok ({files} files)");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colour_values_are_found_in_every_form() {
        for src in [
            "fn f() { g(Color::srgb(1.0, 0.0, 0.0)); }",
            "const C: Color = Color::WHITE;",
            "fn f() { bevy::color::Color::hsl(1.0, 0.5, 0.5); }",
            "fn f() { Srgba { red: 1.0, ..d }; }",
            "use bevy::color::palettes::css::RED;",
            "fn f() { vec![Oklcha::new(0.5, 0.1, 3.0, 1.0)]; }",
        ] {
            assert_eq!(scan(src).unwrap().len(), 1, "{src}");
        }
    }

    #[test]
    fn the_type_comments_and_strings_are_fine() {
        let src = "/// Color::WHITE\nstruct S { c: Color, d: Option<Color> }\n\
                   fn f(c: Color) -> Color { let _ = \"Color::RED\"; c }";
        assert!(scan(src).unwrap().is_empty());
    }

    #[test]
    fn the_crate_is_clean() {
        run(&crate::buildenv::repo_root()).unwrap();
    }
}
