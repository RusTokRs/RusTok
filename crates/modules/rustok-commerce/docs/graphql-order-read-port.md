# Commerce GraphQL direct selected Order projection reads

The six public Order detail/list operations are called directly from the
actual GraphQL resolver, not through a compatibility OrderService. The
mounted runtime, explicit host inputs and explicitly bound detached
fixtures use one selected OrderReadPort. An explicit absence overrides
a stale bare provider; a missing capability returns a bounded typed
unavailable result, never local Order construction. Actor is derived from
validated `AuthContext`; channel and locale from trusted RequestContext,
with the existing explicit/fallback locale on complete Order reads.
Every invocation uses the original bounded read deadline.

Portable Order proofs validate exact tenant and requested resource,
nested owner scope, known lifecycle, unique bounded page IDs and applied
filters (including storefront customer and return/change order).
Both the native owner adapter and GraphQL verify the same proof; identity
conflicts are never serialized as successful data. Only typed NotFound
on a detail read returns null. Other PortError kinds map directly to the
static GraphQL envelope, preserving retryability with bounded diagnostics.
No raw OrderError conversion or Order task-local bridge remains.

Storefront return admission uses the same selected Order read and verifies
the Order identity before customer ownership. Remaining native command
carriers and other Commerce owner facades are separate contract cuts.
See the canonical implementation plan for scoped tests and outstanding
deployment/remote acceptance.
