//! Runtime hooks used by the synchronous generated bindings. The generated
//! code owns all canonical ABI lowering, lifting, and component metadata.

/// Keep the guest's actual exported realloc in the P2 link, without a native
/// archive or build script. Native signature tests have no component link.
pub(crate) fn maybe_link_cabi_realloc() {
    #[cfg(all(target_arch = "wasm32", target_os = "wasi", target_env = "p2"))]
    {
        unsafe extern "C" {
            fn cabi_realloc(
                old_ptr: *mut u8,
                old_size: usize,
                align: usize,
                new_size: usize,
            ) -> *mut u8;
        }
        #[used]
        static REALLOC: unsafe extern "C" fn(*mut u8, usize, usize, usize) -> *mut u8 =
            cabi_realloc;
    }
}

/// Preserve the upstream synchronous export constructor hook. The linker
/// synthesizes this function. It is deliberately never called from realloc.
#[cfg(target_arch = "wasm32")]
pub(crate) fn run_ctors_once() {
    use core::sync::atomic::{AtomicBool, Ordering};

    static STARTED: AtomicBool = AtomicBool::new(false);
    if !STARTED.swap(true, Ordering::Relaxed) {
        unsafe extern "C" {
            fn __wasm_call_ctors();
        }
        // SAFETY: wasm-ld synthesizes the constructor function; the guest
        // instance is single-threaded and the guard calls it at most once.
        unsafe { __wasm_call_ctors() };
    }
}
