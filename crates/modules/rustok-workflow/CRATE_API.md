# rustok-workflow / CRATE_API

## Schedule revision consistency

- All definition edits (including workflow step graph changes and restore)
  advance `updated_at` monotonically by at least 1 microsecond. Concurrent
  writers use the existing parent-row transaction lock.
- A failure counter increment without a state change does not alter the
  schedule revision. Actual auto-pause does advance the revision.
- A newly seeded cursor clamps a future-skewed updated timestamp to current
  UTC, preserving the bounded catch-up horizon.

## Lifecycle and admission guards

- Event, manual and authenticated webhook admission carries the exact selected
  definition revision through the parent-row lock. If the definition, steps,
  status or webhook credentials changed before admission, reject the stale
  selection before committing an execution receipt. A manual force request may
  bypass inactive status only for the same revision.

- Cron syntax is validated with the runtime parser when a Workflow enters
  `active`, when an active cron is modified, and when an active workflow
  version is restored. Draft configurations may be incomplete.
- A destructive `WorkflowService::delete` rejects running/uncertain
  executions or running/unresolved cron firings with
  `WorkflowDeletionBlocked` (`409` via REST). This protects active recovery
  evidence against parent cascade. Completed history remains subject to the
  existing explicit workflow deletion/retention contract.

## Step execution contract

- An explicit `timeout_ms` bounds **each** step execution attempt to 1–3,600,000 ms (one hour). `None` means no engine-level deadline. Owner service validates new/updated/restored step configurations, and the engine applies the bound to first and retry attempts.
- Pure steps have retry/skip/stop semantics; `stop_with` must stop the chain even when returned after a successful retry. Typed `StepTimedOut` produces an overall `timed_out` terminal state when a pure step fails without recovery.
- Potentially external HTTP/notify/script/event steps fail closed on any executor error, including timeout or a misleading validation error. The individual step and parent execution use `reconciliation_required`; a generic retry/skip policy cannot establish whether a remote effect was already accepted.
- An unavailable executor rejects admission even if the requested policy is skip.

## Durable cron owner contract (proposed, 2026-11-23)

- Three Workflow-owned tables: `workflow_cron_cursors` (revision + CAS
  watermark), `workflow_cron_firings` (unique scheduled slot, one current
  attempt), `workflow_cron_reconciliation_decisions` (immutable human
  decision/evidence).
- `WorkflowCronScheduler::validate_persistence` rejects missing migration.
  `start_with_stop` claims and supervises bounded due work without replaying
  expired attempts merely because their lease aged.
- WorkflowEngine uses firing UUID as the canonical trigger identity. Replays
  of terminal event/cron executions reuse journal identity; incomplete or
  uncertain executions return `ExecutionOutcomeUncertain`.
- For possible external effects, a failure without a proven pre-effect
  rejection records `reconciliation_required`. Generic retry and skip do
  not authorize external re-dispatch.
- Tenant-scoped REST and GraphQL review/decision surfaces share permission
  checks and one owner reconciliation transaction. Requeuing requires
  `prior_worker_fenced` attestation, evidence and absence of an execution
  record; confirmed terminal decisions require terminal journal evidence.
- The cron decision remains **Proposed**. Scoped SQLite tests cover claim
  and recovery behavior. The [verification plan](docs/implementation-plan.md)
  distinguishes that evidence from multi-replica deployment tests.

## Cron lifecycle ownership (2026-11-23)

Workflow registers its cron and continuation poll through
`rustok-runtime::ModuleWorkRegistrations`. The generic host scheduler owns
cadence and the stop receiver; standalone `WorkflowCronScheduler::start_with_stop`
delegates to that same runtime. The scheduler tracks its
spawned execution tasks, refuses new triggers on stop (including after async
step loading), and joins accepted executions on cooperative shutdown. A forced
host abort or process crash still interrupts those tasks and is **not**
reconciled as a durable execution completion. The legacy `start` method also
retains child-task ownership. No cross-replica or missed-firing guarantees are
added by this local lifecycle fix.

## Public surface

WorkflowModule publishes the WorkflowQuery and WorkflowMutation objects,
the authenticated REST API, the read projection and the runtime contracts
in [rustok-workflow-ports](ports/README.md). The journal and engine stay
inside the owner. The operator UI uses these same contracts.

## Platform Capability Bindings

