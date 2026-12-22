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
    let Data::Struct(data) = input.data else {
        return syn::Error::new_spanned(&name, "FugueValue derive supports named structs only")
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
        impl ::fugue_pure::FugueValue for #name {
            fn pure_type() -> ::fugue_pure::PureType {
                ::fugue_pure::PureType::Record(#record_name.to_owned())
            }

            fn to_pure(&self) -> ::fugue_pure::PureValue {
                let mut fields = ::std::collections::BTreeMap::new();
                #(
                    fields.insert(
                        #field_names.to_owned(),
                        ::fugue_pure::FugueValue::to_pure(&self.#field_idents),
                    );
                )*
                ::fugue_pure::PureValue::Record(fields)
            }

            fn from_pure(value: &::fugue_pure::PureValue) -> ::std::result::Result<Self, ::fugue_pure::ConversionError> {
                let ::fugue_pure::PureValue::Record(fields) = value else {
                    return ::std::result::Result::Err(::fugue_pure::ConversionError::root(
                        format!(#expected),
                    ));
                };
                for key in fields.keys() {
                    if ![#(#field_names),*].contains(&key.as_str()) {
                        return ::std::result::Result::Err(
                            ::fugue_pure::ConversionError::field(
                                key,
                                #unknown,
                            ),
                        );
                    }
                }
                #(
                    let #field_idents = match fields.get(#field_names) {
                        ::std::option::Option::Some(value) => {
                            <#field_types as ::fugue_pure::FugueValue>::from_pure(value)
                                .map_err(|error| error.with_field(#field_names))?
                        }
                        ::std::option::Option::None => {
                            return ::std::result::Result::Err(
                                ::fugue_pure::ConversionError::field(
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
