//! Selected native historical broker drain. No connector or SQL type crosses
//! the portable package boundary; the host retains the actual connector.

use crate::{RelayConfig, SharedOutboxRelayRuntimePort};
use async_trait::async_trait;
use rustok_api::PortError;
use std::{collections::BTreeSet, sync::Arc, time::Duration};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoricalRouteIdentity {
    pub source: String,
    pub target: String,
}

impl HistoricalRouteIdentity {
    pub fn for_fingerprint(fingerprint: &str) -> Result<Self, PortError> {
        let source = format!("server-iggy-fanout:{fingerprint}");
        let target = format!("server-iggy-broker:{fingerprint}");
        if !valid_identity(fingerprint, 128) || source.len() > 128 || target.len() > 128 {
            return Err(PortError::validation(
                "outbox.historical_route_invalid",
                "invalid admitted broker fingerprint",
            ));
        }
        Ok(Self { source, target })
    }
    pub fn validate(&self) -> Result<(), PortError> {
        let fingerprint = self
            .source
            .strip_prefix("server-iggy-fanout:")
            .ok_or_else(|| {
                PortError::validation(
                    "outbox.historical_route_invalid",
                    "invalid historical source route",
                )
            })?;
        if Self::for_fingerprint(fingerprint)? != *self {
            return Err(PortError::conflict(
                "outbox.historical_route_mismatch",
                "historical source and target refer to different physical routes",
            ));
        }
        Ok(())
    }
}

fn valid_identity(value: &str, limit: usize) -> bool {
    !value.is_empty()
        && value.len() <= limit
        && value.trim() == value
        && !value.chars().any(char::is_control)
}

pub fn validate_historical_group(group: &str) -> Result<(), PortError> {
    if !valid_identity(group, 128 - ".handlers".len()) {
        return Err(PortError::validation(
            "outbox.historical_group_invalid",
            "invalid historical delivery group",
        ));
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoricalTopicScope {
    pub route: HistoricalRouteIdentity,
    pub group: String,
    pub topic: String,
    pub event_types: Vec<String>,
}

impl HistoricalTopicScope {
    pub fn validate(&self) -> Result<(), PortError> {
        self.route.validate()?;
        validate_historical_group(&self.group)?;
        if !valid_identity(&self.topic, 128)
            || self.event_types.is_empty()
            || self
                .event_types
                .iter()
                .any(|value| !valid_identity(value, 255))
            || self.event_types.iter().collect::<BTreeSet<_>>().len() != self.event_types.len()
        {
            return Err(PortError::validation(
                "outbox.historical_topic_invalid",
                "invalid historical topic or event inventory",
            ));
        }
        Ok(())
    }
}

/// Native cursor lifecycle. The receive bound is not a cancellation deadline
/// for effects already admitted; those finish with their durable cursor commit.
/// The caller stops and closes the exact cursor before reopening.
#[async_trait]
pub trait OutboxHistoricalCursorPort: Send + Sync {
    type Stop: Send;
    async fn poll_next_until_stop(
        &mut self,
        receive_timeout: Duration,
        stop: &mut Self::Stop,
    ) -> Result<bool, PortError>;
    async fn reconcile(&self) -> Result<(), PortError>;
    async fn shutdown(&self) -> Result<(), PortError>;
}

pub type BoxedHistoricalCursor<S> = Box<dyn OutboxHistoricalCursorPort<Stop = S>>;

pub struct HistoricalCursorRuntime<S: Send> {
    pub scope: HistoricalTopicScope,
    pub cursor: BoxedHistoricalCursor<S>,
}

/// Route and group selection remain with the native owner. Initialization
/// and open may have durable/external effects: settle instead of cancelling
/// them, and close any opened cursor on subsequent admission failure.
#[async_trait]
pub trait OutboxHistoricalRoutePort: Send + Sync {
    type Stop: Send;
    async fn group(&self) -> Result<String, PortError>;
    async fn initialize(&self, group: &str) -> Result<(), PortError>;
    async fn open(
        &self,
        scope: &HistoricalTopicScope,
    ) -> Result<HistoricalCursorRuntime<Self::Stop>, PortError>;
}

pub type SharedHistoricalRoute<S> = Arc<dyn OutboxHistoricalRoutePort<Stop = S>>;

pub struct HistoricalRouteRuntime<S: Send> {
    pub identity: HistoricalRouteIdentity,
    pub policy: RelayConfig,
    pub relay: SharedOutboxRelayRuntimePort,
    pub delivery: SharedHistoricalRoute<S>,
}

impl<S: Send> HistoricalRouteRuntime<S> {
    pub fn validate(
        &self,
        identity: &HistoricalRouteIdentity,
        policy: &RelayConfig,
    ) -> Result<(), PortError> {
        identity.validate()?;
        policy.validate()?;
        if &self.identity != identity || &self.policy != policy {
            return Err(PortError::conflict(
                "outbox.historical_route_mismatch",
                "historical relay and consumer do not match the selected broker route and policy",
            ));
        }
        Ok(())
    }
}

pub type DeliveryDecorator<T> = Arc<dyn Fn(Arc<T>) -> Arc<T> + Send + Sync>;

/// Construct both relay and consumer from one already-admitted physical
/// broker. Composition does not perform SQL or open a broker/cursor.
pub trait OutboxHistoricalFactory: Send + Sync {
    type Database: Sync;
    type Broker: Send + Sync;
    type Listener: Send + Sync;
    type Target: ?Sized + Send + Sync;
    type Stop: Send;

    fn historical_route(
        &self,
        db: &Self::Database,
        broker: Arc<Self::Broker>,
        listeners: Self::Listener,
        decorate: DeliveryDecorator<Self::Target>,
        policy: &RelayConfig,
    ) -> Result<HistoricalRouteRuntime<Self::Stop>, PortError>;
}

pub type SharedOutboxHistoricalFactory<D, B, L, T, S> =
    Arc<dyn OutboxHistoricalFactory<Database = D, Broker = B, Listener = L, Target = T, Stop = S>>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn historical_identity_and_scope_reject_invalid_values() {
        let route = HistoricalRouteIdentity::for_fingerprint("abc").unwrap();
        assert_eq!(route.source, "server-iggy-fanout:abc");
        assert_eq!(route.target, "server-iggy-broker:abc");
        for fingerprint in [
            "", " abc", "abc
",
        ] {
            assert!(HistoricalRouteIdentity::for_fingerprint(fingerprint).is_err());
        }
        assert!(HistoricalRouteIdentity::for_fingerprint(&"x".repeat(128)).is_err());
        let mut scope = HistoricalTopicScope {
            route,
            group: "group".into(),
            topic: "domain".into(),
            event_types: vec!["Event".into()],
        };
        scope.validate().unwrap();
        scope.event_types.push("Event".into());
        assert!(scope.validate().is_err());
        scope.event_types.clear();
        assert!(scope.validate().is_err());
        assert!(validate_historical_group(&"x".repeat(120)).is_err());
    }
}
