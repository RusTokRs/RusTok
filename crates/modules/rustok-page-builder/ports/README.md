# rustok-page-builder-ports

Page Builder owns the capability request/result envelopes, typed failures, tenant-contextual
project storage and authorized preview rendering collaborator contracts, and the reviewed
publication runtime identity. It also owns portable provider-health and rollout policy, scenario
context/render snapshots, baseline integrity and release policy, and the contextual baseline store
contract. It does not implement authorization, process-local sampling, persistence, project
rendering, or module lifecycle. The pure Fly dependency supplies canonical validation, rendering
policy data, and digest primitives;
no server, ORM, or Page Builder runtime is required.

The native owner composes the existing guarded service with Pages' contextual renderer and store.
The renderer collaborator is invoked only after the owner checks authority, rollout and Fly
validation. It is not an independently authorized public preview endpoint. The reviewed runtime
identity is a shared canonical input to Pages-owned publication and exact retained-source rebuild;
it does not confer permission to publish. Pages retains its transaction and immutable artifact
ownership.

Scenario baseline capture and actual candidate rendering stay in the native owner. Portable
validation checks the exact retained baseline/snapshot bytes and the existing SHA-256 and legacy
FNV fingerprints; the pure release comparison is not publication authority. Disabled, missing
and invalid baseline outcomes do not invoke candidate capture. Actual Pages CAS/journal storage
and publication admission remain owner-local.


The `landing_artifact` and `materialization` modules publish retained static build
and page/registry/section envelopes, typed failures and the same hash construction
and verification used by the native compiler. An independent reader can decode
the stored envelope and check exact identity, SHA-256 and snapshot-document
fingerprint without linking the Page Builder root or invoking a renderer.
Native source sanitization, resource policy and actual materialization remain
distinct operations. Hash consistency does not establish tenant authority or
permission to publish; Pages still owns admission, binding, storage, cache,
rollback and exact-source rebuild.


The `document` module is the canonical `grapesjs` wire marker and shallow
object/collection validation (not full document admission). The portable
`blog_editorial_slot`, `shop_catalog_slot` and `forum_workspace_slot` modules
define closed published marker versions, bounded options and the single Fly
node templates used for authoring and starter composition. A marker or its
cheap text prefilter never grants a read or mounts a component: the consumer
still validates actual empty published DOM elements, matching section/route,
effective owner policy and tenant/actor authorization before owner calls.
The shared `landing_artifact::static_publish_render_policy` value now lives
alongside the artifact contract; it remains HTTPS-only and is used by native
compile and previews without changing any sanitizer or renderer behavior.


The `static_publish_policy` and `static_publish_resource_limits` contracts now
publish the canonical fixed policy/limit values, hashes, diagnostics, URL-kind
classification and evidence verification. The `publish_sanitization` envelope
checks the current policy identity and canonical sanitized-source hash; it
checks object shape and the existing Fly decode depth bound before recursive
hashing. Its `verify_envelope_integrity` is intentionally not publication or
source admission. The native root still performs real symbol-expanded policy
validation, bounded traversal and byte measurement, secure-resource and
structural preparation and full source revalidation via
`verify_sanitized_static_landing_project`. This full gate remains mandatory
in reviewed publish, provenance, exact rebuild, layout freshness and layout
preview. No producer/consumer can replace it with a claimed hash/evidence.
The v2 sanitization, v14 static policy and resource-limit v1 formats and exact
hash payloads are unchanged; a policy change still requires the existing
reviewed re-publication/rebuild decision.


The `render::PageBuilderDocumentRenderingPort`,
`static_landing::PageBuilderStaticLandingPort` and
`scenario::PageBuilderRuntimeScenarioReleasePort` describe synchronous trusted
in-process computation. They use the existing Fly request/result/error shape,
fixed materialization and sanitization evidence, and no storage or credentials.
They are not the contextual `PageBuilderPreviewRenderingPort`, a new tenant
grant, brokered operation or a selectable remote provider. The registered Page Builder owner supplies the canonical native renderer,
fixed-policy static engine and scenario inspector through independent host
runtime extension bindings. Pages preview/rebuild/freshness, scenario and
reviewed publication consumers select these values; explicit withholding stays
absent. The same captured static port computes the candidate and verifies
retained-source provenance inside the existing Pages owner transaction. The default render convenience methods
compose exactly the request/response contract, rather than silently changing
the context or policy. The shared `locale` value uses the platform locale
normalizer in isolated ports builds; native Accept-Language negotiation stays
separate. `forum_layout` publishes the plan, surface and typed issues and
closed placement check. The opt-in `forum-layout-analysis` feature provides
strict artifact-local DOM verification and the shared empty-slot predicate
for Forum, Blog and Shop consumers. The base ports profile has no HTML parser.
Strict validation is never replaced by tolerant discovery or a populated plan;
no live provider, renderer or Forum data access is needed.
