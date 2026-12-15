import fs from "node:fs";
import path from "node:path";

const root = process.cwd();
const failures = [];
const readRaw = (relative) => fs.readFileSync(path.join(root, relative), "utf8");
const read = (relative) => {
  let source = readRaw(relative);
  if (relative.endsWith("/applications.rs")) {
    for (const child of source.matchAll(/#\[path = "([^"\n]+\.rs)"\]/g)) {
      source += "\n" + readRaw(path.join(path.dirname(relative), child[1]));
    }
  } else if (relative.endsWith("/applications_cas.rs")) {
    source += "\n" + readRaw(relative.replace("applications_cas.rs", "applications_transactional_cas.rs"));
  } else if (relative.endsWith("/applications_lifecycle.rs")) {
    source += "\n" + readRaw(relative.replace("applications_lifecycle.rs", "applications_transactional_lifecycle.rs"));
  }
  return source;
};
const exists = (relative) => fs.existsSync(path.join(root, relative));

const required = [
  "crates/modules/rustok-groups/Cargo.toml",
  "crates/modules/rustok-groups/rustok-module.toml",
  "crates/modules/rustok-groups/README.md",
  "crates/modules/rustok-groups/docs/README.md",
  "crates/modules/rustok-groups/docs/implementation-plan.md",
  "crates/modules/rustok-groups/contracts/groups-fba-registry.json",
  "crates/modules/rustok-groups/src/domain.rs",
  "crates/modules/rustok-groups/src/ports.rs",
  "crates/modules/rustok-groups/src/service.rs",
  "crates/modules/rustok-groups/src/localization.rs",
  "crates/modules/rustok-groups/src/invitations.rs",
  "crates/modules/rustok-groups/src/targeted_invitations.rs",
  "crates/modules/rustok-groups/src/applications.rs",
  "crates/modules/rustok-groups/src/applications_cas.rs",
  "crates/modules/rustok-groups/src/policy_history.rs",
  "crates/modules/rustok-groups/src/governance.rs",
  "crates/modules/rustok-groups/src/graphql_applications.rs",
  "crates/modules/rustok-groups/src/graphql_policy_history.rs",
  "crates/modules/rustok-groups/src/graphql_application_cas.rs",
  "crates/modules/rustok-groups/src/migrations/m20260722_000007_create_group_membership_policy_revisions.rs",
  "crates/modules/rustok-groups/admin/src/core.rs",
  "crates/modules/rustok-groups/admin/src/application_core.rs",
  "crates/modules/rustok-groups/admin/src/transport.rs",
  "crates/modules/rustok-groups/admin/src/ui/root.rs",
  "crates/modules/rustok-groups/admin/src/ui/applications.rs",
  "crates/modules/rustok-groups/admin/src/ui/policy_editor.rs",
  "crates/modules/rustok-groups/storefront/src/core.rs",
  "crates/modules/rustok-groups/storefront/src/application_core.rs",
  "crates/modules/rustok-groups/storefront/src/transport.rs",
  "crates/modules/rustok-groups/storefront/src/ui/leptos.rs",
  "crates/modules/rustok-groups/storefront/src/ui/application.rs",
  "scripts/verify/verify-groups-localization-boundary.mjs",
  "scripts/verify/verify-groups-invitations-boundary.mjs",
  "scripts/verify/verify-groups-targeted-invitation-delivery.mjs",
  "scripts/verify/verify-groups-membership-applications.mjs",
  "scripts/verify/verify-groups-membership-policy-revisions.mjs",
  "scripts/verify/verify-groups-application-policy-cas.mjs",
];

for (const relative of required) {
  if (!exists(relative)) failures.push(`missing required Groups artifact: ${relative}`);
}

for (const corePath of [
  "crates/modules/rustok-groups/admin/src/core.rs",
  "crates/modules/rustok-groups/admin/src/application_core.rs",
  "crates/modules/rustok-groups/storefront/src/core.rs",
  "crates/modules/rustok-groups/storefront/src/application_core.rs",
]) {
  if (exists(corePath) && /use\s+leptos|leptos::/.test(read(corePath))) {
    failures.push(`FFA core must remain framework-neutral: ${corePath}`);
  }
}

for (const uiPath of [
  "crates/modules/rustok-groups/admin/src/ui/leptos.rs",
  "crates/modules/rustok-groups/admin/src/ui/localization.rs",
  "crates/modules/rustok-groups/admin/src/ui/invitations.rs",
  "crates/modules/rustok-groups/admin/src/ui/applications.rs",
  "crates/modules/rustok-groups/admin/src/ui/policy_editor.rs",
  "crates/modules/rustok-groups/storefront/src/ui/leptos.rs",
  "crates/modules/rustok-groups/storefront/src/ui/invitation_acceptance.rs",
  "crates/modules/rustok-groups/storefront/src/ui/application.rs",
]) {
  if (!exists(uiPath)) continue;
  const ui = read(uiPath);
  if (!ui.includes("crate::transport")) {
    failures.push(`Leptos UI must consume the Groups transport facade: ${uiPath}`);
  }
  if (/graphql_(?:applications|invitations|policy_history|policy_locale)?_?adapter|native_(?:applications|invitations|policy_history|policy_locale)?_?adapter|native_server_adapter/.test(ui)) {
    failures.push(`Leptos UI must not import raw transport adapters: ${uiPath}`);
  }
}

const serviceFiles = [
  "crates/modules/rustok-groups/src/service.rs",
  "crates/modules/rustok-groups/src/localization.rs",
  "crates/modules/rustok-groups/src/invitations.rs",
  "crates/modules/rustok-groups/src/targeted_invitations.rs",
  "crates/modules/rustok-groups/src/applications_cas.rs",
  "crates/modules/rustok-groups/src/policy_history.rs",
  "crates/modules/rustok-groups/src/governance.rs",
];
for (const servicePath of serviceFiles) {
  if (!exists(servicePath)) continue;
  const service = read(servicePath);
  for (const forbidden of [
    "rustok_forum::entities",
    "rustok_blog::entities",
    "rustok_pages::entities",
    "rustok_product::entities",
    "rustok_marketplace_listing::entities",
  ]) {
    if (service.includes(forbidden)) {
      failures.push(`Groups owner service must not import foreign persistence: ${servicePath} -> ${forbidden}`);
    }
  }
}

if (exists("crates/modules/rustok-groups/src/service.rs")) {
  const service = read("crates/modules/rustok-groups/src/service.rs");
  for (const marker of [
    "GroupAction::ViewSummary",
    "GroupVisibility::Closed.as_str()",
    "include_private_content",
    "PortCallPolicy::read()",
    "PortCallPolicy::write()",
    "translation::Column::Locale.eq(effective_locale.clone())",
  ]) {
    if (!service.includes(marker)) failures.push(`Groups core service is missing marker: ${marker}`);
  }
  for (const forbidden of ["PLATFORM_FALLBACK_LOCALE", "build_locale_candidates", "rows.first()"] ) {
    if (service.includes(forbidden)) failures.push(`Groups must not own locale fallback policy: ${forbidden}`);
  }
}

if (exists("crates/modules/rustok-groups/src/policy_history.rs")) {
  const history = read("crates/modules/rustok-groups/src/policy_history.rs");
  for (const marker of [
    "GroupApplicationPolicyHistoryReadPort",
    "GroupApplicationPolicyHistoryService",
    "PortCallPolicy::read()",
    "require_effective_manager_direct_owned",
    "GroupManagerCapability::Moderate",
  ]) {
    if (!history.includes(marker)) failures.push(`Groups policy history boundary is missing marker: ${marker}`);
  }
}

if (exists("crates/modules/rustok-groups/src/applications_cas.rs")) {
  const cas = read("crates/modules/rustok-groups/src/applications_cas.rs");
  for (const marker of [
    "GroupApplicationCasCommandPort",
    "GROUP_APPLICATION_POLICY_CHANGED_CODE",
    "ensure_policy_update_precondition",
    "ensure_loaded_policy_precondition",
  ]) {
    if (!cas.includes(marker)) failures.push(`Groups application CAS boundary is missing marker: ${marker}`);
  }
}

if (exists("crates/modules/rustok-groups/rustok-module.toml")) {
  const manifest = read("crates/modules/rustok-groups/rustok-module.toml");
  for (const marker of [
    'query = "graphql_application_cas::GroupsQueryRoot"',
    'mutation = "graphql_application_cas::GroupsMutationRoot"',
    'subpath = "applications"',
    'subpath = "invitations"',
  ]) {
    if (!manifest.includes(marker)) failures.push(`Groups manifest is missing final composition marker: ${marker}`);
  }
}

if (exists("crates/modules/rustok-groups/src/graphql_application_cas.rs")) {
  const graphql = read("crates/modules/rustok-groups/src/graphql_application_cas.rs");
  for (const marker of [
    "GroupsBaseQueryRoot",
    "GroupsPreApplicationMutationRoot",
    "GroupsApplicationCasMutation",
    "upsert_group_application_policy_if_current",
    "submit_group_membership_application_if_current",
    "review_group_membership_application",
  ]) {
    if (!graphql.includes(marker)) failures.push(`Groups final GraphQL root is missing marker: ${marker}`);
  }
  for (const forbidden of [
    "GroupsMutationRoot as GroupsBaseMutationRoot",
    "async fn upsert_group_application_policy(\n",
    "async fn submit_group_membership_application(\n",
  ]) {
    if (graphql.includes(forbidden)) failures.push(`Groups final GraphQL root exposes a forbidden legacy path: ${forbidden}`);
  }
}

if (exists("crates/modules/rustok-groups/src/ports.rs")) {
  const ports = read("crates/modules/rustok-groups/src/ports.rs");
  for (const marker of [
    "GroupSummaryReadPort",
    "GroupMembershipReadPort",
    "GroupAccessReadPort",
    "GroupLocalizationReadPort",
    "GroupInvitationReadPort",
    "GroupTargetedInvitationCommandPort",
    "GroupApplicationReadPort",
    "GroupApplicationPolicyHistoryReadPort",
    "GroupApplicationCasCommandPort",
    "GroupApplicationCommandPort",
    "GroupGovernanceCommandPort",
    'private_content_fallback: "deny"',
    "implicit_transport_fallback: false",
  ]) {
    if (!ports.includes(marker)) failures.push(`Groups capability descriptor is missing marker: ${marker}`);
  }
}

for (const facadePath of [
  "crates/modules/rustok-groups/admin/src/transport.rs",
  "crates/modules/rustok-groups/storefront/src/transport.rs",
]) {
  if (!exists(facadePath)) continue;
  const facade = read(facadePath);
  if (!facade.includes("execute_selected_transport")) {
    failures.push(`Groups facade must use the selected transport executor: ${facadePath}`);
  }
  if (!facade.includes('"never falls back"')) {
    failures.push(`Groups facade must declare no implicit fallback: ${facadePath}`);
  }
}

if (exists("crates/modules/rustok-groups/contracts/groups-fba-registry.json")) {
  const registry = JSON.parse(read("crates/modules/rustok-groups/contracts/groups-fba-registry.json"));
  const contractId = "groups.access";
  if (registry.provider?.contract_id !== contractId ||
      Object.hasOwn(registry.provider ?? {}, "contract_version")) {
    failures.push("Groups registry must declare one current access contract ID");
  }
  const manifest = readRaw("crates/modules/rustok-groups/rustok-module.toml");
  const provider = manifest.split("[fba.provider]")[1]?.split(/^\[/m)[0] ?? "";
  const ids = [...provider.matchAll(/^[ \t]*contract_id\s*=\s*"([^"]+)"[ \t]*(?:#[^\n]*)?$/gm)];
  if (ids.length !== 1 || ids[0][1] !== contractId || /^[ \t]*contract_version\s*=/m.test(provider)) {
    failures.push("Groups manifest must declare one current access contract ID");
  }
  const ports = readRaw("crates/modules/rustok-groups/src/ports.rs");
  if (!ports.includes(`contract_id: "${contractId}"`) || /\bcontract_version\s*:/.test(ports)) {
    failures.push("Groups Rust descriptor must expose the current access contract ID");
  }
  if (registry?.status !== "in_progress") failures.push("Groups FBA registry must remain in_progress until runtime evidence exists");
  if (registry?.privacy?.default_on_provider_unavailable !== "deny_private_content") failures.push("Groups privacy fallback must fail closed");
  if (registry?.privacy?.secret_group_direct_read !== "not_found_without_membership_or_platform_manage") failures.push("Secret group direct reads must preserve non-disclosure");
  if (registry?.feature_provider?.implicit_fallback !== false) failures.push("Feature providers must not use implicit fallback");
  if (registry?.membership_applications?.module_local_fallback !== false) failures.push("Application policy must not own locale fallback");
  if (registry?.membership_applications?.transport_fallback !== "never") failures.push("Application transport must never fall back implicitly");
  if (registry?.membership_applications?.policy_revision_history !== "implemented_source") failures.push("Policy revision history must remain source-only before runtime evidence");
  if (registry?.membership_applications?.atomic_expected_revision_guard !== "implemented_source") failures.push("Atomic expected-revision guard must be source-complete");
  if (registry?.membership_applications?.final_graphql_legacy_application_mutations !== "not_exposed") failures.push("Final GraphQL root must not expose legacy application mutations");
  if (registry?.evidence?.membership_application_policy_cas !== null) failures.push("Unexecuted application CAS evidence must remain null");
}

for (const localePath of [
  "crates/modules/rustok-groups/admin/locales/en.ftl",
  "crates/modules/rustok-groups/admin/locales/ru.ftl",
  "crates/modules/rustok-groups/storefront/locales/en.ftl",
  "crates/modules/rustok-groups/storefront/locales/ru.ftl",
]) {
  if (exists(localePath) && !read(localePath).trim()) failures.push(`${localePath}: empty locale file`);
}

// Verify the compiled ownership graph, not just matching text in disconnected copies.
const ownerRoot = readRaw("crates/modules/rustok-groups/src/lib.rs");
for (const file of ["applications.rs", "invitations.rs", "targeted_invitations.rs"]) {
  if (!ownerRoot.includes(`#[path = "${file}"]`)) failures.push(`owner module is not connected: ${file}`);
}
if (ownerRoot.includes('include!(') || /mod (?:application_owner|invitation_owner|targeted_invitation_owner)\s*\{/.test(ownerRoot)) {
  failures.push("owner implementations must be ordinary modules, not inline/source-stitched copies");
}
const commands = readRaw("crates/modules/rustok-groups/src/commands.rs");
for (const marker of ["pg_advisory_xact_lock", "UPDATE group_command_receipts", "row.actor_user_id != self.actor_id", "row.request_hash != self.hash"]) {
  if (!commands.includes(marker)) failures.push(`command admission/receipt invariant is missing: ${marker}`);
}
const regressions = readRaw("crates/modules/rustok-groups/tests/command_lifecycle.rs");
for (const marker of ["delayed_leave_replay", "request_join_does_not_create_orphan", "approved_candidate_can_apply_again", "invitation_completes_pending_application", "concurrent_invitation_replay", "roster_hides_candidates", "feature_replay", "translation_delete_replays"]) {
  if (!regressions.includes(marker)) failures.push(`behavioral regression test is missing: ${marker}`);
}

if (failures.length > 0) {
  console.error("Groups aggregate FFA/FBA boundary verification failed:");
  for (const failure of failures) console.error(`- ${failure}`);
  process.exit(1);
}

console.log("Groups aggregate ownership, privacy, exact-locale, FFA/FBA, application CAS/history, GraphQL no-bypass, invitation, governance, and no-fallback boundary checks passed.");
