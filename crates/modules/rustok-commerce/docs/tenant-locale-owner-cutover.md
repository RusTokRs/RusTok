# Commerce storefront language owner cutover

Status: native/transport scoped verification passed (2027-01-01); deployment acceptance remains open.
Severity: `P1` cross-module ownership and pricing-context integrity.

The accepted [Channel language ADR](../../../../DECISIONS/2027-01-01-channel-owned-language-policy.md)
supersedes the former Tenant storefront policy. Commerce receives the
host-selected `SharedChannelLocalePolicyPort`, verifies exact project,
Channel UUID, optional slug, active state, revision and canonical enabled
language. A withheld, substituted, disabled or stalled provider cannot grant
new scoped work. The platform continues independent storage/project admission.
Detached authoring accepts the explicit canonical operation language or the
neutral seed, not a Tenant whitelist.

HTTP, GraphQL and native SSR create against the admitted request Channel;
existing Cart operations use the saved Channel even if the current page is
different. A PATCH distinguishes omitted saved language from explicit null
(default reset); the reset observes the selected default and its revision
before repricing. Cart revalidates the exact priced target and reset revision
under the original owner transaction fence. Changed revision/default fails
before price or shipping mutation. Receipt-bound checkout context stays
frozen; existing Payment reuse does not need a new language grant.
Region still selects its own bounded read capability and enforces currency
and country identity.

The source guards and real SQLite Channel fixtures cover independent Channel
defaults, exact script/region locale, foreign/invalid/withdrawn policy,
concurrent default change, caller deadline and historical reuse. The prior
Tenant-backed adapter was a transitional boundary, not an alternative
production path. No Commerce Tenant package or lifecycle edge is allowed.
This does not promote Commerce FBA/FFA status; deployed and remote profile
acceptance remain separate. See the [canonical FBA plan](../../../../docs/research/fluid-backend-architecture-unified-plan.md#channel-language-ownership-cutover).
