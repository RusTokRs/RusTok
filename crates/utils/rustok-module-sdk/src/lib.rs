//! # rustok-module-sdk
//!
//! Generated Rust guest bindings for the canonical RusToK module Component
//! Model contract. The SDK records its own release identity, the WIT package
//! version, and the selected guest world so module builds stay reproducible.

#![cfg_attr(
    all(target_arch = "wasm32", target_os = "wasi", target_env = "p2"),
    no_std
)]

#[cfg(all(target_arch = "wasm32", target_os = "wasi", target_env = "p2"))]
extern crate alloc;

#[cfg(all(target_arch = "wasm32", target_os = "wasi", target_env = "p2"))]
#[doc(hidden)]
pub mod guest_runtime;

/// Independently released author SDK identity recorded in build provenance.
pub const SDK_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Independently deployed WIT package identity.
pub const WIT_PACKAGE: &str = "rustok:module@1.0.0";

/// Current guest world selected by the module build contract.
pub const WIT_WORLD: &str = "module-runtime";

/// Canonical WIT source packaged with the author SDK.
pub const WIT_SOURCE: &str = include_str!("../wit/module-runtime.wit");

mod bindings_runtime;

// Regenerated from the canonical WIT with the pinned maintainer-side CLI.
// The guest compiler consumes only Rust source, not a codegen dependency.
#[path = "module_runtime.rs"]
pub mod bindings;

pub use bindings::{Guest, rustok};

/// Install the capability-only WASI P2 guest runtime in a `no_std` component.
///
/// This macro is empty on native host tests. On the reviewed component target
/// it installs a linear-memory allocator, trap-only panic handler and the
/// canonical ABI realloc export that Rust usually supplies through `std`.
/// It never grants WASI imports. Use it once at the guest crate root, without
/// another global allocator or panic handler.
#[macro_export]
macro_rules! guest_runtime {
    () => {
        #[cfg(all(target_arch = "wasm32", target_os = "wasi", target_env = "p2"))]
        #[global_allocator]
        static RUSTOK_GUEST_ALLOCATOR: $crate::guest_runtime::GuestAllocator =
            $crate::guest_runtime::new_guest_allocator();

        #[cfg(all(target_arch = "wasm32", target_os = "wasi", target_env = "p2"))]
        #[panic_handler]
        fn rustok_guest_panic(_: &core::panic::PanicInfo<'_>) -> ! {
            core::arch::wasm32::unreachable()
        }

        #[cfg(all(target_arch = "wasm32", target_os = "wasi", target_env = "p2"))]
        #[unsafe(no_mangle)]
        /// Canonical ABI realloc for the component's own linear memory.
        ///
        /// # Safety
        /// The caller must supply a valid allocation from this guest for
        /// nonzero old sizes, with the matching size and alignment.
        pub unsafe extern "C" fn cabi_realloc(
            old_ptr: *mut u8,
            old_size: usize,
            align: usize,
            new_size: usize,
        ) -> *mut u8 {
            // SAFETY: the canonical ABI caller must satisfy the exported
            // realloc contract; the SDK validates sizes and alignment.
            unsafe { $crate::guest_runtime::reallocate(old_ptr, old_size, align, new_size) }
        }
    };
}

/// Export a `Guest` implementation through the canonical component world.
#[macro_export]
macro_rules! export {
    ($component:ident) => {
        $crate::bindings::export!($component with_types_in $crate::bindings);
    };
}

#[cfg(test)]
mod tests {
    use super::{WIT_PACKAGE, WIT_SOURCE, WIT_WORLD};

    #[test]
    fn packaged_wit_has_the_frozen_identity_and_surface() {
        assert!(WIT_SOURCE.contains(&format!("package {WIT_PACKAGE};")));
        assert!(WIT_SOURCE.contains(&format!("world {WIT_WORLD}")));
        assert!(WIT_SOURCE.contains("import host;"));
        assert!(WIT_SOURCE.contains("export run:"));
    }
}

#[cfg(test)]
mod contract_tests;
