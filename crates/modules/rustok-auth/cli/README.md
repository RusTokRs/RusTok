# RusToK Auth CLI

For full public interface and operational contract definitions, see [CRATE_API.md](CRATE_API.md).

Operational command adapters for the Auth module.

Production JWT authority import, witness initialization/recovery and revocation
use pinned independent PostgreSQL stores. See [offline cutover](../docs/README.md#independent-jwt-authority)
and [witness recovery](../docs/README.md#jwt-rollback-witness).

## Responsibilities

- Parse Auth CLI commands through the shared CLI runtime.
- Invoke Auth owner services without duplicating domain policy.
- Return structured command output and errors.

## Interactions

This crate depends on `rustok-auth`, `rustok-cli-core`, and the shared runtime. It does not own Auth persistence or policy.

## Entry points

- `src/lib.rs` — command registration and dispatch.

See the [Auth module documentation](../docs/README.md) and the [module documentation map](../../../../docs/modules/_index.md).

## Recovery email reconciliation (candidate, not live)

Use the deployment's restricted maintenance credentials and an authenticated
operator session. First correlate the external SMTP evidence to the tenant,
intent and exact attempt; preserve the evidence in the restricted incident
record under its UUID. Do not paste message content, recipients or tokens.
The CLI does not authenticate an operator from a supplied UUID or verify
provider evidence automatically.

```sh
rustok-cli auth recovery-email-reconcile \
  --tenant-id "$TENANT_ID" --intent-id "$INTENT_ID" --ordinal "$ATTEMPT" \
  --operator-id "$OPERATOR_ID" --evidence-id "$EVIDENCE_ID" \
  --decision smtp-accepted --confirm
```

Only use `smtp-not-accepted --sender-quiesced` when the original deadline
has passed, nonacceptance is positively established and the prior sender
cannot perform further effects. If evidence is insufficient, leave the
attempt quarantined. The command never sends or reissues a token. An
unconfirmed commit can be checked by repeating exactly the same command.
The output contains opaque identifiers and timestamps, not mail content.
