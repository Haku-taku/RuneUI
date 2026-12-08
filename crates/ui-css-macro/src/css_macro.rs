//! The compile-time CSS front end.
//!
//! Both macros take a string literal because a Rust token stream cannot tell
//! `div.card` from `div .card`: whitespace between a punctuation token and the
//! token after it is not recorded. With the text intact, the macros parse and
//! validate it here, then emit the constructor for the same `StyleSheet` IR a
//! runtime parse would produce.

use std::path::PathBuf;

use proc_macro::TokenStream;
use quote::quote;
use syn::{LitStr, parse_macro_input};
use ui_css::{Origin, StyleSheet};

mod codegen;

/// Parse a CSS literal at compile time and emit its sheet constructor.
///
/// The result is a [`ui_css::CompiledSheet`] at `Origin::App`; the source text is
/// not retained.
#[proc_macro]
pub fn css(input: TokenStream) -> TokenStream {
    let source = parse_macro_input!(input as LitStr);
    match parse(&source) {
        Ok(sheet) => expand(None, &sheet),
        Err(error) => error.into_compile_error().into(),
    }
}

/// Read a CSS file relative to the crate root, compile it, and track the file.
///
/// The generated `include_str!` makes Cargo track the file for rebuilds.
#[proc_macro]
pub fn css_file(input: TokenStream) -> TokenStream {
    let path = parse_macro_input!(input as LitStr);
    let file = match resolve(&path) {
        Ok(file) => file,
        Err(error) => return error.into_compile_error().into(),
    };
    let contents = match std::fs::read_to_string(&file) {
        Ok(contents) => contents,
        Err(error) => {
            let message = format!("cannot read `{}`: {error}", file.display());
            return syn::Error::new(path.span(), message)
                .into_compile_error()
                .into();
        }
    };
    let source = LitStr::new(&contents, path.span());
    let absolute = LitStr::new(&file.to_string_lossy(), path.span());
    match parse(&source) {
        Ok(sheet) => expand(
            Some(quote!(
                const _: &str = include_str!(#absolute);
            )),
            &sheet,
        ),
        Err(error) => error.into_compile_error().into(),
    }
}

fn expand(track: Option<proc_macro2::TokenStream>, sheet: &StyleSheet) -> TokenStream {
    let sheet = codegen::sheet(sheet);
    quote! {{
        #track
        static SHEET: ::std::sync::LazyLock<::ui_css::StyleSheet> =
            ::std::sync::LazyLock::new(|| #sheet);
        ::ui_css::CompiledSheet::new(&SHEET)
    }}
    .into()
}

fn parse(source: &LitStr) -> Result<StyleSheet, syn::Error> {
    match StyleSheet::parse(&source.value(), Origin::App) {
        Ok(sheet) => Ok(sheet),
        Err(diagnostics) => {
            let mut combined: Option<syn::Error> = None;
            for diagnostic in diagnostics.iter() {
                let error = syn::Error::new(source.span(), diagnostic.to_string());
                combined = Some(match combined {
                    Some(mut previous) => {
                        previous.combine(error);
                        previous
                    }
                    None => error,
                });
            }
            match combined {
                Some(error) => Err(error),
                None => Err(syn::Error::new(
                    source.span(),
                    "the CSS parser rejected the sheet without a diagnostic",
                )),
            }
        }
    }
}

fn resolve(path: &LitStr) -> Result<PathBuf, syn::Error> {
    let manifest = std::env::var_os("CARGO_MANIFEST_DIR")
        .ok_or_else(|| syn::Error::new(path.span(), "CARGO_MANIFEST_DIR is not set"))?;
    Ok(PathBuf::from(manifest).join(path.value()))
}
