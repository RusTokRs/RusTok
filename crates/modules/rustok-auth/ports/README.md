# Auth owner ports

Storage-neutral publication of OAuth application identity, directory and
transaction-aware reference proofs. No SeaORM, persistence models, runtime
engine, token, secret or credential data belongs here.

- `OAuthApplicationReadPort` reads the localized active application directory
  or resolves trusted client-ID evidence to an internal application identity.
  The caller must already admit the namespace and read authority. This is not
  an authentication endpoint. The consumer verifies scope and identity.
- `OAuthApplicationReferencePort` is a native transaction participant with
  generic transaction and storage-error types. The caller supplies the admitted
  namespace and existing transaction; active references retain a non-waiting
  share lock, cascade parents retain sorted key-share locks. SQLite callers
  reserve their writer. Exact proof is checked before consumer mutation.
- The Auth owner implements both in `src/oauth_reference.rs`. The host selects
  the same read and transaction providers for REST, native SSR and middleware.
  No provider fallback exists in Channel. A missing provider fails closed for
  real Auth operations; unrelated operations need no new admission.

The native directory uses one joined snapshot, excludes revoked/inactive apps,
preserves localized fallback without legacy unknown provenance, and rejects
ambiguous client identities. This does not claim a cross-process transaction
or owner-independent Auth deployment.
