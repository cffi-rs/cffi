use std::error::Error;
use std::fmt;
use std::io;
use std::str::Utf8Error;
use std::string::FromUtf8Error;

/// An argument that a function `#[cffi::marshal]` makes could not read, because its marshaler's
/// `from_foreign` failed.
///
/// The function reports it through the exception callback with its `Display` text, which names
/// the argument: ``argument `bundle` is null``, ``argument `path` is not valid UTF-8: …``, or, for
/// any other failure, ``argument `config` is not valid: `` followed by the marshaler's error.
#[derive(Debug)]
pub struct ArgumentError {
    name: &'static str,
    error: Box<dyn Error>,
}

impl ArgumentError {
    /// The failure `error` of the marshaler that reads the argument `name`.
    pub fn new(name: &'static str, error: impl Into<Box<dyn Error>>) -> ArgumentError {
        ArgumentError {
            name,
            error: error.into(),
        }
    }

    /// The argument's name, as the C signature gives it.
    pub fn name(&self) -> &str {
        self.name
    }
}

impl fmt::Display for ArgumentError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let name = self.name;
        let error = &*self.error;

        if is_null_pointer(error) {
            write!(f, "argument `{name}` is null")
        } else if let Some(error) = utf8_error(error) {
            write!(f, "argument `{name}` is not valid UTF-8: {error}")
        } else {
            write!(f, "argument `{name}` is not valid: {error}")
        }
    }
}

impl Error for ArgumentError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        Some(&*self.error)
    }
}

/// What [`crate::null_ptr_error`] wraps, so that the NULL it reports can be told from any other
/// `InvalidData`.
#[derive(Debug)]
pub(crate) struct NullPointer;

impl fmt::Display for NullPointer {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("null pointer")
    }
}

impl Error for NullPointer {}

fn is_null_pointer(error: &(dyn Error + 'static)) -> bool {
    error
        .downcast_ref::<io::Error>()
        .and_then(io::Error::get_ref)
        .is_some_and(|error| error.is::<NullPointer>())
}

fn utf8_error(error: &(dyn Error + 'static)) -> Option<Utf8Error> {
    error.downcast_ref::<Utf8Error>().copied().or_else(|| {
        error
            .downcast_ref::<FromUtf8Error>()
            .map(FromUtf8Error::utf8_error)
    })
}
