//! Turns the parser's sheet into the expression a compiled `css!` builds.
//!
//! The macro has already parsed and validated the source. Emitting constructors
//! keeps the runtime on the same public IR as a runtime sheet, without keeping
//! the CSS text parser in the startup path.

use proc_macro2::TokenStream;
use quote::quote;
use ui_css::__private::{Easing, StepPosition};
use ui_css::{
    ColorScheme, Combinator, Compound, Declaration, LayerName, MediaCondition, MediaQuery, Origin,
    PseudoClass, PseudoElement, Rule, Selector, SelectorFunction, SheetRule, StyleSheet, Symbol,
    TransitionShorthand, TransitionTarget, Value,
};

pub fn sheet(sheet: &StyleSheet) -> TokenStream {
    let origin = origin(sheet.origin);
    let scope = match sheet.scope {
        Some(scope) => {
            let value = scope.as_u64();
            quote!(Some(::ui_css::ScopeId::from_u64(#value)))
        }
        None => quote!(None),
    };
    let rules = sheet.rules.iter().map(sheet_rule);
    quote! {
        ::ui_css::StyleSheet {
            origin: #origin,
            scope: #scope,
            rules: vec![#(#rules),*],
        }
    }
}

fn rule(rule: &Rule) -> TokenStream {
    let selectors = rule.selectors.iter().map(selector);
    let declarations = rule.declarations.iter().map(declaration);
    let rules = rule.rules.iter().map(sheet_rule);
    quote! {
        ::ui_css::Rule {
            selectors: vec![#(#selectors),*],
            declarations: vec![#(#declarations),*],
            rules: vec![#(#rules),*],
        }
    }
}

fn layer_name(name: &LayerName) -> TokenStream {
    let segments = name.segments().iter().copied().map(symbol);
    quote!(::ui_css::LayerName::from_segments(vec![#(#segments),*]))
}

fn sheet_rule(value: &SheetRule) -> TokenStream {
    match value {
        SheetRule::NestedDeclarations(values) => {
            let values = values.iter().map(declaration);
            quote!(::ui_css::SheetRule::NestedDeclarations(vec![#(#values),*]))
        }
        SheetRule::Style(value) => {
            let value = rule(value);
            quote!(::ui_css::SheetRule::Style(#value))
        }
        SheetRule::Media { condition, rules } => {
            let condition = media_query(condition);
            let rules = rules.iter().map(sheet_rule);
            quote!(::ui_css::SheetRule::Media { condition: #condition, rules: vec![#(#rules),*] })
        }
        SheetRule::LayerBlock { name, rules } => {
            let name = match name {
                Some(name) => {
                    let name = layer_name(name);
                    quote!(Some(#name))
                }
                None => quote!(None),
            };
            let rules = rules.iter().map(sheet_rule);
            quote!(::ui_css::SheetRule::LayerBlock { name: #name, rules: vec![#(#rules),*] })
        }
        SheetRule::LayerStatement(names) => {
            let names = names.iter().map(layer_name);
            quote!(::ui_css::SheetRule::LayerStatement(vec![#(#names),*]))
        }
        SheetRule::Scope { start, end, rules } => {
            let start = start.iter().map(selector);
            let end = end.iter().map(selector);
            let rules = rules.iter().map(sheet_rule);
            quote!(::ui_css::SheetRule::Scope {
                start: vec![#(#start),*],
                end: vec![#(#end),*],
                rules: vec![#(#rules),*],
            })
        }
    }
}

fn selector(selector: &Selector) -> TokenStream {
    let mut parts = selector.parts().iter();
    let Some((relation, first)) = parts.next() else {
        return quote!(::ui_css::Selector::universal());
    };
    let first = compound_tokens(first);
    let mut expression = quote!(::ui_css::Selector::new(#first));
    if let Some(relation) = relation {
        let relation = combinator_tokens(&Some(*relation));
        expression = quote!(#expression.relative_start(#relation));
    }
    for (combinator, compound) in parts {
        let combinator = combinator_tokens(combinator);
        let compound = compound_tokens(compound);
        expression = quote!(#expression.then(#combinator, #compound));
    }
    for target in selector.pseudo_path() {
        let kind = match target.kind {
            PseudoElement::Before => quote!(Before),
            PseudoElement::After => quote!(After),
            PseudoElement::Placeholder => quote!(Placeholder),
            PseudoElement::Marker => quote!(Marker),
        };
        let pseudos = target.pseudos.iter().copied().map(pseudo);
        let functions = target.functions.iter().map(selector_function);
        expression = quote!(#expression.with_pseudo(::ui_css::PseudoCompound {
            kind: ::ui_css::PseudoElement::#kind,
            pseudos: vec![#(#pseudos),*],
            functions: vec![#(#functions),*],
        }));
    }
    let nesting = selector.contains_nesting();
    quote!(#expression.with_nesting_syntax(#nesting))
}

fn compound_tokens(compound: &Compound) -> TokenStream {
    let universal = compound.universal;
    let type_name = option_symbol(compound.type_name);
    let role = option_symbol(compound.role);
    let id = option_symbol(compound.id);
    let classes = compound.classes.iter().copied().map(symbol);
    let pseudos = compound.pseudos.iter().copied().map(pseudo);
    let nesting = compound.nesting;
    let functions = compound.functions.iter().map(selector_function);
    quote! {
        ::ui_css::Compound {
            universal: #universal,
            type_name: #type_name,
            role: #role,
            id: #id,
            classes: vec![#(#classes),*],
            pseudos: vec![#(#pseudos),*],
            functions: vec![#(#functions),*],
            nesting: #nesting,
        }
    }
}

fn selector_function(function: &SelectorFunction) -> TokenStream {
    let selectors = function.selectors().iter().map(selector);
    let variant = match function {
        SelectorFunction::Is(_) => quote!(Is),
        SelectorFunction::Where(_) => quote!(Where),
        SelectorFunction::Not(_) => quote!(Not),
        SelectorFunction::Has(_) => quote!(Has),
    };
    quote!(::ui_css::SelectorFunction::#variant(vec![#(#selectors),*]))
}

fn option_symbol(value: Option<Symbol>) -> TokenStream {
    match value {
        Some(value) => {
            let value = symbol(value);
            quote!(Some(#value))
        }
        None => quote!(None),
    }
}

fn symbol(value: Symbol) -> TokenStream {
    let value = value.as_u64();
    quote!(::ui_css::Symbol::from_u64(#value))
}

fn combinator_tokens(value: &Option<Combinator>) -> TokenStream {
    match value {
        Some(Combinator::Child) => quote!(::ui_css::Combinator::Child),
        Some(Combinator::Descendant) => quote!(::ui_css::Combinator::Descendant),
        Some(Combinator::NextSibling) => quote!(::ui_css::Combinator::NextSibling),
        Some(Combinator::LaterSibling) => quote!(::ui_css::Combinator::LaterSibling),
        None => quote!(::ui_css::Combinator::Descendant),
    }
}

fn pseudo(value: PseudoClass) -> TokenStream {
    match value {
        PseudoClass::Hover => quote!(::ui_css::PseudoClass::Hover),
        PseudoClass::Active => quote!(::ui_css::PseudoClass::Active),
        PseudoClass::Focus => quote!(::ui_css::PseudoClass::Focus),
        PseudoClass::FocusVisible => quote!(::ui_css::PseudoClass::FocusVisible),
        PseudoClass::Disabled => quote!(::ui_css::PseudoClass::Disabled),
        PseudoClass::ReadOnly => quote!(::ui_css::PseudoClass::ReadOnly),
        PseudoClass::ReadWrite => quote!(::ui_css::PseudoClass::ReadWrite),
        PseudoClass::Invalid => quote!(::ui_css::PseudoClass::Invalid),
        PseudoClass::Checked => quote!(::ui_css::PseudoClass::Checked),
        PseudoClass::Selected => quote!(::ui_css::PseudoClass::Selected),
        PseudoClass::Indeterminate => quote!(::ui_css::PseudoClass::Indeterminate),
        PseudoClass::PlaceholderShown => quote!(::ui_css::PseudoClass::PlaceholderShown),
        PseudoClass::FirstChild => quote!(::ui_css::PseudoClass::FirstChild),
        PseudoClass::LastChild => quote!(::ui_css::PseudoClass::LastChild),
        PseudoClass::Scope => quote!(::ui_css::PseudoClass::Scope),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_scope_block_emits_the_scope_variant() {
        let parsed = StyleSheet::parse(
            "@scope (.card) to (.body) { .title { color: red; } }",
            Origin::App,
        )
        .expect("`@scope` is accepted");
        let tokens = sheet(&parsed).to_string();
        assert!(tokens.contains("Scope"));
        assert!(tokens.contains("start : vec !"));
        assert!(tokens.contains("end : vec !"));
    }
}

fn media_query(value: &MediaQuery) -> TokenStream {
    let conditions = value.conditions().iter().copied().map(media_condition);
    quote!(::ui_css::MediaQuery::new(vec![#(#conditions),*]))
}

fn media_condition(value: MediaCondition) -> TokenStream {
    match value {
        MediaCondition::ColorScheme(ColorScheme::Light) => {
            quote!(::ui_css::MediaCondition::ColorScheme(
                ::ui_css::ColorScheme::Light
            ))
        }
        MediaCondition::ColorScheme(ColorScheme::Dark) => {
            quote!(::ui_css::MediaCondition::ColorScheme(
                ::ui_css::ColorScheme::Dark
            ))
        }
        MediaCondition::ReducedMotion(value) => {
            quote!(::ui_css::MediaCondition::ReducedMotion(#value))
        }
        MediaCondition::MinWidth(value) => quote!(::ui_css::MediaCondition::MinWidth(#value)),
        MediaCondition::MaxWidth(value) => quote!(::ui_css::MediaCondition::MaxWidth(#value)),
        MediaCondition::MinHeight(value) => quote!(::ui_css::MediaCondition::MinHeight(#value)),
        MediaCondition::MaxHeight(value) => quote!(::ui_css::MediaCondition::MaxHeight(#value)),
    }
}

fn declaration(value: &Declaration) -> TokenStream {
    match value {
        Declaration::Custom(value) => {
            let name = value.name().as_u64();
            let value = match value.value() {
                ui_css::CustomPropertyValue::Tokens(value) => {
                    let value = token_list(value);
                    quote!(::ui_css::CustomPropertyValue::Tokens(#value))
                }
                ui_css::CustomPropertyValue::Initial => {
                    quote!(::ui_css::CustomPropertyValue::Initial)
                }
                ui_css::CustomPropertyValue::Inherit => {
                    quote!(::ui_css::CustomPropertyValue::Inherit)
                }
                ui_css::CustomPropertyValue::Unset => quote!(::ui_css::CustomPropertyValue::Unset),
            };
            quote!(::ui_css::Declaration::Custom(::ui_css::CustomPropertyDeclaration::new(
                ::ui_css::CustomProperty::from_u64(#name), #value,
            )))
        }
        Declaration::Pending(value) => {
            let id = match value.id() {
                ui_css::DeclarationId::Property(id) => {
                    let property = property(id);
                    quote!(::ui_css::DeclarationId::Property(#property))
                }
                ui_css::DeclarationId::Shorthand(shorthand) => {
                    let name = proc_macro2::Ident::new(
                        &format!("{shorthand:?}"),
                        proc_macro2::Span::call_site(),
                    );
                    quote!(::ui_css::DeclarationId::Shorthand(::ui_css::ShorthandId::#name))
                }
            };
            let value = token_list(value.value());
            quote!(::ui_css::Declaration::Pending(::ui_css::PendingDeclaration::new(#id, #value)))
        }
        Declaration::BackgroundColor(value) => {
            let value = colour(value);
            quote!(::ui_css::Declaration::BackgroundColor(#value))
        }
        Declaration::BackgroundImage(value) => {
            let value = background_image(value);
            quote!(::ui_css::Declaration::BackgroundImage(#value))
        }
        Declaration::Color(value) => {
            let value = colour(value);
            quote!(::ui_css::Declaration::Color(#value))
        }
        Declaration::FontSize(value) => {
            let value = len_value(value);
            quote!(::ui_css::Declaration::FontSize(#value))
        }
        Declaration::FontWeight(value) => {
            let value = weight(value);
            quote!(::ui_css::Declaration::FontWeight(#value))
        }
        Declaration::FontStyle(value) => {
            let value = font_style(value);
            quote!(::ui_css::Declaration::FontStyle(#value))
        }
        Declaration::FontFamily(value) => {
            let value = generic_family(value);
            quote!(::ui_css::Declaration::FontFamily(#value))
        }
        Declaration::FontVariationSettings(value) => {
            let value = variations(value);
            quote!(::ui_css::Declaration::FontVariationSettings(#value))
        }
        Declaration::FontFeatureSettings(value) => {
            let value = features(value);
            quote!(::ui_css::Declaration::FontFeatureSettings(#value))
        }
        Declaration::FontKerning(value) => {
            let value = font_kerning(value);
            quote!(::ui_css::Declaration::FontKerning(#value))
        }
        Declaration::FontVariantLigatures(value) => {
            let value = font_variant_ligatures(value);
            quote!(::ui_css::Declaration::FontVariantLigatures(#value))
        }
        Declaration::FontVariantCaps(value) => {
            let value = font_variant_caps(value);
            quote!(::ui_css::Declaration::FontVariantCaps(#value))
        }
        Declaration::FontVariantNumeric(value) => {
            let value = font_variant_numeric(value);
            quote!(::ui_css::Declaration::FontVariantNumeric(#value))
        }
        Declaration::FontVariantEastAsian(value) => {
            let value = font_variant_east_asian(value);
            quote!(::ui_css::Declaration::FontVariantEastAsian(#value))
        }
        Declaration::FontVariantPosition(value) => {
            let value = font_variant_position(value);
            quote!(::ui_css::Declaration::FontVariantPosition(#value))
        }
        Declaration::FontVariant(value) => {
            let value = font_variant(value);
            quote!(::ui_css::Declaration::FontVariant(#value))
        }
        Declaration::LetterSpacing(value) => {
            let value = specified_length(value);
            quote!(::ui_css::Declaration::LetterSpacing(#value))
        }
        Declaration::WordSpacing(value) => {
            let value = specified_length(value);
            quote!(::ui_css::Declaration::WordSpacing(#value))
        }
        Declaration::LineHeight(value) => {
            let value = line_height(value);
            quote!(::ui_css::Declaration::LineHeight(#value))
        }
        Declaration::TextAlign(value) => {
            let value = text_align(value);
            quote!(::ui_css::Declaration::TextAlign(#value))
        }
        Declaration::TextIndent(value) => {
            let value = specified_length(value);
            quote!(::ui_css::Declaration::TextIndent(#value))
        }
        Declaration::LineClamp(value) => {
            let value = line_limit(value);
            quote!(::ui_css::Declaration::LineClamp(#value))
        }
        Declaration::WhiteSpace(value) => {
            let value = white_space(value);
            quote!(::ui_css::Declaration::WhiteSpace(#value))
        }
        Declaration::OverflowWrap(value) => {
            let value = value_with(value, |value| {
                use ui_css::__private::OverflowWrap;
                let variant = match value {
                    OverflowWrap::Normal => quote!(Normal),
                    OverflowWrap::BreakWord => quote!(BreakWord),
                    OverflowWrap::Anywhere => quote!(Anywhere),
                };
                quote!(::ui_css::__private::OverflowWrap::#variant)
            });
            quote!(::ui_css::Declaration::OverflowWrap(#value))
        }
        Declaration::TextDecoration(value) => {
            let value = decoration_lines(value);
            quote!(::ui_css::Declaration::TextDecoration(#value))
        }
        Declaration::TextDecorationLine(value) => {
            let value = decoration_lines(value);
            quote!(::ui_css::Declaration::TextDecorationLine(#value))
        }
        Declaration::TextDecorationStyle(value) => {
            let value = value_with(value, |value| {
                let variant = match value {
                    ui_css::TextDecorationStyle::Solid => quote!(Solid),
                    ui_css::TextDecorationStyle::Double => quote!(Double),
                    ui_css::TextDecorationStyle::Dotted => quote!(Dotted),
                    ui_css::TextDecorationStyle::Dashed => quote!(Dashed),
                    ui_css::TextDecorationStyle::Wavy => quote!(Wavy),
                };
                quote!(::ui_css::TextDecorationStyle::#variant)
            });
            quote!(::ui_css::Declaration::TextDecorationStyle(#value))
        }
        Declaration::BorderRadius(value) => {
            let value = specified_corners(value);
            quote!(::ui_css::Declaration::BorderRadius(#value))
        }
        Declaration::BorderWidth(value) => {
            let value = specified_length(value);
            quote!(::ui_css::Declaration::BorderWidth(#value))
        }
        Declaration::BorderStyle(value) => {
            let value = border_style(value);
            quote!(::ui_css::Declaration::BorderStyle(#value))
        }
        Declaration::BorderColor(value) => {
            let value = color_value(value);
            quote!(::ui_css::Declaration::BorderColor(#value))
        }
        Declaration::OutlineWidth(value) => {
            let value = specified_length(value);
            quote!(::ui_css::Declaration::OutlineWidth(#value))
        }
        Declaration::OutlineStyle(value) => {
            let value = border_style(value);
            quote!(::ui_css::Declaration::OutlineStyle(#value))
        }
        Declaration::OutlineColor(value) => {
            let value = color_value(value);
            quote!(::ui_css::Declaration::OutlineColor(#value))
        }
        Declaration::OutlineOffset(value) => {
            let value = specified_length(value);
            quote!(::ui_css::Declaration::OutlineOffset(#value))
        }
        Declaration::AspectRatio(value) => {
            let value = aspect_ratio(value);
            quote!(::ui_css::Declaration::AspectRatio(#value))
        }
        Declaration::InterpolateSize(value) => {
            let value = value_with(value, |value| match value {
                ui_css::InterpolateSize::NumericOnly => {
                    quote!(::ui_css::InterpolateSize::NumericOnly)
                }
                ui_css::InterpolateSize::AllowKeywords => {
                    quote!(::ui_css::InterpolateSize::AllowKeywords)
                }
            });
            quote!(::ui_css::Declaration::InterpolateSize(#value))
        }
        Declaration::BoxShadow(value) => {
            let value = box_shadow(value);
            quote!(::ui_css::Declaration::BoxShadow(#value))
        }
        Declaration::Opacity(value) => {
            let value = number(value);
            quote!(::ui_css::Declaration::Opacity(#value))
        }
        Declaration::Visibility(value) => {
            let value = visibility(value);
            quote!(::ui_css::Declaration::Visibility(#value))
        }
        Declaration::Padding(value) => {
            let value = insets(value);
            quote!(::ui_css::Declaration::Padding(#value))
        }
        Declaration::Margin(value) => {
            let value = insets(value);
            quote!(::ui_css::Declaration::Margin(#value))
        }
        Declaration::Inset(value) => {
            let value = insets(value);
            quote!(::ui_css::Declaration::Inset(#value))
        }
        Declaration::Overflow(value) => {
            let value = overflow_value(value);
            quote!(::ui_css::Declaration::Overflow(#value))
        }
        Declaration::BoxSizing(value) => {
            let value = value_with(value, |sizing| match sizing {
                ui_css::BoxSizing::ContentBox => quote!(::ui_css::BoxSizing::ContentBox),
                ui_css::BoxSizing::BorderBox => quote!(::ui_css::BoxSizing::BorderBox),
            });
            quote!(::ui_css::Declaration::BoxSizing(#value))
        }
        Declaration::Transform(value) => {
            let value = value_with(value, |value| {
                let operations = value.operations().iter().map(|operation| {
                    match operation {
                        ui_css::value::specified::TransformOperation::Translate { x, y } => {
                            let x = len(x);
                            let y = len(y);
                            quote!(::ui_css::value::specified::TransformOperation::Translate { x: #x, y: #y })
                        }
                        ui_css::value::specified::TransformOperation::Scale { x, y } => {
                            quote!(::ui_css::value::specified::TransformOperation::Scale { x: #x, y: #y })
                        }
                        ui_css::value::specified::TransformOperation::Rotate(angle) => {
                            let value = angle.value;
                            let unit = match angle.unit {
                                ui_css::value::specified::AngleUnit::Degrees => {
                                    quote!(::ui_css::value::specified::AngleUnit::Degrees)
                                }
                                ui_css::value::specified::AngleUnit::Radians => {
                                    quote!(::ui_css::value::specified::AngleUnit::Radians)
                                }
                                ui_css::value::specified::AngleUnit::Gradians => {
                                    quote!(::ui_css::value::specified::AngleUnit::Gradians)
                                }
                                ui_css::value::specified::AngleUnit::Turns => {
                                    quote!(::ui_css::value::specified::AngleUnit::Turns)
                                }
                            };
                            quote!(::ui_css::value::specified::TransformOperation::Rotate(
                                ::ui_css::value::specified::Angle { value: #value, unit: #unit }
                            ))
                        }
                    }
                });
                quote!(::ui_css::value::specified::TransformList::new([#(#operations),*]))
            });
            quote!(::ui_css::Declaration::Transform(#value))
        }
        Declaration::TransformOrigin(value) => {
            let value = value_with(value, |value| {
                let x = len(&value.x);
                let y = len(&value.y);
                quote!(::ui_css::value::specified::TransformOrigin { x: #x, y: #y })
            });
            quote!(::ui_css::Declaration::TransformOrigin(#value))
        }
        Declaration::Position(value) => {
            let value = position(value);
            quote!(::ui_css::Declaration::Position(#value))
        }
        Declaration::Top(value) => {
            let value = len_value(value);
            quote!(::ui_css::Declaration::Top(#value))
        }
        Declaration::Right(value) => {
            let value = len_value(value);
            quote!(::ui_css::Declaration::Right(#value))
        }
        Declaration::Bottom(value) => {
            let value = len_value(value);
            quote!(::ui_css::Declaration::Bottom(#value))
        }
        Declaration::Left(value) => {
            let value = len_value(value);
            quote!(::ui_css::Declaration::Left(#value))
        }
        Declaration::ZIndex(value) => {
            let value = integer(value);
            quote!(::ui_css::Declaration::ZIndex(#value))
        }
        Declaration::OverflowX(value) => {
            let value = overflow_value(value);
            quote!(::ui_css::Declaration::OverflowX(#value))
        }
        Declaration::OverflowY(value) => {
            let value = overflow_value(value);
            quote!(::ui_css::Declaration::OverflowY(#value))
        }
        Declaration::ScrollBehavior(value) => {
            let value = value_with(value, |behavior| {
                let variant = match behavior {
                    ui_css::ScrollBehaviorValue::Auto => quote!(Auto),
                    ui_css::ScrollBehaviorValue::Smooth => quote!(Smooth),
                };
                quote!(::ui_css::ScrollBehaviorValue::#variant)
            });
            quote!(::ui_css::Declaration::ScrollBehavior(#value))
        }
        Declaration::OverscrollBehaviorX(value) => {
            let value = overscroll_behavior(value);
            quote!(::ui_css::Declaration::OverscrollBehaviorX(#value))
        }
        Declaration::OverscrollBehaviorY(value) => {
            let value = overscroll_behavior(value);
            quote!(::ui_css::Declaration::OverscrollBehaviorY(#value))
        }
        Declaration::AlignItems(value) => {
            let value = align_items(value);
            quote!(::ui_css::Declaration::AlignItems(#value))
        }
        Declaration::AlignSelf(value) => {
            let value = align_self(value);
            quote!(::ui_css::Declaration::AlignSelf(#value))
        }
        Declaration::JustifySelf(value) => {
            let value = align_self(value);
            quote!(::ui_css::Declaration::JustifySelf(#value))
        }
        Declaration::FlexGrow(value) => {
            let value = grow_value(value);
            quote!(::ui_css::Declaration::FlexGrow(#value))
        }
        Declaration::FlexBasis(value) => {
            let value = size_value(value);
            quote!(::ui_css::Declaration::FlexBasis(#value))
        }
        Declaration::FlexShrink(value) => {
            let value = number(value);
            quote!(::ui_css::Declaration::FlexShrink(#value))
        }
        Declaration::Gap(value) => {
            let value = gap_value(value);
            quote!(::ui_css::Declaration::Gap(#value))
        }
        Declaration::RowGap(value) => {
            let value = specified_length(value);
            quote!(::ui_css::Declaration::RowGap(#value))
        }
        Declaration::ColumnGap(value) => {
            let value = specified_length(value);
            quote!(::ui_css::Declaration::ColumnGap(#value))
        }
        Declaration::JustifyContent(value) => {
            let value = justify_content(value);
            quote!(::ui_css::Declaration::JustifyContent(#value))
        }
        Declaration::Width(value) => {
            let value = size_value(value);
            quote!(::ui_css::Declaration::Width(#value))
        }
        Declaration::Height(value) => {
            let value = size_value(value);
            quote!(::ui_css::Declaration::Height(#value))
        }
        Declaration::MinWidth(value) => {
            let value = len_value(value);
            quote!(::ui_css::Declaration::MinWidth(#value))
        }
        Declaration::MinHeight(value) => {
            let value = len_value(value);
            quote!(::ui_css::Declaration::MinHeight(#value))
        }
        Declaration::MaxWidth(value) => {
            let value = len_value(value);
            quote!(::ui_css::Declaration::MaxWidth(#value))
        }
        Declaration::MaxHeight(value) => {
            let value = len_value(value);
            quote!(::ui_css::Declaration::MaxHeight(#value))
        }
        Declaration::Cursor(value) => {
            let value = cursor(value);
            quote!(::ui_css::Declaration::Cursor(#value))
        }
        Declaration::PointerEvents(value) => {
            let value = pointer_events(value);
            quote!(::ui_css::Declaration::PointerEvents(#value))
        }
        Declaration::TransitionProperty(value) => {
            let value = transition_properties(value);
            quote!(::ui_css::Declaration::TransitionProperty(#value))
        }
        Declaration::TransitionDuration(value) => {
            let value = transition_times(value);
            quote!(::ui_css::Declaration::TransitionDuration(#value))
        }
        Declaration::TransitionTimingFunction(value) => {
            let value = transition_easings(value);
            quote!(::ui_css::Declaration::TransitionTimingFunction(#value))
        }
        Declaration::TransitionDelay(value) => {
            let value = transition_times(value);
            quote!(::ui_css::Declaration::TransitionDelay(#value))
        }
        Declaration::Transition(value) => {
            let pushes = value.entries().iter().map(|entry| {
                let target = transition_target(entry.target);
                let duration = entry.transition.duration;
                let easing = easing(entry.transition.easing);
                let delay = entry.transition.delay;
                quote! {
                    list.push(
                        #target,
                        ::ui_css::Transition::new(#duration, #easing).delayed(#delay),
                    );
                }
            });
            quote!(::ui_css::Declaration::Transition({
                let mut list = ::ui_css::TransitionList::new();
                #(#pushes)*
                list
            }))
        }
    }
}

fn token_list(value: &ui_css::TokenList) -> TokenStream {
    let parts = value.parts().iter().map(|part| match part {
        ui_css::__private::TokenPart::Text { css, first, last } => {
            let css = css.as_str();
            let first =
                proc_macro2::Ident::new(&format!("{first:?}"), proc_macro2::Span::call_site());
            let last =
                proc_macro2::Ident::new(&format!("{last:?}"), proc_macro2::Span::call_site());
            quote!(::ui_css::__private::TokenPart::Text {
                css: ::std::string::String::from(#css),
                first: ::ui_css::__private::TokenSerializationType::#first,
                last: ::ui_css::__private::TokenSerializationType::#last,
            })
        }
        ui_css::__private::TokenPart::Variable { name, fallback } => {
            let name = name.as_u64();
            let fallback = match fallback {
                Some(value) => {
                    let value = token_list(value);
                    quote!(Some(#value))
                }
                None => quote!(None),
            };
            quote!(::ui_css::__private::TokenPart::Variable {
                name: ::ui_css::CustomProperty::from_u64(#name), fallback: #fallback,
            })
        }
    });
    quote!(::ui_css::TokenList::from_parts(vec![#(#parts),*]))
}

fn colour(value: &Value<ui_css::__private::Color>) -> TokenStream {
    value_with(value, |colour| {
        let (red, green, blue, alpha) = (colour.r, colour.g, colour.b, colour.a);
        quote!(::ui_css::__private::Color::rgba(#red, #green, #blue, #alpha))
    })
}

fn number(value: &Value<f32>) -> TokenStream {
    value_with(value, |number| quote!(#number))
}

fn integer(value: &Value<i32>) -> TokenStream {
    value_with(value, |integer| quote!(#integer))
}

fn overscroll_behavior(value: &Value<ui_css::OverscrollBehavior>) -> TokenStream {
    value_with(value, |behavior| {
        let variant = match behavior {
            ui_css::OverscrollBehavior::Auto => quote!(Auto),
            ui_css::OverscrollBehavior::Contain => quote!(Contain),
            ui_css::OverscrollBehavior::None => quote!(None),
        };
        quote!(::ui_css::OverscrollBehavior::#variant)
    })
}

fn overflow_value(value: &Value<ui_css::__private::OverflowValue>) -> TokenStream {
    value_with(value, |overflow| {
        use ui_css::__private::OverflowValue;
        let variant = match overflow {
            OverflowValue::Visible => quote!(Visible),
            OverflowValue::Hidden => quote!(Hidden),
            OverflowValue::Clip => quote!(Clip),
            OverflowValue::Scroll => quote!(Scroll),
            OverflowValue::Auto => quote!(Auto),
        };
        quote!(::ui_css::__private::OverflowValue::#variant)
    })
}

fn insets(value: &Value<ui_css::value::specified::Insets>) -> TokenStream {
    value_with(value, |insets| {
        let (left, top, right, bottom) = (
            len(&insets.left),
            len(&insets.top),
            len(&insets.right),
            len(&insets.bottom),
        );
        quote!(::ui_css::value::specified::Insets::new(#left, #top, #right, #bottom))
    })
}

fn len(value: &ui_css::value::specified::LengthPercentage) -> TokenStream {
    use ui_css::value::specified::LengthPercentage as Len;
    match value {
        Len::Auto => quote!(::ui_css::value::specified::LengthPercentage::Auto),
        Len::Px(value) => quote!(::ui_css::value::specified::LengthPercentage::Px(#value)),
        Len::Pct(value) => quote!(::ui_css::value::specified::LengthPercentage::Pct(#value)),
        Len::Em(value) => quote!(::ui_css::value::specified::LengthPercentage::Em(#value)),
        Len::Rem(value) => quote!(::ui_css::value::specified::LengthPercentage::Rem(#value)),
        Len::Calc(value) => {
            let calculation = calculation(value);
            calculation
        }
    }
}

fn calculation(value: &ui_css::value::specified::Math) -> TokenStream {
    use ui_css::value::specified::Operation as CalculationOperation;
    let mut stack = Vec::new();
    for operation in value.operations() {
        let expression = match operation {
            CalculationOperation::Px(value) => {
                quote!(::ui_css::value::specified::LengthPercentage::Px(#value))
            }
            CalculationOperation::Percentage(value) => {
                quote!(::ui_css::value::specified::LengthPercentage::Pct(#value))
            }
            CalculationOperation::Em(value) => {
                quote!(::ui_css::value::specified::LengthPercentage::Em(#value))
            }
            CalculationOperation::Rem(value) => {
                quote!(::ui_css::value::specified::LengthPercentage::Rem(#value))
            }
            CalculationOperation::Scale(value) => {
                let Some(operand) = stack.pop() else {
                    return quote!(compile_error!("invalid calculation scale"));
                };
                quote!((#operand).scaled(#value))
            }
            CalculationOperation::Add | CalculationOperation::Min | CalculationOperation::Max => {
                let (Some(right), Some(left)) = (stack.pop(), stack.pop()) else {
                    return quote!(compile_error!("invalid binary calculation"));
                };
                match operation {
                    CalculationOperation::Add => quote!((#left).plus(#right)),
                    CalculationOperation::Min => quote!((#left).minimum(#right)),
                    CalculationOperation::Max => quote!((#left).maximum(#right)),
                    _ => unreachable!(),
                }
            }
            CalculationOperation::Clamp => {
                let (Some(upper), Some(preferred), Some(lower)) =
                    (stack.pop(), stack.pop(), stack.pop())
                else {
                    return quote!(compile_error!("invalid calculation clamp"));
                };
                quote!(::ui_css::value::specified::LengthPercentage::clamp(#lower, #preferred, #upper))
            }
        };
        stack.push(expression);
    }
    match stack.pop() {
        Some(expression) => expression,
        None => quote!(compile_error!("empty calculation")),
    }
}

fn size_value(value: &Value<ui_css::value::specified::Size>) -> TokenStream {
    value_with(value, |size| match size {
        ui_css::value::specified::Size::Auto => quote!(::ui_css::value::specified::Size::Auto),
        ui_css::value::specified::Size::FitContent => {
            quote!(::ui_css::value::specified::Size::FitContent)
        }
        ui_css::value::specified::Size::Length(length) => {
            let length = len(length);
            quote!(::ui_css::value::specified::Size::Length(#length))
        }
    })
}

fn len_value(value: &Value<ui_css::value::specified::LengthPercentage>) -> TokenStream {
    value_with(value, len)
}

fn specified_length(value: &Value<ui_css::value::specified::Length>) -> TokenStream {
    value_with(value, length_expression)
}

fn length_expression(value: &ui_css::value::specified::Length) -> TokenStream {
    let value = len(value.as_length_percentage());
    quote!(match ::ui_css::value::specified::Length::try_from(#value) {
        Ok(value) => value,
        Err(()) => unreachable!("validated length"),
    })
}

fn specified_corners(value: &Value<ui_css::value::specified::Corners>) -> TokenStream {
    value_with(value, |corners| {
        let length = |value: &ui_css::value::specified::Length| {
            let value = len(value.as_length_percentage());
            quote!(match ::ui_css::value::specified::Length::try_from(#value) {
                Ok(value) => value,
                Err(()) => unreachable!("validated corner length"),
            })
        };
        let (top_left, top_right, bottom_right, bottom_left) = (
            length(&corners.tl),
            length(&corners.tr),
            length(&corners.br),
            length(&corners.bl),
        );
        quote! {
            ::ui_css::value::specified::Corners {
                tl: #top_left,
                tr: #top_right,
                br: #bottom_right,
                bl: #bottom_left,
            }
        }
    })
}

fn position(value: &Value<ui_css::__private::Position>) -> TokenStream {
    value_with(value, |position| {
        use ui_css::__private::Position;
        match position {
            Position::Static => quote!(::ui_css::__private::Position::Static),
            Position::Relative => quote!(::ui_css::__private::Position::Relative),
            Position::Absolute => quote!(::ui_css::__private::Position::Absolute),
            Position::Fixed => quote!(::ui_css::__private::Position::Fixed),
        }
    })
}

fn grow_value(value: &Value<ui_css::__private::GrowValue>) -> TokenStream {
    value_with(value, |grow| match grow {
        ui_css::__private::GrowValue::Never => quote!(::ui_css::GrowValue::Never),
        ui_css::__private::GrowValue::Weight(value) => {
            quote!(::ui_css::GrowValue::Weight(#value))
        }
    })
}

fn gap_value(value: &Value<ui_css::value::specified::Gap>) -> TokenStream {
    value_with(value, |gap| {
        let (row, column) = (length_expression(&gap.row), length_expression(&gap.column));
        quote!(::ui_css::value::specified::Gap { row: #row, column: #column })
    })
}

fn justify_content(value: &Value<ui_css::__private::JustifyContent>) -> TokenStream {
    value_with(value, |value| {
        use ui_css::__private::JustifyContent;
        let variant = match value {
            JustifyContent::Normal => quote!(Normal),
            JustifyContent::Start => quote!(Start),
            JustifyContent::End => quote!(End),
            JustifyContent::FlexStart => quote!(FlexStart),
            JustifyContent::FlexEnd => quote!(FlexEnd),
            JustifyContent::Center => quote!(Center),
            JustifyContent::Stretch => quote!(Stretch),
            JustifyContent::SpaceBetween => quote!(SpaceBetween),
            JustifyContent::SpaceAround => quote!(SpaceAround),
            JustifyContent::SpaceEvenly => quote!(SpaceEvenly),
        };
        quote!(::ui_css::__private::JustifyContent::#variant)
    })
}

fn weight(value: &Value<ui_css::__private::Weight>) -> TokenStream {
    value_with(value, |weight| {
        let weight = weight.0;
        quote!(::ui_css::__private::Weight(#weight))
    })
}

fn font_style(value: &Value<ui_css::__private::FontStyle>) -> TokenStream {
    value_with(value, |value| {
        use ui_css::__private::FontStyle;
        let variant = match value {
            FontStyle::Normal => quote!(Normal),
            FontStyle::Italic => quote!(Italic),
        };
        quote!(::ui_css::__private::FontStyle::#variant)
    })
}

fn font_kerning(value: &Value<ui_css::__private::FontKerning>) -> TokenStream {
    value_with(value, |value| {
        use ui_css::__private::FontKerning;
        let variant = match value {
            FontKerning::Auto => quote!(Auto),
            FontKerning::Normal => quote!(Normal),
            FontKerning::None => quote!(None),
        };
        quote!(::ui_css::__private::FontKerning::#variant)
    })
}

fn font_variant_ligatures(value: &Value<ui_css::__private::FontVariantLigatures>) -> TokenStream {
    value_with(value, |value| {
        let bits = value.bits();
        quote!(::ui_css::__private::FontVariantLigatures::from_bits(#bits))
    })
}

fn font_variant_caps(value: &Value<ui_css::__private::FontVariantCaps>) -> TokenStream {
    value_with(value, font_variant_caps_value)
}

fn font_variant_caps_value(value: &ui_css::__private::FontVariantCaps) -> TokenStream {
    use ui_css::__private::FontVariantCaps;
    let variant = match value {
        FontVariantCaps::Normal => quote!(Normal),
        FontVariantCaps::SmallCaps => quote!(SmallCaps),
        FontVariantCaps::AllSmallCaps => quote!(AllSmallCaps),
        FontVariantCaps::PetiteCaps => quote!(PetiteCaps),
        FontVariantCaps::AllPetiteCaps => quote!(AllPetiteCaps),
        FontVariantCaps::Unicase => quote!(Unicase),
        FontVariantCaps::TitlingCaps => quote!(TitlingCaps),
    };
    quote!(::ui_css::__private::FontVariantCaps::#variant)
}

fn font_variant_numeric(value: &Value<ui_css::__private::FontVariantNumeric>) -> TokenStream {
    value_with(value, |value| {
        let bits = value.bits();
        quote!(::ui_css::__private::FontVariantNumeric::from_bits(#bits))
    })
}

fn font_variant_east_asian(value: &Value<ui_css::__private::FontVariantEastAsian>) -> TokenStream {
    value_with(value, |value| {
        let bits = value.bits();
        quote!(::ui_css::__private::FontVariantEastAsian::from_bits(#bits))
    })
}

fn font_variant_position(value: &Value<ui_css::__private::FontVariantPosition>) -> TokenStream {
    value_with(value, font_variant_position_value)
}

fn font_variant_position_value(value: &ui_css::__private::FontVariantPosition) -> TokenStream {
    use ui_css::__private::FontVariantPosition;
    let variant = match value {
        FontVariantPosition::Normal => quote!(Normal),
        FontVariantPosition::Sub => quote!(Sub),
        FontVariantPosition::Super => quote!(Super),
    };
    quote!(::ui_css::__private::FontVariantPosition::#variant)
}

fn font_variant(value: &Value<ui_css::__private::FontVariantValue>) -> TokenStream {
    value_with(value, |value| {
        let ligatures = value.ligatures.bits();
        let caps = font_variant_caps_value(&value.caps);
        let numeric = value.numeric.bits();
        let east_asian = value.east_asian.bits();
        let position = font_variant_position_value(&value.position);
        quote!(::ui_css::__private::FontVariantValue {
            ligatures: ::ui_css::__private::FontVariantLigatures::from_bits(#ligatures),
            caps: #caps,
            numeric: ::ui_css::__private::FontVariantNumeric::from_bits(#numeric),
            east_asian: ::ui_css::__private::FontVariantEastAsian::from_bits(#east_asian),
            position: #position,
        })
    })
}

fn generic_family(value: &Value<ui_css::__private::GenericFamily>) -> TokenStream {
    value_with(value, |value| {
        use ui_css::__private::GenericFamily;
        let variant = match value {
            GenericFamily::SansSerif => quote!(SansSerif),
            GenericFamily::Serif => quote!(Serif),
            GenericFamily::Monospace => quote!(Monospace),
            GenericFamily::SystemUi => quote!(SystemUi),
        };
        quote!(::ui_css::__private::GenericFamily::#variant)
    })
}

fn variations(value: &Value<ui_css::__private::Variations>) -> TokenStream {
    value_with(value, |value| {
        let number = |axis: Option<f32>| match axis {
            Some(value) => quote!(Some(#value)),
            None => quote!(None),
        };
        let optical_size = number(value.optical_size);
        let fill = number(value.fill);
        let grade = number(value.grade);
        quote! {
            ::ui_css::__private::Variations {
                optical_size: #optical_size,
                fill: #fill,
                grade: #grade,
            }
        }
    })
}

fn features(value: &Value<ui_css::__private::Features>) -> TokenStream {
    value_with(value, |value| {
        let items: Vec<TokenStream> = value
            .iter()
            .map(|feature| {
                let tag = feature.tag.iter();
                let setting = feature.value;
                quote!(::ui_css::__private::FontFeature::new([#(#tag),*], #setting))
            })
            .collect();
        if items.is_empty() {
            quote!(::ui_css::__private::Features::NONE)
        } else {
            quote!(
                ::ui_css::__private::Features::from_static(const { &[#(#items),*] })
            )
        }
    })
}

fn line_height(value: &Value<ui_css::value::specified::LineHeight>) -> TokenStream {
    value_with(value, |value| match value {
        ui_css::value::specified::LineHeight::Normal => {
            quote!(::ui_css::value::specified::LineHeight::Normal)
        }
        ui_css::value::specified::LineHeight::Factor(factor) => {
            quote!(::ui_css::value::specified::LineHeight::Factor(#factor))
        }
        ui_css::value::specified::LineHeight::Length(length) => {
            let length = len(length);
            quote!(::ui_css::value::specified::LineHeight::Length(#length))
        }
    })
}

fn text_align(value: &Value<ui_css::__private::TextAlign>) -> TokenStream {
    value_with(value, |value| {
        use ui_css::__private::TextAlign;
        let variant = match value {
            TextAlign::Start => quote!(Start),
            TextAlign::Center => quote!(Center),
            TextAlign::End => quote!(End),
            TextAlign::Justify => quote!(Justify),
        };
        quote!(::ui_css::__private::TextAlign::#variant)
    })
}

fn line_limit(value: &Value<ui_css::__private::LineLimit>) -> TokenStream {
    value_with(value, |value| match value {
        ui_css::__private::LineLimit::None => quote!(::ui_css::__private::LineLimit::None),
        ui_css::__private::LineLimit::Lines(lines) => {
            quote!(::ui_css::__private::LineLimit::Lines(#lines))
        }
    })
}

fn white_space(value: &Value<ui_css::__private::WhiteSpace>) -> TokenStream {
    value_with(value, |value| {
        use ui_css::__private::WhiteSpace;
        let variant = match value {
            WhiteSpace::Normal => quote!(Normal),
            WhiteSpace::Nowrap => quote!(Nowrap),
        };
        quote!(::ui_css::__private::WhiteSpace::#variant)
    })
}

fn decoration_lines(value: &Value<ui_css::DecorationLines>) -> TokenStream {
    value_with(value, |value| {
        let underline = value.underline;
        let line_through = value.line_through;
        quote!(::ui_css::DecorationLines {
            underline: #underline,
            line_through: #line_through,
        })
    })
}

fn cursor(value: &Value<ui_css::__private::CursorShape>) -> TokenStream {
    value_with(value, |value| {
        use ui_css::__private::CursorShape;
        let shape = match value {
            CursorShape::Arrow => quote!(Arrow),
            CursorShape::Text => quote!(Text),
            CursorShape::Crosshair => quote!(Crosshair),
            CursorShape::PointingHand => quote!(PointingHand),
            CursorShape::Grab => quote!(Grab),
            CursorShape::Grabbing => quote!(Grabbing),
            CursorShape::Move => quote!(Move),
            CursorShape::NotAllowed => quote!(NotAllowed),
            CursorShape::Copy => quote!(Copy),
            CursorShape::Alias => quote!(Alias),
            CursorShape::NoDrop => quote!(NoDrop),
            CursorShape::ResizeHorizontal => quote!(ResizeHorizontal),
            CursorShape::ResizeVertical => quote!(ResizeVertical),
            CursorShape::ResizeDiagonalDownRight => quote!(ResizeDiagonalDownRight),
            CursorShape::ResizeDiagonalUpRight => quote!(ResizeDiagonalUpRight),
            CursorShape::ResizeColumn => quote!(ResizeColumn),
            CursorShape::ResizeRow => quote!(ResizeRow),
            CursorShape::AllScroll => quote!(AllScroll),
            CursorShape::ZoomIn => quote!(ZoomIn),
            CursorShape::ZoomOut => quote!(ZoomOut),
        };
        quote!(::ui_css::__private::CursorShape::#shape)
    })
}

fn pointer_events(value: &Value<ui_css::PointerEvents>) -> TokenStream {
    value_with(value, |value| match value {
        ui_css::PointerEvents::Auto => quote!(::ui_css::PointerEvents::Auto),
        ui_css::PointerEvents::None => quote!(::ui_css::PointerEvents::None),
    })
}

fn border_style(value: &Value<ui_css::BorderStyle>) -> TokenStream {
    value_with(value, |value| match value {
        ui_css::BorderStyle::None => quote!(::ui_css::BorderStyle::None),
        ui_css::BorderStyle::Solid => quote!(::ui_css::BorderStyle::Solid),
        ui_css::BorderStyle::Dashed => quote!(::ui_css::BorderStyle::Dashed),
        ui_css::BorderStyle::Dotted => quote!(::ui_css::BorderStyle::Dotted),
    })
}

fn visibility(value: &Value<ui_css::Visibility>) -> TokenStream {
    value_with(value, |value| match value {
        ui_css::Visibility::Visible => quote!(::ui_css::Visibility::Visible),
        ui_css::Visibility::Hidden => quote!(::ui_css::Visibility::Hidden),
    })
}

fn aspect_ratio(value: &Value<ui_css::AspectRatio>) -> TokenStream {
    value_with(value, |value| match value.0 {
        Some(ratio) => quote!(::ui_css::AspectRatio::new(#ratio)),
        None => quote!(::ui_css::AspectRatio::AUTO),
    })
}

fn box_shadow(value: &Value<ui_css::value::specified::BoxShadow>) -> TokenStream {
    value_with(value, |shadow| match shadow {
        ui_css::value::specified::BoxShadow::None => {
            quote!(::ui_css::value::specified::BoxShadow::None)
        }
        ui_css::value::specified::BoxShadow::Layers(layers) => {
            let layers = layers.iter().map(shadow_layer);
            quote!(::ui_css::value::specified::BoxShadow::Layers(
                vec![#(#layers),*]
            ))
        }
        ui_css::value::specified::BoxShadow::Shadow(layer) => {
            let layer = shadow_layer(layer);
            quote!(::ui_css::value::specified::BoxShadow::Shadow(#layer))
        }
    })
}

fn background_image(value: &Value<ui_css::BackgroundImage>) -> TokenStream {
    value_with(value, |image| match image {
        ui_css::BackgroundImage::None => quote!(::ui_css::BackgroundImage::None),
        ui_css::BackgroundImage::Linear(gradient) => {
            let (from_red, from_green, from_blue, from_alpha) = (
                gradient.from.r,
                gradient.from.g,
                gradient.from.b,
                gradient.from.a,
            );
            let (to_red, to_green, to_blue, to_alpha) =
                (gradient.to.r, gradient.to.g, gradient.to.b, gradient.to.a);
            let axis = match gradient.axis {
                ui_css::GradientAxis::Vertical => {
                    quote!(::ui_css::__private::GradientAxis::Vertical)
                }
                ui_css::GradientAxis::Horizontal => {
                    quote!(::ui_css::__private::GradientAxis::Horizontal)
                }
                ui_css::GradientAxis::Radial => {
                    quote!(::ui_css::__private::GradientAxis::Radial)
                }
            };
            let (near, far) = gradient.stops;
            let extent = match gradient.extent {
                Some(extent) => quote!(Some(#extent)),
                None => quote!(None),
            };
            let flip = gradient.flip;
            quote! {
                ::ui_css::BackgroundImage::Linear(::ui_css::__private::Gradient {
                    from: ::ui_css::__private::Color::rgba(
                        #from_red, #from_green, #from_blue, #from_alpha
                    ),
                    to: ::ui_css::__private::Color::rgba(
                        #to_red, #to_green, #to_blue, #to_alpha
                    ),
                    axis: #axis,
                    stops: (#near, #far),
                    extent: #extent,
                    flip: #flip,
                })
            }
        }
    })
}

fn shadow_layer(layer: &ui_css::value::specified::ShadowLayer) -> TokenStream {
    let length = |value: &ui_css::value::specified::Length| {
        let value = len(value.as_length_percentage());
        quote!(match ::ui_css::value::specified::Length::try_from(#value) {
            Ok(value) => value,
            Err(()) => unreachable!("validated shadow length"),
        })
    };
    let (dx, dy, blur, spread) = (
        length(&layer.dx),
        length(&layer.dy),
        length(&layer.blur),
        length(&layer.spread),
    );
    let inset = layer.inset;
    let colour = match layer.colour {
        Some(colour) => {
            let (red, green, blue, alpha) = (colour.r, colour.g, colour.b, colour.a);
            quote!(Some(::ui_css::__private::Color::rgba(#red, #green, #blue, #alpha)))
        }
        None => quote!(None),
    };
    quote! {
        ::ui_css::value::specified::ShadowLayer {
            dx: #dx,
            dy: #dy,
            blur: #blur,
            spread: #spread,
            colour: #colour,
            inset: #inset,
        }
    }
}

fn color_value(value: &Value<ui_css::ColorValue>) -> TokenStream {
    value_with(value, |value| match value {
        ui_css::ColorValue::Absolute(colour) => {
            let (red, green, blue, alpha) = (colour.r, colour.g, colour.b, colour.a);
            quote!(::ui_css::ColorValue::Absolute(::ui_css::__private::Color::rgba(#red, #green, #blue, #alpha)))
        }
        ui_css::ColorValue::CurrentColor => quote!(::ui_css::ColorValue::CurrentColor),
    })
}

fn align_items(value: &Value<ui_css::AlignItems>) -> TokenStream {
    value_with(value, |value| match value {
        ui_css::AlignItems::Stretch => quote!(::ui_css::AlignItems::Stretch),
        ui_css::AlignItems::Start => quote!(::ui_css::AlignItems::Start),
        ui_css::AlignItems::Center => quote!(::ui_css::AlignItems::Center),
        ui_css::AlignItems::End => quote!(::ui_css::AlignItems::End),
        ui_css::AlignItems::Baseline => quote!(::ui_css::AlignItems::Baseline),
    })
}

fn align_self(value: &Value<ui_css::AlignSelf>) -> TokenStream {
    value_with(value, |value| match value {
        ui_css::AlignSelf::Auto => quote!(::ui_css::AlignSelf::Auto),
        ui_css::AlignSelf::Stretch => quote!(::ui_css::AlignSelf::Stretch),
        ui_css::AlignSelf::Start => quote!(::ui_css::AlignSelf::Start),
        ui_css::AlignSelf::Center => quote!(::ui_css::AlignSelf::Center),
        ui_css::AlignSelf::End => quote!(::ui_css::AlignSelf::End),
        ui_css::AlignSelf::Baseline => quote!(::ui_css::AlignSelf::Baseline),
    })
}

fn transition_properties(value: &Value<ui_css::TransitionProperties>) -> TokenStream {
    value_with(value, |value| {
        let targets: Vec<_> = value.targets().collect();
        if targets == [TransitionTarget::All] {
            return quote!(::ui_css::TransitionProperties::all());
        }
        if targets.is_empty() {
            return quote!(::ui_css::TransitionProperties::none());
        }
        let targets = targets.iter().copied().map(transition_target);
        quote!(::ui_css::TransitionProperties::from_targets(
            vec![#(#targets),*]
        ))
    })
}

fn transition_target(value: TransitionTarget) -> TokenStream {
    match value {
        TransitionTarget::All => quote!(::ui_css::TransitionTarget::All),
        TransitionTarget::Property(value) => {
            let value = property(value);
            quote!(::ui_css::TransitionTarget::Property(#value))
        }
        TransitionTarget::Shorthand(value) => {
            let value = match value {
                TransitionShorthand::Border => quote!(::ui_css::TransitionShorthand::Border),
                TransitionShorthand::Outline => quote!(::ui_css::TransitionShorthand::Outline),
                TransitionShorthand::Gap => quote!(::ui_css::TransitionShorthand::Gap),
                TransitionShorthand::Inset => quote!(::ui_css::TransitionShorthand::Inset),
                TransitionShorthand::Flex => quote!(::ui_css::TransitionShorthand::Flex),
            };
            quote!(::ui_css::TransitionTarget::Shorthand(#value))
        }
    }
}

fn property(value: ui_css::PropertyId) -> TokenStream {
    use ui_css::PropertyId;
    let value = match value {
        PropertyId::BackgroundColor => quote!(BackgroundColor),
        PropertyId::BackgroundImage => quote!(BackgroundImage),
        PropertyId::Color => quote!(Color),
        PropertyId::FontSize => quote!(FontSize),
        PropertyId::FontWeight => quote!(FontWeight),
        PropertyId::FontStyle => quote!(FontStyle),
        PropertyId::FontFamily => quote!(FontFamily),
        PropertyId::FontVariationSettings => quote!(FontVariationSettings),
        PropertyId::FontFeatureSettings => quote!(FontFeatureSettings),
        PropertyId::FontKerning => quote!(FontKerning),
        PropertyId::FontVariantLigatures => quote!(FontVariantLigatures),
        PropertyId::FontVariantCaps => quote!(FontVariantCaps),
        PropertyId::FontVariantNumeric => quote!(FontVariantNumeric),
        PropertyId::FontVariantEastAsian => quote!(FontVariantEastAsian),
        PropertyId::FontVariantPosition => quote!(FontVariantPosition),
        PropertyId::LetterSpacing => quote!(LetterSpacing),
        PropertyId::WordSpacing => quote!(WordSpacing),
        PropertyId::LineHeight => quote!(LineHeight),
        PropertyId::TextAlign => quote!(TextAlign),
        PropertyId::TextIndent => quote!(TextIndent),
        PropertyId::LineClamp => quote!(LineClamp),
        PropertyId::WhiteSpace => quote!(WhiteSpace),
        PropertyId::OverflowWrap => quote!(OverflowWrap),
        PropertyId::TextDecorationLine => quote!(TextDecorationLine),
        PropertyId::TextDecorationStyle => quote!(TextDecorationStyle),
        PropertyId::BorderRadius => quote!(BorderRadius),
        PropertyId::BorderWidth => quote!(BorderWidth),
        PropertyId::BorderStyle => quote!(BorderStyle),
        PropertyId::BorderColor => quote!(BorderColor),
        PropertyId::OutlineWidth => quote!(OutlineWidth),
        PropertyId::OutlineStyle => quote!(OutlineStyle),
        PropertyId::OutlineColor => quote!(OutlineColor),
        PropertyId::OutlineOffset => quote!(OutlineOffset),
        PropertyId::AspectRatio => quote!(AspectRatio),
        PropertyId::InterpolateSize => quote!(InterpolateSize),
        PropertyId::BoxShadow => quote!(BoxShadow),
        PropertyId::Opacity => quote!(Opacity),
        PropertyId::Visibility => quote!(Visibility),
        PropertyId::Padding => quote!(Padding),
        PropertyId::BoxSizing => quote!(BoxSizing),
        PropertyId::Transform => quote!(Transform),
        PropertyId::TransformOrigin => quote!(TransformOrigin),
        PropertyId::Margin => quote!(Margin),
        PropertyId::Position => quote!(Position),
        PropertyId::Top => quote!(Top),
        PropertyId::Right => quote!(Right),
        PropertyId::Bottom => quote!(Bottom),
        PropertyId::Left => quote!(Left),
        PropertyId::ZIndex => quote!(ZIndex),
        PropertyId::OverflowX => quote!(OverflowX),
        PropertyId::OverflowY => quote!(OverflowY),
        PropertyId::ScrollBehavior => quote!(ScrollBehavior),
        PropertyId::OverscrollBehaviorX => quote!(OverscrollBehaviorX),
        PropertyId::OverscrollBehaviorY => quote!(OverscrollBehaviorY),
        PropertyId::FlexShrink => quote!(FlexShrink),
        PropertyId::AlignItems => quote!(AlignItems),
        PropertyId::AlignSelf => quote!(AlignSelf),
        PropertyId::JustifySelf => quote!(JustifySelf),
        PropertyId::FlexGrow => quote!(FlexGrow),
        PropertyId::FlexBasis => quote!(FlexBasis),
        PropertyId::RowGap => quote!(RowGap),
        PropertyId::ColumnGap => quote!(ColumnGap),
        PropertyId::JustifyContent => quote!(JustifyContent),
        PropertyId::Width => quote!(Width),
        PropertyId::Height => quote!(Height),
        PropertyId::MinWidth => quote!(MinWidth),
        PropertyId::MinHeight => quote!(MinHeight),
        PropertyId::MaxWidth => quote!(MaxWidth),
        PropertyId::MaxHeight => quote!(MaxHeight),
        PropertyId::Cursor => quote!(Cursor),
        PropertyId::PointerEvents => quote!(PointerEvents),
        PropertyId::TransitionProperty => quote!(TransitionProperty),
        PropertyId::TransitionDuration => quote!(TransitionDuration),
        PropertyId::TransitionTimingFunction => quote!(TransitionTimingFunction),
        PropertyId::TransitionDelay => quote!(TransitionDelay),
    };
    quote!(::ui_css::PropertyId::#value)
}

fn transition_times(value: &Value<ui_css::TransitionTimes>) -> TokenStream {
    value_with(value, |value| {
        let times = value.as_slice();
        quote!(::ui_css::TransitionTimes::from_times(vec![#(#times),*]))
    })
}

fn transition_easings(value: &Value<ui_css::TransitionEasings>) -> TokenStream {
    value_with(value, |value| {
        let easings = value.as_slice().iter().copied().map(easing);
        quote!(::ui_css::TransitionEasings::from_easings(
            vec![#(#easings),*]
        ))
    })
}

fn easing(value: Easing) -> TokenStream {
    match value {
        Easing::Linear => quote!(::ui_css::__private::Easing::Linear),
        Easing::EaseOut => quote!(::ui_css::__private::Easing::EaseOut),
        Easing::EaseIn => quote!(::ui_css::__private::Easing::EaseIn),
        Easing::EaseInOut => quote!(::ui_css::__private::Easing::EaseInOut),
        Easing::Cubic(x1, y1, x2, y2) => {
            quote!(::ui_css::__private::Easing::Cubic(#x1, #y1, #x2, #y2))
        }
        Easing::Steps { count, position } => {
            let position = step_position(position);
            quote!(::ui_css::__private::Easing::Steps {
                count: #count,
                position: #position,
            })
        }
        Easing::Piece(piece) => {
            let (a1x, a1y) = piece.a1;
            let (b1x, b1y) = piece.b1;
            let (midx, midy) = piece.mid;
            let (a2x, a2y) = piece.a2;
            let (b2x, b2y) = piece.b2;
            quote! {
                ::ui_css::__private::Easing::Piece(&::ui_css::__private::PieceCubic {
                    a1: (#a1x, #a1y),
                    b1: (#b1x, #b1y),
                    mid: (#midx, #midy),
                    a2: (#a2x, #a2y),
                    b2: (#b2x, #b2y),
                })
            }
        }
    }
}

fn step_position(value: StepPosition) -> TokenStream {
    match value {
        StepPosition::Start => quote!(::ui_css::__private::StepPosition::Start),
        StepPosition::End => quote!(::ui_css::__private::StepPosition::End),
        StepPosition::JumpNone => quote!(::ui_css::__private::StepPosition::JumpNone),
        StepPosition::JumpBoth => quote!(::ui_css::__private::StepPosition::JumpBoth),
    }
}

fn value_with<T>(value: &Value<T>, literal: impl Fn(&T) -> TokenStream) -> TokenStream {
    match value {
        Value::Literal(value) => {
            let value = literal(value);
            quote!(::ui_css::Value::Literal(#value))
        }
        Value::Var(name, fallback) => {
            let name = name.as_u64();
            let name = quote!(::ui_css::CustomProperty::from_u64(#name));
            match fallback {
                Some(fallback) => {
                    let fallback = value_with(fallback, literal);
                    quote!(::ui_css::Value::Var(#name, Some(Box::new(#fallback))))
                }
                None => quote!(::ui_css::Value::Var(#name, None)),
            }
        }
        Value::Inherit => quote!(::ui_css::Value::Inherit),
        Value::Initial => quote!(::ui_css::Value::Initial),
        Value::Unset => quote!(::ui_css::Value::Unset),
    }
}

fn origin(value: Origin) -> TokenStream {
    match value {
        Origin::Engine => quote!(::ui_css::Origin::Engine),
        Origin::Component => quote!(::ui_css::Origin::Component),
        Origin::App => quote!(::ui_css::Origin::App),
        Origin::Inline => quote!(::ui_css::Origin::Inline),
    }
}
