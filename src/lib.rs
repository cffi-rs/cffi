pub use cffi_impl::marshal;

#[cfg(feature = "url")]
mod url;

mod arc;
mod arc_ref;
mod argument;
mod bool;
mod box_ref;
mod boxed;
mod copy;
mod panic;
mod pathbuf;
mod str;
mod string;
mod unit;
mod vec;
mod vec_ref;

/// Exported functions for consumption via C API
pub mod ffi {
    pub use super::{string::cffi_string_free, vec::cffi_vec_free};
}

#[cfg(feature = "url")]
pub use self::url::UrlMarshaler;

pub use self::argument::ArgumentError;
pub use self::bool::BoolMarshaler;
pub use self::panic::Panic;
pub use self::pathbuf::PathBufMarshaler;
pub use self::str::StrMarshaler;
pub use self::vec::VecMarshaler;
pub use arc::ArcMarshaler;
pub use arc_ref::ArcRefMarshaler;
pub use box_ref::{BoxMutRefMarshaler, BoxRefMarshaler};
pub use boxed::BoxMarshaler;
pub use copy::CopyMarshaler;
pub use string::StringMarshaler;
pub use unit::UnitMarshaler;
pub use vec_ref::VecRefMarshaler;

use std::{io, marker::PhantomData};

/// The exception callback a function `#[cffi::marshal]` makes takes after its own arguments.
///
/// It is called with a failure's message, the `Display` text of the error, as a pointer to UTF-8
/// bytes and their length, which stay valid only until it returns, and with the context pointer
/// the caller passed as the function's last argument, untouched, so that a callback which captures
/// nothing can still put the message somewhere of the caller's. An argument a marshaler could not
/// read is reported as an [`ArgumentError`], which names it, a panic as a [`Panic`], and any other
/// failure as the error the function returned. Whatever the failure, the function then returns the
/// zero value of its return type.
pub type ErrCallback = Option<extern "C" fn(*const u8, usize, *mut std::ffi::c_void)>;

/// The return callback a function `#[cffi::marshal(callback)]` makes takes in place of returning
/// its value. It is called with the value and with the same context pointer as [`ErrCallback`].
pub type RetCallback<T> = Option<extern "C" fn(T, *mut std::ffi::c_void)>;

pub trait ReturnType {
    type Foreign;
    type ForeignTraitObject;

    fn foreign_default() -> Self::Foreign;
    fn foreign_default_trait_object() -> Self::ForeignTraitObject {
        unimplemented!();
    }
}

pub trait InputType {
    // type Local;
    type Foreign;
    type ForeignTraitObject;

    // fn local_default() -> Self::Local;
}

pub trait ToForeign<Local, Foreign>: Sized {
    type Error;
    fn to_foreign(_: Local) -> Result<Foreign, Self::Error>;
}

pub trait ToForeignTraitObject<Local: ?Sized, Foreign: ?Sized> {
    type Error;
    fn to_foreign_trait_object(_: Local) -> Result<crate::TraitObject<Foreign>, Self::Error>;
}

pub trait FromForeign<Foreign, Local>: Sized {
    type Error;
    /// # Safety
    /// The foreign value must be valid and properly initialized.
    unsafe fn from_foreign(_: Foreign) -> Result<Local, Self::Error>;
}

#[inline(always)]
pub fn null_ptr_error() -> Box<io::Error> {
    Box::new(io::Error::new(
        io::ErrorKind::InvalidData,
        argument::NullPointer,
    ))
}

#[repr(C)]
pub struct Slice<T: ?Sized> {
    pub data: *mut T,
    pub len: usize,
}

impl<T> Slice<T> {
    unsafe fn cast<U>(self) -> Slice<U> {
        unsafe { std::mem::transmute::<Slice<T>, Slice<U>>(self) }
    }
}

impl<T> std::default::Default for Slice<T> {
    fn default() -> Self {
        Slice {
            data: std::ptr::null_mut(),
            len: 0,
        }
    }
}

impl<T> std::fmt::Debug for Slice<T> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
        formatter
            .debug_struct(&format!("Slice<{}>", std::any::type_name::<T>()))
            .field("data", &self.data.cast::<std::ffi::c_void>())
            .field("len", &self.len)
            .finish()
    }
}

impl<T> AsRef<[T]> for Slice<T> {
    fn as_ref(&self) -> &[T] {
        unsafe { std::slice::from_raw_parts(self.data as _, self.len) }
    }
}

#[repr(C)]
#[derive(Copy, Clone)]
pub struct TraitObject<T: ?Sized> {
    pub data: *mut (),
    pub vtable: *mut (),
    pub ty: PhantomData<T>,
}

#[macro_export]
macro_rules! trait_object {
    ($input:path : $ty:ty) => {
        std::mem::transmute_copy::<_, $crate::TraitObject<$ty>>(&$input)
    };
}

#[cfg(test)]
mod tests {
    #[test]
    fn test() {}
}
