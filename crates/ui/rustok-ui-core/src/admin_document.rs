//! Explicit owner opt-in for one protected Admin document route.
//!
//! The seed is comparison data, never authentication or operation authority.
//! The host supplies it only after the native read and, in the browser,
//! independent Auth, Modules and owner-data comparisons have succeeded.
use std::{
    future::Future,
    pin::Pin,
    sync::{Arc, Mutex},
};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::UiRouteContext;

/// A module-owned exact document read, serialized without making the host
/// depend on the owner's domain DTOs. The payload is the owner's
/// DocumentReadProjection wire value.
pub type UiAdminDocumentRead =
    fn(
        UiRouteContext,
        String,
    ) -> Pin<Box<dyn Future<Output = Result<Value, UiAdminDocumentError>> + Send>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UiAdminDocumentError {
    UnsupportedRoute,
    ReadUnavailable,
    InvalidProjection,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UiAdminDocumentData {
    pub route: UiRouteContext,
    pub projection: Value,
}

/// One initial owner projection is consumed at most once by the exact
/// declared route. Navigation (including a later return to the same route)
/// must use fresh owner reads. A mismatched consumer discards the seed.
#[derive(Clone)]
pub struct UiAdminDocumentSeed(Arc<Mutex<SeedState>>);

struct SeedState {
    data: Option<UiAdminDocumentData>,
    consumed: bool,
}

impl UiAdminDocumentSeed {
    pub fn new(data: UiAdminDocumentData) -> Self {
        Self(Arc::new(Mutex::new(SeedState {
            data: Some(data),
            consumed: false,
        })))
    }

    pub fn take_for_route<T: serde::de::DeserializeOwned>(
        &self,
        route: &UiRouteContext,
    ) -> Option<T> {
        let mut state = self.0.lock().ok()?;
        let data = state.data.take()?;
        if data.route != *route {
            return None;
        }
        let projection = serde_json::from_value(data.projection).ok()?;
        state.consumed = true;
        Some(projection)
    }

    /// The server may release prepared HTML only if its exact owner view
    /// actually consumed the initial projection.
    pub fn was_consumed(&self) -> bool {
        self.0.lock().is_ok_and(|state| state.consumed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_route_consumes_initial_data_once_and_mismatch_is_terminal() {
        let route = UiRouteContext {
            route_segment: Some("fixture".into()),
            subpath: Some("records".into()),
            locale: Some("en".into()),
            ..Default::default()
        };
        let payload = serde_json::json!({"binding":"marker","value":{"items":[]}});
        let data = UiAdminDocumentData {
            route: route.clone(),
            projection: payload.clone(),
        };
        let seed = UiAdminDocumentSeed::new(data.clone());
        assert_eq!(seed.clone().take_for_route::<Value>(&route), Some(payload));
        assert_eq!(seed.take_for_route::<Value>(&route), None);
        assert!(seed.was_consumed());
        let invalid = UiAdminDocumentSeed::new(data.clone());
        assert_eq!(invalid.take_for_route::<u32>(&route), None);
        assert!(!invalid.was_consumed());
        assert_eq!(invalid.take_for_route::<Value>(&route), None);
        let seed = UiAdminDocumentSeed::new(data);
        let mut other = route.clone();
        other.locale = Some("ru".into());
        assert_eq!(seed.take_for_route::<Value>(&other), None);
        assert_eq!(seed.take_for_route::<Value>(&route), None);
        assert!(!seed.was_consumed());
    }
}
