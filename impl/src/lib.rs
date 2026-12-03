extern crate proc_macro;

use darling::{Error, FromMeta, ast::NestedMeta};
use proc_macro2::TokenStream;
use quote::quote;

mod attr;
mod call_fn;
mod call_impl;
mod ext;
mod function;
mod return_type;

use attr::invoke::InvokeParams;
use ext::*;

#[proc_macro_attribute]
pub fn marshal(
    params: proc_macro::TokenStream,
    function: proc_macro::TokenStream,
) -> proc_macro::TokenStream {
    let params = match NestedMeta::parse_meta_list(params.into()) {
        Ok(v) => v,
        Err(e) => {
            return Error::from(e).write_errors().into();
        }
    };

    let params = match InvokeParams::from_list(&params) {
        Ok(v) => v,
        Err(err) => return err.write_errors().into(),
    };

    match call_with(params, function.into()) {
        Ok(tokens) => tokens.into(),
        Err(err) => syn::Error::new(err.span(), err.to_string())
            .to_compile_error()
            .into(),
    }
}

fn call_with(invoke_params: InvokeParams, item: TokenStream) -> Result<TokenStream, syn::Error> {
    let item: syn::Item = syn::parse2(item.clone()).context("error parsing function body")?;
    let result = match item {
        syn::Item::Fn(item) => call_fn::call_with_function(
            invoke_params.return_marshaler,
            invoke_params.callback,
            item,
            None,
        ),
        syn::Item::Impl(item) => call_impl::call_with_impl(invoke_params.prefix, item),
        item => {
            tracing::error!("{:?}", &item);
            Err(syn::Error::new_spanned(
                &item,
                "Only supported on functions and impls",
            ))
        }
    };

    if result.is_err() {
        tracing::debug!("macro finished with error");
    } else {
        tracing::debug!("macro finished successfully");
    }
    result
}

include!(concat!(env!("OUT_DIR"), "/codegen.rs"));

