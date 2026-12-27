# rustok-module-build-transport

This support crate provides typed mTLS gRPC adapters for the owner-owned
`rustok_modules::ModuleBuildWorker` and
`rustok_modules::ModuleStaticDistributionExecutor` ports. It contains the
single current protobuf framing plus control-plane client and worker-side
server adapters for both build boundaries.

`rustok-modules` owns request/result validation, durable queueing, leases, and
terminal result persistence. Separately deployed workers own source
materialization, isolated execution, and build tooling. A transport error is
returned to the owner path; it never authorizes server-local Cargo execution or
records a false terminal build result.

See [local documentation](./docs/README.md) and the
[control-plane plan](../../../docs/modules/module-control-plane-consolidation-plan.md).


Module builds use only `ExecuteClaimedBuild` and `RecoverCompleted`.
Both require the exact owner execution fence in request and response. The
recovery path cannot invoke execution. The old `ExecuteBuild` method is not
available for module builds; stop existing dispatchers/workers and update
together. Reconciliation maps to ABORTED and invalid framing to INVALID_ARGUMENT;
worker internals are not returned to clients. Static distribution is unchanged.


The separate native owner gRPC service uses worker-to-owner mTLS. The
`native-owner-host` feature is for the trusted owner process only; its
resolver binds certificate fingerprints to workers and host-assigned release
contexts. External workers use `GrpcNativeBuildOwner` without that feature.
See [CRATE_API.md](CRATE_API.md#native-owner-transport).
