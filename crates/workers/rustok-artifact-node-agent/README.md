# rustok-artifact-node-agent

`rustok-artifact-node-agent` is the independently deployed operations process
that materializes owner-issued dynamic module assignments on one execution
node. It never selects topology, resolves releases, reads the owner database,
or receives tenant identity, policies, grants, secrets, AI, Alloy, or product
infrastructure.

The same signed executable supports explicit
`RUSTOK_ARTIFACT_NODE_AGENT_MODE=native_preparation`. It claims only
unprepared native roles, verifies the already staged bytes under the instance
root, and reports `prepared` or a bounded failure to the owner. It does not
launch native processes, probe health, or switch traffic. The separate
`native_startup_probe` mode on Linux and Windows adds a bounded offline
process check, not a readiness check. Unset keeps dynamic behavior.

The agent authenticates to `rustok-artifact-node-controller` with mTLS, reads
only the exact admitted payload digest from platform CAS, writes it atomically
under the canonical portable instance cache, and rehashes every cache reuse.
It reports `prepared` after non-executing local payload preparation and
`healthy` only after the exact runtime check succeeds. The control-plane owner
alone promotes all healthy assignments to `active` and advances convergence.

On heartbeat failure or timeout the agent waits for the in-flight materializer
future and does not start a new report; if a report is already in flight, it
awaits its outcome. Waiting does not cancel materialization or prove that local
or external effects have stopped; shutdown or process termination can interrupt
the wait. The agent handles pending and prepared assignments but not active
assignments that the owner can offer for drift observation. These gaps require
reconciliation and an execution fence before using node leases as a lifecycle
safety boundary. The new heartbeat supervision has not been compiled or tested
in the current environment.

See the [deployment contract](./docs/README.md) and the
[module control-plane plan](../../../docs/modules/module-control-plane-consolidation-plan.md).
