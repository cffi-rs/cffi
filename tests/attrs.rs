use std::sync::Arc;

use cffi::ToForeign;

pub struct Counter {
    n: u32,
}

#[cffi::marshal(prefix = "test")]
impl Counter {
    /// Makes a counter.
    #[marshal(return_marshaler = cffi::ArcMarshaler::<Counter>)]
    pub fn new(n: u32) -> Arc<Counter> {
        Arc::new(Counter { n })
    }

    /// Calls a function that does not exist, so this file compiles only if both this method and
    /// the function made for it are left out by its `cfg`.
    #[cfg(any())]
    pub fn never() -> u32 {
        not_compiled()
    }
}

#[test]
fn a_methods_cfg_leaves_out_the_function_made_for_it() {
    let counter = test_counter_new(3, None, std::ptr::null_mut());
    let counter = unsafe { Arc::from_raw(counter) };
    assert_eq!(counter.n, 3);
}
