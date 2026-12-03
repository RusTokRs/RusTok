# rustok-telemetry documentation

`rustok-telemetry` owns the shared tracing, OpenTelemetry, Prometheus registry,
and instrumentation helpers for RusToK. It does not own module metric meaning,
alerts, or domain runbooks.

The server composes process-wide telemetry once; modules use the shared API for
instrumentation. Current bootstrap, registry, and operations work is tracked in
the [implementation plan](./implementation-plan.md).

## Outbox-to-Iggy delivery timing

`rustok_outbox_iggy_stage_duration_seconds` reports bounded stage and outcome
labels for the Iggy relay publication path. `primary` includes broker route
verification, Outbox checkpoint work, and any broker send. `broker_publish`
measures the publish call only when it runs. `local_delivery` measures the
registered module listener call in the embedded server. `primary` and
`broker_publish` overlap.
The outcome is `ok`, `error`, or `interrupted` if a started future ends before
returning a result. Cache gates, artifact projection and final SQL settlement
are outside these measurements.

Use the successful-stage p95 to compare the two phases on the same workload.

```promql
histogram_quantile(0.95, sum by (stage, le) (
  rate(rustok_outbox_iggy_stage_duration_seconds_bucket{outcome="ok"}[5m])
))
```

Check the attempt rate by outcome to include stages interrupted by a relay
deadline or shutdown.

```promql
sum by (stage, outcome) (rate(rustok_outbox_iggy_stage_duration_seconds_count[5m]))
```
