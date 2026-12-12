# AI Blog Connector implementation plan

## Scope
Replace AI's direct dependency on Blog with an optional native connector.
Preserve create and locale-update for editorial drafts, without letting
generated content enter the published or scheduled corpus automatically.

## Current state
- Native build membership follows the reviewed AI and Blog members.
- AI checks admission before inference; the connector checks it again on save
  and invokes the Blog owner for Rich Text and writes.
- Tests cover tenant/actor/permission and policy rejection, an idempotent
  create receipt, localized updates, and rejection of stale, scheduled and
  published targets. Source regressions also cover editorial edit receipt
  replay, command rebinding, nil identity and later revision mismatch.
  These added checks have not been executed. The AI handler test uses a mock provider.
- FFA: no UI change. FBA: embedded owner binding, no remote write protocol.

## Release and Data Rollback Readiness

- Runtime kind: Optional
- Rollback unit: Component
- Data boundary owner: `data boundary: none`
- Native migrations: none
- Supported migration policy: none
- Predecessor standby strategy: none
- Rollback eligibility: `DeniedMaintenanceOnly`
- Removing the connector never removes Blog records. Live release adoption
  and rollback are not established by local tests.

## Local work phases
- [x] Define the AI draft port and register the connector in the native build.
- [ ] Verify rollout and removal on an admitted deployment.

## Verification
- `cargo xtask module lint ai_blog_connector`
- `cargo xtask module validate ai_blog_connector`
- `cargo test --locked -p rustok-ai-blog-connector --lib`
- `cargo test --locked -p rustok-ai --features server --lib direct::tests::`
- `cargo test --locked -p rustok-manifest`
- `npm run verify:blog:ai-richtext-boundary`

## Change rules
Keep AI orchestration and Blog persistence separate. Do not write around the
Blog owner's revision, draft state or publication schedule checks.
