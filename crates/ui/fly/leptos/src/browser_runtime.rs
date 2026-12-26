#[allow(
    unused_imports,
    reason = "contracted facade re-export for wasm-client surface"
)]
pub use fly_web::{
    BrowserRuntimeError, EventListenerHandle, IframeJsonSubscription, IframeMessagePort,
    RealDomInlineEditSubscription, ResizeObserverHandle, WindowMessageSubscription,
    attach_real_dom_inline_editing, release_pointer_capture, set_pointer_capture,
};
