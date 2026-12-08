use std::collections::BTreeMap;

use proc_macro::TokenStream;
use proc_macro2::TokenStream as Tokens;
use quote::{format_ident, quote};
use syn::{Data, DeriveInput, Member, Path, Type, parse_macro_input, parse_quote};

#[proc_macro_derive(Component, attributes(ui))]
pub fn component(input: TokenStream) -> TokenStream {
    derive(input, "Component")
}

#[proc_macro_derive(Styled, attributes(ui))]
pub fn styled(input: TokenStream) -> TokenStream {
    derive(input, "Styled")
}

#[proc_macro_derive(NodeElement, attributes(ui))]
pub fn node_element(input: TokenStream) -> TokenStream {
    derive(input, "NodeElement")
}

#[proc_macro_derive(Interactive, attributes(ui))]
pub fn interactive(input: TokenStream) -> TokenStream {
    derive(input, "Interactive")
}

#[proc_macro_derive(Keyed, attributes(ui))]
pub fn keyed(input: TokenStream) -> TokenStream {
    derive(input, "Keyed")
}

#[proc_macro_derive(ParentElement, attributes(ui))]
pub fn parent_element(input: TokenStream) -> TokenStream {
    derive(input, "ParentElement")
}

#[proc_macro_derive(Slotted, attributes(ui))]
pub fn slotted(input: TokenStream) -> TokenStream {
    derive(input, "Slotted")
}

fn derive(input: TokenStream, capability: &str) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    expand(&input, capability)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

struct Target {
    member: Member,
    ty: Type,
    events: bool,
}

struct Mapping {
    path: Path,
    targets: BTreeMap<String, Target>,
    fields: Vec<Target>,
    view_eq: Option<Path>,
}

impl Mapping {
    fn parse(input: &DeriveInput) -> syn::Result<Self> {
        let mut explicit_path = None;
        let mut view_eq = None;
        for attribute in &input.attrs {
            if attribute.path().is_ident("ui") {
                attribute.parse_nested_meta(|meta| {
                    if meta.path.is_ident("view_eq") {
                        if view_eq.is_some() {
                            return Err(meta.error("duplicate view_eq path"));
                        }
                        view_eq = Some(meta.value()?.parse::<Path>()?);
                        return Ok(());
                    }
                    if !meta.path.is_ident("crate") {
                        return Err(meta.error("expected crate = path on the component type"));
                    }
                    if explicit_path.is_some() {
                        return Err(meta.error("duplicate crate path"));
                    }
                    explicit_path = Some(meta.value()?.parse::<Path>()?);
                    Ok(())
                })?;
            }
        }
        let path = match explicit_path {
            Some(path) => path,
            None => framework_path()?,
        };
        let Data::Struct(data) = &input.data else {
            return Err(syn::Error::new_spanned(
                input,
                "UI derives require a struct",
            ));
        };
        let mut targets = BTreeMap::new();
        let mut fields = Vec::new();
        for (index, field) in data.fields.iter().enumerate() {
            let member = field
                .ident
                .clone()
                .map_or_else(|| Member::Unnamed(syn::Index::from(index)), Member::Named);
            let mut events = false;
            for attribute in &field.attrs {
                if !attribute.path().is_ident("ui") {
                    continue;
                }
                attribute.parse_nested_meta(|meta| {
                    let Some(name) = meta.path.get_ident().map(ToString::to_string) else {
                        return Err(meta.error("expected a UI field mapping"));
                    };
                    if name == "events" {
                        if events {
                            return Err(meta.error("duplicate events mapping"));
                        }
                        events = true;
                        return Ok(());
                    }
                    if ![
                        "root",
                        "style",
                        "node",
                        "interaction",
                        "key",
                        "children",
                        "slots",
                        "delegate",
                    ]
                    .contains(&name.as_str())
                    {
                        return Err(meta.error("unknown UI field mapping"));
                    }
                    if targets.contains_key(&name) {
                        return Err(meta.error(format!("duplicate {name} mapping")));
                    }
                    targets.insert(
                        name,
                        Target {
                            member: member.clone(),
                            ty: field.ty.clone(),
                            events: false,
                        },
                    );
                    Ok(())
                })?;
            }
            fields.push(Target {
                member,
                ty: field.ty.clone(),
                events,
            });
        }
        Ok(Self {
            path,
            targets,
            fields,
            view_eq,
        })
    }

    fn target(&self, name: &str) -> syn::Result<&Target> {
        self.targets
            .get(name)
            .or_else(|| {
                ["style", "node", "interaction"]
                    .contains(&name)
                    .then(|| self.targets.get("root"))
                    .flatten()
            })
            .or_else(|| self.targets.get("delegate"))
            .or_else(|| {
                (self.fields.len() == 1)
                    .then(|| self.fields.first())
                    .flatten()
            })
            .ok_or_else(|| syn::Error::new_spanned(&self.path, format!("missing {name} target")))
    }
}

