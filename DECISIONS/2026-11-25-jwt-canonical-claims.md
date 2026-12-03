# Canonical JWT claims

- Date: 2026-11-25
- Decision status: Accepted
- Implementation status: In progress
- Owners: Auth; server host composition
- Extends: [Mandatory JWT key identity](2026-11-25-jwt-mandatory-key-identity.md).
- Supersedes: None
- Superseded by: None

## Context

AGENTS.md §13 rejects pre-release compatibility paths for repository-owned
tokens. Previously, missing access grant type defaulted to a direct
principal, missing scopes defaulted to an empty vector, and invites without
an issuance nonce could still decode. Current issuers already produce these
fields.

## Decision

The access claim model requires explicit grant_type and scopes. The
existing principal validation remains authoritative: direct sessions have
no OAuth client or OAuth access row ID and have empty scopes; OAuth access
must bind the client and durable access-token registration. Missing or null
grant type or scopes must fail decoding, not select a default principal.
The nullable OAuth identifiers represent actual domain optionality, not
a historical format.

Invite claims require a unique non-nil UUID jti. Reject missing, null
and nil nonces. A missing custom role slug still denotes a baseline role.
The exact persisted token digest remains the single-use authority; the
nonce is not a replacement for transactional invite consumption.

## Cutover and verification

Reissue obsolete development JWTs and invitation links; do not introduce
old/new claim types, format readers or fallback. No database schema or
destructive operation is introduced. Do not delete non-disposable invite
or session state. Existing canonical issued tokens are unaffected.
Source regressions sign malformed payloads with valid keys to exercise
missing/null claims and nil invite IDs. Scoped compilation, regression
execution and ADR verification remain pending.

## Sources of truth and ownership

Auth owns the closed claim types and verifies them after exact purpose-key selection. The
session and OAuth stores retain authority for live credential state.

## Invariants

Direct and OAuth access claims have distinct explicit shapes. An invitation binds its exact
scope and issuer evidence.

## Non-goals

The claim model does not migrate unrelated session schemas or replace request-time revocation
and policy checks.

## Data, transaction, and concurrency boundary

Claim decoding is local. Current session, token and invitation records remain governed by their
owner write transactions.

## Context dimensions

Check the exact tenant, principal, session or OAuth identity, grant type and scope relevant to
the credential purpose.

## Events and projections

Decoded claims carry evidence to request admission and are not authoritative projections of
current RBAC or OAuth grants.

## Failure semantics

Reject absent, unknown or mismatched claim fields before authorizing the credential. Reissue
obsolete pre-release credentials.

## Migration and cutover

Deploy issuers and readers together. Existing tokens with removed shapes require
reauthentication or reissuance.

## Alternatives considered

Filling missing principal and scope fields with defaults would treat a different input shape as
an authorized canonical credential.

## Verification

Exercise emitted claim round trips and rejection of prior missing/defaulted fields with
otherwise valid signatures.

## Consequences

Credential producers must supply the explicit principal and scope state required by the current
format.