The module registry installs ProcessFactory and ScenarioFactory. The host
supplies the database, ModuleRuntimeExtensions and transactional event writer.
The registered Workflow poll validates durable storage at startup and drains
accepted work at shutdown. Enable background workers on at least one host
and do not exclude the `workflow_cron` slug in `disabled_module_workers`.
The legacy `workflow_cron_enabled: false` remains an opt-out.

## Domain Collaborations

Domain modules register typed activities through ActivityRegistry. Automation
provides the scenario author, templates, webhook endpoint and step executors.
Removing Automation closes the authoring surface. Native processes retain
their identity, permissions and journal.

## Minimum Contract Set

### Input DTOs/Commands

- `ProcessPort::start_process::<P>` takes an authenticated context, a command
  UUID and a serializable input. It returns an execution UUID. Read the
  execution to determine its outcome.
- `ScenarioPort::create_draft` accepts an authorized tenant, optional actor
  and complete ScenarioDraft. The draft and all steps commit together.
- `CreateWorkflowInput`, `UpdateWorkflowInput`, `CreateWorkflowStepInput`
  and `UpdateWorkflowStepInput` describe editable definitions only.
- `workflowExecutionReview` and `closeInterruptedWorkflow` inspect and close an interrupted non-cron run after human review.
- `workflowPendingWait`, `signalWorkflow` and `cancelWorkflowExecution`
  inspect or control an individual admitted run. See the
  [operator contract](docs/README.md#execution-controls).

### Domain Invariants

A native process is keyed by tenant, process key and revision. A repeated
command must have the same actor, input and plan. A successful inverse only
runs for confirmed forward work. A delayed or duplicated signal cannot
advance a different step. Missing bindings, forged native steps and withdrawn
authority fail closed.

### Events / Outbox Side Effects

A committed `emit_event` writes a `workflow.signal.emitted` envelope and the
step receipt transactionally. Addressed control signals wake existing runs.
Incoming events deduplicate by definition and event ID. Replaying an
acknowledged suspension does not restart the plan.

### Errors / Failure Codes

The public WorkflowError distinguishes invalid inputs, missing definitions,
unavailable steps, expired deadlines, blocked deletion, unknown outcomes
and cron reconciliation conflicts. Public controls return false for a stale
address or a lost race. They never authorize a blind retry.

## Execution Model

The versioned plan and its progress are in `workflow_continuations` for
non-cron executions. The existing execution row holds the current context
and terminal outcome. The step journal retains inputs, output and status.
A generation compare-and-set elects the next writer. An interrupted
external dispatch enters reconciliation. An interrupted transactional
signal can recover from its committed receipt.

## Extensibility Contract

Only trusted Rust modules can register activities. A user-defined scenario
cannot name an activity to bypass the provider's authority. A new activity
requires a real owner and a versioned contract. Keep the old provider
available while an admitted run can still need it.

Cron inline execution rechecks the exact firing/execution token and current
scenario author authority before every dispatch, including after retry
backoff. A known pre-dispatch policy refusal closes the execution as failed
without invoking an owner. An unavailable tenant policy before reservation
releases only the live worker's exact unstarted claim; bounded keyset scans
advance past it so unrelated tenants continue. Crashed or journal-reserved
claims remain subject to the existing reconciliation contract. Retry bounds
are shared between scenario validation, continuations and inline cron.

REST and GraphQL bind authenticated tenant identity before owner access.
Native Workflow admin listing uses the same effective module policy and
the public read port; GraphQL/port errors expose safe codes and messages,
not raw database or executor error strings. Activation validates trigger
reachability and stored step configuration. Workflow versions restore
scenario content, not webhook credential history: the current slug and
secret remain paired, and any credential change requires explicit update.

The cron down migration refuses pending, running or reconciliation-required
firings and immutable review evidence. Stop writers and drain the queue
before considering a rollback; retain the owner tables if reviews exist.

### Scenario step provider admission

The public `rustok-workflow-ports::WorkflowStep` interface separates pure
`validate_config` from the async `validate_admission` authorization check
and `execute`. Registered providers own their configuration parser, and
Workflow checks all bound providers before issuing any effect, including
preclaimed cron runs. Runtime dispatch rechecks owner authority. Scope
metadata (tenant, origin actor, effect key) is supplied by Workflow, not by
scenario payload. No Automation implementation is imported by Workflow.
