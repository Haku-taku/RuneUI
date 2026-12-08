// SPDX-License-Identifier: Apache-2.0 OR MIT
// Added by the UI framework vendor patch; see patches/series.

use quote::quote;
use std::{env, fs, path::PathBuf};
use syn::{ForeignItem, Item};

pub fn generate() -> anyhow::Result<()> {
    let architecture = env::var("CARGO_CFG_TARGET_ARCH")?;
    let filename = match architecture.as_str() {
        "x86_64" => "x86_64_unknown_linux_gnu.rs",
        "aarch64" => "aarch64_unknown_linux_gnu.rs",
        "arm" => "arm_unknown_linux_gnueabi.rs",
        _ => anyhow::bail!("unsupported Linux CEF architecture: {architecture}"),
    };
    let source = PathBuf::from("src/bindings").join(filename);
    println!("cargo::rerun-if-changed={}", source.display());
    println!("cargo::rerun-if-changed=build/runtime_loading.rs");
    let syntax = syn::parse_file(&fs::read_to_string(source)?)?;
    let mut declarations = Vec::new();
    let mut fields = Vec::new();
    let mut resolutions = Vec::new();
    let mut wrappers = Vec::new();
    for item in syntax.items {
        let Item::ForeignMod(foreign) = item else {
            declarations.push(quote!(#item));
            continue;
        };
        anyhow::ensure!(
            foreign
                .abi
                .name
                .as_ref()
                .is_some_and(|name| name.value() == "C"),
            "unexpected foreign ABI in CEF bindings"
        );
        for item in foreign.items {
            let ForeignItem::Fn(function) = item else {
                anyhow::bail!("unexpected non-function foreign item in CEF bindings");
            };
            let mut signature = function.sig;
            anyhow::ensure!(signature.variadic.is_none(), "variadic CEF function");
            let name = &signature.ident;
            anyhow::ensure!(
                name.to_string().starts_with("cef_"),
                "non-CEF foreign function"
            );
            let inputs = &signature.inputs;
            let output = &signature.output;
            let mut arguments = Vec::new();
            for input in inputs {
                let syn::FnArg::Typed(argument) = input else {
                    anyhow::bail!("unexpected CEF receiver");
                };
                let syn::Pat::Ident(identifier) = argument.pat.as_ref() else {
                    anyhow::bail!("unexpected CEF argument pattern");
                };
                arguments.push(identifier.ident.clone());
            }
            fields.push(quote!(pub(crate) #name: unsafe extern "C" fn(#inputs) #output));
            let symbol = syn::LitByteStr::new(format!("{name}\0").as_bytes(), name.span());
            resolutions.push(quote!(#name: unsafe { *library.get(#symbol)? }));
            signature.unsafety = Some(syn::token::Unsafe::default());
            signature.abi = Some(foreign.abi.clone());
            let attributes = function.attrs;
            wrappers.push(quote! {
                #(#attributes)*
                #[doc = "\n# Safety\nLoad the library first and obey the upstream C API contract."]
                pub #signature {
                    // SAFETY: the caller upholds the original C API contract; the table pins its library.
                    unsafe { (crate::runtime_loading::api().#name)(#(#arguments),*) }
                }
            });
        }
    }
    anyhow::ensure!(!fields.is_empty(), "no CEF functions found");
    let output = quote! {
        #(#declarations)*
        pub(crate) struct RuntimeApi { #(#fields,)* }
        impl RuntimeApi {
            // SAFETY: the caller loads a trusted library matching these generated C signatures.
            pub(crate) unsafe fn resolve(library: &libloading::Library) -> Result<Self, libloading::Error> {
                Ok(Self { #(#resolutions,)* })
            }
        }
        #(#wrappers)*
    };
    fs::write(
        PathBuf::from(env::var("OUT_DIR")?).join("runtime_bindings.rs"),
        output.to_string(),
    )?;
    Ok(())
}
