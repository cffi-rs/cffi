pub mod invoke;
pub mod marshal;

use marshal::MarshalAttr;

#[derive(Debug)]
pub struct Mapping {
    pub output_type: syn::Type,
    pub marshaler: Option<MarshalAttr>,
}

impl Mapping {
    pub fn self_type(receiver: &syn::Receiver, parent: &syn::Type) -> Result<Mapping, syn::Error> {
        let path = match parent {
            syn::Type::Path(path) => path,
            e => return Err(syn::Error::new_spanned(e, "not a valid self type path")),
        };

        let output_type = match &receiver.kind {
            syn::ReceiverKind::Value | syn::ReceiverKind::Typed(..) => {
                syn::Type::Path(path.clone())
            }
            syn::ReceiverKind::Reference(and_token, lifetime, mutability) => {
                syn::Type::Reference(syn::TypeReference {
                    attrs: vec![],
                    and_token: *and_token,
                    lifetime: lifetime.clone(),
                    mutability: *mutability,
                    elem: Box::new(syn::Type::Path(path.clone())),
                })
            }
            _ => {
                return Err(syn::Error::new_spanned(
                    receiver,
                    "unsupported self receiver",
                ));
            }
        };

        Ok(Mapping {
            output_type,
            marshaler: MarshalAttr::self_type(parent),
        })
    }
}

fn is_any_of(attr: &syn::Attribute, names: &[&str]) -> bool {
    names.iter().any(|name| attr.path().is_ident(name))
}

/// Whether an attribute documents a function or decides whether it is compiled at all, and so
/// belongs on the function `#[cffi::marshal]` makes for C to call.
pub(crate) fn is_doc_or_cfg(attr: &syn::Attribute) -> bool {
    is_any_of(attr, &["doc", "cfg", "cfg_attr"])
}

/// Whether an attribute on a function `#[cffi::marshal]` wraps belongs instead on the function it
/// makes: what [`is_doc_or_cfg`] keeps, `deprecated`, and lint levels. The wrapped function is
/// nested inside the one C calls, so a lint level set there still reaches its body.
pub(crate) fn is_forwarded(attr: &syn::Attribute) -> bool {
    is_doc_or_cfg(attr)
        || is_any_of(
            attr,
            &["deprecated", "allow", "expect", "warn", "deny", "forbid"],
        )
}

pub(crate) trait AttrExt {
    fn drain_marshal_attrs(&mut self) -> Result<Option<MarshalAttr>, syn::Error>;
}

#[inline]
fn drain_marshal_attrs(attrs: &mut Vec<syn::Attribute>) -> Result<Option<MarshalAttr>, syn::Error> {
    let mut unhandled_attrs = vec![];
    std::mem::swap(attrs, &mut unhandled_attrs);

    let idents = unhandled_attrs
        .into_iter()
        .filter_map(|item| match MarshalAttr::from_attribute(item.clone()) {
            Ok(None) => {
                attrs.push(item);
                None
            }
            Ok(Some(v)) => Some(Ok(v)),
            Err(e) => Some(Err(e)),
        })
        .collect::<Result<Vec<_>, _>>()?;

    Ok(idents.into_iter().last())
}

impl AttrExt for syn::PatType {
    fn drain_marshal_attrs(&mut self) -> Result<Option<MarshalAttr>, syn::Error> {
        drain_marshal_attrs(&mut self.attrs)
    }
}

impl AttrExt for syn::FnArg {
    fn drain_marshal_attrs(&mut self) -> Result<Option<MarshalAttr>, syn::Error> {
        match self {
            syn::FnArg::Receiver(receiver) => drain_marshal_attrs(&mut receiver.attrs),
            syn::FnArg::Typed(typed) => drain_marshal_attrs(&mut typed.attrs),
        }
    }
}

pub(crate) trait SignatureExt {
    fn drain_mappings(
        &mut self,
        parent_type: Option<&syn::Type>,
    ) -> Result<Vec<Mapping>, syn::Error>;
}

impl SignatureExt for syn::Signature {
    fn drain_mappings(
        &mut self,
        parent_type: Option<&syn::Type>,
    ) -> Result<Vec<Mapping>, syn::Error> {
        self.inputs
            .iter_mut()
            .map(|input| {
                // Check if we're a self-type, and short-circuit
                let input = match input {
                    syn::FnArg::Receiver(receiver) => {
                        if let Some(parent_type) = parent_type {
                            return Mapping::self_type(receiver, parent_type);
                        } else {
                            return Err(syn::Error::new_spanned(
                                receiver,
                                "no self type found; using invoke wrong?",
                            ));
                        }
                    }
                    syn::FnArg::Typed(t) => t,
                };

                let marshaler = input
                    .drain_marshal_attrs()?
                    .or_else(|| MarshalAttr::from_defaults_by_type(&input.ty));

                Ok(Mapping {
                    output_type: *input.ty.clone(),
                    marshaler,
                })
            })
            .collect()
    }
}
