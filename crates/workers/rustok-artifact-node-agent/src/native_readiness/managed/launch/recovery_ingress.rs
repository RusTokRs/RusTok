//! Recovery ingress may adopt only a separately approved Recovery lease.
use super::*;
use rustok_modules::ModuleStaticNativeIngressRequest;
use std::net::{Ipv4Addr, SocketAddr};
use tokio::{
    net::TcpListener,
    time::{sleep, sleep_until},
};

pub struct NativeRecoveryIngress<'a> {
    pub observer: &'a mut NativeReadinessObserver,
    pub port: u16,
    pub exchange: &'a dyn NativeIngressExchange,
}

impl ManagedSuccessorBoot {
    /// Returns true only if the caller's shutdown signal was consumed.
    /// Reaching the window deadline leaves the retained child diagnostic-only.
    pub(super) async fn supervise_recovery_ingress(
        &mut self,
        ingress: NativeRecoveryIngress<'_>,
        traffic: ModuleStaticNativeTrafficCommand,
        traffic_expires_at: chrono::DateTime<chrono::Utc>,
        end: Instant,
        shutdown: impl std::future::Future<Output = ()>,
    ) -> Result<bool, String> {
        let NativeRecoveryIngress {
            observer,
            port,
            exchange,
        } = ingress;
        if !self.recovery
            || self.ingress_attempted
            || port == 0
            || port == self.loopback_port
            || observer.node_id.to_string() != self.receipt.node_id
            || self.admitted_worker_key != Some(traffic.worker_admission_key)
            || self.admitted_traffic_key != Some(traffic.decision_key)
        {
            return Err("Recovery ingress needs an exact acknowledged local traffic grant and a distinct port".into());
        }
        self.ingress_attempted = true;
        let request = ModuleStaticNativeIngressRequest {
            traffic,
            ingress_port: port,
            traffic_expires_at,
        };
        tokio::pin!(shutdown);
        let handoff = tokio::select! {
            biased;
            _ = &mut shutdown => return Ok(true),
            _ = sleep_until(end) => return Ok(false),
            reason = watch_successor_exit(&mut self.child) => return Err(reason),
            result = exchange.await_publication(request.clone()) => result?,
        };
        if handoff.request != request
            || [
                Uuid::nil(),
                request.traffic.boot.dispatch_key,
                request.traffic.worker_admission_key,
                request.traffic.decision_key,
            ]
            .contains(&handoff.publication_key)
            || handoff.expires_at <= chrono::Utc::now()
            || handoff.expires_at > traffic_expires_at
        {
            return Err(
                "Recovery ingress handoff does not match the original traffic window".into(),
            );
        }
        let original =
            exact_owned_listener(&mut self.child, &self.snapshot, self.loopback_port).await?;
        let publication = handoff.publication_key;
        let dispatch = Uuid::new_v4();
        let rollout = self.receipt.rollout_id;
        let sent = Instant::now();
        let work = tokio::select! {
            biased;
            _ = &mut shutdown => return Ok(true),
            _ = sleep_until(end) => return Ok(false),
            result = timeout(INGRESS_IO_BUDGET,
                observer.claim_ingress_for(rollout, publication, dispatch, true)) =>
                    result.map_err(|_| "Recovery ingress claim timed out")??,
        }
        .ok_or("owner denied Recovery ingress")?;
        if work.publication_key != publication
            || work.dispatch_key != dispatch
            || work.boot != self.receipt
            || work.worker_admission_key != request.traffic.worker_admission_key
            || work.traffic_decision_key != request.traffic.decision_key
            || work.ingress_port != port
            || work.backend_port != self.loopback_port
            || work.approved_readiness_status != ModuleStaticNativeReadinessStatus::Ok
            || work.expires_at != handoff.expires_at
        {
            return Err(
                "Recovery ingress dispatch does not match its exact retained process or approval"
                    .into(),
            );
        }
        let mut deadline = end.min(ingress_deadline(sent, work.remaining_window())?);
        if exact_owned_listener(&mut self.child, &self.snapshot, self.loopback_port).await?
            != original
        {
            return Err("Recovery backend listener changed before ingress binding".into());
        }
        let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        let listener = tokio::select! {
            biased;
            _ = &mut shutdown => return Ok(true),
            _ = sleep_until(deadline) => return Ok(false),
            result = TcpListener::bind(address) => result.map_err(|_| "could not bind Recovery loopback ingress")?,
        };
        self.ingress_cleanup_uncertain = true;
        let mut bridge = LocalIngress::start(
            listener,
            original,
            self.snapshot.executable().to_owned(),
            self.loopback_port,
            deadline,
        );

        let result = async {
            let initial = async {
                let observation = self.measure_ingress(&work, &bridge, original).await?;
                if observation.readiness_status != ModuleStaticNativeReadinessStatus::Ok {
                    return Err("Recovery bridge did not report healthy readiness".into());
                }
                let receipt = observer.record_ingress_for(&work, observation, true).await?;
                self.check_ingress_listener(&bridge, original).await?;
                exchange.record_receipt(receipt.clone()).await?;
                Ok::<_, String>(receipt)
            };
            let receipt = tokio::select! {
                biased;
                _ = &mut shutdown => return Ok(true),
                _ = sleep_until(deadline) => return Ok(false),
                result = timeout(INGRESS_IO_BUDGET, initial) =>
                    result.map_err(|_| "Recovery ingress observation timed out")??,
            };
            tracing::info!(rollout_id = %rollout, port, "temporary Recovery loopback ingress observed");
            let offer = async {
                let handoff = exchange.await_serving().await?;
                if handoff.receipt != receipt
                    || [Uuid::nil(), receipt.publication_key, receipt.dispatch_key].contains(&handoff.lease_key)
                    || handoff.initial_expires_at <= chrono::Utc::now()
                {
                    return Err("Recovery serving handoff does not match its exact live ingress receipt".into());
                }
                Ok::<_, String>(ServingOffer { key: handoff.lease_key, initial_expires_at: Some(handoff.initial_expires_at) })
            };
            tokio::pin!(offer);
            let mut lease: Option<ModuleStaticNativeServingLease> = None;
            loop {
                let offered = tokio::select! {
                    biased;
                    _ = &mut shutdown => return Ok(true),
                    _ = sleep_until(deadline) => return if lease.is_some() { Err("Recovery serving lease expired".into()) } else { Ok(false) },
                    reason = watch_successor_exit(&mut self.child) => return Err(reason),
                    granted = &mut offer, if lease.is_none() => Some(granted?),
                    _ = sleep(INGRESS_RECHECK) => None,
                };
                if Instant::now() >= deadline {
                    return if lease.is_some() { Err("Recovery serving lease expired".into()) } else { Ok(false) };
                }
                if bridge.is_finished() {
                    return Err("Recovery ingress forwarder stopped".into());
                }
                if let Some(offered) = offered {
                    let adopted = tokio::select! {
                        biased;
                        _ = &mut shutdown => return Ok(true),
                        result = timeout_at(deadline, self.adopt_serving_offer(observer, &work, &bridge, original, offered, true)) => result.map_err(|_| "Recovery temporary ingress expired during serving handoff")??,
                    };
                    super::super::publish_local_deadline(&bridge, &self.control, adopted.1)?;
                    deadline = adopted.1;
                    lease = Some(adopted.0);
                    tracing::info!(rollout_id = %rollout, port, "retained Recovery proxy adopted its own renewable serving lease");
                    continue;
                }
                if let Some(current) = lease.as_ref() {
                    let update = tokio::select! {
                        biased;
                        _ = &mut shutdown => return Ok(true),
                        result = timeout_at(deadline.min(Instant::now() + INGRESS_IO_BUDGET), self.refresh_serving_lease(observer, ServingBridge { work: &work, ingress: &bridge, original, recovery: true }, current, &mut deadline)) => result.map_err(|_| "Recovery serving revalidation timed out")??,
                    };
                    if let Some((renewed, until)) = update {
                        super::super::publish_local_deadline(&bridge, &self.control, until)?;
                        deadline = until;
                        lease = Some(renewed);
                    }
                    continue;
                }
                let sent = Instant::now();
                let current = tokio::select! {
                    biased;
                    _ = &mut shutdown => return Ok(true),
                    _ = sleep_until(deadline) => return Ok(false),
                    result = timeout(INGRESS_IO_BUDGET, async {
                        let current = observer.claim_ingress_for(rollout, publication, dispatch, true)
                            .await?.ok_or("owner withdrew Recovery ingress")?;
                        self.check_ingress_listener(&bridge, original).await?;
                        Ok::<_, String>(current)
                    }) => result.map_err(|_| "Recovery ingress revalidation timed out")??,
                };
                let mut expected = work.clone();
                expected.issued_at = current.issued_at;
                if current != expected {
                    return Err("Recovery ingress scope or deadline changed".into());
                }
                let Ok(until) = ingress_deadline(sent, current.remaining_window()) else {
                    return Ok(false);
                };
                if until < deadline {
                    bridge.replace_live_deadline(until)?;
                    deadline = until;
                }
            }
        }.await;
        if result.is_err() {
            self.control.withdraw();
        }
        if let Err(error) = bridge.close().await {
            self.control.withdraw();
            return Err(error);
        }
        self.ingress_cleanup_uncertain = false;
        result
    }
}
