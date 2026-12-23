//! Derive conversions between named Rust structs and Fugue records.

use proc_macro::TokenStream;
use quote::quote;
use syn::{Data, DeriveInput, Fields, parse_macro_input};

#[proc_macro_derive(FugueValue)]
pub fn derive_fugue_value(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    let name = input.ident;
    if !input.generics.params.is_empty() {
        return syn::Error::new_spanned(
            &input.generics,
            "FugueValue derive does not support generic structs yet",
        )
        .to_compile_error()
        .into();
    }
    match input.data {
        Data::Struct(data) => {
            let Fields::Named(fields) = data.fields else {
                return syn::Error::new_spanned(&name, "FugueValue derive requires named fields")
                    .to_compile_error()
                    .into();
            };
            let record_name = name.to_string();
            let field_idents: Vec<_> = fields
                .named
                .iter()
                .filter_map(|f| f.ident.clone())
                .collect();
            let field_names: Vec<String> = field_idents.iter().map(ToString::to_string).collect();
            let field_types: Vec<_> = fields.named.iter().map(|f| f.ty.clone()).collect();
            let expected = format!("expected record `{record_name}`");
            let unknown = format!("unknown field for record `{record_name}`");
            return quote! {
                impl ::fugue_lang_core::pure::FugueValue for #name {
                    fn pure_type() -> ::fugue_lang_core::pure::PureType {
                        ::fugue_lang_core::pure::PureType::Record(#record_name.to_owned())
                    }
                    fn to_pure(&self) -> ::fugue_lang_core::pure::PureValue {
                        let mut fields = ::std::collections::BTreeMap::new();
                        #(fields.insert(#field_names.to_owned(), ::fugue_lang_core::pure::FugueValue::to_pure(&self.#field_idents));)*
                        ::fugue_lang_core::pure::PureValue::Record(fields)
                    }
                    fn from_pure(value: &::fugue_lang_core::pure::PureValue) -> ::std::result::Result<Self, ::fugue_lang_core::pure::ConversionError> {
                        let ::fugue_lang_core::pure::PureValue::Record(fields) = value else {
                            return ::std::result::Result::Err(::fugue_lang_core::pure::ConversionError::root(format!(#expected)));
                        };
                        for key in fields.keys() {
                            if ![#(#field_names),*].contains(&key.as_str()) {
                                return ::std::result::Result::Err(::fugue_lang_core::pure::ConversionError::field(key, #unknown));
                            }
                        }
                        #(
                            let #field_idents = match fields.get(#field_names) {
                                ::std::option::Option::Some(value) => <#field_types as ::fugue_lang_core::pure::FugueValue>::from_pure(value).map_err(|error| error.with_field(#field_names))?,
                                ::std::option::Option::None => return ::std::result::Result::Err(::fugue_lang_core::pure::ConversionError::field(#field_names, concat!("missing field of record `", #record_name, "`"))),
                            };
                        )*
                        ::std::result::Result::Ok(Self { #(#field_idents),* })
                    }
                }
            }.into();
        }
        Data::Enum(data) => {
            let enum_name = name.to_string();
            let mut to_arms = Vec::new();
            let mut from_arms = Vec::new();
            let mut variant_names = Vec::new();
            for variant in data.variants {
                let variant_ident = variant.ident;
                let variant_name = variant_ident.to_string();
                variant_names.push(variant_name.clone());
                match variant.fields {
                    Fields::Unit => {
                        to_arms.push(quote! {
                            Self::#variant_ident => {
                                let mut fields = ::std::collections::BTreeMap::new();
                                ::fugue_lang_core::pure::PureValue::Enum { enum_name: #enum_name.to_owned(), variant: #variant_name.to_owned(), fields }
                            }
                        });
                        from_arms.push(quote! {
                            #variant_name if fields.is_empty() => Self::#variant_ident,
                        });
                    }
                    Fields::Named(fields) => {
                        let idents: Vec<_> = fields
                            .named
                            .iter()
                            .filter_map(|f| f.ident.clone())
                            .collect();
                        let names: Vec<String> = idents.iter().map(ToString::to_string).collect();
                        let types: Vec<_> = fields.named.iter().map(|f| f.ty.clone()).collect();
                        to_arms.push(quote! {
                            Self::#variant_ident { #(#idents),* } => {
                                let mut fields = ::std::collections::BTreeMap::new();
                                #(fields.insert(#names.to_owned(), ::fugue_lang_core::pure::FugueValue::to_pure(#idents));)*
                                ::fugue_lang_core::pure::PureValue::Enum { enum_name: #enum_name.to_owned(), variant: #variant_name.to_owned(), fields }
                            }
                        });
                        let unknown = format!("unknown field for variant `{variant_name}`");
                        from_arms.push(quote! {
                            #variant_name => {
                                for key in fields.keys() {
                                    if ![#(#names),*].contains(&key.as_str()) {
                                        return ::std::result::Result::Err(::fugue_lang_core::pure::ConversionError::field(key, #unknown));
                                    }
                                }
                                #(
                                    let #idents = match fields.get(#names) {
                                        ::std::option::Option::Some(value) => <#types as ::fugue_lang_core::pure::FugueValue>::from_pure(value).map_err(|error| error.with_field(#names))?,
                                        ::std::option::Option::None => return ::std::result::Result::Err(::fugue_lang_core::pure::ConversionError::field(#names, concat!("missing field of variant `", #variant_name, "`"))),
                                    };
                                )*
                                Self::#variant_ident { #(#idents),* }
                            }
                        });
                    }
                    Fields::Unnamed(_) => {
                        return syn::Error::new_spanned(
                            &variant_ident,
                            "tuple enum variants are not supported by FugueValue",
                        )
                        .to_compile_error()
                        .into();
                    }
                }
            }
            let expected = format!("expected enum `{enum_name}`");
            let unknown_variant = format!("unknown variant for enum `{enum_name}`");
            return quote! {
                impl ::fugue_lang_core::pure::FugueValue for #name {
                    fn pure_type() -> ::fugue_lang_core::pure::PureType {
                        ::fugue_lang_core::pure::PureType::Enum(#enum_name.to_owned())
                    }
                    fn to_pure(&self) -> ::fugue_lang_core::pure::PureValue {
                        match self { #(#to_arms),* }
                    }
                    fn from_pure(value: &::fugue_lang_core::pure::PureValue) -> ::std::result::Result<Self, ::fugue_lang_core::pure::ConversionError> {
                        let ::fugue_lang_core::pure::PureValue::Enum { enum_name, variant, fields } = value else {
                            return ::std::result::Result::Err(::fugue_lang_core::pure::ConversionError::root(format!(#expected)));
                        };
                        if enum_name != #enum_name && enum_name.rsplit("::").next() != Some(#enum_name) {
                            return ::std::result::Result::Err(::fugue_lang_core::pure::ConversionError::root(format!(#expected)));
                        }
                        ::std::result::Result::Ok(match variant.as_str() {
                            #(#from_arms)*
                            _ => return ::std::result::Result::Err(::fugue_lang_core::pure::ConversionError::root(format!(#unknown_variant))),
                        })
                    }
                }
            }.into();
        }
        Data::Union(_) => {
            return syn::Error::new_spanned(&name, "FugueValue derive does not support unions")
                .to_compile_error()
                .into();
        }
    }
    #[allow(unreachable_code)]
    let Data::Struct(data) = input.data else {
        return syn::Error::new_spanned(
            &name,
            "FugueValue derive supports named structs and enums only",
        )
        .to_compile_error()
        .into();
    };
    let Fields::Named(fields) = data.fields else {
        return syn::Error::new_spanned(&name, "FugueValue derive requires named fields")
            .to_compile_error()
            .into();
    };
    let record_name = name.to_string();
    let field_idents: Vec<_> = fields
        .named
        .iter()
        .filter_map(|f| f.ident.clone())
        .collect();
    let field_names: Vec<String> = field_idents.iter().map(ToString::to_string).collect();
    let field_types: Vec<_> = fields.named.iter().map(|f| f.ty.clone()).collect();
    let expected = format!("expected record `{record_name}`");
    let unknown = format!("unknown field for record `{record_name}`");
    quote! {
        impl ::fugue_lang_core::pure::FugueValue for #name {
            fn pure_type() -> ::fugue_lang_core::pure::PureType {
                ::fugue_lang_core::pure::PureType::Record(#record_name.to_owned())
            }

            fn to_pure(&self) -> ::fugue_lang_core::pure::PureValue {
                let mut fields = ::std::collections::BTreeMap::new();
                #(
                    fields.insert(
                        #field_names.to_owned(),
                        ::fugue_lang_core::pure::FugueValue::to_pure(&self.#field_idents),
                    );
                )*
                ::fugue_lang_core::pure::PureValue::Record(fields)
            }

            fn from_pure(value: &::fugue_lang_core::pure::PureValue) -> ::std::result::Result<Self, ::fugue_lang_core::pure::ConversionError> {
                let ::fugue_lang_core::pure::PureValue::Record(fields) = value else {
                    return ::std::result::Result::Err(::fugue_lang_core::pure::ConversionError::root(
                        format!(#expected),
                    ));
                };
                for key in fields.keys() {
                    if ![#(#field_names),*].contains(&key.as_str()) {
                        return ::std::result::Result::Err(
                            ::fugue_lang_core::pure::ConversionError::field(
                                key,
                                #unknown,
                            ),
                        );
                    }
                }
                #(
                    let #field_idents = match fields.get(#field_names) {
                        ::std::option::Option::Some(value) => {
                            <#field_types as ::fugue_lang_core::pure::FugueValue>::from_pure(value)
                                .map_err(|error| error.with_field(#field_names))?
                        }
                        ::std::option::Option::None => {
                            return ::std::result::Result::Err(
                                ::fugue_lang_core::pure::ConversionError::field(
                                    #field_names,
                                    concat!("missing field of record `", #record_name, "`"),
                                ),
                            );
                        }
                    };
                )*
                ::std::result::Result::Ok(Self { #(#field_idents),* })
            }
        }
    }
    .into()
}
