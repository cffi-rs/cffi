use darling::FromAttributes;
use heck::ToSnakeCase as _;
use proc_macro2::TokenStream;
use quote::quote;
use tracing::debug;

use super::{function::Function, function::InnerFn, return_type::ReturnType};
use crate::attr::{self, SignatureExt, invoke::InvokeParams, marshal::MarshalAttr};

pub(crate) fn call_with_impl(
    prefix: Option<String>,
    mut item: syn::ItemImpl,
) -> Result<TokenStream, syn::Error> {
    debug!("{}", {
        let mut item = item.clone();
        item.items = vec![];
        quote! { #item }
    });

    if let Some(defaultness) = item.modifiers.defaultness {
        return Err(syn::Error::new_spanned(
            defaultness,
            "Does not support specialised impls",
        ));
    }

    if let Some(unsafety) = item.unsafety {
        return Err(syn::Error::new_spanned(
            unsafety,
            "Does not support unsafe impls",
        ));
    }

    if !item.generics.params.is_empty() {
        return Err(syn::Error::new_spanned(
            &item.generics,
            "Does not support generic impls",
        ));
    }

    if let Some(trait_) = item.trait_ {
        return Err(syn::Error::new_spanned(
            &trait_.0,
            "Does not support trait impls",
        ));
    }

    let self_ty: &syn::Type = &item.self_ty;
    let invoke_prefix = prefix.unwrap_or_else(|| "".into());
    let prefix = format!("{}_{}", invoke_prefix, quote! { #self_ty }).to_snake_case();
    let pub_methods = item
        .items
        .iter_mut()
        .filter_map(|impl_item| match impl_item {
            syn::ImplItem::Fn(method) => match (
                &method.vis,
                method.sig.asyncness,
                &method.sig.safety,
                &method.sig.abi,
                &method.sig.generics.params.is_empty(),
            ) {
                (syn::Visibility::Public(_), None, syn::Safety::Default, None, true) => {
                    Some(method)
                }
                _ => None,
            },
            _ => None,
        });

    let foreign_methods = pub_methods
        .map(|x| {
            let ident = &x.sig.ident;
            let fn_path: syn::Path = syn::parse2(quote! { #self_ty::#ident })?;
            let c_ident: syn::Ident =
                syn::parse_str(&format!("{}_{}", prefix, &ident).to_snake_case()).unwrap();

            let mappings = x.sig.drain_mappings(Some(self_ty))?;

            debug!("mappings {:?}", mappings);
            debug!("impl fn {}", quote! { #fn_path });
            debug!("impl fn def: {}", quote! { #x });

            let (marshal_attrs, kept) = std::mem::take(&mut x.attrs)
                .into_iter()
                .partition::<Vec<_>, _>(|attr| attr.path().is_ident("marshal"));
            x.attrs = kept;

            debug!("attrs {:?}", marshal_attrs);

            // The method stays as it was written, so the function C calls takes copies of only
            // what documents it or decides whether it is compiled.
            let forwarded = x
                .attrs
                .iter()
                .filter(|attr| attr::is_doc_or_cfg(attr))
                .cloned()
                .collect();

            let invoke_params = InvokeParams::from_attributes(&marshal_attrs)?;
            debug!("invoke_params {:?}", invoke_params);
            let syn::Signature {
                inputs: params,
                output: local_return_type,
                ..
            } = x.sig.clone();

            let fn_marshal_attr = match invoke_params.return_marshaler {
                Some(p) => MarshalAttr::from_path(p)?,
                None => MarshalAttr::from_defaults_by_return_type(&local_return_type),
            };

            let return_type = ReturnType::new(fn_marshal_attr.as_ref(), local_return_type)?;
            let function = Function::new(
                c_ident,
                params,
                &mappings,
                return_type,
                InnerFn::FunctionCall(fn_path),
                fn_marshal_attr,
                false,
            )?
            .with_attrs(forwarded);

            debug!("{:#?}", &function);

            function.to_token_stream()
        })
        .collect::<Result<Vec<_>, _>>()?;

    Ok(quote! {
        #item

        #(#foreign_methods)*
    })
}
