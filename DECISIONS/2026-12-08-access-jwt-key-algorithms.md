# Per-key access JWT signature algorithms

- Date: 2026-12-08
- Decision status: Accepted
- Implementation status: In progress
- Owners: Auth; server host composition
- Extends: [Mandatory JWT key identity](2026-11-25-jwt-mandatory-key-identity.md), [rolling replica admission](2026-11-25-jwt-rolling-admission.md).
- Supersedes: [RS256-only JWT architecture](2026-11-25-rs256-only-jwt.md).
- Superseded by: None

## Context

A fixed RS256 signer cannot support ES256 access credentials without replacing
the access pipeline. JWT issuer policy needs to support approved algorithms
without letting the token, tenant, or integration choose a trusted verifier.

## Decision

Use one JWT pipeline. The access purpose, shared by direct and OAuth access,
accepts RS256 and ES256. Password reset, email verification, and invite stay
RS256-only. Fresh provisioning selects RS256 unless ES256 was explicitly
requested with matching P-256 key material.

## Sources of truth and ownership

Auth owns preparation, purpose policy, exact key selection, and key lifecycle.
The deployment key document supplies keys; the durable authority and witness
control any generation's right to operate. Private material remains in the
deployment's secret source. Neither user settings nor provider credentials
can select the platform's signer.

## Invariants

Each prepared verifier and authenticated ledger entry binds one algorithm and
one exact cryptographic verifier to its purpose and key ID. The untrusted JOSE
header must match; there is no fallback to another key or algorithm, HS256, or
symmetric JWT signing. The independent MAC root remains outside JWT signing.
Canonical reuse identities are based on the RSA modulus or validated P-256
point. Only one key signs per purpose; non-active keys are public-only and
verify only before their deadline. Access history may mix the two algorithms,
while link history remains RS256-only.

## Non-goals

No custom cryptography, post-quantum support, external integration signing
policy, legacy data migration, or deployed configuration change is included.
An operator control, if implemented, must not grant a tenant signing authority
or expose or store private key material in the admin API.

## Data, transaction, and concurrency boundary

Selection changes only through a complete admitted generation. The same
authenticated authority, witness, checked clock, transaction and leases apply
to both algorithms. Stage a new public verifier, then admit the generation
with the new signer and retain the outgoing verifier through overlap and the
last token deadline. A retired signer cannot be selected again: a switch
back requires a fresh key. Emergency revocation retains its separate controls.

## Context dimensions

Access authorization, tenant scope and direct/delegated/service classification
are unchanged. Signing authority is host-wide, not tenant-, channel-, or locale-
specific. The isolated development CLI observes read-only signer status and
preflight over a loopback-only host-authorized endpoint, without a tenant.
External partners retain separate key and algorithm policies.

## Events and projections

No domain events, sessions, credential registrations or tenant records change
merely because a new generation selects the signer. Each replica prepares the
admitted snapshot; there is no separate writable algorithm projection.

## Failure semantics

Unknown algorithms, wrong-purpose or mismatched keys, and invalid candidates
are rejected. An invalid replacement does not displace an admitted snapshot.
The existing lease rules prevent a stale issuer or verifier from operating
indefinitely.

## Migration and cutover

This development stage targets clean installations. No converter, deployment
or automatic change to an existing signer is supplied. The RSA key document
shape and authenticated RSA identity bindings stay valid; unsupported legacy
state remains rejected. Do not reset an enrolled authority or witness to bypass
admission. Mixed operation requires all participating hosts to support both
algorithms.

## Alternatives considered

Separate JWT mechanisms duplicate claims and verification policy. A free-form
global or tenant algorithm switch can diverge from the admitted key. Binding
the algorithm to the key in the existing generation avoids both problems.

## Verification

Cover direct and OAuth access, all unchanged link purposes, key-pair and curve
validation, exact per-key algorithm binding, mixed rotation, revoked or retired
keys, and replica overlap. Compile the Auth sources and regression definitions;
runtime and multi-replica execution are separate evidence.

## Consequences

Adding another algorithm requires approved cryptography, key parsing and
canonical identity, compatibility evidence and an explicit allowlist addition.
An operator control should stage and present provisioned candidates through
the same generation authority rather than introduce a second signer.
