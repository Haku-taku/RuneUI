//! The compile-time CSS front end.
//!
//! Both macros take a string literal because a Rust token stream cannot tell
//! `div.card` from `div .card`: whitespace between a punctuation token and the
//! token after it is not recorded. With the text intact, the macros only add a
//! compile-time parse and a `LazyLock`; every rule goes through the same
//! `StyleSheet::parse` as a runtime sheet.

use std::path::PathBuf;

use proc_macro::TokenStream;
use quote::quote;
use syn::{LitStr, parse_macro_input};

/// Parse a CSS literal at compile time and embed the sheet.
///
/// The result is a `&'static StyleSheet` at `Origin::App`.
#[proc_macro]
pub fn css(input: TokenStream) -> TokenStream {
    let source = parse_macro_input!(input as LitStr);
    if let Err(error) = validate(&source) {
        return error.into_compile_error().into();
    }
    expand(&source)
}

/// Read a CSS file relative to the crate root, validate it, and embed the sheet.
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
    if let Err(error) = validate(&source) {
        return error.into_compile_error().into();
    }
    let absolute = LitStr::new(&file.to_string_lossy(), path.span());
    let included = quote! { include_str!(#absolute) };
    expand(&included)
}

/// `include` is a string literal or an `include_str!` expression.
fn expand(include: &impl quote::ToTokens) -> TokenStream {
    quote! {{
        static SHEET: ::std::sync::LazyLock<::ui_css::StyleSheet> =
            ::std::sync::LazyLock::new(|| {
                let source: &'static str = #include;
                match ::ui_css::StyleSheet::parse(source, ::ui_css::Origin::App) {
                    Ok(sheet) => sheet,
                    Err(diagnostics) => {
                        panic!("a `css!` sheet failed to parse: {diagnostics}")
                    }
                }
            });
        &*SHEET
    }}
    .into()
}

fn validate(source: &LitStr) -> Result<(), syn::Error> {
    match ::ui_css::StyleSheet::parse(&source.value(), ::ui_css::Origin::App) {
        Ok(_) => Ok(()),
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
