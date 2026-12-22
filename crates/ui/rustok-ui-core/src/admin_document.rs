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

/// The browser consumes the initial projection once for the exact route.
/// A server render is request-local and may evaluate that same view more
/// than once while resolving Suspense; each pass must see the same data.
/// A mismatched consumer discards the seed. Browser navigation uses fresh
/// owner reads, including a later return to the original route.
#[derive(Clone)]
pub struct UiAdminDocumentSeed(Arc<Mutex<SeedState>>);

struct SeedState {
    data: Option<UiAdminDocumentData>,
    consumed: bool,
    repeat_server_render: bool,
}

impl UiAdminDocumentSeed {
    pub fn new(data: UiAdminDocumentData) -> Self {
        Self::with_render_mode(data, false)
    }

    /// Only for the host's single admitted SSR request, never for browser
    /// navigation. Async rendering may traverse the exact route repeatedly.
    pub fn for_server_render(data: UiAdminDocumentData) -> Self {
        Self::with_render_mode(data, true)
    }

    fn with_render_mode(data: UiAdminDocumentData, repeat_server_render: bool) -> Self {
        Self(Arc::new(Mutex::new(SeedState {
            data: Some(data),
            consumed: false,
            repeat_server_render,
        })))
    }

    pub fn take_for_route<T: serde::de::DeserializeOwned>(
        &self,
        route: &UiRouteContext,
    ) -> Option<T> {
        let mut state = self.0.lock().ok()?;
        let data = state.data.as_ref()?;
        let projection = if data.route == *route {
            T::deserialize(&data.projection).ok()
        } else {
            None
        };
        state.consumed = projection.is_some();
        if !state.repeat_server_render || projection.is_none() {
            state.data = None;
        }
        projection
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
    fn server_render_replays_exact_projection_but_refuses_any_mismatch() {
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
        let seed = UiAdminDocumentSeed::for_server_render(data.clone());
        for _ in 0..3 {
            assert_eq!(
                seed.clone().take_for_route::<Value>(&route),
                Some(payload.clone())
            );
        }
        assert!(seed.was_consumed());
        let mut other = route.clone();
        other.locale = Some("ru".into());
        assert_eq!(seed.take_for_route::<Value>(&other), None);
        assert!(!seed.was_consumed());
        assert_eq!(seed.take_for_route::<Value>(&route), None);

        let malformed = UiAdminDocumentSeed::for_server_render(data);
        assert_eq!(malformed.take_for_route::<Value>(&route), Some(payload));
        assert_eq!(malformed.take_for_route::<u32>(&route), None);
        assert!(!malformed.was_consumed());
        assert_eq!(malformed.take_for_route::<Value>(&route), None);
    }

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
