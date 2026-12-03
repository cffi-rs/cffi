use proc_macro2::TokenStream;
use quote::quote;
use std::fmt::{self, Debug};
use syn::ext::IdentExt;
use syn::punctuated::Punctuated;

use crate::attr::{Mapping, marshal::MarshalAttr};
use crate::ext::*;
use crate::return_type::ReturnType;

/// Hands the `Display` text of `error` to the exception callback, when the caller gave one, then
/// returns `fallback` unless `no_return`.
fn gen_throw(error: TokenStream, fallback: Option<TokenStream>, no_return: bool) -> TokenStream {
    let fallback = if no_return {
        None
    } else {
        Some(quote! { return #fallback; })
    };

    // A marshaler whose error is `Infallible`, such as `BoolMarshaler`, can never report one.
    quote! {
        {
            #[allow(unreachable_code)]
            if let Some(callback) = __exception {
                let err = format!("{}", #error);
                callback(err.as_bytes().as_ptr().cast(), err.len(), __context);
            }
            #fallback
        }
    }
}

/// The value a function returns when it fails, or `None` when it returns nothing.
fn gen_zero_value(
    ret_ty: Option<&syn::Type>,
    return_marshaler: Option<&syn::Path>,
    has_callback: bool,
) -> Option<TokenStream> {
    ret_ty.filter(|_| !has_callback).map(|ty| {
        if matches!(ty, syn::Type::FnPtr(_)) {
            // A function pointer is never NULL, so there is no zero value to return.
            quote! { ::std::process::abort() }
        } else if crate::is_passthrough_type(ty) {
            quote! { <#ty>::default() }
        } else if is_trait_object(ty) {
            quote! { <#return_marshaler as ::cffi::ReturnType>::foreign_default_trait_object() }
        } else {
            quote! { <#return_marshaler as ::cffi::ReturnType>::foreign_default() }
        }
    })
}

fn gen_try_not_null(
    path: TokenStream,
    arg_name: &str,
    fallback: Option<TokenStream>,
    no_return: bool,
) -> TokenStream {
    let throw = gen_throw(
        quote! { ::cffi::ArgumentError::new(#arg_name, e) },
        fallback,
        no_return,
    );

    quote! {
        match #path {
            Ok(v) => v,
            Err(e) => #throw
        }
    }
}

fn gen_foreign(
    marshaler: &MarshalAttr,
    name: &syn::Pat,
    out_ty: &syn::Type,
    zero_value: Option<TokenStream>,
) -> TokenStream {
    let marshaler_path = &marshaler.path;
    let marshal_ty = marshaler.first_type();

    let block = gen_try_not_null(
        if marshal_ty.as_ref().map(is_trait_object).unwrap_or(false) {
            quote! { unsafe {
                let #name = std::mem::transmute::<_, *const (#marshal_ty)>(#name);
                #marshaler_path::from_foreign(#name)
            } }
        } else {
            quote! { unsafe { #marshaler_path::from_foreign(#name) } }
        },
        &arg_name(name),
        zero_value,
        false,
    );

    quote! { let #name: #out_ty = #block; }
}

pub enum InnerFn {
    FunctionBody(Box<syn::ItemFn>),
    FunctionCall(syn::Path),
}

impl Debug for InnerFn {
    fn fmt(&self, fmt: &mut fmt::Formatter) -> fmt::Result {
        fmt.debug_tuple("InnerFn")
            .field(&match self {
                InnerFn::FunctionBody(_item_fn) => "FunctionBody".to_string(),
                InnerFn::FunctionCall(_path) => "FunctionCall".to_string(),
            })
            .finish()
    }
}

#[allow(dead_code)]
pub struct Function {
    name: syn::Ident,
    attrs: Vec<syn::Attribute>,
    original_params: Punctuated<syn::FnArg, syn::Token![,]>,
    foreign_params: Punctuated<syn::PatType, syn::Token![,]>,
    foreign_args: Punctuated<syn::Pat, syn::Token![,]>,
    return_type: ReturnType,
    return_marshaler: Option<syn::Path>,
    from_foreigns: TokenStream,
    inner_fn: InnerFn,
    fn_marshal_attr: Option<MarshalAttr>,
    /// The names of the arguments handed to a marshaler's `from_foreign`, in order.
    marshaled_args: Vec<String>,
    has_callback: bool,
    has_exception_param: bool,
    zero_value: Option<TokenStream>,
}

impl std::fmt::Debug for Function {
    fn fmt(&self, fmt: &mut std::fmt::Formatter) -> std::fmt::Result {
        let Function {
            name,
            original_params,
            foreign_params,
            foreign_args,
            from_foreigns,
            ..
        } = &self;

        fmt.debug_struct("Function")
            .field("name", &format!("{}", quote! { #name }))
            .field(
                "original_params",
                &format!("{}", quote! { #original_params }),
            )
            .field("foreign_params", &format!("{}", quote! { #foreign_params }))
            .field("foreign_args", &format!("{}", quote! { #foreign_args }))
            .field("return_type", &self.return_type)
            .field("from_foreigns", &format!("{}", quote! { #from_foreigns }))
            .field("inner_fn", &self.inner_fn)
            .field("fn_marshal_attr", &self.fn_marshal_attr)
            .finish()
    }
}

trait TypeMarshalExt {
    fn resolve_marshaler<'a>(
        &self,
        marshaler_attr: Option<&'a MarshalAttr>,
    ) -> Option<&'a syn::Path>;
}

impl TypeMarshalExt for syn::ReturnType {
    fn resolve_marshaler<'a>(
        &self,
        marshaler_attr: Option<&'a MarshalAttr>,
    ) -> Option<&'a syn::Path> {
        match &self {
            syn::ReturnType::Default => None,
            syn::ReturnType::Type(_, ty) if crate::is_passthrough_type(ty) => None,
            syn::ReturnType::Type(_, ty) => ty.resolve_marshaler(marshaler_attr),
        }
    }
}

impl TypeMarshalExt for syn::Type {
    fn resolve_marshaler<'a>(
        &self,
        marshaler_attr: Option<&'a MarshalAttr>,
    ) -> Option<&'a syn::Path> {
        marshaler_attr.map(|a| &a.path)
    }
}

fn is_trait_object(ty: &syn::Type) -> bool {
    matches!(ty, syn::Type::TraitObject(_))
}

/// An argument's name as the C signature gives it.
fn arg_name(pat: &syn::Pat) -> String {
    match pat {
        syn::Pat::Ident(pat) => pat.ident.unraw().to_string(),
        pat => quote! { #pat }.to_string(),
    }
}

/// `names` as English lists them, each in backticks: `a`, `b` and `c`.
fn english_list(names: &[String]) -> String {
    let names: Vec<_> = names.iter().map(|name| format!("`{name}`")).collect();
    match names.split_last() {
        Some((last, [])) => last.clone(),
        Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
        None => String::new(),
    }
}

/// Whether doc comments already have a `# Safety` section.
fn has_safety_section(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|attr| match &attr.meta {
        syn::Meta::NameValue(nv) if nv.path.is_ident("doc") => match &nv.value {
            syn::Expr::Lit(syn::ExprLit {
                lit: syn::Lit::Str(doc),
                ..
            }) => doc.value().lines().any(|line| line.trim() == "# Safety"),
            _ => false,
        },
        _ => false,
    })
}

impl Function {
    pub fn new(
        name: syn::Ident,
        params: Punctuated<syn::FnArg, syn::Token![,]>,
        mappings: &[Mapping],
        return_type: ReturnType,
        inner_fn: InnerFn,
        fn_marshal_attr: Option<MarshalAttr>,
        has_callback: bool,
    ) -> Result<Function, syn::Error> {
        let mut from_foreigns = TokenStream::new();
        let mut foreign_params: Punctuated<syn::PatType, syn::Token![,]> = Punctuated::new();
        let mut foreign_args: Punctuated<syn::Pat, syn::Token![,]> = Punctuated::new();
        let return_marshaler = return_type
            .local
            .resolve_marshaler(fn_marshal_attr.as_ref());

        let zero_value = gen_zero_value(
            return_type.foreign_type().as_ref(),
            return_marshaler,
            has_callback,
        );

        let mut marshaled_args = vec![];

        for (i, param) in params.iter().enumerate() {
            tracing::debug!("{i} {:?}", param);
            let mapping = &mappings[i];
            let out_type = &mapping.output_type;
            let _marshaler = &mapping.marshaler;

            let name = param
                .to_foreign_arg()
                .context("failed to convert Rust type to FFI type")?;
            let mut in_type = param
                .to_foreign_param()
                .context("failed to convert Rust type to FFI type")?;

            if let Some(marshaler) = mapping.marshaler.as_ref() {
                let path = &marshaler.path;
                assert!(!path.segments.is_empty());
                let is_trait_object = marshaler
                    .first_type()
                    .map(|x| is_trait_object(&x))
                    .unwrap_or(false);

                in_type.ty = if is_trait_object {
                    Box::new(syn::Type::Verbatim(
                        quote! { <#path as ::cffi::InputType>::ForeignTraitObject },
                    ))
                } else {
                    Box::new(syn::Type::Verbatim(
                        quote! { <#path as ::cffi::InputType>::Foreign },
                    ))
                };

                let foreign = gen_foreign(marshaler, &name, out_type, zero_value.clone());
                from_foreigns.extend(foreign);
                marshaled_args.push(arg_name(&name));
            } else if !crate::is_passthrough_type(out_type) {
                in_type.ty = Box::new(syn::Type::Verbatim(quote! {
                    <::cffi::BoxMarshaler::<#out_type> as ::cffi::InputType>::Foreign
                }));

                let box_marshaler = MarshalAttr {
                    path: syn::parse2(quote! { ::cffi::BoxMarshaler::<#out_type> })?,
                    types: vec![out_type.clone()],
                };
                let foreign = gen_foreign(&box_marshaler, &name, out_type, zero_value.clone());
                from_foreigns.extend(foreign);
                marshaled_args.push(arg_name(&name));
            }

            foreign_params.push(in_type);
            foreign_args.push(name);
        }

        let passthrough_return = return_type
            .local_type()
            .map(|ty| crate::is_passthrough_type(&ty))
            .unwrap_or(true);

        let has_exception_param = !marshaled_args.is_empty() || !passthrough_return;

        if has_exception_param {
            foreign_params.push(syn::PatType {
                attrs: vec![],
                pat: Box::new(syn::Pat::Verbatim(quote! { __exception })),
                colon_token: <syn::Token![:]>::default(),
                ty: Box::new(syn::Type::Verbatim(quote! { ::cffi::ErrCallback })),
            });
        }

        Ok(Function {
            name,
            attrs: vec![],
            original_params: params,
            foreign_params,
            foreign_args,
            return_type,
            return_marshaler: return_marshaler.cloned(),
            from_foreigns,
            inner_fn,
            fn_marshal_attr,
            marshaled_args,
            has_callback,
            has_exception_param,
            zero_value,
        })
    }

    /// Gives the function C calls `attrs`, such as the doc comments and `cfg` of what it wraps.
    pub fn with_attrs(mut self, attrs: Vec<syn::Attribute>) -> Function {
        self.attrs = attrs;
        self
    }

    /// Whether the function C calls is unsafe, as it is when it hands an argument to a
    /// marshaler's `from_foreign`, whose safety requirements become its caller's.
    fn is_unsafe(&self) -> bool {
        !self.marshaled_args.is_empty()
    }

    /// The lines of the `# Safety` section of an unsafe function's docs, or none when its own
    /// docs have one.
    fn safety_doc(&self) -> Vec<String> {
        if !self.is_unsafe() || has_safety_section(&self.attrs) {
            return vec![];
        }

        let mut lines = vec![];
        if self.attrs.iter().any(|attr| attr.path().is_ident("doc")) {
            lines.push(String::new());
        }

        let must = match self.marshaled_args.len() {
            1 => "must",
            _ => "must each",
        };
        lines.extend([
            " # Safety".to_owned(),
            String::new(),
            format!(
                " {} {must} meet the safety requirements of `FromForeign::from_foreign` on the \
                 marshaler its type names. For cffi's own marshalers, a pointer must be null, \
                 which is reported through `__exception`, or valid for what the marshaler reads \
                 through it until this function returns. A pointer that an owning marshaler, \
                 such as `ArcMarshaler` or `BoxMarshaler`, takes must also have come from that \
                 marshaler's `to_foreign`, and is this function's to free once passed.",
                english_list(&self.marshaled_args),
            ),
        ]);
        lines
    }

    /// The foreign type the function returns, or hands to its return callback, or `None` when it
    /// returns nothing.
    fn foreign_return_type(&self) -> Result<Option<TokenStream>, syn::Error> {
        let syn::ReturnType::Type(_, ty) = &self.return_type.local else {
            return Ok(None);
        };

        if crate::is_passthrough_type(ty) {
            return Ok(Some(quote! { #ty }));
        }

        let return_marshaler = match ty.resolve_marshaler(self.fn_marshal_attr.as_ref()) {
            Some(v) => v,
            None => {
                return Err(syn::Error::new_spanned(
                    ty,
                    format!("no marshaler found for return type {}", quote! { #ty }),
                ));
            }
        };

        let is_trait_object = self
            .fn_marshal_attr
            .as_ref()
            .and_then(|x| x.first_type())
            .map(|x| is_trait_object(&x))
            .unwrap_or(false);

        Ok(Some(if is_trait_object {
            quote! { <#return_marshaler as ::cffi::ReturnType>::ForeignTraitObject }
        } else {
            quote! { <#return_marshaler as ::cffi::ReturnType>::Foreign }
        }))
    }

    fn build_signature(&self) -> Result<TokenStream, syn::Error> {
        let Self {
            name,
            attrs,
            foreign_params,
            ..
        } = self;

        let safety = self.is_unsafe().then(|| quote! { unsafe });
        let safety_doc = self.safety_doc();
        let mut sig = quote! {
            #(#attrs)*
            #(#[doc = #safety_doc])*
            #[unsafe(no_mangle)]
            pub #safety extern "C" fn #name
        };

        let return_type = self.foreign_return_type()?;
        let return_callback = match &return_type {
            Some(ty) if self.has_callback => Some(quote! { __return: ::cffi::RetCallback<#ty> }),
            _ => None,
        };

        // The caller's context comes last, after every callback it is handed back to.
        let context = (self.has_exception_param || return_callback.is_some())
            .then(|| quote! { __context: *mut ::std::ffi::c_void });

        let params = foreign_params
            .iter()
            .map(|param| quote! { #param })
            .chain(return_callback.clone())
            .chain(context);
        sig.extend(quote! { ( #(#params),* ) });

        if let (Some(ty), None) = (return_type, return_callback) {
            sig.extend(quote! { -> #ty });
        }

        Ok(sig)
    }

    fn build_inner_block(&self) -> Result<TokenStream, syn::Error> {
        let Self {
            name,
            from_foreigns,
            foreign_args,
            ..
        } = self;

        // If we have a function body, inject it or just ignore it
        let original_fn = match &self.inner_fn {
            InnerFn::FunctionBody(body) => Some(body),
            _ => None,
        };

        let mut inner_block = quote! {
            #from_foreigns
            #original_fn
        };

        let call_name: syn::Path = match &self.inner_fn {
            InnerFn::FunctionCall(path) => path.clone(),
            _ => syn::parse2(quote! { #name }).unwrap(),
        };

        match &self.return_type.local {
            syn::ReturnType::Default => {
                inner_block.extend(quote! { #call_name(#foreign_args); });
            }
            syn::ReturnType::Type(_, ty) if crate::is_passthrough_type(ty) => {
                if self.has_callback {
                    inner_block.extend(quote! {
                        if let Some(__return) = __return {
                            __return(#call_name(#foreign_args), __context);
                        }
                    });
                } else {
                    inner_block.extend(quote! { #call_name(#foreign_args) });
                }
            }
            syn::ReturnType::Type(_, ty) => {
                let return_marshaler = match ty.resolve_marshaler(self.fn_marshal_attr.as_ref()) {
                    Some(v) => v,
                    None => {
                        return Err(syn::Error::new_spanned(
                            ty,
                            format!("no marshaler found for return type {}", quote! { #ty }),
                        ));
                    }
                };

                let is_trait_object = self
                    .fn_marshal_attr
                    .as_ref()
                    .and_then(|x| x.first_type())
                    .map(|x| is_trait_object(&x))
                    .unwrap_or(false);

                let throw = gen_throw(
                    quote! { e },
                    Some(if is_trait_object {
                        quote! {
                            <#return_marshaler as ::cffi::ReturnType>::foreign_default_trait_object()
                        }
                    } else {
                        quote! {
                            <#return_marshaler as ::cffi::ReturnType>::foreign_default()
                        }
                    }),
                    self.has_callback,
                );

                if self.has_callback {
                    inner_block.extend(quote! {
                        let result = #call_name(#foreign_args);
                        if let Some(__return) = __return {
                            match #return_marshaler::to_foreign(result) {
                                Ok(v) => __return(v, __context),
                                Err(e) => #throw
                            }
                        }
                    });
                } else if is_trait_object {
                    let dyn_ty = self
                        .fn_marshal_attr
                        .as_ref()
                        .and_then(|x| x.first_type())
                        .unwrap();

                    inner_block.extend(quote! {
                        let result = #call_name(#foreign_args);
                        match #return_marshaler::to_foreign(result) {
                            Ok(v) => unsafe { cffi::trait_object!(v: (#dyn_ty)) },
                            Err(e) => #throw
                        }
                    });
                } else {
                    inner_block.extend(quote! {
                        let result = #call_name(#foreign_args);
                        match #return_marshaler::to_foreign(result) {
                            Ok(v) => v,
                            Err(e) => #throw
                        }
                    });
                }
            }
        };

        Ok(inner_block)
    }

    /// Runs the function's work inside `catch_unwind`, since a panic unwinding out of an
    /// `extern "C"` function aborts the process. A caught panic is reported through the exception
    /// callback, when the function has one, and the function returns its zero value.
    fn build_unwind_guard(&self, inner_block: TokenStream) -> Result<TokenStream, syn::Error> {
        let ret_ty = match self.foreign_return_type()? {
            Some(ty) if !self.has_callback => ty,
            _ => quote! { () },
        };

        let on_panic = if self.has_exception_param {
            let throw = gen_throw(
                quote! { ::cffi::Panic::from(e) },
                self.zero_value.clone(),
                false,
            );
            quote! { Err(e) => #throw }
        } else {
            let zero_value = self.zero_value.clone().unwrap_or_else(|| quote! { () });
            quote! { Err(_) => #zero_value }
        };

        Ok(quote! {
            match ::std::panic::catch_unwind(::std::panic::AssertUnwindSafe(move || -> #ret_ty {
                #inner_block
            })) {
                Ok(v) => v,
                #on_panic
            }
        })
    }

    pub fn to_token_stream(&self) -> Result<TokenStream, syn::Error> {
        let sig = self.build_signature()?;
        let inner_block = self.build_inner_block()?;
        let body = self.build_unwind_guard(inner_block)?;

        Ok(quote! {
            #sig {
                #body
            }
        })
    }
}
