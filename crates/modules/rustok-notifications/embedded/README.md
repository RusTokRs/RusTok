# rustok-notifications-embedded

Trusted native source/provider registration and reconciliation factory composition
for [Notifications ports](../ports/README.md). Selected module hooks bind source
identity; the host materializes the same registry only when Notifications is
selected. Duplicate or foreign identities and failed factory builds are errors.

This is not the Notifications persistence owner, a remote API, or an
authorization proof. It uses the real host context and retains the existing
native placement and failure semantics.
