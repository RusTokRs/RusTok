pub use crate::shared::context::enabled_modules::{
    EnabledModulesProvider, EnabledModulesResource, ModuleGuard, ModulePolicyReadError,
    use_enabled_modules, use_enabled_modules_context, use_enabled_modules_resource,
    use_is_module_enabled,
};

#[cfg(any(
    feature = "embedded-hydration",
    all(feature = "hydrate", target_arch = "wasm32")
))]
pub(crate) use crate::shared::context::enabled_modules::InitialDocumentPolicy;
