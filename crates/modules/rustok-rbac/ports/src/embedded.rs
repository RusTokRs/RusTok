//! Native module declarations collected by the host during registration.
//! Declarations do not grant permissions and do not participate in v1 decisions.

use std::collections::{BTreeMap, BTreeSet};

use rustok_api::module_registry_contract::is_valid_module_slug;
use rustok_core::{Error, ModuleRuntimeExtensions};

const MAX_ACTIONS: usize = 128;
const MAX_ACTION_BYTES: usize = 64;

/// Catalog of exact native permission keys, separated by the registered owner.
/// The collection contains declarations only, never users, roles, or grants.
#[derive(Default)]
pub struct NativePermissionDeclarations {
    by_module: BTreeMap<&'static str, BTreeSet<String>>,
}

impl NativePermissionDeclarations {
    /// Publish action names for the currently registering module. The host,
    /// not the caller, selects the owner. Each module submits at most one list.
    /// An error leaves the previous catalog unchanged.
    pub fn register(
        extensions: &mut ModuleRuntimeExtensions,
        actions: &[&str],
    ) -> rustok_core::Result<()> {
        let owner = extensions.registering_module_slug().ok_or_else(|| {
            Error::Internal("native permission declaration requires module registration".into())
        })?;
        if !is_valid_module_slug(owner) || actions.is_empty() || actions.len() > MAX_ACTIONS {
            return Err(Error::Internal(format!(
                "invalid native permission declaration list for {owner}"
            )));
        }

        let mut keys = BTreeSet::new();
        for action in actions {
            if !valid_action(action) {
                return Err(Error::Internal(format!(
                    "invalid native permission action for {owner}"
                )));
            }
            if !keys.insert(format!("native:{owner}:{action}")) {
                return Err(Error::Internal(format!(
                    "duplicate native permission action for {owner}"
                )));
            }
        }

        let catalog = extensions.get_or_insert_with(Self::default);
        match catalog.by_module.entry(owner) {
            std::collections::btree_map::Entry::Vacant(entry) => {
                entry.insert(keys);
                Ok(())
            }
            std::collections::btree_map::Entry::Occupied(_) => Err(Error::Internal(format!(
                "native permission declarations already registered for {owner}"
            ))),
        }
    }

    /// An exact declaration for the specified owner. An absent owner or key
    /// is not a platform permission and never matches.
    pub fn contains(&self, owner: &str, key: &str) -> bool {
        self.by_module
            .get(owner)
            .is_some_and(|keys| keys.contains(key))
    }

    /// Enumerate the deterministic keys declared by the specified owner.
    pub fn keys_for(&self, owner: &str) -> impl Iterator<Item = &str> {
        self.by_module
            .get(owner)
            .into_iter()
            .flatten()
            .map(String::as_str)
    }
}

fn valid_action(action: &str) -> bool {
    !action.is_empty()
        && action.len() <= MAX_ACTION_BYTES
        && action.split('-').all(|segment| {
            !segment.is_empty()
                && segment.as_bytes()[0].is_ascii_lowercase()
                && segment
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
        })
}