fn framework_path() -> syn::Result<Path> {
    // Prefer the vocabulary crate: `ui-host` is a facade, and a crate may depend on
    // it only for an example while its library still derives against `ui-core`.
    for package in ["ui-core", "ui-host"] {
        match proc_macro_crate::crate_name(package) {
            Ok(proc_macro_crate::FoundCrate::Itself) => {
                let name = format_ident!("{}", package.replace('-', "_"));
                return Ok(parse_quote!(::#name));
            }
            Ok(proc_macro_crate::FoundCrate::Name(name)) => {
                let name = format_ident!("{name}");
                return Ok(parse_quote!(::#name));
            }
            Err(_) => continue,
        }
    }
    Err(syn::Error::new(
        proc_macro2::Span::call_site(),
        "UI derive needs ui-host or ui-core, or #[ui(crate = path)]",
    ))
}

fn expand(input: &DeriveInput, capability: &str) -> syn::Result<Tokens> {
    let mapping = Mapping::parse(input)?;
    if capability != "Component" {
        return delegate(input, &mapping, capability);
    }
    let path = &mapping.path;
    let name = &input.ident;
    if mapping.targets.contains_key("delegate") {
        return Err(syn::Error::new_spanned(
            input,
            "Component requires explicit group mappings, not delegate",
        ));
    }
    let mut capabilities = Vec::new();
    let mut methods = Vec::new();
    let mut root = quote!(#path::RootAttributes::default());
    if let Some(target) = mapping.targets.get("root") {
        for group in ["style", "node", "interaction"] {
            if mapping.targets.contains_key(group) {
                return Err(syn::Error::new_spanned(
                    &target.member,
                    "root conflicts with separate style, node or interaction mappings",
                ));
            }
        }
        let member = &target.member;
        root = quote!(::core::clone::Clone::clone(&self.#member));
        capabilities.extend(["Styled", "NodeElement", "Interactive"]);
    } else {
        for (group, capability) in [
            ("style", "Styled"),
            ("node", "NodeElement"),
            ("interaction", "Interactive"),
        ] {
            if let Some(target) = mapping.targets.get(group) {
                let member = &target.member;
                let method = format_ident!("with_{group}");
                root = quote!(#root.#method(::core::clone::Clone::clone(&self.#member)));
                capabilities.push(capability);
            }
        }
    }
    methods.push(quote! {
        fn root_attributes(&self) -> #path::RootAttributes { #root }
    });
    if let Some(target) = mapping.targets.get("key") {
        let member = &target.member;
        methods.push(quote! {
            fn identity(&self) -> #path::Identity {
                ::core::clone::Clone::clone(&self.#member)
            }
        });
        capabilities.push("Keyed");
    }
    let children = mapping.targets.get("children");
    let slots = mapping.targets.get("slots");
    if let (Some(children), Some(slots)) = (children, slots)
        && children.member != slots.member
    {
        return Err(syn::Error::new_spanned(
            &slots.member,
            "component children and slots must select the same ComponentInputs field",
        ));
    }
    if let Some(target) = children.or(slots) {
        let member = &target.member;
        methods.push(quote! {
            fn inputs(&self) -> #path::ComponentInputs {
                ::core::clone::Clone::clone(&self.#member)
            }
        });
    }
    if children.is_some() {
        capabilities.push("ParentElement");
    }
    if slots.is_some() {
        capabilities.push("Slotted");
    }
    let has_events = mapping.fields.iter().any(|field| field.events);
    let mut generics = input.generics.clone();
    if has_events {
        generics
            .make_where_clause()
            .predicates
            .push(parse_quote!(Self: ::core::clone::Clone));
        for field in &mapping.fields {
            let ty = &field.ty;
            let predicate = if field.events {
                parse_quote!(#ty: #path::EventProps)
            } else {
                parse_quote!(#ty: ::core::cmp::PartialEq)
            };
            generics.make_where_clause().predicates.push(predicate);
        }
    }
    for target in mapping.targets.values() {
        let ty = &target.ty;
        generics
            .make_where_clause()
            .predicates
            .push(parse_quote!(#ty: ::core::clone::Clone));
    }
    let mut event_implementation = Tokens::new();
    if has_events {
        let names: Vec<_> = mapping
            .fields
            .iter()
            .filter(|field| field.events)
            .map(|field| &field.member)
            .collect();
        let comparisons = mapping.fields.iter().map(|field| {
            let member = &field.member;
            if field.events {
                quote!(#path::EventProps::same_view(&self.#member, &other.#member))
            } else {
                quote!(self.#member == other.#member)
            }
        });
        let comparison = match &mapping.view_eq {
            Some(compare) => quote!((true #(&& #comparisons)*) && #compare(self, other)),
            None => quote!(true #(&& #comparisons)*),
        };
        let (implementation, arguments, constraints) = generics.split_for_impl();
        event_implementation = quote! {
            impl #implementation #path::EventProps for #name #arguments #constraints {
                fn bind_events(&self, bindings: &mut #path::EventBindings, field: #path::Id) -> Self {
                    bindings.nested(field, |bindings| {
                        let mut candidate = ::core::clone::Clone::clone(self);
                        #(candidate.#names = #path::EventProps::bind_events(&self.#names, bindings, #path::Id::str(stringify!(#names)));)*
                        candidate
                    })
                }
                fn same_view(&self, other: &Self) -> bool { #comparison }
            }
        };
        methods.push(quote! {
            fn prepare_events(&self, bindings: &mut #path::EventBindings) -> Option<Self> {
                Some(#path::EventProps::bind_events(self, bindings, #path::Id::str("props")))
            }
            fn same_view(&self, other: &Self) -> bool { #path::EventProps::same_view(self, other) }
        });
    } else if mapping.view_eq.is_some() {
        return Err(syn::Error::new_spanned(
            input,
            "view_eq requires an events field",
        ));
    }

    let (implementation, arguments, constraints) = generics.split_for_impl();
    let delegates = capabilities
        .into_iter()
        .map(|capability| delegate(input, &mapping, capability))
        .collect::<syn::Result<Vec<_>>>()?;
    Ok(quote! {
        impl #implementation #path::ComponentDefinition for #name #arguments #constraints {
            #(#methods)*
        }
        #event_implementation
        #(#delegates)*
    })
}

fn delegate(input: &DeriveInput, mapping: &Mapping, capability: &str) -> syn::Result<Tokens> {
    let path = &mapping.path;
    let (group, method, output) = match capability {
        "Styled" => ("style", "style_attributes_mut", "StyleAttributes"),
        "NodeElement" => ("node", "node_attributes_mut", "NodeAttributes"),
        "Interactive" => (
            "interaction",
            "interaction_attributes_mut",
            "InteractionAttributes",
        ),
        "Keyed" => ("key", "identity_mut", "Identity"),
        "ParentElement" => ("children", "push_child", ""),
        "Slotted" => ("slots", "push_slot", ""),
        _ => return Err(syn::Error::new_spanned(input, "unknown UI capability")),
    };
    let target = mapping.target(group)?;
    let member = &target.member;
    let ty = &target.ty;
    let capability = format_ident!("{capability}");
    let method = format_ident!("{method}");
    let body = match group {
        "children" => quote! {
            fn #method(&mut self, child: #path::Child) {
                #path::#capability::#method(&mut self.#member, child);
            }
        },
        "slots" => quote! {
            fn #method(&mut self, name: #path::SlotName, child: #path::Child) {
                #path::#capability::#method(&mut self.#member, name, child);
            }
        },
        _ => {
            let output = format_ident!("{output}");
            quote! {
                fn #method(&mut self) -> &mut #path::#output {
                    #path::#capability::#method(&mut self.#member)
                }
            }
        }
    };
    let mut generics = input.generics.clone();
    generics
        .make_where_clause()
        .predicates
        .push(parse_quote!(#ty: #path::#capability));
    let (implementation, arguments, constraints) = generics.split_for_impl();
    let name = &input.ident;
    Ok(quote! {
        impl #implementation #path::#capability for #name #arguments #constraints {
            #body
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ambiguous_mappings_never_select_a_silent_winner() {
        for (input, message) in [
            (
                parse_quote! {
                    #[ui(crate = framework)]
                    struct Panel {
                        #[ui(root)] root: RootAttributes,
                        #[ui(style)] style: StyleAttributes,
                    }
                },
                "root conflicts",
            ),
            (
                parse_quote! {
                    #[ui(crate = framework)]
                    struct Panel {
                        #[ui(key)] first: Identity,
                        #[ui(key)] second: Identity,
                    }
                },
                "duplicate key",
            ),
            (
                parse_quote! {
                    #[ui(crate = framework)]
                    struct Panel {
                        #[ui(children)] first: ComponentInputs,
                        #[ui(slots)] second: ComponentInputs,
                    }
                },
                "same ComponentInputs",
            ),
        ] {
            let error = expand(&input, "Component").unwrap_err();
            assert!(error.to_string().contains(message), "{error}");
        }
    }

    #[test]
    fn delegation_retains_generic_constraints_and_explicit_targets() {
        let input = parse_quote! {
            #[ui(crate = renamed)]
            struct Wrapper<'scope, Value: Clone, const COUNT: usize>
            where Value: 'scope {
                #[ui(style)] appearance: Value,
                marker: &'scope [u8; COUNT],
            }
        };
        let expanded = expand(&input, "Styled").unwrap();
        let implementation: syn::ItemImpl = syn::parse2(expanded).unwrap();
        assert_eq!(implementation.generics.params.len(), 3);
        let constraints = implementation.generics.where_clause.as_ref().unwrap();
        assert_eq!(constraints.predicates.len(), 2);
        let rendered = quote!(#implementation).to_string();
        assert!(rendered.contains("renamed :: Styled"));
        assert!(rendered.contains("self . appearance"));
        assert!(!rendered.contains("self . marker"));
    }
}