pub(crate) fn default_marshaler(ty: &syn::Type) -> Option<syn::Path> {
    DEFAULT_MARSHALERS
        .get(&*quote! { #ty }.to_string())
        .and_then(|x| syn::parse_str(x).ok())
}

pub(crate) fn is_passthrough_type(ty: &syn::Type) -> bool {
    match ty {
        syn::Type::FnPtr(fn_ptr) => fn_ptr.abi.is_some(),
        _ => PASSTHROUGH_TYPES.contains(&&*quote! { #ty }.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use darling::{FromMeta, ast::NestedMeta};
    use proc_macro2::TokenStream;
    use quote::{ToTokens, quote};

    use super::{InvokeParams, call_with};

    fn expand(params: TokenStream, item: TokenStream) -> syn::File {
        let params = NestedMeta::parse_meta_list(params).unwrap();
        let params = InvokeParams::from_list(&params).unwrap();
        syn::parse2(call_with(params, item).unwrap()).unwrap()
    }

    fn function(file: &syn::File, name: &str) -> syn::ItemFn {
        file.items
            .iter()
            .find_map(|item| match item {
                syn::Item::Fn(item) if item.sig.ident == name => Some(item.clone()),
                _ => None,
            })
            .unwrap_or_else(|| panic!("no function {name}"))
    }

    fn docs(attrs: &[syn::Attribute]) -> Vec<String> {
        attrs
            .iter()
            .filter_map(|attr| match &attr.meta {
                syn::Meta::NameValue(nv) if nv.path.is_ident("doc") => match &nv.value {
                    syn::Expr::Lit(syn::ExprLit {
                        lit: syn::Lit::Str(s),
                        ..
                    }) => Some(s.value()),
                    _ => None,
                },
                _ => None,
            })
            .collect()
    }

    fn others(attrs: &[syn::Attribute]) -> Vec<String> {
        attrs
            .iter()
            .filter(|attr| !attr.path().is_ident("doc"))
            .map(|attr| attr.to_token_stream().to_string())
            .collect()
    }

    #[test]
    fn a_functions_docs_cfg_deprecation_and_lint_levels_go_on_the_function_c_calls() {
        let file = expand(
            quote!(),
            quote! {
                /// Adds `a` and `b`.
                ///
                /// Wraps on overflow.
                #[cfg(feature = "maths")]
                #[deprecated = "use add2"]
                #[allow(clippy::too_many_arguments)]
                #[must_use]
                pub extern "C" fn add(a: u32, b: u32) -> u32 {
                    a.wrapping_add(b)
                }
            },
        );

        let add = function(&file, "add");
        assert_eq!(
            docs(&add.attrs),
            [" Adds `a` and `b`.", "", " Wraps on overflow."]
        );
        assert_eq!(
            others(&add.attrs),
            [
                "# [cfg (feature = \"maths\")]",
                "# [deprecated = \"use add2\"]",
                "# [allow (clippy :: too_many_arguments)]",
                "# [unsafe (no_mangle)]",
            ]
        );

        let body = add.block.to_token_stream().to_string();
        assert!(body.contains("# [must_use] # [inline (always)] fn add"));
        for moved in ["doc", "cfg", "deprecated", "allow"] {
            assert!(
                !body.contains(moved),
                "{moved} left on the wrapped function"
            );
        }
    }

    #[test]
    fn a_method_keeps_its_attributes_and_the_function_c_calls_copies_its_docs_and_cfg() {
        let file = expand(
            quote!(prefix = "test"),
            quote! {
                impl Counter {
                    /// Makes a counter.
                    #[cfg(feature = "counting")]
                    #[must_use]
                    #[marshal(return_marshaler = cffi::ArcMarshaler::<Counter>)]
                    pub fn new(n: u32) -> Arc<Counter> {
                        Arc::new(Counter { n })
                    }
                }
            },
        );

        let syn::Item::Impl(item) = &file.items[0] else {
            panic!("no impl");
        };
        let syn::ImplItem::Fn(new) = &item.items[0] else {
            panic!("no method");
        };
        assert_eq!(docs(&new.attrs), [" Makes a counter."]);
        assert_eq!(
            others(&new.attrs),
            ["# [cfg (feature = \"counting\")]", "# [must_use]"]
        );

        let exported = function(&file, "test_counter_new");
        assert_eq!(docs(&exported.attrs), [" Makes a counter."]);
        assert_eq!(
            others(&exported.attrs),
            ["# [cfg (feature = \"counting\")]", "# [unsafe (no_mangle)]"]
        );
    }

    #[test]
    fn a_function_that_reads_through_a_marshaler_is_unsafe_and_says_what_its_caller_must_do() {
        let file = expand(
            quote!(),
            quote! {
                /// Greets `name`.
                pub extern "C" fn greet(
                    #[marshal(cffi::StrMarshaler)] name: &str,
                    #[marshal(cffi::StrMarshaler)] r#type: &str,
                    times: u32,
                ) {}
            },
        );

        let greet = function(&file, "greet");
        assert!(matches!(greet.sig.safety, syn::Safety::Unsafe(_)));
        assert_eq!(others(&greet.attrs), ["# [unsafe (no_mangle)]"]);

        let docs = docs(&greet.attrs);
        assert_eq!(docs[..4], [" Greets `name`.", "", " # Safety", ""]);
        assert!(docs[4].starts_with(
            " `name` and `type` must each meet the safety requirements of \
             `FromForeign::from_foreign` on the marshaler its type names."
        ));
        assert_eq!(docs.len(), 5);
    }

    #[test]
    fn a_function_that_reads_through_no_marshaler_is_safe() {
        let file = expand(
            quote!(return_marshaler = cffi::ArcMarshaler::<Counter>),
            quote! {
                pub extern "C" fn counter(n: u32) -> Arc<Counter> {
                    Arc::new(Counter { n })
                }
            },
        );

        let counter = function(&file, "counter");
        assert!(matches!(counter.sig.safety, syn::Safety::Default));
        assert!(docs(&counter.attrs).is_empty());
    }

    #[test]
    fn a_functions_own_safety_section_is_left_as_it_is() {
        let file = expand(
            quote!(),
            quote! {
                /// Takes `name`.
                ///
                /// # Safety
                /// `name` must be valid UTF-8 that lives for the call.
                pub extern "C" fn take(#[marshal(cffi::StrMarshaler)] name: &str) {}
            },
        );

        let take = function(&file, "take");
        assert!(matches!(take.sig.safety, syn::Safety::Unsafe(_)));
        assert_eq!(
            docs(&take.attrs),
            [
                " Takes `name`.",
                "",
                " # Safety",
                " `name` must be valid UTF-8 that lives for the call.",
            ]
        );
    }
}
