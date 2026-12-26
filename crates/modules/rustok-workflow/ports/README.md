# rustok-workflow-ports

Use this package to contribute a native activity or submit an executable
scenario without linking to the Workflow implementation. The embedded binding
is installed through `ModuleRuntimeExtensions`. This package exposes no table
entities and no scheduler.

## Scenario authoring

With the `graphql` feature, call `ScenarioDraftWriter::from_graphql` after
module admission. The adapter verifies the active binding and create
permission, then binds the registered provider to the request. Submit a
`ScenarioDraft` through `create_draft`. Use `generator_context` for generation.
For journaled steps, `StepContext::effect_context` requires an execution
binding and replay key. An execution without a human origin uses the
Workflow service actor. Providers enforce their own permissions.

## Native process

The [compiled example](src/process.rs) defines a typed plan. Implement
`Activity` in the domain that owns the effect. Use the registering module's
slug as `MODULE`, select a stable `KEY` and increment `REVISION` when the
meaning or data contract changes. Register it from that module's
`register_runtime_extensions` hook.

```rust,ignore
ActivityRegistry::contribute(extensions, Inspect)?;
```

Resolve the owner factory from the same composed registry. Obtain the
authenticated principal from the host. Keep the command ID stable across
retries of the same request.

```rust,ignore
let factory = extensions.get::<ProcessFactory>().ok_or(ProviderUnavailable)?;
let processes = (factory.0)(db.clone(), extensions);
let run_id = processes.start_process::<Review>(&auth, command_id, order_ref).await?;
```

The factory returns an embedded process port. The owner checks permission,
tenant enablement, activity identity, revision and type before execution.
A changed plan requires a new revision. Deploy old and new activity revisions
together until old runs finish. A running process keeps its admitted plan.

## Activities and effects

The input to each activity is the preceding typed output. A wait preserves
that value and exposes the signal through `ActivityContext.signal`. Each
owner must authorize its operation using the current domain policy. Reuse
`effect_key` for the owner receipt. Return `Rejected` only with proof that the
effect was refused. A lost acknowledgement is `Uncertain`. Each registered
compensator accepts the original successful activity output. It gets its own
effect key and cannot recursively register another inverse.

## Scenario bindings

An authoring module contributes `ScenarioAuthor` and `StepProviders`. The
registry derives the owner slug from the registration hook. The scenario
port accepts drafts and signed webhook input from authorized adapters.
A subscriber cannot replace reserved control steps. Runtime permissions,
limits and recovery are specified in the [owner guide](../docs/README.md).
