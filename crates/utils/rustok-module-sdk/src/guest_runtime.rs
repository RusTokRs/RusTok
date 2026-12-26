//! WASI P2 support without the standard library or ambient host capabilities.

use alloc::alloc::{Layout, alloc, dealloc, realloc};
use core::ptr;

pub use talc::wasm::WasmDynamicTalc as GuestAllocator;

/// Create the single-threaded Wasm allocator using only linear-memory growth.
pub const fn new_guest_allocator() -> GuestAllocator {
    talc::wasm::new_wasm_dynamic_allocator()
}

fn checked_layout(size: usize, align: usize) -> Layout {
    match Layout::from_size_align(size, align) {
        Ok(layout) => layout,
        Err(_) => core::arch::wasm32::unreachable(),
    }
}

/// Reallocate memory using the same linear-memory allocator as guest strings.
///
/// # Safety
/// For a nonzero old size, `old_ptr` must identify an allocation belonging
/// to this guest's global allocator with the given size and alignment.
pub unsafe fn reallocate(
    old_ptr: *mut u8,
    old_size: usize,
    align: usize,
    new_size: usize,
) -> *mut u8 {
    let old = checked_layout(old_size, align);
    let new = checked_layout(new_size, align);

    if old_size != 0 && (old_ptr.is_null() || old_ptr.addr() & (align - 1) != 0) {
        core::arch::wasm32::unreachable()
    }
    if new_size == 0 {
        if old_size != 0 {
            // SAFETY: the caller guarantees ownership and the old layout.
            unsafe { dealloc(old_ptr, old) };
        }
        return ptr::without_provenance_mut(align);
    }

    let result = if old_size == 0 {
        // SAFETY: checked layout has a nonzero size and valid alignment.
        unsafe { alloc(new) }
    } else {
        // SAFETY: the caller guarantees ownership and the old layout;
        // the new layout has the same alignment and a valid nonzero size.
        unsafe { realloc(old_ptr, old, new_size) }
    };
    if result.is_null() {
        core::arch::wasm32::unreachable();
    }
    result
}
