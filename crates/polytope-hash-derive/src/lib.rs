//! `#[derive(CanonicalHash)]` -- PLAN.md D2, `SPEC.md` section 5.
//!
//! # Why a macro rather than a hand-written impl
//!
//! `SPEC.md` section 5 requires the field order to be "defined by a derive
//! macro, not by struct layout", and `VERIFICATION.md` section 1.3 requires that
//! reordering fields in source does *not* change the hash unless the declared
//! order changes. A derive that simply walked the fields in declaration order
//! would fail that: it would make the hash a function of source layout.
//!
//! So every field carries an explicit `#[hash(n)]` index, and the macro emits
//! them sorted by `n`. Moving a field up or down in the struct changes nothing.
//! Changing its index changes the hash, which is the point.
//!
//! A hand-written impl could declare an order too, but it cannot promise it
//! covers every field. This macro **fails to compile** if any field lacks an
//! index, which is what makes `VERIFICATION.md`'s sensitivity requirement --
//! changing any single component value changes the root -- a property of the
//! type rather than of someone's diligence.
//!
//! # Indices are protocol numbers
//!
//! An index is part of the state hash, so it is part of the replay protocol.
//! Treat them the way protobuf treats field numbers: assign once, never
//! renumber, and never reuse a retired number. Gaps are allowed and are the
//! correct outcome of deleting a field -- renumbering the survivors to close the
//! gap would change the hash of every entity for no reason.
//!
//! ```ignore
//! #[derive(CanonicalHash)]
//! struct Body {
//!     #[hash(1)] velocity: Fx,   // declaration order is irrelevant;
//!     #[hash(0)] position: Fx,   // position is hashed first because 0 < 1
//! }
//! ```

use proc_macro::TokenStream;
use quote::quote;
use syn::{Data, DeriveInput, Fields, LitInt, parse_macro_input, spanned::Spanned};

#[proc_macro_derive(CanonicalHash, attributes(hash))]
pub fn derive_canonical_hash(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    match expand(&input) {
        Ok(tokens) => tokens.into(),
        Err(err) => err.to_compile_error().into(),
    }
}

fn expand(input: &DeriveInput) -> syn::Result<proc_macro2::TokenStream> {
    if !input.generics.params.is_empty() {
        return Err(syn::Error::new(
            input.generics.span(),
            "CanonicalHash does not support generic types: a component's hash is \
             protocol, and a generic one would have a different layout per \
             instantiation",
        ));
    }

    let Data::Struct(data) = &input.data else {
        return Err(syn::Error::new(
            input.span(),
            "CanonicalHash applies to structs with named fields; an enum's \
             discriminant would need a declared encoding of its own",
        ));
    };
    let Fields::Named(fields) = &data.fields else {
        return Err(syn::Error::new(
            data.fields.span(),
            "CanonicalHash needs named fields, so that every field can carry a \
             #[hash(n)] index",
        ));
    };

    // (declared index, field name). Collected rather than emitted directly so
    // that the order can be checked and then sorted.
    let mut declared: Vec<(u32, &syn::Ident)> = Vec::new();
    for field in &fields.named {
        let name = field.ident.as_ref().expect("named field");
        let mut index = None;
        for attr in &field.attrs {
            if !attr.path().is_ident("hash") {
                continue;
            }
            if index.is_some() {
                return Err(syn::Error::new(
                    attr.span(),
                    "duplicate #[hash(..)] on one field",
                ));
            }
            index = Some(attr.parse_args::<LitInt>()?.base10_parse::<u32>()?);
        }
        let Some(index) = index else {
            return Err(syn::Error::new(
                field.span(),
                "every field needs a #[hash(n)] index: an unhashed field would be \
                 invisible to the state root, so a change to it would not show up \
                 in a replay comparison",
            ));
        };
        declared.push((index, name));
    }

    if declared.is_empty() {
        return Err(syn::Error::new(
            fields.span(),
            "CanonicalHash needs at least one field; an empty component hashes to \
             the same leaf for every entity",
        ));
    }

    declared.sort_by_key(|(index, _)| *index);
    for pair in declared.windows(2) {
        if pair[0].0 == pair[1].0 {
            return Err(syn::Error::new(
                pair[1].1.span(),
                "duplicate #[hash(..)] index: the declared order must be total, or \
                 the hash would depend on which field the compiler saw first",
            ));
        }
    }

    let name = &input.ident;
    let fields = declared.iter().map(|(_, field)| field);
    Ok(quote! {
        impl ::polytope_sim_core::CanonicalHash for #name {
            fn hash_canonical(&self, sink: &mut ::polytope_sim_core::FieldSink) {
                // Emitted in declared-index order, which is why moving a field
                // in the source changes nothing here.
                #(::polytope_sim_core::CanonicalHash::hash_canonical(&self.#fields, sink);)*
            }
        }
    })
}
