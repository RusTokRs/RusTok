# rustok-content-richtext

The Content capability's portable, synchronous richtext policy. It owns the
executable Article, Discussion, and Comment profiles, strict validation,
canonical normalization, safe HTML and plain-text projections, and their
behavioral fixtures. The neutral wire document remains in `rustok-api`.

Consumers choose their owner-selected profile at the domain boundary.
The package has no database, owner service, registration, transport, or
tenant module dependency; it does not need Content to be installed.
The Content capability retains ownership of the policy; this is not a new
module or an independent authority. See the [accepted richtext decision](../../../../DECISIONS/2026-07-22-richtext-capability-boundary.md).

`cargo test -p rustok-content-richtext` verifies the shared profiles, canonical
fixture, and validation/rendering behavior. The `export_richtext_contracts`
example exports the same profile manifest and API document schema for browsers.
