# JWT keyring and controlled verification retirement

- Date: 2026-11-25
- Decision status: Accepted
- Implementation status: In progress
- Owners: Auth
- Extends: [Auth lifecycle invalidation](./2026-02-26-auth-lifecycle-unification-session-invalidation.md)
- Supersedes: None
- Superseded by: [Mandatory JWT key identity](./2026-11-25-jwt-mandatory-key-identity.md) for missing-ID and raw-root compatibility.

The missing-ID and raw-root compatibility provisions (where present) are superseded by [Mandatory JWT key identity](2026-11-25-jwt-mandatory-key-identity.md). The remaining security invariants are retained.

## Context

A single static signer offered no bounded verification retirement during planned rotation.

## Decision

Auth owns the deployment JWT keyring for direct and OAuth access, invite, reset and email verification JWTs. The host supplies a startup configuration snapshot. One active key signs and all newly issued JWTs carry its bounded ASCII `kid`. Verification selects exactly one configured key by ID and configured algorithm; unknown, empty, ambiguous and retired identifiers are rejected. There is no trial verification. Historical keys carry an exclusive Unix-second verification cutoff and never enter the signing path. RSA history stores public PEMs only; HS256 history necessarily retains symmetric verification material. Rotation within one algorithm is supported; algorithm migration and separate purpose keyrings remain pending.

The existing active RSA configuration remains the signing source. HS256 can use independent signing material in the keyring, leaving the host MAC root stable. The default key ID is `default` for deployments without a keyring. The optional environment-backed JSON keyring is secret configuration and is never logged. For HS256, verification-only is a runtime restriction, not a cryptographic restriction on a party holding the symmetric material. Invalid or ambiguous configuration fails startup.

## Sources of truth and ownership

Auth owns key selection and retirement. The host supplies the startup keyring and operators
coordinate replicas.

## Invariants

Only the active key signs. Historic entries are selected exactly and cease verifying at their
recorded cutoff.

## Non-goals

Independent purpose rings, managed rollout and current compatibility rules are covered by later
Auth decisions.

## Data, transaction, and concurrency boundary

The historical runtime prepared one immutable snapshot at startup. Session and revocation writes
remained with their existing owners.

## Context dimensions

The expected credential class and configured key identity govern verification. Claims still
require current session or OAuth authority.

## Events and projections

The prepared keyring is a runtime representation of the admitted configuration. No new domain
events were specified.

## Failure semantics

Unknown, ambiguous, invalid or retired material fails closed. A compromised verifier is removed
by the deployment's revocation procedure.

## Migration and cutover

A deployment can explicitly designate one key ID for pre-key-ID JWTs with an exclusive cutoff. This is a bounded external-token migration only; missing IDs otherwise fail closed. Remove that setting once existing JWTs expire. Do not rotate the root MAC secret as part of JWT rotation. For the initial deployment, keep the existing signing material and default ID, with the explicit pre-key-ID acceptance window configured on every replica before switching signers. Before switching the active key, distribute the future verification key to all verifiers, then switch signers and retain the outgoing key for at least the longest outstanding JWT lifetime. Never reuse a key ID or key material. Keep session and OAuth revocation authority unchanged; no persistence or client contract migration is required.

Runtime configuration is immutable per process; multi-replica rollout is operator-coordinated, not hot reload. Emergency compromise requires removing the affected verification key immediately and handling outstanding credentials separately.

## Alternatives considered

Trial verification against every configured key would blur identity and retirement boundaries.

## Verification

Auth unit regressions cover exact key selection, old and new signatures, missing and unknown IDs, cutoff, and invalid configuration. Run scoped Auth and server checks and exercise coordinated replica rollout before claiming deployment readiness.

## Consequences

Planned rotations stage verification authority before switching the active signer. See later
ADRs for current production controls.
