#!/usr/bin/env node

import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.resolve(
  path.dirname(fileURLToPath(import.meta.url)),
  "../..",
);

// Dir-aware file reader: when a Rust module file (e.g. data.rs, governance.rs)
// is split into a directory of submodules, reading the directory returns the
// concatenation of all .rs files beneath it so marker/regex checks keep their
// meaning across the split. Files are read as before.
function readTree(target) {
  if (fs.statSync(target).isDirectory()) {
    const parts = [];
    const walk = (dir) => {
      for (const entry of fs.readdirSync(dir).sort()) {
        const full = path.join(dir, entry);
        if (fs.statSync(full).isDirectory()) walk(full);
        else if (entry.endsWith(".rs")) parts.push(fs.readFileSync(full, "utf8"));
      }
    };
    walk(target);
    return parts.join("\n");
  }
  return fs.readFileSync(target, "utf8");
}
const nonOwnerRoots = [
  "apps/server/src",
  "crates/utils/rustok-installer-persistence/src",
  "crates/workers/rustok-module-build-worker/src",
  "crates/workers/rustok-registry-validation-worker/src",
  "crates/workers/rustok-module-build-transport/src",
  "crates/workers/rustok-verification-worker/src",
  "crates/workers/rustok-verification-transport/src",
  "crates/workers/rustok-module-build-dispatcher/src",
  "crates/workers/rustok-static-distribution-worker/src",
  "crates/workers/rustok-worker-transport/src",
].map((relativePath) => path.join(root, relativePath));
const ownerRoot = path.join(root, "crates/modules/rustok-modules/src");
const adminModuleTransportRoot = path.join(
  root,
  "apps/admin/src/features/modules/transport",
);
const ownerManifestPath = path.join(
  root,
  "crates/modules/rustok-modules/Cargo.toml",
);
const ownerContractsPath = path.join(
  root,
  "crates/modules/rustok-modules/ports/src/contracts.rs",
);
const lifecycleOwnerPath = path.join(
  root,
  "crates/modules/rustok-modules/src/installation",
);
const transitionOwnerPath = path.join(
  root,
  "crates/modules/rustok-modules/src/transition_service.rs",
);
const transitionStorePath = path.join(
  root,
  "crates/modules/rustok-modules/src/transition_store.rs",
);
const controlPlanePath = path.join(
  root,
  "crates/modules/rustok-modules/src/control_plane.rs",
);
const artifactAdmissionReverificationMigrationPath = path.join(
  root,
  "crates/modules/rustok-modules/src/migrations/m20260901_000045_artifact_admission_reverification_operations.rs",
);
const artifactDataOwnerPath = path.join(
  root,
  "crates/modules/rustok-modules/src/data",
);
const artifactDataPurgeMigrationPath = path.join(
  root,
  "crates/modules/rustok-modules/src/migrations/m20260716_000011_artifact_data_namespace_lifecycle.rs",
);
const moduleBuildOwnerPath = path.join(
  root,
  "crates/modules/rustok-modules/src/build.rs",
);
const artifactDataExportMigrationPath = path.join(
  root,
  "crates/modules/rustok-modules/src/migrations/m20260718_000031_artifact_data_exports.rs",
);
const artifactBindingIdempotencyOwnerPath = path.join(
  root,
  "crates/modules/rustok-modules/src/binding_idempotency.rs",
);
const artifactBindingIdempotencyMigrationPath = path.join(
  root,
  "crates/modules/rustok-modules/src/migrations/m20260717_000023_artifact_binding_operations.rs",
);
const serverArtifactBindingPath = path.join(
  root,
  "apps/server/src/services/artifact_binding.rs",
);
const artifactSettingsRecoveryOwnerPath = path.join(
  root,
  "crates/modules/rustok-modules/src/artifact_settings_recovery.rs",
);
const serverGraphqlQueriesPath = path.join(
  root,
  "apps/server/src/graphql/queries.rs",
);
const artifactDataSnapshotOwnerPath = path.join(
  root,
  "crates/modules/rustok-modules/src/data_snapshot.rs",
);
const postPurgeRecoveryOwnerPath = path.join(
  root,
  "crates/modules/rustok-modules/src/data_post_purge_recovery.rs",
);
const postPurgeRecoveryMigrationPath = path.join(
  root,
  "crates/modules/rustok-modules/src/migrations/m20260903_000049_artifact_data_snapshot_and_recovery_operations.rs",
);
const artifactSecretOwnerPath = path.join(
  root,
  "crates/modules/rustok-modules/src/secrets.rs",
);
const artifactSecurityStateOwnerPath = path.join(
  root,
  "crates/modules/rustok-modules/src/security_state.rs",
);
const staticPromotionOwnerPath = path.join(
  root,
  "crates/modules/rustok-modules/src/promotion.rs",
);
const staticDistributionBootstrapOwnerPath = path.join(
  root,
  "crates/modules/rustok-modules/src/distribution_bootstrap.rs",
);
const staticDistributionReleaseOwnerPath = path.join(
  root,
  "crates/modules/rustok-modules/src/distribution_release.rs",
);
const staticDistributionRolloutOwnerPath = path.join(
  root,
  "crates/modules/rustok-modules/src/distribution_rollout.rs",
);
const staticDistributionOwnerPath = path.join(
  root,
  "crates/modules/rustok-modules/src/distribution.rs",
);
const artifactNodeReconciliationOwnerPath = path.join(
  root,
  "crates/modules/rustok-modules/src/artifact_node_reconciliation.rs",
);
const operationsToolOwnerPath = path.join(
  root,
  "crates/modules/rustok-modules/src/operations_tool.rs",
);
const operationsToolMigrationPath = path.join(
  root,
  "crates/modules/rustok-modules/src/migrations/m20261022_000059_module_operations_tool.rs",
);
const ociAdmissionOwnerPath = path.join(
  root,
  "crates/modules/rustok-modules/src/oci_admission.rs",
);
const externalPrebuiltIngressOwnerPath = path.join(
  root,
  "crates/modules/rustok-modules/src/external_prebuilt_ingress.rs",
);
const admittedOciReleasesMigrationPath = path.join(
  root,
  "crates/modules/rustok-modules/src/migrations/m20261022_000057_admitted_oci_releases.rs",
);
const runtimeManifestPath = path.join(
  root,
  "crates/libs/rustok-runtime/Cargo.toml",
);
const registryValidationWorkerRoot = path.join(
  root,
  "crates/workers/rustok-registry-validation-worker",
);
const registryValidationWorkerManifestPath = path.join(
  registryValidationWorkerRoot,
  "Cargo.toml",
);
const registryValidationWorkerMainPath = path.join(
  registryValidationWorkerRoot,
  "src/main.rs",
);
const registryValidationWorkerLibraryPath = path.join(
  registryValidationWorkerRoot,
  "src/lib.rs",
);
const staticDistributionWorkerRoot = path.join(
  root,
  "crates/workers/rustok-static-distribution-worker",
);
const staticDistributionWorkerManifestPath = path.join(
  staticDistributionWorkerRoot,
  "Cargo.toml",
);
const publicationEvidencePath = path.join(ownerRoot, "publication_evidence.rs");
const recoveryPath = path.join(ownerRoot, "recovery.rs");
const serverLifecyclePath = path.join(
  root,
  "apps/server/src/services/module_lifecycle.rs",
);
const staticLifecycleWriterPath = path.join(ownerRoot, "lifecycle_writer.rs");
const lifecycleExecutorPath = path.join(ownerRoot, "executor.rs");
const effectivePolicyTransitionOwnerPath = path.join(
  ownerRoot,
  "policy_transition_event.rs",
);
const staticLifecycleJournalPath = path.join(ownerRoot, "operation_store.rs");
const alloyOwnerSourcePath = path.join(ownerRoot, "governance");
const registryPublicationEvidenceMigrationPath = path.join(
  root,
  "crates/modules/rustok-modules/src/migrations/m20260717_000072_create_registry_publication_evidence.rs",
);
const registryPublicationMigrationPath = path.join(
  root,
  "crates/modules/rustok-modules/src/migrations/m20260718_000074_add_registry_publication_idempotency.rs",
);
const registryHttpControllerPath = path.join(
  root,
  "apps/server/src/controllers/marketplace_registry.rs",
);
const alloyServerImportPath = path.join(
  root,
  "apps/server/src/services/registry_governance/alloy_import.rs",
);
const alloyHttpControllerPath = path.join(
  root,
  "crates/modules/alloy/src/controllers/mod.rs",
);
const alloyGraphqlMutationPath = path.join(
  root,
  "crates/modules/alloy/src/graphql/mutation.rs",
);
const alloyMcpImportPath = path.join(
  root,
  "crates/modules/rustok-mcp/src/alloy_import.rs",
);
const alloyMcpAccessPath = path.join(
  root,
  "crates/modules/rustok-mcp/src/access.rs",
);
const alloyMcpStdioServerPath = path.join(
  root,
  "crates/modules/rustok-mcp/src/server.rs",
);
const serverMcpControllerPath = path.join(
  root,
  "apps/server/src/controllers/mcp.rs",
);
const alloySandboxRuntimePath = path.join(
  root,
  "crates/modules/alloy/src/sandbox_request.rs",
);
const alloyTestRunnerPath = path.join(
  root,
  "crates/modules/alloy/src/runner/test.rs",
);
const alloyReleaseStagerPath = path.join(
  root,
  "crates/modules/alloy/src/runner/release.rs",
);
const alloyImportModelPath = path.join(
  root,
  "crates/modules/alloy/src/model/import.rs",
);
const serverAppRuntimePath = path.join(
  root,
  "apps/server/src/services/app_runtime.rs",
);
const alloyPublicationMigrationPath = path.join(
  root,
  "crates/modules/rustok-modules/src/migrations/m20260727_000041_registry_release_artifact_contracts.rs",
);
const forbiddenOwnerDependencies = [
  "alloy",
  "async-graphql",
  "axum",
  "leptos",
  "rustok-ai",
  "rustok-commerce",
  "rustok-mcp",
  "rustok-product",
];
const forbiddenOwnerImportPattern =
  /\b(?:use|extern\s+crate)\s+(?:alloy|async_graphql|axum|leptos|rustok_ai|rustok_commerce|rustok_mcp|rustok_product)\b/;
const writePattern =
  /\b(?:INSERT\s+INTO|UPDATE|DELETE\s+FROM)\s+(?:platform_state|module_operations|tenant_modules|module_artifact_[a-z_]+|module_build_requests|module_static_[a-z_]+|module_transition_[a-z_]+|module_retention_holds|registry_[a-z_]+)\b/i;
const activeModelPattern =
  /\b(?:module_operations|tenant_modules|module_artifact_[a-z_]+|module_build_requests|module_static_[a-z_]+|module_transition_[a-z_]+|module_retention_holds|registry_[a-z_]+)::ActiveModel\b/;
const entityMutationPattern =
  /\b(?:module_operations|tenant_modules|module_artifact_[a-z_]+|module_build_requests|module_static_[a-z_]+|module_transition_[a-z_]+|module_retention_holds|registry_[a-z_]+)::Entity::(?:insert|insert_many|update_many|delete_many|delete_by_id)\b/;
const ownerServiceConstructorPattern =
  /\b(?:ModuleDefinitionCatalog::from_static_registry|ModuleEffectivePolicyQuery::new|ModuleLifecycleDbWriter::new|SeaOrmArtifactInstallationStore::new|SeaOrmArtifactSandboxPolicyResolver::new|SeaOrmArtifactDataCapabilityBrokerResolver::new|SeaOrmArtifactDataObjectCapabilityBrokerResolver::new|SeaOrmArtifactDataExportService::new|SeaOrmArtifactDataSnapshotService::new|SeaOrmArtifactDataSnapshotRetentionService::new|SeaOrmArtifactDataSnapshotCollectionService::new|SeaOrmArtifactSecretService::new|SeaOrmArtifactSecretHandleService::new|SeaOrmArtifactSecretHandlePolicy::new|SeaOrmArtifactSecretCapabilityBroker::new|SeaOrmArtifactSecretCapabilityBrokerResolver::new|SeaOrmArtifactSecretUseService::new|ArtifactMcpCapabilityBrokerResolver::new|SeaOrmArtifactExecutionObserver::new|SeaOrmArtifactEventSubscriptionProjector::new|SeaOrmArtifactBindingIdempotencyStore::new|SeaOrmModuleBuildService::new|SeaOrmModuleCompositionService::new|SeaOrmModuleGovernanceService::new|SeaOrmModulePolicyRevisionConsumer::new|SeaOrmModulePromotionService::with_infrastructure|SeaOrmModuleStaticDistributionService::with_infrastructure|SeaOrmModuleStaticDistributionWorkerService::with_infrastructure|SeaOrmModuleStaticDistributionReleaseService::with_infrastructure|SeaOrmModuleTransitionService::with_infrastructure)\s*\(/;
const directEventEnvelopePattern = /\bEventEnvelope::new\s*\(/;
const adminBackendLogicPattern =
  /\b(?:Statement::from|DatabaseBackend::|query_(?:one|all)|std::fs::|tokio::fs::|read_to_string\s*\(|Sha256::|walkdir::|cargo\s+(?:build|metadata)|ModuleBuildService::new|(?:rustok_build::)?BuildService\b)\b/;
const staticDistributionWorkerOwnerTypePattern =
  /\b(?:ModuleStaticDistribution(?:Rollout(?:Request|Receipt|State|Node(?:Report|Phase|Failure|Receipt))?|Release(?:Activation|Rollback|Revocation)?(?:Command|Receipt|State)?|TopologySnapshot)|SeaOrmModuleStaticDistribution(?:Rollout|Release)Service)\b/;
const ownerBoundaries = [
  {
    path: "crates/modules/rustok-modules/src/composition.rs",
    pattern: /\b(?:INSERT\s+INTO|UPDATE|DELETE\s+FROM)\s+platform_state\b/i,
  },
  {
    path: "crates/modules/rustok-modules/src/operation_store.rs",
    pattern:
      /\b(?:INSERT\s+INTO|UPDATE|DELETE\s+FROM)\s+(?:module_operations|tenant_modules)\b/i,
  },
  {
    path: "crates/modules/rustok-modules/src/installation",
    pattern:
      /\b(?:INSERT\s+INTO|UPDATE|DELETE\s+FROM)\s+module_artifact_[a-z_]+\b/i,
  },
  {
    path: "crates/modules/rustok-modules/src/data",
    pattern:
      /\b(?:INSERT\s+INTO|UPDATE|DELETE\s+FROM)\s+module_artifact_data[a-z_]*\b/i,
  },
  {
    path: "crates/modules/rustok-modules/src/data_snapshot.rs",
    pattern:
      /\b(?:INSERT\s+INTO|UPDATE|DELETE\s+FROM)\s+module_artifact_data[a-z_]*\b/i,
  },
  {
    path: "crates/modules/rustok-modules/src/build.rs",
    pattern:
      /\b(?:INSERT\s+INTO|UPDATE|DELETE\s+FROM)\s+module_build_requests\b/i,
  },
  {
    path: "crates/modules/rustok-modules/src/governance",
    pattern: /\b(?:INSERT\s+INTO|UPDATE|DELETE\s+FROM)\s+registry_[a-z_]+\b/i,
  },
  {
    path: "crates/modules/rustok-modules/src/promotion.rs",
    pattern:
      /\b(?:INSERT\s+INTO|UPDATE|DELETE\s+FROM)\s+module_static_[a-z_]+\b/i,
  },
  {
    path: "crates/modules/rustok-modules/src/distribution.rs",
    pattern:
      /\b(?:INSERT\s+INTO|UPDATE|DELETE\s+FROM)\s+module_static_distribution_[a-z_]+\b/i,
  },
  {
    path: "crates/modules/rustok-modules/src/distribution_release.rs",
    pattern:
      /\b(?:INSERT\s+INTO|UPDATE|DELETE\s+FROM)\s+module_static_distribution_release[a-z_]*\b/i,
  },
  {
    path: "crates/modules/rustok-modules/src/transition_service.rs",
    pattern: /\b(?:INSERT\s+INTO|UPDATE)\s+module_transition_operations\b/i,
  },
  {
    path: "crates/modules/rustok-modules/src/transition_store.rs",
    pattern: /\bUPDATE\s+module_transition_checkpoints\b/i,
  },
];

function fail(message) {
  throw new Error(`[verify-module-control-plane-write-path] ${message}`);
}

function rustFiles(directory) {
  return fs.readdirSync(directory, { withFileTypes: true }).flatMap((entry) => {
    const entryPath = path.join(directory, entry.name);
    if (entry.isDirectory()) return rustFiles(entryPath);
    return entry.isFile() && entry.name.endsWith(".rs") ? [entryPath] : [];
  });
}

function relative(filePath) {
  return path.relative(root, filePath).replaceAll(path.sep, "/");
}

function read(relativePath) {
  return readTree(path.join(root, relativePath), "utf8");
}

/// Removes items that require `test`, including a leading `test` inside
/// `all(...)`, so a test fixture
/// that touches an owner table is not reported as a production control-plane
/// write. Items after the test module — and `#[cfg(test)] use` lines — are cut
/// by brace/semicolon matching rather than by truncating the whole tail, so
/// production code that follows a test module is still scanned.
function productionSource(source) {
  const testOnly = /#\[cfg\(\s*(?:test\s*|all\(\s*test\s*,[^\n]*\)\s*)\)\]/g;
  let out = "";
  let cursor = 0;
  for (;;) {
    testOnly.lastIndex = cursor;
    const match = testOnly.exec(source);
    if (!match) return out + source.slice(cursor);
    const start = match.index;
    out += source.slice(cursor, start);
    let index = testOnly.lastIndex;
    let depth = 0;
    let terminated = false;
    while (index < source.length) {
      const char = source[index];
      if (char === "{") {
        depth += 1;
      } else if (char === "}") {
        depth -= 1;
        if (depth === 0) {
          index += 1;
          terminated = true;
          break;
        }
      } else if (char === ";" && depth === 0) {
        index += 1;
        terminated = true;
        break;
      }
      index += 1;
    }
    if (!terminated) {
      // Unterminated item: keep the remainder untouched rather than guessing.
      return out + source.slice(start);
    }
    cursor = index;
  }
}

function writesControlPlane(source) {
  const production = productionSource(source);
  return (
    writePattern.test(production) ||
    activeModelPattern.test(production) ||
    entityMutationPattern.test(production)
  );
}

function constructsOwnerService(source) {
  return ownerServiceConstructorPattern.test(productionSource(source));
}

function isProductionSource(filePath) {
  const file = relative(filePath);
  return !file.includes("/tests/") &&
    !file.endsWith("/tests.rs") &&
    !/^(?:\s*\/\/[^\n]*\n)*\s*#!\[cfg\(test\)\]/.test(readTree(filePath, "utf8"));
}

try {
  const ownerManifest = readTree(ownerManifestPath, "utf8");
  const ownerContracts = readTree(ownerContractsPath, "utf8");
  const lifecycleOwner = readTree(lifecycleOwnerPath, "utf8");
  const transitionOwner = readTree(transitionOwnerPath, "utf8");
  const transitionStore = readTree(transitionStorePath, "utf8");
  const controlPlane = readTree(controlPlanePath, "utf8");
  const artifactAdmissionReverificationMigration = readTree(
    artifactAdmissionReverificationMigrationPath,
    "utf8",
  );
  const artifactDataOwner = readTree(artifactDataOwnerPath, "utf8");
  const artifactDataPurgeMigration = readTree(
    artifactDataPurgeMigrationPath,
    "utf8",
  );
  const moduleBuildOwner = readTree(moduleBuildOwnerPath, "utf8");
  const artifactDataExportMigration = readTree(
    artifactDataExportMigrationPath,
    "utf8",
  );
  const artifactBindingIdempotencyOwner = readTree(
    artifactBindingIdempotencyOwnerPath,
    "utf8",
  );
  const artifactBindingIdempotencyMigration = readTree(
    artifactBindingIdempotencyMigrationPath,
    "utf8",
  );
  const serverArtifactBinding = readTree(
    serverArtifactBindingPath,
    "utf8",
  );
  const artifactSettingsRecoveryOwner = readTree(
    artifactSettingsRecoveryOwnerPath,
    "utf8",
  );
  const serverGraphqlQueries = readTree(serverGraphqlQueriesPath, "utf8");
  const artifactDataSnapshotOwner = readTree(
    artifactDataSnapshotOwnerPath,
    "utf8",
  );
  const postPurgeRecoveryOwner = readTree(
    postPurgeRecoveryOwnerPath,
    "utf8",
  );
  const postPurgeRecoveryMigration = readTree(
    postPurgeRecoveryMigrationPath,
    "utf8",
  );
  const artifactSecretOwner = readTree(artifactSecretOwnerPath, "utf8");
  const artifactSecurityStateOwner = readTree(
    artifactSecurityStateOwnerPath,
    "utf8",
  );
  const staticPromotionOwner = readTree(
    staticPromotionOwnerPath,
    "utf8",
  );
  const staticDistributionBootstrapOwner = readTree(
    staticDistributionBootstrapOwnerPath,
    "utf8",
  );
  const staticDistributionReleaseOwner = readTree(
    staticDistributionReleaseOwnerPath,
    "utf8",
  );
  const staticDistributionRolloutOwner = readTree(
    staticDistributionRolloutOwnerPath,
    "utf8",
  );
  const staticDistributionOwner = readTree(
    staticDistributionOwnerPath,
    "utf8",
  );
  const artifactNodeReconciliationOwner = readTree(
    artifactNodeReconciliationOwnerPath,
    "utf8",
  );
  const operationsToolOwner = readTree(operationsToolOwnerPath, "utf8");
  const operationsToolMigration = readTree(
    operationsToolMigrationPath,
    "utf8",
  );
  const ociAdmissionOwner = readTree(ociAdmissionOwnerPath, "utf8");
  const externalPrebuiltIngressOwner = readTree(
    externalPrebuiltIngressOwnerPath,
    "utf8",
  );
  const admittedOciReleasesMigration = readTree(
    admittedOciReleasesMigrationPath,
    "utf8",
  );
  const lifecycleExecutor = readTree(lifecycleExecutorPath, "utf8");
  const effectivePolicyTransitionOwner = readTree(
    effectivePolicyTransitionOwnerPath,
    "utf8",
  );
  const staticLifecycleWriter = readTree(
    staticLifecycleWriterPath,
    "utf8",
  );
  const lifecycleWriterSource = staticLifecycleWriter;
  const recoverySource = readTree(recoveryPath, "utf8");
  const runtimeManifest = readTree(runtimeManifestPath, "utf8");
  const forbiddenDependencyViolations = forbiddenOwnerDependencies.filter(
    (dependency) =>
      new RegExp(`^${dependency.replaceAll("-", "\\-")}\\s*=`, "m").test(
        ownerManifest,
      ),
  );
  const forbiddenImportViolations = rustFiles(ownerRoot)
    .filter(isProductionSource)
    .filter((filePath) =>
      forbiddenOwnerImportPattern.test(readTree(filePath, "utf8")),
    )
    .map(relative);
  const productionSources = nonOwnerRoots
    .flatMap((directory) => rustFiles(directory))
    .filter(
      (filePath) => !relative(filePath).startsWith("apps/server/src/models/"),
    )
    .filter(isProductionSource);
  const writeViolations = productionSources
    .filter((filePath) => writesControlPlane(readTree(filePath, "utf8")))
    .map(relative);
  const constructionViolations = productionSources
    .filter((filePath) =>
      constructsOwnerService(readTree(filePath, "utf8")),
    )
    .map(relative);
  const directEventEnvelopeViolations = rustFiles(ownerRoot)
    .filter(isProductionSource)
    .filter((filePath) => !relative(filePath).includes("/migrations/"))
    .filter(
      (filePath) =>
        relative(filePath) !==
        "crates/modules/rustok-modules/src/infrastructure.rs",
    )
    .filter((filePath) =>
      directEventEnvelopePattern.test(readTree(filePath, "utf8")),
    )
    .map(relative);
  const adminBackendLogicViolations = rustFiles(adminModuleTransportRoot)
    .filter(isProductionSource)
    .filter((filePath) =>
      adminBackendLogicPattern.test(readTree(filePath, "utf8")),
    )
    .map(relative);

  if (forbiddenDependencyViolations.length > 0) {
    fail(
      `modules owner must remain independent from AI, product, commerce, MCP, and host/UI frameworks; dependencies found: ${forbiddenDependencyViolations.join(", ")}`,
    );
  }

  if (
    !ownerContracts.includes("pub struct ModuleCommandContext") ||
    !ownerContracts.includes("pub actor_id: Uuid,") ||
    !ownerContracts.includes("pub correlation_id: Uuid,") ||
    !ownerContracts.includes("pub idempotency_key: Uuid,") ||
    !ownerContracts.includes(
      "tenant_id.is_some_and(|tenant_id| tenant_id.is_nil())",
    )
  ) {
    fail(
      "module command context must use typed UUID evidence and reject a nil tenant identity; platform scope is represented only by an absent tenant_id",
    );
  }

  const promotionContextFields =
    staticPromotionOwner.match(/pub context: ModuleCommandContext,/g) ?? [];
  if (
    promotionContextFields.length !== 2 ||
    !staticPromotionOwner.includes("valid_platform_command_context") ||
    !staticPromotionOwner.includes("trace_id, correlation_id") ||
    !staticPromotionOwner.includes("event_envelope_for_command(")
  ) {
    fail(
      "static promotion commands must retain a platform-scoped ModuleCommandContext in their durable operation receipt and owner-created outbox events",
    );
  }

  const distributionReleaseContextFields =
    staticDistributionReleaseOwner.match(
      /pub context: ModuleCommandContext,/g,
    ) ?? [];
  if (
    distributionReleaseContextFields.length !== 2 ||
    !staticDistributionReleaseOwner.includes(
      "valid_platform_command_context",
    ) ||
    !staticDistributionReleaseOwner.includes("trace_id, correlation_id") ||
    !staticDistributionReleaseOwner.includes("event_envelope_for_command(") ||
    !staticDistributionReleaseOwner.includes('"admit", context, request_digest')
  ) {
    fail(
      "static distribution admission and revocation must retain platform-scoped ModuleCommandContext evidence in their shared durable receipt and owner-created outbox events",
    );
  }

  const distributionRolloutContextFields =
    staticDistributionRolloutOwner.match(
      /pub context: ModuleCommandContext,/g,
    ) ?? [];
  if (
    distributionRolloutContextFields.length !== 2 ||
    !staticDistributionRolloutOwner.includes(
      "command.context.tenant_id.is_some()",
    ) ||
    !staticDistributionRolloutOwner.includes(
      "trace_id, correlation_id, created_at",
    ) ||
    !staticDistributionRolloutOwner.includes("event_envelope_for_command(") ||
    !staticDistributionRolloutOwner.includes("revoke_rollouts_for_release(") ||
    !staticDistributionRolloutOwner.includes(
      "context: &ModuleCommandContext,",
    ) ||
    !staticDistributionRolloutOwner.includes(
      "infrastructure.event_envelope_for_command(\n                        context,",
    ) ||
    !staticDistributionRolloutOwner.includes(
      "release_revocation_preserves_command_context_in_derived_rollout_event",
    )
  ) {
    fail(
      "static distribution rollout, recovery, and revocation-derived events must retain platform-scoped ModuleCommandContext evidence in durable receipts and owner-created outbox events",
    );
  }

  if (
    !staticDistributionOwner.includes("pub context: ModuleCommandContext,") ||
    !staticDistributionOwner.includes("command.context.tenant_id.is_some()") ||
    !staticDistributionOwner.includes("trace_id, correlation_id, created_at") ||
    !staticDistributionOwner.includes("event_envelope_for_command(")
  ) {
    fail(
      "static distribution build commands must retain platform-scoped ModuleCommandContext evidence in their durable receipt and owner-created outbox event",
    );
  }

  const moduleBuildContract = readTree(path.join(root, "crates/modules/rustok-modules/ports/src/build_protocol.rs"), "utf8");
  const moduleBuildContextFields =
    moduleBuildContract.match(/pub context: ModuleCommandContext,/g) ?? [];
  const moduleBuildCommandEnvelopes =
    moduleBuildOwner.match(/event_envelope_for_command\(/g) ?? [];
  if (
    moduleBuildContextFields.length !== 1 ||
    moduleBuildCommandEnvelopes.length < 2 ||
    !moduleBuildOwner.includes(
      "let request_hash = build_request_hash(&request)?;",
    ) ||
    !moduleBuildOwner.includes(
      "build_events_retain_the_submitted_command_context",
    )
  ) {
    fail(
      "module build submission must bind the tenant-scoped ModuleCommandContext into its replay identity and both queued/completed owner-created outbox events",
    );
  }

  if (
    !staticLifecycleWriter.includes("context: &'a ModuleCommandContext,") ||
    !staticLifecycleWriter.includes("context: request.context.clone(),") ||
    !lifecycleExecutor.includes("pub context: ModuleCommandContext,") ||
    lifecycleExecutor.includes("requested_by: request.requested_by") ||
    !effectivePolicyTransitionOwner.includes(
      "context: &ModuleCommandContext,",
    ) ||
    !effectivePolicyTransitionOwner.includes(
      "event_envelope_for_command(\n                    context,",
    ) ||
    !effectivePolicyTransitionOwner.includes(
      "publisher_retains_the_command_context_in_the_transition_event",
    )
  ) {
    fail(
      "tenant lifecycle transitions must retain one tenant-scoped ModuleCommandContext through the journal and effective-policy outbox event",
    );
  }

  const artifactNodeReconciliationContextFields =
    artifactNodeReconciliationOwner.match(
      /pub context: ModuleCommandContext,/g,
    ) ?? [];
  if (
    artifactNodeReconciliationContextFields.length !== 1 ||
    !artifactNodeReconciliationOwner.includes(
      "valid_platform_command_context",
    ) ||
    !artifactNodeReconciliationOwner.includes(
      "trace_id, correlation_id, created_at",
    ) ||
    !artifactNodeReconciliationOwner.includes("event_envelope_for_command(") ||
    !artifactNodeReconciliationOwner.includes(
      "context: Option<&ModuleCommandContext>",
    )
  ) {
    fail(
      "artifact-node reconciliation requests must retain a platform-scoped ModuleCommandContext in durable receipts and owner-created outbox events while agent reports keep their bounded mTLS evidence path",
    );
  }

  const operationsToolStartCommand = operationsToolOwner.match(
    /pub struct StartOperationsToolMaintenanceCommand\s*\{(?<fields>[\s\S]*?)\n\}/,
  );
  const operationsToolRecoveryCommand = operationsToolOwner.match(
    /pub struct AuthorizeOperationsToolPredecessorRecoveryCommand\s*\{(?<fields>[\s\S]*?)\n\}/,
  );
  if (
    !operationsToolStartCommand?.groups?.fields.includes(
      "pub context: ModuleCommandContext,",
    ) ||
    !operationsToolRecoveryCommand?.groups?.fields.includes(
      "pub context: ModuleCommandContext,",
    ) ||
    operationsToolStartCommand.groups.fields.includes("pub actor_id:") ||
    operationsToolStartCommand.groups.fields.includes("pub idempotency_key:") ||
    !operationsToolOwner.includes("validate_start_maintenance_command(&command)?") ||
    !operationsToolOwner.includes("validate_recovery_command(&command)?") ||
    !operationsToolOwner.includes("let request_digest = crate::idempotency::semantic_request_digest(&command)") ||
    !operationsToolOwner.includes("load_start_replay(") ||
    !operationsToolOwner.includes("load_recovery_replay(") ||
    !operationsToolOwner.includes("ON CONFLICT DO NOTHING") ||
    !operationsToolOwner.includes("find_active_maintenance_operation(") ||
    !operationsToolOwner.includes("status = 'rolling_back'") ||
    !operationsToolOwner.includes("OperationsToolSupervisorObservationStatus") ||
    !operationsToolOwner.includes("expected_desired_digest") ||
    !operationsToolOwner.includes("validate_supervisor_report(&report)?") ||
    !operationsToolOwner.includes("SupervisorReportStale") ||
    !operationsToolOwner.includes("SupervisorReportDigestMismatch") ||
    !operationsToolOwner.includes("status = 'recovery_required'") ||
    !operationsToolOwner.includes(
      "status IN ('in_progress', 'rolling_back', 'recovery_required')",
    ) ||
    !operationsToolOwner.includes("context.tenant_id.is_none()") ||
    !operationsToolOwner.includes(
      "operation.context.actor_id != command.context.actor_id",
    ) ||
    !operationsToolMigration.includes(
      "request_digest TEXT NOT NULL CHECK (request_digest ~ '^sha256:[0-9a-f]{64}$')",
    ) ||
    !operationsToolMigration.includes(
      "request_digest TEXT NOT NULL CHECK (length(request_digest) = 71 AND substr(request_digest, 1, 7) = 'sha256:'",
    ) ||
    !operationsToolMigration.includes(
      "CREATE UNIQUE INDEX uq_operations_tool_active_fleet_maintenance",
    ) ||
    !operationsToolMigration.includes(
      "status IN ('in_progress', 'rolling_back', 'recovery_required')",
    )
  ) {
    fail(
      "operations-tool start and predecessor-recovery commands must use platform-scoped ModuleCommandContext evidence, exact durable replay, atomic assignment staging, and one active fleet maintenance fence; separately authenticated supervisor reports must bind the current desired digest, fail closed on stale or divergent evidence, and retain the fence through recovery_required",
    );
  }

  const ociAdmissionCommand = ociAdmissionOwner.match(
    /pub struct OciReleaseAdmissionCommand\s*\{(?<fields>[\s\S]*?)\n\}/,
  );
  const externalPrebuiltIngressCommand = externalPrebuiltIngressOwner.match(
    /pub struct ExternalPrebuiltIngressCommand\s*\{(?<fields>[\s\S]*?)\n\}/,
  );
  if (
    !ociAdmissionCommand?.groups?.fields.includes(
      "pub context: ModuleCommandContext,",
    ) ||
    !externalPrebuiltIngressCommand?.groups?.fields.includes(
      "pub context: ModuleCommandContext,",
    ) ||
    !ociAdmissionOwner.includes("#[serde(deny_unknown_fields)]") ||
    !externalPrebuiltIngressOwner.includes("#[serde(deny_unknown_fields)]") ||
    !ociAdmissionOwner.includes(
      "command.scope.matches_command_context(&command.context)",
    ) ||
    !externalPrebuiltIngressOwner.includes(
      "command.scope.matches_command_context(&command.context)",
    ) ||
    !ociAdmissionOwner.includes("let request_digest = command.semantic_request_digest()?") ||
    !externalPrebuiltIngressOwner.includes(
      "let request_digest = command.semantic_request_digest()?",
    ) ||
    !ociAdmissionOwner.includes("fn semantic_request_digest(&self)") ||
    !externalPrebuiltIngressOwner.includes("fn semantic_request_digest(&self)") ||
    !ociAdmissionOwner.includes("SELECT release_digest, request_digest") ||
    !externalPrebuiltIngressOwner.includes(
      "SELECT release_digest, request_digest",
    ) ||
    !admittedOciReleasesMigration.includes(
      "request_digest TEXT NOT NULL CHECK (request_digest ~ '^sha256:[0-9a-f]{64}$')",
    ) ||
    !admittedOciReleasesMigration.includes(
      "request_digest TEXT NOT NULL CHECK (length(request_digest) = 71 AND substr(request_digest, 1, 7) = 'sha256:'",
    )
  ) {
    fail(
      "OCI and external-prebuilt admission commands must validate scope-matched ModuleCommandContext, bind complete command facts into durable request digests, and reject changed idempotency evidence before returning an existing immutable release",
    );
  }

  const distributionBootstrapContextFields =
    staticDistributionBootstrapOwner.match(
      /pub context: ModuleCommandContext,/g,
    ) ?? [];
  if (
    distributionBootstrapContextFields.length !== 1 ||
    !staticDistributionBootstrapOwner.includes("context.tenant_id.is_some()") ||
    !staticDistributionBootstrapOwner.includes("trace_id, correlation_id") ||
    !staticDistributionBootstrapOwner.includes(
      "stored_context.actor_id != context.actor_id",
    )
  ) {
    fail(
      "static distribution bootstrap import must retain and replay a platform-scoped ModuleCommandContext in the shared durable receipt",
    );
  }

  const securityStateContextFields =
    artifactSecurityStateOwner.match(/pub context: ModuleCommandContext,/g) ??
    [];
  if (
    securityStateContextFields.length !== 1 ||
    !artifactSecurityStateOwner.includes("valid_platform_command_context") ||
    !artifactSecurityStateOwner.includes("trace_id, correlation_id") ||
    !artifactSecurityStateOwner.includes("event_envelope_for_command(")
  ) {
    fail(
      "global artifact security transitions must retain a platform-scoped ModuleCommandContext in their durable operation receipt and owner-created outbox event",
    );
  }

  const lifecycleContextFields =
    lifecycleOwner.match(/pub context: ModuleCommandContext,/g) ?? [];
  const commandEventEnvelopes =
    lifecycleOwner.match(/event_envelope_for_command\(/g) ?? [];
  if (
    lifecycleContextFields.length < 7 ||
    commandEventEnvelopes.length < 6 ||
    !lifecycleOwner.includes("context.tenant_id != scope_tenant_id")
  ) {
    fail(
      "artifact lifecycle commands must carry one scope-matched ModuleCommandContext through durable receipts and owner-created events",
    );
  }

  const reverificationCommand = lifecycleOwner.match(
    /pub struct ArtifactAdmissionReverificationCommand\s*\{(?<fields>[\s\S]*?)\n\}/,
  );
  if (
    !reverificationCommand?.groups?.fields.includes(
      "pub context: ModuleCommandContext,",
    ) ||
    !lifecycleOwner.includes(
      "validate_admission_reverification(&request, &self.trust_policy)?",
    ) ||
    !lifecycleOwner.includes(
      "admission_reverification_request_digest(&request, &self.trust_policy)?",
    ) ||
    !lifecycleOwner.includes(
      "event_envelope_for_command(\n                    &request.context,",
    ) ||
    !lifecycleOwner.includes("replay_admission_reverification(") ||
    !artifactAdmissionReverificationMigration.includes(
      "module_artifact_admission_reverification_operations",
    ) ||
    !artifactAdmissionReverificationMigration.includes(
      "trace_id TEXT NOT NULL",
    ) ||
    !artifactAdmissionReverificationMigration.includes(
      "correlation_id UUID NOT NULL",
    )
  ) {
    fail(
      "artifact admission reverification must retain a scope-matched ModuleCommandContext in a durable exact-replay receipt and its owner-created outbox event",
    );
  }

  const admissionCommand = lifecycleOwner.match(
    /pub struct ArtifactAdmissionCommand\s*\{(?<fields>[\s\S]*?)\n\}/,
  );
  if (
    !admissionCommand?.groups?.fields.includes(
      "pub context: ModuleCommandContext,",
    ) ||
    lifecycleOwner.includes(
      "pub actor_id: Uuid,\n    pub idempotency_key: Uuid,",
    ) ||
    !lifecycleOwner.includes(
      "admission command context tenant does not match installation scope",
    ) ||
    !lifecycleOwner.includes(
      "trace_id, correlation_id, request_digest, committed_at",
    ) ||
    !lifecycleOwner.includes(
      "event_envelope_for_command(\n                    &command.context,",
    )
  ) {
    fail(
      "artifact admission must retain one scope-matched ModuleCommandContext in its durable idempotency receipt and owner-created outbox event",
    );
  }

  const serverDataPurgeHost = readTree(
    path.join(root, "apps/server/src/services/artifact_purge_recovery_host.rs"), "utf8",
  );
  const purgeBodyStart = artifactDataOwner.indexOf("impl<A> SeaOrmArtifactDataPurgeService");
  const purgeBodyEnd = artifactDataOwner.indexOf("async fn find_artifact_data_purge_operation", purgeBodyStart);
  const purgeBody = artifactDataOwner.slice(purgeBodyStart, purgeBodyEnd);
  const authorityLock = purgeBody.indexOf(".lock_purge_authority_on(&transaction, &request)");
  const lifecycleLock = purgeBody.indexOf("lock_artifact_data_installation_on(");
  const replayAfterLock = purgeBody.indexOf("find_artifact_data_purge_operation(", lifecycleLock);
  const targetAfterReplay = purgeBody.indexOf("query_artifact_data_purge_target(", replayAfterLock);
  const policyOn = purgeBody.indexOf(".authorize_purge_on(", targetAfterReplay);
  const firstDelete = purgeBody.indexOf("DELETE FROM module_artifact_data_index_contracts");
  const finalAuthorityCheck = purgeBody.indexOf(".ensure_purge_authority_on(&transaction, &request, &authority)", firstDelete);
  const finalCommit = purgeBody.indexOf("transaction.commit()", finalAuthorityCheck);
  const purgePolicyCall = purgeBody.slice(policyOn, firstDelete).replace(/\s+/g, " ");
  const hostAuthorityLock = serverDataPurgeHost.slice(
    serverDataPurgeHost.indexOf("async fn lock_purge_authority_on("),
    serverDataPurgeHost.indexOf("async fn authorize_purge_on("),
  ).replace(/\s+/g, " ");
  const sharedHostAuthorityLock = serverDataPurgeHost.slice(
    serverDataPurgeHost.indexOf("async fn lock_modules_manage_on("),
    serverDataPurgeHost.indexOf("async fn ensure_modules_manage_on("),
  ).replace(/\s+/g, " ");
  if (
    !artifactDataOwner.includes("transaction: &DatabaseTransaction,") ||
    authorityLock < 0 || lifecycleLock < authorityLock || replayAfterLock < lifecycleLock ||
    targetAfterReplay < replayAfterLock || policyOn < targetAfterReplay ||
    firstDelete < policyOn || finalAuthorityCheck < firstDelete || finalCommit < finalAuthorityCheck ||
    !purgePolicyCall.includes(".authorize_purge_on( &transaction, &request, &locked_target.authorization, &authority,") ||
    purgeBody.includes("pre_authorization") ||
    purgeBody.includes(".authorize_purge(&request") ||
    !hostAuthorityLock.includes("transaction: &DatabaseTransaction,") ||
    !hostAuthorityLock.includes("lock_modules_manage_on(&self.0, transaction, &request.context)") ||
    !sharedHostAuthorityLock.includes(".lock( transaction, tenant_id, context.actor_id, None, &[Permission::MODULES_MANAGE],") ||
    !serverDataPurgeHost.includes("lock_modules_manage_on(&self.authority, transaction, command.context())") ||
    !serverDataPurgeHost.includes("ensure_modules_manage_on(&self.authority, transaction, command.context(), authority)") ||
    !serverDataPurgeHost.includes("ensure_modules_manage_on(&self.0, transaction, &request.context, authority)") ||
    !serverDataPurgeHost.includes(".ensure_deadline(transaction, authority)") ||
    serverDataPurgeHost.includes("&self.db")
  ) {
    fail("data purge must replay after lifecycle serialization before mutable target reads, and current host policy must use the same write transaction before deletion; production revocation and operational fences require separate evidence");
  }

  const settingsBegin = artifactSettingsRecoveryOwner.slice(
    artifactSettingsRecoveryOwner.indexOf("async fn begin_authorized("),
    artifactSettingsRecoveryOwner.indexOf("async fn commit_authorized("),
  ).replace(/\s+/g, " ");
  const settingsCommit = artifactSettingsRecoveryOwner.slice(
    artifactSettingsRecoveryOwner.indexOf("async fn commit_authorized("),
    artifactSettingsRecoveryOwner.indexOf("pub async fn create_recovery_point("),
  ).replace(/\s+/g, " ");
  if (
    !settingsBegin.includes("begin_fenced_transaction(&self.db)") ||
    !settingsBegin.includes(".lock_command_on(&transaction, command)") ||
    !settingsBegin.includes(".authorize_command_on(&transaction, command)") ||
    !settingsCommit.includes(".ensure_command_on(&transaction, command)") ||
    !settingsCommit.includes(".ensure_command_on(&transaction, command, authority)") ||
    !settingsCommit.includes("transaction.commit()") ||
    !artifactSettingsRecoveryOwner.includes("FOR UPDATE OF installation, admission")
  ) {
    fail("settings recovery must use transaction-bound independent command policy and credential authority before receipt replay and commit");
  }

  const purgeRequest = artifactDataOwner.match(
    /pub struct ArtifactDataPurgeRequest\s*\{(?<fields>[\s\S]*?)\n\}/,
  );
  if (
    !purgeRequest?.groups?.fields.includes(
      "pub context: ModuleCommandContext,",
    ) ||
    !purgeRequest.groups.fields.includes("pub installation_id: Uuid,") ||
    purgeRequest.groups.fields.includes("pub scope: ArtifactDataScope,") ||
    !artifactDataOwner.includes("load_artifact_data_purge_target(") ||
    !artifactDataOwner.includes(
      "ensure_artifact_data_purge_target_is_retired",
    ) ||
    !artifactDataOwner.includes("find_artifact_data_purge_operation(") ||
    !artifactDataOwner.includes("installation_id, data_owner_id, namespace_instance_id") ||
    !artifactDataOwner.includes("pub data_owner_id: Uuid,") ||
    !artifactDataOwner.includes("pub namespace_instance_id: Uuid,") ||
    !artifactDataOwner.includes("pub data_contract_digest: String,") ||
    !artifactDataOwner.includes("resolve_serving_artifact_data_scope") ||
    !artifactDataOwner.includes("reference.namespace_instance_id = {}") ||
    !artifactDataPurgeMigration.includes("installation_id UUID NOT NULL") ||
    !artifactDataPurgeMigration.includes("installation_id TEXT NOT NULL") ||
    !artifactDataPurgeMigration.includes(
      "PRIMARY KEY (tenant_id, installation_id, idempotency_key)",
    ) ||
    !serverGraphqlQueries.includes(".artifact_data_purge_preview()") ||
    !serverGraphqlQueries.includes(".artifact_settings_purge_preview()") ||
    serverGraphqlQueries.includes("module_artifact_data_records") ||
    serverGraphqlQueries.includes("FROM module_artifact_data_namespaces") ||
    serverGraphqlQueries.includes(
      "FROM module_artifact_settings_recovery_points",
    ) ||
    !artifactSettingsRecoveryOwner.includes(
      "ArtifactSettingsPurgePreviewService",
    ) ||
    !artifactDataOwner.includes("ArtifactDataPurgePreviewService") ||
    !artifactDataOwner.includes("event_envelope_for_command(")
  ) {
    fail(
      "artifact purge previews must use owner read projections; data purge must derive its namespace from an exact retired installation, bind durable replay to that installation, and retain command-context outbox evidence",
    );
  }

  const exportRequest = artifactDataOwner.match(
    /pub struct ArtifactDataExportRequest\s*\{(?<fields>[\s\S]*?)\n\}/,
  );
  if (
    !exportRequest?.groups?.fields.includes(
      "pub context: ModuleCommandContext,",
    ) ||
    !artifactDataOwner.includes(
      "request.context.tenant_id != Some(request.scope.tenant_id)",
    ) ||
    !artifactDataOwner.includes(
      "actor_id, trace_id, correlation_id, idempotency_key",
    ) ||
    !artifactDataOwner.includes(
      "event_envelope_for_command(\n                    &request.context,",
    ) ||
    !artifactDataExportMigration.includes("trace_id TEXT NOT NULL") ||
    !artifactDataExportMigration.includes("correlation_id UUID NOT NULL") ||
    !artifactDataExportMigration.includes("idempotency_key UUID NOT NULL")
  ) {
    fail(
      "dynamic artifact data export must preserve a tenant-matched ModuleCommandContext in its durable audit row and owner-created outbox event",
    );
  }

  const bindingIdempotencyRequest = artifactBindingIdempotencyOwner.match(
    /pub struct ArtifactBindingIdempotencyRequest\s*\{(?<fields>[\s\S]*?)\n\}/,
  );
  if (
    !bindingIdempotencyRequest?.groups?.fields.includes(
      "pub context: ModuleCommandContext,",
    ) ||
    !artifactBindingIdempotencyOwner.includes(
      "stored_digest != request.request_digest",
    ) ||
    !artifactBindingIdempotencyMigration.includes(
      "idempotency_key UUID NOT NULL",
    ) ||
    !artifactBindingIdempotencyMigration.includes("trace_id TEXT NOT NULL") ||
    !artifactBindingIdempotencyMigration.includes(
      "correlation_id UUID NOT NULL",
    ) ||
    !serverArtifactBinding.includes("artifact_binding_command_context") ||
    !serverArtifactBinding.includes("idempotency_key: Option<Uuid>")
  ) {
    fail(
      "routed artifact binding idempotency must retain a tenant-matched ModuleCommandContext in its durable replay receipt and server adapter",
    );
  }

  const settingsRecoveryContextFields =
    artifactSettingsRecoveryOwner.match(
      /pub context: ModuleCommandContext,/g,
    ) ?? [];
  const settingsRecoveryEventEnvelopes =
    artifactSettingsRecoveryOwner.match(/event_envelope_for_command\(/g) ?? [];
  if (
    settingsRecoveryContextFields.length < 7 ||
    settingsRecoveryEventEnvelopes.length < 7 ||
    !artifactSettingsRecoveryOwner.includes(
      "valid_command_context(request.tenant_id, &request.context)",
    ) ||
    !artifactSettingsRecoveryOwner.includes(
      "trace_id, correlation_id, idempotency_key",
    ) ||
    !artifactSettingsRecoveryOwner.includes(
      "settings_recovery_collection_work_in",
    )
  ) {
    fail(
      "artifact settings recovery commands must retain tenant-matched ModuleCommandContext evidence in every receipt and preserve it when collection work resumes",
    );
  }

  const snapshotContextFields =
    artifactDataSnapshotOwner.match(/pub context: ModuleCommandContext,/g) ??
    [];
  const snapshotEventEnvelopes =
    artifactDataSnapshotOwner.match(/event_envelope_for_command\(/g) ?? [];
  if (
    snapshotContextFields.length < 4 ||
    snapshotEventEnvelopes.length < 4 ||
    !artifactDataSnapshotOwner.includes("valid_command_context") ||
    !artifactDataSnapshotOwner.includes("command_context_from_row") ||
    !artifactDataSnapshotOwner.includes('uuid_from_row(row, "correlation_id", backend)?') ||
    !artifactDataSnapshotOwner.includes('uuid_from_row(row, "idempotency_key", backend)?') ||
    !artifactDataSnapshotOwner.includes('.try_get("", "trace_id")')
  ) {
    fail(
      "artifact data snapshot commands must preserve tenant-matched ModuleCommandContext evidence across staging, receipts, and resumable collection work",
    );
  }

  if (
    !postPurgeRecoveryOwner.includes("pub context: ModuleCommandContext,") ||
    !postPurgeRecoveryOwner.includes("validate_context(&request.context, &request.reason)") ||
    !postPurgeRecoveryOwner.includes(
      "crate::idempotency::semantic_request_digest(&request)",
    ) ||
    !postPurgeRecoveryOwner.includes("stored_request_digest != request_digest") ||
    !postPurgeRecoveryOwner.includes("ArtifactDataRestoreRequest") ||
    !postPurgeRecoveryOwner.includes("namespace_instance_id: Uuid") ||
    !postPurgeRecoveryOwner.includes("module_artifact_data_owner_references") ||
    !postPurgeRecoveryOwner.includes("load_retired_artifact_data_authorization_on") ||
    !postPurgeRecoveryOwner.includes("lock_artifact_data_installation_on") ||
    !postPurgeRecoveryOwner.includes("authorize_cutover_on") ||
    !postPurgeRecoveryOwner.includes("verify_restored_rows_in") ||
    !postPurgeRecoveryOwner.includes("terminal_cutover_replay") ||
    !postPurgeRecoveryOwner.includes("ensure_recovery_hold_on") ||
    !postPurgeRecoveryOwner.includes("module_artifact_data_purge_operations") ||
    /SET\s+purged_at\s*=\s*NULL/i.test(postPurgeRecoveryOwner) ||
    /pub\s+(?:module_slug|data_contract_revision):/.test(postPurgeRecoveryOwner) ||
    !postPurgeRecoveryMigration.includes("UNIQUE (tenant_id, installation_id, idempotency_key)") ||
    !postPurgeRecoveryMigration.includes("cutover_request_digest TEXT NULL") ||
    !postPurgeRecoveryMigration.includes("source_namespace_instance_id UUID NOT NULL") ||
    !postPurgeRecoveryMigration.includes("source_namespace_instance_id TEXT NOT NULL")
  ) {
    fail(
      "canonical post-purge recovery must derive retired-installation authority, perform real restore and content verification, retain source holds, and require independently authorized exact owner-reference CAS/replay without clearing tombstones; host/fleet evidence remains a separate gate",
    );
  }

  const secretBindingContextFields =
    artifactSecretOwner.match(/pub context: ModuleCommandContext,/g) ?? [];
  if (
    secretBindingContextFields.length !== 1 ||
    !artifactSecretOwner.includes(
      "valid_command_context(request.scope.capability.tenant_id, &request.context)",
    ) ||
    !artifactSecretOwner.includes("command_context_from_receipt_row") ||
    !artifactSecretOwner.includes(
      "trace_id, correlation_id, idempotency_key",
    ) ||
    !artifactSecretOwner.includes("event_envelope_for_command(")
  ) {
    fail(
      "artifact secret binding must retain a tenant-matched ModuleCommandContext in its operation receipt and owner-created outbox event",
    );
  }

  // Supplemental source boundaries; stateless/owner-isolation behavior needs
  // the owner's runtime tests, and these checks do not attest host fences.
  const secretBindingMigration = readTree(path.join(ownerRoot,
    "migrations/m20260716_000014_artifact_secret_bindings.rs"), "utf8");
  const compactSecretOwner = artifactSecretOwner.replace(/\s+/g, "");
  if (/\bArtifactDataScope\b|\bartifact_data_scope_for_execution\b|\bdata_contract_revision\b/.test(artifactSecretOwner)
      || /\bmodule_slug\b|\bdata_contract_revision\b/.test(secretBindingMigration)
      || !artifactSecretOwner.includes("pub capability: ArtifactCapabilityScope,")
      || !compactSecretOwner.includes("installation.secret_instance_id")
      || !artifactSecretOwner.includes("stored_digest != request_digest")
      || !artifactSecretOwner.includes("request.handle.secret_instance_id != request.scope.secret_instance_id")
      || !secretBindingMigration.includes("PRIMARY KEY (tenant_id, data_owner_id, secret_instance_id, reference_name)")
      || !secretBindingMigration.includes("secret binding receipts are immutable")) {
    fail("secret scope/catalog/receipts must use independent owner-backed instance identity and full-request replay without data-scope or slug/revision paths");
  }

  if (forbiddenImportViolations.length > 0) {
    fail(
      `modules owner source must not import AI, product, commerce, MCP, or host/UI frameworks; found: ${forbiddenImportViolations.join(", ")}`,
    );
  }

  if (
    /rustok-api\s*=\s*\{[^}]*features\s*=\s*\[[^\]]*"server"/s.test(
      runtimeManifest,
    )
  ) {
    fail(
      "neutral rustok-runtime must not enable rustok-api/server and pull host GraphQL/HTTP frameworks into rustok-modules",
    );
  }

  if (writeViolations.length > 0) {
    fail(
      `control-plane writes must be owner-owned; found: ${writeViolations.join(", ")}`,
    );
  }

  if (constructionViolations.length > 0) {
    fail(
      `control-plane services must be obtained through ModuleControlPlane; found: ${constructionViolations.join(", ")}`,
    );
  }

  if (directEventEnvelopeViolations.length > 0) {
    fail(
      `control-plane events must use injected identity, time, tenant, and actor metadata; found: ${directEventEnvelopeViolations.join(", ")}`,
    );
  }

  if (adminBackendLogicViolations.length > 0) {
    fail(
      `admin module transport must remain an owner-backed adapter without SQL, filesystem, hashing, dependency, or build logic; found: ${adminBackendLogicViolations.join(", ")}`,
    );
  }

  const registryValidationWorkerManifest = readTree(
    registryValidationWorkerManifestPath,
    "utf8",
  );
  const registryValidationWorkerMain = readTree(
    registryValidationWorkerMainPath,
    "utf8",
  );
  const registryValidationWorkerLibrary = readTree(
    registryValidationWorkerLibraryPath,
    "utf8",
  );
  const staticDistributionWorkerManifest = readTree(
    staticDistributionWorkerManifestPath,
    "utf8",
  );
  const staticDistributionWorkerOwnerTypeViolations = rustFiles(
    staticDistributionWorkerRoot,
  )
    .filter(isProductionSource)
    .filter((filePath) =>
      staticDistributionWorkerOwnerTypePattern.test(
        readTree(filePath, "utf8"),
      ),
    )
    .map(relative);
  const publicationEvidence = readTree(publicationEvidencePath, "utf8");
  const serverLifecycleSource = readTree(serverLifecyclePath, "utf8");
  if (
    !lifecycleExecutor.includes("pub(crate) async fn execute_module_toggle(") ||
    !lifecycleExecutor.includes("pub(crate) struct ModuleLifecycleToggleRequest") ||
    lifecycleExecutor.includes("pub async fn execute_module_toggle(") ||
    lifecycleExecutor.includes("pub struct ModuleLifecycleToggleRequest")
  ) {
    fail("the raw lifecycle executor and host-composed request must remain owner-private");
  }
  const lifecycleHeartbeat = read("crates/modules/rustok-modules/src/claim_heartbeat.rs")
    .split("pub(crate) async fn dispatch_lifecycle_with_claim_heartbeat(")[1]
    ?.replace(/\s+/g, "").replace(/,\)/g, ")") ?? "";
  const renewal = "renew_lifecycle_claim(db,tenant_id,module_slug,expected_revision,idempotency_key).await?";
  const firstRenewal = lifecycleHeartbeat.indexOf(renewal);
  const hookDispatch = lifecycleHeartbeat.indexOf("dispatcher.dispatch_lifecycle(");
  const heartbeatRelease = lifecycleHeartbeat.indexOf("drop(heartbeat);");
  const lastRenewal = lifecycleHeartbeat.indexOf(renewal, heartbeatRelease);
  if (
    firstRenewal < 0 || hookDispatch <= firstRenewal ||
    heartbeatRelease <= hookDispatch || lastRenewal <= heartbeatRelease
  ) {
    fail("lifecycle hook dispatch must check claim ownership before and after the hook");
  }
  const lifecycleJournal = readTree(staticLifecycleJournalPath, "utf8");
  for (const name of [
    "record_idempotent", "replay_idempotent", "replay_idempotent_command",
    "record", "discard_validated", "mark_running",
    "mark_committed_hook_pending", "mark_committed", "mark_committed_with_result",
    "mark_committed_hook_failed", "resolve_post_hook_failure", "mark_failed",
  ]) {
    if (!lifecycleJournal.includes(`pub(crate) async fn ${name}<`) ||
        lifecycleJournal.includes(`pub async fn ${name}<`)) {
      fail(`lifecycle journal mutation ${name} must remain owner-private`);
    }
  }
  for (const name of [
    "record_idempotent", "record", "mark_running", "mark_committed_hook_pending",
    "mark_committed", "mark_committed_with_result", "mark_committed_hook_failed",
    "resolve_post_hook_failure", "mark_failed",
  ]) {
    if (!lifecycleJournal.includes(`#[cfg(feature = "test-support")]\n    pub async fn ${name}_for_test<`)) {
      fail(`lifecycle journal fixture ${name} must be gated by test-support`);
    }
  }
  // The transition fence moved into the owner: the lifecycle executor rejects a
  // toggle while an unresolved checkpoint exists, and the lifecycle writer rejects
  // settings writes during an unresolved rollout. The host must not query the
  // transition checkpoint store itself.
  if (
    serverLifecycleSource.includes("TransitionCheckpointStore") ||
    !lifecycleExecutor.includes(
      "list_active_checkpoints_for_slug_and_tenant_or_platform(",
    ) ||
    !lifecycleExecutor.includes(
      "an unresolved module release transition blocks lifecycle changes",
    ) ||
    !lifecycleExecutor.includes("lifecycle_transition_fence::claim(") ||
    !read("crates/modules/rustok-modules/src/lifecycle_transition_fence.rs").includes(
      "resolve_active_many_in_transaction(",
    ) ||
    !read("crates/modules/rustok-modules/src/lifecycle_transition_fence.rs").includes(
      "ensure_artifact_selection_visibility(&tx)",
    ) ||
    !read("crates/modules/rustok-modules/src/recovery.rs").includes(
      "lifecycle_transition_fence::claim(",
    ) ||
    !read("crates/modules/rustok-modules/src/recovery.rs").includes(
      '"hook_identity_and_quiescence_unverified"',
    ) ||
    !read("crates/modules/rustok-modules/src/recovery.rs").includes("let retryable = false;") ||
    !lifecycleExecutor.includes("if let Some(source_id) = request.recovery_source_id") ||
    !lifecycleExecutor.includes("if !source.retryable") ||
    !lifecycleWriterSource.includes("if !plan.retryable") ||
    !transitionOwner.includes("lifecycle_transition_fence::has_journal_claim(") ||
    !readTree(lifecycleOwnerPath).includes("lifecycle_transition_fence::has_journal_claim(") ||
    !lifecycleWriterSource.includes("reject_unverifiable_rollout_settings_write") ||
    !read("crates/modules/rustok-modules/src/settings_transition_fence.rs").includes(
      "settings cannot be changed during an unresolved module transition",
    ) ||
    !lifecycleWriterSource.includes("settings_transition_fence::lock_and_check_at(") ||
    !read("crates/modules/rustok-modules/src/static_settings_localization.rs").includes(
      "settings_transition_fence::lock_and_check_at(",
    ) ||
    !read("crates/modules/rustok-modules/src/static_settings_source_locale.rs").includes(
      "settings_transition_fence::lock_and_check_at(",
    ) ||
    !read("crates/modules/rustok-modules/src/settings_transition_fence.rs").includes(
      "distribution_rollout::check_settings_write(transaction, rollout_revision)",
    ) ||
    !read("crates/modules/rustok-modules/src/distribution_rollout.rs").includes(
      'read_rollout_state(transaction, " FOR SHARE")',
    ) ||
    !lifecycleWriterSource.includes("ArchivedSchema::digest_from_operation(operation)") ||
    !lifecycleWriterSource.includes("prepared.schema.operation()") ||
    !lifecycleWriterSource.includes("prepared.map(|prepared| prepared.schema.digest())") ||
    !lifecycleExecutor.includes("settings_for_enablement(") ||
    !lifecycleExecutor.includes("Some(schema.digest())") ||
    !readTree(staticLifecycleJournalPath).includes("settings_schema_digest = {6}") ||
    !lifecycleWriterSource.includes("idempotency::observe_receipt(") ||
    !serverLifecycleSource.includes(
      "update_prepared_static_settings(",
    ) ||
    !transitionStore.includes("pub(crate) async fn save_checkpoint<") ||
    (transitionStore.match(/ensure_checkpoint_fence_visibility\(db\)\.await\?/g) || []).length !== 2 ||
    !transitionStore.includes("row_security_active('module_transition_checkpoints'::regclass)") ||
    !transitionStore.includes("FROM (SELECT count(*) FROM module_transition_checkpoints WHERE FALSE)") ||
    !readTree(staticLifecycleJournalPath).includes("pub(crate) async fn claim<") ||
    !readTree(staticLifecycleJournalPath).includes("pub(crate) async fn persist_settings<") ||
    !transitionOwner.includes("pub async fn active_checkpoint_for_module(") ||
    !transitionOwner.includes(
      "pub async fn active_observing_checkpoint_for_module(",
    ) ||
    !transitionOwner.includes(
      "list_active_checkpoints_for_tenant(&self.db, tenant_id)",
    ) ||
    !transitionOwner.includes("pub async fn finalize(") ||
    !transitionOwner.includes("expected_revision") ||
    !transitionOwner.includes("idempotency_key") ||
    !transitionStore.includes("WHERE operation_id = {} AND revision = {}") ||
    !controlPlane.includes(
      "pub fn transitions(&self) -> SeaOrmModuleTransitionService",
    )
  ) {
    fail(
      "module transition reads and writes must remain tenant-scoped, revision-guarded owner operations obtained through ModuleControlPlane",
    );
  }
  const transitionBoundarySource = [
    read("apps/server/src/graphql/mutations.rs"),
    read("apps/server/src/graphql/queries.rs"),
    read("apps/server/src/graphql/transition_lifecycle.rs"),
    read("apps/admin/src/features/modules/transport/client.rs"),
    read("apps/admin/src/features/modules/transport/native_server_adapter.rs"),
    read("apps/admin/src/features/modules/transport/types.rs"),
    read("crates/libs/rustok-api/src/module_transition.rs"),
    read(
      "apps/admin/src/features/modules/components/transition_control_card.rs",
    ),
    read("apps/next-admin/src/shared/api/modules.ts"),
    read(
      "apps/next-admin/src/features/modules/components/transition-control-card.tsx",
    ),
  ].join("\n");
  if (
    /triggerModuleRecovery|trigger_module_recovery|ModuleTransitionRecoveryCommand/.test(
      transitionBoundarySource,
    ) ||
    !transitionBoundarySource.includes("finalizeModuleTransition") ||
    !transitionBoundarySource.includes("expectedRevision") ||
    !transitionBoundarySource.includes("idempotencyKey") ||
    !transitionBoundarySource.includes("ModuleTransitionCheckpointView") ||
    !transitionBoundarySource.includes("ModuleRetentionHoldView") ||
    !transitionBoundarySource.includes("module_transition_checkpoint_native") ||
    /(?:finalize_module_transition_native|rollback_tenant_artifact_native|rollback_module_transition_native)/.test(transitionBoundarySource) ||
    !/async fn finalize_module_transition[\s\S]*?\.authorized_artifact_transitions\(authority\)[\s\S]*?\.finalize\(/.test(read("apps/server/src/graphql/mutations.rs")) ||
    !/pub async fn finalize_module_transition[\s\S]*?request\([\s\S]*?FINALIZE_TRANSITION_MUTATION/.test(read("apps/admin/src/features/modules/transport/client.rs")) ||
    /pub\s+(?:struct|enum)\s+(?:ModuleTransitionCheckpoint|ModuleTransitionState|RetentionHold)\b/.test(
      read("apps/admin/src/features/modules/transport/types.rs"),
    )
  ) {
    fail(
      "module transition transports must expose only the real revision-guarded, idempotent owner finalization command over canonical DTOs",
    );
  }
  const lifecycleRecoveryBoundarySource = [
    read("crates/modules/rustok-modules/src/recovery.rs"),
    read("crates/libs/rustok-api/src/module_lifecycle.rs"),
    read("apps/server/src/graphql/types.rs"),
    read("apps/server/src/graphql/queries.rs"),
    read("apps/server/src/services/platform_composition.rs"),
    read("apps/server/src/graphql/mutations.rs"),
    read("apps/admin/src/entities/module/model.rs"),
  ].join("\n");
  if (
    !lifecycleRecoveryBoundarySource.includes(
      "ModuleOperationRecoveryPlanView",
    ) ||
    /pub\s+struct\s+ModuleOperationRecoveryPlan\b/.test(
      read("apps/admin/src/entities/module/model.rs"),
    )
  ) {
    fail(
      "static lifecycle recovery must use the owner-issued canonical DTO instead of an Admin-local recovery plan shape",
    );
  }
  const staticLifecycleViewBoundarySource = [
    read("crates/modules/rustok-modules/src/lifecycle_writer.rs"),
    read("crates/libs/rustok-api/src/module_lifecycle.rs"),
    read("apps/server/src/services/effective_module_policy.rs"),
    read("apps/server/src/graphql/queries.rs"),
    read("apps/server/src/graphql/types.rs"),
    read("apps/admin/src/entities/module/model.rs"),
    read("apps/admin/src/features/modules/transport/native_server_adapter.rs"),
  ].join("\n");
  if (
    !staticLifecycleViewBoundarySource.includes("StaticTenantModuleView") ||
    /pub\s+struct\s+(?:TenantModule|ToggleModuleResult)\b/.test(
      read("apps/admin/src/entities/module/model.rs"),
    )
  ) {
    fail(
      "static lifecycle reads and Admin mutation results must share the owner-issued StaticTenantModuleView contract",
    );
  }
  const compositionSnapshotBoundarySource = [
    read("crates/modules/rustok-modules/src/composition.rs"),
    read("crates/libs/rustok-api/src/module_composition.rs"),
    read("apps/server/src/graphql/types.rs"),
    read("apps/server/src/graphql/queries.rs"),
    read("apps/admin/src/entities/module/model.rs"),
  ].join("\n");
  if (
    !compositionSnapshotBoundarySource.includes("ModuleCompositionSnapshotView") ||
    /pub\s+struct\s+ModuleCompositionSnapshot\b/.test(
      read("apps/admin/src/entities/module/model.rs"),
    )
  ) {
    fail(
      "static composition revision must use the owner-issued ModuleCompositionSnapshotView contract",
    );
  }
  const installedModuleViewBoundarySource = [
    read("crates/libs/rustok-api/src/module_composition.rs"),
    read("crates/modules/rustok-modules/src/composition.rs"),
    read("apps/server/src/services/platform_composition.rs"),
    read("apps/server/src/services/app_router.rs"),
    read("apps/server/src/graphql/types.rs"),
    read("apps/server/src/graphql/queries.rs"),
    read("apps/admin/src/entities/module/model.rs"),
    read("apps/admin/src/features/modules/transport/native_server_adapter.rs"),
  ].join("\n");
  const adminModuleModelSource = read("apps/admin/src/entities/module/model.rs");
  const nativeModuleTransportSource = read(
    "apps/admin/src/features/modules/transport/native_server_adapter.rs",
  );
  const moduleRegistryNativeStart = nativeModuleTransportSource.indexOf(
    "pub async fn list_module_registry_native",
  );
  const moduleRegistryNativeEnd = nativeModuleTransportSource.indexOf(
    '#[server(prefix = "/api/fn", endpoint = "admin/installed-modules")]',
    moduleRegistryNativeStart,
  );
  const moduleRegistryNativeSource =
    moduleRegistryNativeStart === -1 || moduleRegistryNativeEnd === -1
      ? ""
      : nativeModuleTransportSource.slice(
          moduleRegistryNativeStart,
          moduleRegistryNativeEnd,
        );
  const tenantModulesNativeStart = nativeModuleTransportSource.indexOf(
    "pub async fn list_tenant_modules_native",
  );
  const tenantModulesNativeEnd = nativeModuleTransportSource.indexOf(
    '#[server(prefix = "/api/fn", endpoint = "admin/marketplace")]',
    tenantModulesNativeStart,
  );
  const tenantModulesNativeSource =
    tenantModulesNativeStart === -1 || tenantModulesNativeEnd === -1
      ? ""
      : nativeModuleTransportSource.slice(
          tenantModulesNativeStart,
          tenantModulesNativeEnd,
        );
  const installedModulesNativeStart = nativeModuleTransportSource.indexOf(
    "pub async fn list_installed_modules_native",
  );
  const installedModulesNativeEnd = nativeModuleTransportSource.indexOf(
    '#[server(prefix = "/api/fn", endpoint = "admin/list-tenant-modules")]',
    installedModulesNativeStart,
  );
  const installedModulesNativeSource =
    installedModulesNativeStart === -1 || installedModulesNativeEnd === -1
      ? ""
      : nativeModuleTransportSource.slice(
          installedModulesNativeStart,
          installedModulesNativeEnd,
        );
  const graphqlTypesSource = read("apps/server/src/graphql/types.rs");
  const installedModuleDefinitionStart = graphqlTypesSource.indexOf(
    "pub struct InstalledModule {",
  );
  const installedModuleDefinitionEnd = graphqlTypesSource.indexOf(
    "\n}",
    installedModuleDefinitionStart,
  );
  const installedModuleDefinition =
    installedModuleDefinitionStart === -1 || installedModuleDefinitionEnd === -1
      ? ""
      : graphqlTypesSource.slice(
          installedModuleDefinitionStart,
          installedModuleDefinitionEnd,
        );
  if (
    !installedModuleViewBoundarySource.includes("StaticInstalledModuleView") ||
    !installedModuleViewBoundarySource.includes("StaticInstalledModuleReader") ||
    !installedModuleViewBoundarySource.includes(
      "ServerStaticInstalledModuleReader",
    ) ||
    !installedModuleViewBoundarySource.includes(
      ".with_shared_value(static_installed_module_reader)",
    ) ||
    !installedModuleViewBoundarySource.includes(
      "SharedStaticInstalledModuleReader",
    ) ||
    !installedModuleViewBoundarySource.includes(
      "impl From<StaticInstalledModuleView> for InstalledModule",
    ) ||
    !adminModuleModelSource.includes(
      "pub use rustok_api::StaticInstalledModuleView as InstalledModule;",
    ) ||
    /pub\s+struct\s+InstalledModule\b/.test(adminModuleModelSource) ||
    !installedModulesNativeSource.includes("static_installed_modules_native") ||
    /\bactive_runtime_platform_snapshot\b|\bmanifest\.modules\b|\bManifestManager\b|\bInstalledModule\s*\{/.test(
      installedModulesNativeSource,
    ) ||
    /\b(?:git|rev|path)\b/.test(installedModuleDefinition)
  ) {
    fail(
      "installed-module reads must use one browser-safe static composition view through the host-composed reader, without Admin manifest decoding or private manifest locators in GraphQL",
    );
  }
  const staticLifecycleReaderBoundarySource = [
    read("crates/modules/rustok-modules/src/lifecycle_writer.rs"),
    read("apps/server/src/services/effective_module_policy.rs"),
    read("apps/server/src/services/app_router.rs"),
    nativeModuleTransportSource,
  ].join("\n");
  if (
    !staticLifecycleReaderBoundarySource.includes("StaticModuleLifecycleReader") ||
    !staticLifecycleReaderBoundarySource.includes(
      "ServerStaticModuleLifecycleReader",
    ) ||
    !staticLifecycleReaderBoundarySource.includes(
      ".with_shared_value(static_module_lifecycle_reader)",
    ) ||
    !staticLifecycleReaderBoundarySource.includes(
      "SharedStaticModuleLifecycleReader",
    ) ||
    !tenantModulesNativeSource.includes("static_tenant_module_views_native") ||
    /\b(?:ModuleControlPlane::new|active_runtime_platform_snapshot|static_lifecycle_snapshots)\b|\.lifecycle\(/.test(
      tenantModulesNativeSource,
    ) ||
    /\b(?:RuntimePlatformSnapshot|RuntimeModulesManifest)\b/.test(
      nativeModuleTransportSource,
    ) ||
    fs.existsSync(
      path.join(
        root,
        "apps/admin/src/features/modules/transport/manifest.rs",
      ),
    )
  ) {
    fail(
      "static lifecycle reads must use the host-composed active-policy reader, fail closed on missing revisions, and never rebuild lifecycle state from an Admin manifest projection",
    );
  }
  const graphqlQueriesSource = read("apps/server/src/graphql/queries.rs");
  const moduleRegistryGraphqlStart = graphqlQueriesSource.indexOf(
    "async fn module_registry(",
  );
  const moduleRegistryGraphqlEnd = graphqlQueriesSource.indexOf(
    "async fn tenant_modules(",
    moduleRegistryGraphqlStart,
  );
  const moduleRegistryGraphqlSource =
    moduleRegistryGraphqlStart === -1 || moduleRegistryGraphqlEnd === -1
      ? ""
      : graphqlQueriesSource.slice(
          moduleRegistryGraphqlStart,
          moduleRegistryGraphqlEnd,
        );
  const staticModuleRegistryViewBoundarySource = [
    read("crates/libs/rustok-api/src/module_registry_contract.rs"),
    read("crates/modules/rustok-modules/src/composition.rs"),
    read("apps/server/src/services/static_module_registry.rs"),
    read("apps/server/src/services/app_router.rs"),
    read("apps/server/src/services/graphql_schema.rs"),
    read("apps/server/src/graphql/schema.rs"),
    graphqlQueriesSource,
    read("apps/server/src/graphql/types.rs"),
    adminModuleModelSource,
    read("apps/admin/src/features/modules/transport/types.rs"),
    nativeModuleTransportSource,
  ].join("\n");
  const adminBuildSource = read("apps/admin/build.rs");
  const adminModulesSource = read("apps/admin/src/app/modules/mod.rs");
  if (
    !staticModuleRegistryViewBoundarySource.includes(
      "StaticModuleRegistryView",
    ) ||
    !staticModuleRegistryViewBoundarySource.includes(
      "StaticModuleRegistryReader",
    ) ||
    !staticModuleRegistryViewBoundarySource.includes(
      "ServerStaticModuleRegistryReader",
    ) ||
    !staticModuleRegistryViewBoundarySource.includes(
      "static_module_registry_reader_from_context",
    ) ||
    !staticModuleRegistryViewBoundarySource.includes(
      ".with_shared_value(static_module_registry_reader)",
    ) ||
    !staticModuleRegistryViewBoundarySource.includes(
      ".data(static_module_registry_reader)",
    ) ||
    !moduleRegistryGraphqlSource.includes(
      ".list(StaticModuleRegistryQuery",
    ) ||
    !moduleRegistryNativeSource.includes("static_module_registry_views_native") ||
    !adminModuleModelSource.includes(
      "pub use rustok_api::StaticModuleRegistryView as ModuleInfo;",
    ) ||
    /pub\s+struct\s+ModuleInfo\b/.test(adminModuleModelSource) ||
    /\b(?:ModuleRegistry|module_runtime_metadata|ModuleControlPlane::new|active_runtime_platform_snapshot|static_lifecycle|effective_module_policy_view_native|PlatformCompositionService)\b/.test(
      moduleRegistryNativeSource,
    ) ||
    /\b(?:PlatformCompositionService|load_marketplace_catalog|EffectiveModulePolicyService|static_lifecycle_snapshots)\b/.test(
      moduleRegistryGraphqlSource,
    ) ||
    /\b(?:module_runtime_metadata|GeneratedModuleRuntimeMetadata|ModuleRuntimeMetadataEntry|settings_schema_json)\b/.test(
      [adminBuildSource, adminModulesSource].join("\n"),
    ) ||
    !read("apps/admin/src/features/modules/transport/types.rs").includes(
      "hasAdminUi hasStorefrontUi uiClassification",
    )
  ) {
    fail(
      "module-registry reads must use one host-composed browser-safe static view across GraphQL and Admin native transport, without build-time manifest metadata or duplicate lifecycle/policy reconstruction",
    );
  }
  const marketplaceBoundarySource = [
    read("crates/libs/rustok-api/src/module_marketplace.rs"),
    read("crates/modules/rustok-modules/src/marketplace.rs"),
    read("apps/server/src/services/marketplace_catalog_adapter.rs"),
    read("apps/server/src/graphql/queries.rs"),
    read("apps/server/src/graphql/types.rs"),
    adminModuleModelSource,
    read("apps/admin/src/features/modules/transport/types.rs"),
    nativeModuleTransportSource,
  ].join("\n");
  const marketplaceGraphqlStart = graphqlQueriesSource.indexOf(
    "async fn marketplace(",
  );
  const marketplaceGraphqlEnd = graphqlQueriesSource.indexOf(
    "async fn marketplace_module(",
    marketplaceGraphqlStart,
  );
  const marketplaceGraphqlSource =
    marketplaceGraphqlStart === -1 || marketplaceGraphqlEnd === -1
      ? ""
      : graphqlQueriesSource.slice(
          marketplaceGraphqlStart,
          marketplaceGraphqlEnd,
        );
  const marketplaceNativeStart = nativeModuleTransportSource.indexOf(
    "pub async fn list_marketplace_modules_native",
  );
  const marketplaceNativeEnd = nativeModuleTransportSource.indexOf(
    '#[server(prefix = "/api/fn", endpoint = "admin/marketplace-module")]',
    marketplaceNativeStart,
  );
  const marketplaceNativeSource =
    marketplaceNativeStart === -1 || marketplaceNativeEnd === -1
      ? ""
      : nativeModuleTransportSource.slice(
          marketplaceNativeStart,
          marketplaceNativeEnd,
        );
  if (
    !marketplaceBoundarySource.includes("pub struct MarketplaceModule") ||
    !marketplaceBoundarySource.includes(
      "Result<Vec<MarketplaceModule>, ModuleMarketplaceError>",
    ) ||
    !marketplaceBoundarySource.includes("fn map_marketplace_entry") ||
    !marketplaceBoundarySource.includes(
      "impl From<rustok_api::MarketplaceModule> for MarketplaceModule",
    ) ||
    !marketplaceGraphqlSource.includes("marketplace_module_from_view") ||
    !nativeModuleTransportSource.includes("SharedModuleMarketplaceCatalog") ||
    /(?:ModuleMarketplaceEntry|map_marketplace_entry|ModuleSettingSpec|RegistryPrincipalRef|registry_principal_label_from_value)/.test(
      [marketplaceGraphqlSource, marketplaceNativeSource].join("\n"),
    ) ||
    /pub\s+struct\s+(?:MarketplaceModule|MarketplaceModuleVersion|RegistryModuleLifecycle|RegistryPublishRequestLifecycle|RegistryReleaseLifecycle|RegistryOwnerLifecycle|RegistryGovernanceEventLifecycle|RegistryGovernanceEventPayloadLifecycle|RegistryOwnerTransitionLifecycle|RegistryFollowUpGateLifecycle|RegistryValidationStageLifecycle|RegistryModerationPolicyLifecycle|RegistryGovernanceActionLifecycle|ModuleSettingField)\b/.test(
      adminModuleModelSource,
    ) ||
    /\bRegistryPrincipal\b/.test(read("apps/server/src/graphql/types.rs")) ||
    !read("apps/admin/src/features/modules/transport/types.rs").includes(
      "owner boundBy boundAt updatedAt",
    )
  ) {
    fail(
      "marketplace reads must expose the canonical rustok-api browser projection through the host catalog, without Admin/GraphQL owner DTO reconstruction or raw registry principal envelopes",
    );
  }
  const registryPublishStatusApiSource = read(
    "crates/libs/rustok-api/src/module_marketplace.rs",
  );
  const registryPublishStatusAdminSource = [
    adminModuleModelSource,
    read("apps/admin/src/features/modules/transport/types.rs"),
    nativeModuleTransportSource,
  ].join("\n");
  const registryPublishStatusControllerSource = read(
    "apps/server/src/controllers/marketplace_registry.rs",
  );
  const registryPublishStatusCatalogSource = read(
    "apps/server/src/services/marketplace_catalog.rs",
  );
  const registryGovernanceServiceSource = read(
    "apps/server/src/services/registry_governance/mod.rs",
  );
  const registryGovernanceReleaseAdapterSource = read(
    "apps/server/src/services/registry_governance/releases.rs",
  );
  const registryGovernancePublishingAdapterSource = read(
    "apps/server/src/services/registry_governance/publishing.rs",
  );
  const registryGovernanceOwnerSource = read(
    "crates/modules/rustok-modules/src/governance",
  );
  const registryValidationWorkerSource = read(
    "crates/workers/rustok-registry-validation-worker/src/lib.rs",
  );
  const registryMarketplaceAdapterSource = read(
    "apps/server/src/services/marketplace_catalog_adapter.rs",
  );
  const registryGraphqlTypesSource = read("apps/server/src/graphql/types.rs");
  const adminGovernanceDetailSource = read(
    "apps/admin/src/features/modules/components/detail/governance.rs",
  );
  const adminModuleDetailPanelSource = read(
    "apps/admin/src/features/modules/components/module_detail_panel.rs",
  );
  const registryMutationResponseStart = registryPublishStatusCatalogSource.indexOf(
    "pub struct RegistryMutationResponse",
  );
  const registryPublishStatusResponseStart = registryPublishStatusCatalogSource.indexOf(
    "pub struct RegistryPublishStatusResponse",
  );
  const registryGovernanceActionStart = registryPublishStatusCatalogSource.indexOf(
    "pub struct RegistryGovernanceAction",
    registryPublishStatusResponseStart,
  );
  const registryValidationStageResponseStart = registryPublishStatusCatalogSource.indexOf(
    "pub struct RegistryPublishStatusValidationStage",
  );
  const registryPublishStatusResponseAdapterStart =
    registryPublishStatusCatalogSource.indexOf(
      "impl From<RegistryPublishStatus> for RegistryPublishStatusResponse",
    );
  const registryMutationResponseSource =
    registryMutationResponseStart === -1 || registryPublishStatusResponseStart === -1
      ? ""
      : registryPublishStatusCatalogSource.slice(
          registryMutationResponseStart,
          registryPublishStatusResponseStart,
        );
  const registryPublishStatusResponseSource =
    registryPublishStatusResponseStart === -1 || registryGovernanceActionStart === -1
      ? ""
      : registryPublishStatusCatalogSource.slice(
          registryPublishStatusResponseStart,
          registryGovernanceActionStart,
        );
  const registryValidationStageResponseSource =
    registryValidationStageResponseStart === -1 ||
    registryPublishStatusResponseAdapterStart === -1
      ? ""
      : registryPublishStatusCatalogSource.slice(
          registryValidationStageResponseStart,
          registryPublishStatusResponseAdapterStart,
        );
  const registryStatusNativeStart = nativeModuleTransportSource.indexOf(
    "pub async fn fetch_registry_publish_request_status_native",
  );
  const registryStatusNativeEnd = nativeModuleTransportSource.indexOf(
    '#[server(\n    prefix = "/api/fn",\n    endpoint = "admin/registry-validate-publish-request"',
    registryStatusNativeStart,
  );
  const registryStatusNativeSource =
    registryStatusNativeStart === -1 || registryStatusNativeEnd === -1
      ? ""
      : nativeModuleTransportSource.slice(
          registryStatusNativeStart,
          registryStatusNativeEnd,
        );
  const completeRegistryValidationStageFields = [
    "execution_mode: String",
    "runnable: bool",
    "requires_manual_confirmation: bool",
    "allowed_terminal_reason_codes: Vec<String>",
    "suggested_pass_reason_code: Option<String>",
    "suggested_failure_reason_code: Option<String>",
    "suggested_blocked_reason_code: Option<String>",
  ];
  if (
    !registryPublishStatusApiSource.includes(
      "pub struct RegistryMutationResult",
    ) ||
    !registryPublishStatusApiSource.includes(
      "pub struct RegistryPublishStatus",
    ) ||
    !registryPublishStatusAdminSource.includes(
      "pub use crate::entities::module::{RegistryMutationResult, RegistryPublishStatus};",
    ) ||
    /pub\s+struct\s+(?:RegistryMutationResult|RegistryPublishStatus(?:Contract)?)\b/.test(
      [
        adminModuleModelSource,
        read("apps/admin/src/features/modules/transport/types.rs"),
      ].join("\n"),
    ) ||
    registryPublishStatusAdminSource.includes("RegistryPublishStatusContract") ||
    !registryStatusNativeSource.includes(
      "Result<RegistryPublishStatus, ServerFnError>",
    ) ||
    !registryStatusNativeSource.includes("registry_governance_get_native") ||
    !registryPublishStatusControllerSource.includes(
      "RegistryPublishStatusResponse::from(status)",
    ) ||
    !registryPublishStatusControllerSource.includes(
      ".map(map_registry_follow_up_gate)",
    ) ||
    !registryPublishStatusControllerSource.includes(
      ".map(map_registry_validation_stage)",
    ) ||
    !registryPublishStatusControllerSource.includes(
      ".map(map_registry_governance_action)",
    ) ||
    /fn\s+publish_status_(?:follow_up_gate|validation_stage|governance_action)\b/.test(
      registryPublishStatusControllerSource,
    ) ||
    !registryPublishStatusCatalogSource.includes(
      "impl From<RegistryPublishStatus> for RegistryPublishStatusResponse",
    ) ||
    /pub\s+struct\s+Registry(?:FollowUpGate|ValidationStage|GovernanceAction)Snapshot\b/.test(
      registryGovernanceServiceSource,
    ) ||
    !registryGovernanceServiceSource.includes(
      "pub resulting_request_revision: Option<i64>",
    ) ||
    /pub\s+struct\s+RegistryPublish(?:Request(?:Status|Authorization)?|ArtifactDownload)Snapshot\b/.test(
      [registryGovernanceServiceSource, registryGovernanceReleaseAdapterSource].join(
        "\n",
      ),
    ) ||
    /\bmap_owner_request(?:_status)?_snapshot\b/.test(
      registryGovernanceReleaseAdapterSource,
    ) ||
    !registryGovernanceReleaseAdapterSource.includes(
      "anyhow::Result<Option<ModuleGovernancePublishRequestStatusSnapshot>>",
    ) ||
    !registryGovernanceReleaseAdapterSource.includes(
      "anyhow::Result<Option<ModuleGovernancePublishArtifactDownloadSnapshot>>",
    ) ||
    !registryGovernanceReleaseAdapterSource.includes(
      "anyhow::Result<ModuleGovernancePublishRequestStatusSnapshot>",
    ) ||
    !registryGovernancePublishingAdapterSource.includes(
      "anyhow::Result<ModuleGovernancePublishRequestStatusSnapshot>",
    ) ||
    !registryGovernancePublishingAdapterSource.includes(
      "anyhow::Result<String>",
    ) ||
    /\bschema_version\b/.test(
      [registryMutationResponseSource, registryPublishStatusResponseSource].join(
        "\n",
      ),
    ) ||
    !completeRegistryValidationStageFields.every((field) =>
      registryValidationStageResponseSource.includes(field),
    ) ||
    registryPublishStatusCatalogSource.includes(
      "#![allow(clippy::items_after_test_module)]",
    )
  ) {
    fail(
      "registry publish-status and mutation responses must preserve the owner-issued complete validation-stage snapshot through one strict rustok-api browser contract, without server/Admin-local DTOs or response-version fallbacks",
    );
  }
  const registryValidationAdapterSource = read("apps/server/src/services/registry_governance/validation.rs");
  const creationAdapterStart = registryGovernancePublishingAdapterSource.indexOf("pub async fn create_publish_request(");
  const creationAdapterEnd = registryGovernancePublishingAdapterSource.indexOf("pub fn publish_request_warnings(", creationAdapterStart);
  const creationAdapter = registryGovernancePublishingAdapterSource.slice(creationAdapterStart, creationAdapterEnd);
  const enqueueAdapterStart = registryValidationAdapterSource.indexOf("pub async fn validate_publish_request(");
  const enqueueAdapterEnd = registryValidationAdapterSource.indexOf("pub async fn report_validation_stage(", enqueueAdapterStart);
  const enqueueAdapter = registryValidationAdapterSource.slice(enqueueAdapterStart, enqueueAdapterEnd);
  const stageReportAdapter = registryValidationAdapterSource.slice(enqueueAdapterEnd);
  const commandReceiptMigration = read("crates/modules/rustok-modules/src/migrations/m20261224_000351_registry_command_receipts.rs");
  if (
    !enqueueAdapter.includes("resulting_request_revision: result.resulting_request_revision") ||
    !stageReportAdapter.includes("anyhow::Result<ModuleValidationStageReportResult>") ||
    !stageReportAdapter.includes("Ok(result)") ||
    !registryPublishStatusControllerSource.includes("resulting_request_revision: Some(result.resulting_request_revision)") ||
    !registryPublishStatusControllerSource.includes("resulting_request_revision: validation.resulting_request_revision") ||
    !commandReceiptMigration.includes("registry command receipt is immutable") ||
    !commandReceiptMigration.includes("registry_stage_report_receipt") ||
    !commandReceiptMigration.includes("registry_enqueue_receipt") ||
    !commandReceiptMigration.includes("resulting_request_revision IS NOT NULL")
  ) {
    fail("registry validation enqueue and stage reports must preserve the exact owner receipt, reject conflicting effects and never invent a historical enqueue revision");
  }
  const privatePreviewStart = registryPublishStatusControllerSource.indexOf("async fn authorized_registry_preview(");
  const privatePreview = registryPublishStatusControllerSource.slice(privatePreviewStart, registryPublishStatusControllerSource.indexOf("fn validate_registry_stage_preview(", privatePreviewStart));
  if (
    creationAdapter.includes("publish_request_status_snapshot_for_authority(") ||
    enqueueAdapter.includes("publish_request_status_snapshot_for_authority(") ||
    !enqueueAdapter.includes("request_status: result.request_status") ||
    !privatePreview.includes("authorized_publish_request_status_snapshot(") ||
    !privatePreview.includes("validate_registry_preview_revision(") ||
    !privatePreview.includes("require_registry_preview_action(") ||
    !privatePreview.includes("ensure_registry_preview_scope_still_live(") ||
    !registryPublishStatusControllerSource.includes("live_authority_from_auth(") ||
    /\.publish_request_status_snapshot_for_authority\(/.test(registryPublishStatusControllerSource)
  ) {
    fail("private registry previews must use live direct authority and the exact action/revision, and create/validation replies must carry original owner receipts rather than later status reads");
  }
  const transferAdapterStart = registryGovernanceReleaseAdapterSource.indexOf("pub(crate) async fn transfer_registry_slug_owner(");
  const transferAdapterEnd = registryGovernanceReleaseAdapterSource.indexOf("pub(crate) async fn preview_registry_slug_owner_transfer(", transferAdapterStart);
  const transferAdapter = registryGovernanceReleaseAdapterSource.slice(transferAdapterStart, transferAdapterEnd);
  const transferPreviewStart = transferAdapterEnd;
  const transferPreviewEnd = registryGovernanceReleaseAdapterSource.indexOf("async fn require_active_owner_transfer_target(", transferPreviewStart);
  const transferPreview = registryGovernanceReleaseAdapterSource.slice(transferPreviewStart, transferPreviewEnd);
  const transferMiddleware = read("apps/server/src/middleware/registry_artifact_access.rs");
  if (
    !transferAdapter.includes("owner_transfer_preflight_replay(") ||
    !transferAdapter.includes("if !replay") ||
    transferAdapter.indexOf("owner_transfer_preflight_replay(") >= transferAdapter.indexOf("require_active_owner_transfer_target(") ||
    !transferPreview.includes("preview_owner_transfer(") ||
    transferPreview.indexOf("preview_owner_transfer(") >= transferPreview.indexOf("require_active_owner_transfer_target(") ||
    transferMiddleware.includes("users::Entity::find_by_id(")
  ) {
    fail("owner transfer must authorize current owner or exact historical replay before any tenant user target lookup");
  }
  const reviewAdapterStart = registryGovernancePublishingAdapterSource.indexOf("pub async fn approve_publish_request(");
  const reviewAdapter = registryGovernancePublishingAdapterSource.slice(reviewAdapterStart);
  const decisionReceiptOwnerSource = read("crates/modules/rustok-modules/src/governance/receipts_reviews.rs");
  const publicationDecisionSource = read("crates/modules/rustok-modules/src/governance/publication.rs");
  const decisionMigrationSource = read("crates/modules/rustok-modules/src/migrations/m20261224_000350_registry_decision_receipts.rs");
  const nextDecisionContract = read("apps/next-admin/src/features/modules/components/detail/governance-contract.ts");
  const nativeDecisionContract = read("apps/admin/src/features/modules/components/detail/governance.rs");
  const cliDecisionReceipt = read("xtask/src/registry_request_lifecycle.rs");
  if (
    !reviewAdapter.includes("anyhow::Result<ModulePublishRequestDecisionResult>") ||
    reviewAdapter.includes("publish_request_status_snapshot_for_authority(") ||
    !decisionReceiptOwnerSource.includes("o.resulting_status, o.resulting_revision") ||
    !decisionReceiptOwnerSource.includes("receipt_count") ||
    !decisionReceiptOwnerSource.includes("read_publish_request_review_result(tx, backend, receipt, true)") ||
    !publicationDecisionSource.includes("read_publication_decision_receipt(") ||
    !publicationDecisionSource.includes("receipt_count") ||
    !decisionMigrationSource.includes("registry decision receipt is immutable") ||
    !decisionMigrationSource.includes("same_outcome") ||
    !registryPublishStatusApiSource.includes("resultingRequestRevision") ||
    !registryPublishStatusControllerSource.includes("resulting_request_revision: Some(receipt.resulting_revision)") ||
    !nextDecisionContract.includes("result.resultingRequestRevision") ||
    !nativeDecisionContract.includes("result.resulting_request_revision") ||
    !cliDecisionReceipt.includes("response.resulting_request_revision")
  ) {
    fail("review and approval must confirm the exact immutable, unique owner decision receipt and reviewed successor, not a later status projection");
  }
  const privateDownloadStart = registryPublishStatusControllerSource.indexOf("async fn download_publish_artifact(");
  const privateDownloadEnd = registryPublishStatusControllerSource.indexOf("/// POST /v2/catalog/publish/{request_id}/validate", privateDownloadStart);
  const privateDownloadSource = registryPublishStatusControllerSource.slice(privateDownloadStart, privateDownloadEnd);
  const registryPrincipalSource = read("apps/server/src/services/registry_principal.rs");
  const privateReadAuthority = registryPrincipalSource.slice(registryPrincipalSource.indexOf("pub(crate) async fn live_registry_read_authority("));
  const registryArtifactMiddlewareSource = read("apps/server/src/middleware/registry_artifact_access.rs");
  const downloadMiddlewareStart = registryArtifactMiddlewareSource.indexOf("RegistryOperation::ArtifactDownload => {");
  const downloadMiddlewareEnd = registryArtifactMiddlewareSource.indexOf("RegistryOperation::ManageMutation => {", downloadMiddlewareStart);
  const downloadMiddlewareSource = registryArtifactMiddlewareSource.slice(downloadMiddlewareStart, downloadMiddlewareEnd);
  const registryOwnerProjectionSource = read("crates/modules/rustok-modules/src/governance/projections.rs");
  const ownerDownloadStart = registryOwnerProjectionSource.indexOf("pub async fn publish_artifact_download_snapshot(");
  const ownerDownloadEnd = registryOwnerProjectionSource.indexOf("pub async fn publish_request_status_snapshot(", ownerDownloadStart);
  const ownerDownloadSource = registryOwnerProjectionSource.slice(ownerDownloadStart, ownerDownloadEnd);
  if (
    !privateDownloadSource.includes("authority_from_auth(") ||
    (privateDownloadSource.match(/publish_artifact_download_snapshot\(&request_id, &authority\)/g) ?? []).length !== 2 ||
    !privateDownloadSource.includes("read_verified_publish_artifact(") ||
    !privateDownloadSource.includes("if current != artifact") ||
    !privateDownloadSource.includes("live_registry_read_authority(") ||
    !privateReadAuthority.includes("ensure_scope_authority(") ||
    !privateReadAuthority.includes("credential.session_id == viewer.session_id") ||
    !privateDownloadSource.includes("CONTENT_DISPOSITION") ||
    /signed_download_url|require_remote_executor_access|VerifiedRegistryRunnerAccess/.test(privateDownloadSource) ||
    !downloadMiddlewareSource.includes("is_registry_session") ||
    /runner_token_valid|VerifiedRegistryRunnerAccess/.test(downloadMiddlewareSource) ||
    !ownerDownloadSource.includes("current_attachment_revision_sql") ||
    !ownerDownloadSource.includes("governance_actor_can_manage_request_principals") ||
    !ownerDownloadSource.includes("LEFT JOIN registry_module_owners") ||
    registryPublishStatusCatalogSource.includes("artifactDownloadUrl")
  ) {
    fail("private registry downloads must bind current direct-user authority and exact upload receipt before and after verified storage IO, never a generic runner secret or signed redirect");
  }
  const statusHandlerStart = registryPublishStatusControllerSource.indexOf("async fn publish_status(");
  const statusHandlerEnd = registryPublishStatusControllerSource.indexOf("/// PUT /v2/catalog/publish/", statusHandlerStart);
  const statusHandler = registryPublishStatusControllerSource.slice(statusHandlerStart, statusHandlerEnd);
  const catalogAdapterSource = read("apps/server/src/services/marketplace_catalog_adapter.rs");
  const statusProjectionStart = registryOwnerProjectionSource.indexOf("pub async fn publish_request_status_snapshot(");
  const statusProjection = registryOwnerProjectionSource.slice(statusProjectionStart);
  const lifecycleProjectionStart = registryOwnerProjectionSource.indexOf("pub async fn lifecycle_snapshot(");
  const lifecycleProjectionEnd = registryOwnerProjectionSource.indexOf("pub async fn owner_binding_snapshot(", lifecycleProjectionStart);
  const lifecycleProjection = registryOwnerProjectionSource.slice(lifecycleProjectionStart, lifecycleProjectionEnd);
  if (
    !statusHandler.includes("authority_from_auth(") ||
    !statusHandler.includes("require_registry_read_scope(") ||
    !statusHandler.includes("authorized_publish_request_status_snapshot(") ||
    !statusHandler.includes("RegistryPublishRequestPermission::Manage") ||
    !statusHandler.includes("private, no-store") ||
    /optional_authority_from_auth|publish_request_status_snapshot_for_authority/.test(statusHandler) ||
    !statusProjection.includes("begin_snapshot_transaction(") ||
    !statusProjection.includes("rejected_request_retry_allowed(connection,") ||
    !lifecycleProjection.includes("begin_snapshot_transaction(") ||
    !registryOwnerProjectionSource.includes("Self::published_artifact_contracts_selected(connection, &selection)") ||
    !registryOwnerProjectionSource.includes("RegistryReleaseSelection::Slugs(page)") ||
    !registryOwnerProjectionSource.includes("Self::lifecycle_snapshot_for_actor_on(&tx, &entry.slug, actor)") ||
    !registryOwnerProjectionSource.includes("entry.registry_lifecycle = None") ||
    !registryOwnerProjectionSource.includes("governance_actor_can_manage_request_principals(") ||
    !registryOwnerProjectionSource.includes("AND request_id = {}") ||
    !catalogAdapterSource.includes("live_registry_read_authority(&self.db, viewer)") ||
    !catalogAdapterSource.includes("actor.as_ref()") ||
    !catalogAdapterSource.includes("current_direct_user_identity()") ||
    !catalogAdapterSource.includes(".apply_marketplace_detail_projection(") ||
    catalogAdapterSource.includes(".lifecycle_snapshot(")
  ) {
    fail("registry status and catalog detail must use a coherent owner snapshot; private status requires live direct user and exact management authority");
  }
  if (
    !registryGovernanceOwnerSource.includes(
      "pub struct ModuleGovernanceAutomatedCheck",
    ) ||
    !registryGovernanceOwnerSource.includes(
      "pub automated_checks: Vec<ModuleGovernanceAutomatedCheck>",
    ) ||
    registryGovernanceOwnerSource.includes(
      "pub automated_checks: serde_json::Value",
    ) ||
    !registryGovernanceOwnerSource.includes(
      "normalize_governance_automated_checks",
    ) ||
    !registryGovernanceOwnerSource.includes(
      "ORDER BY created_at DESC, id DESC LIMIT 10",
    ) ||
    !registryValidationWorkerSource.includes("ModuleGovernanceAutomatedCheck") ||
    registryValidationWorkerSource.includes('{"check"') ||
    !registryPublishStatusApiSource.includes(
      "pub struct RegistryAutomatedCheckLifecycle",
    ) ||
    !registryPublishStatusApiSource.includes(
      "pub automated_checks: Vec<RegistryAutomatedCheckLifecycle>",
    ) ||
    !registryMarketplaceAdapterSource.includes("map_registry_event_payload") ||
    !registryMarketplaceAdapterSource.includes("automated_checks: payload") ||
    !registryGraphqlTypesSource.includes(
      "pub struct RegistryAutomatedCheckLifecycle",
    ) ||
    !registryGraphqlTypesSource.includes(
      "automated_checks: Vec<RegistryAutomatedCheckLifecycle>",
    ) ||
    !read("apps/admin/src/entities/module/model.rs").includes(
      "RegistryAutomatedCheckLifecycle",
    ) ||
    !read("apps/admin/src/features/modules/transport/types.rs").includes(
      "automatedChecks { key status detail }",
    ) ||
    !adminGovernanceDetailSource.includes("pub fn latest_automated_checks") ||
    adminGovernanceDetailSource.includes("RegistryAutomatedCheckItem") ||
    adminGovernanceDetailSource.includes("governance_detail_automated_checks") ||
    /let\s+automated_check_items[^=]*=\s*Vec::new\(\)/.test(
      adminModuleDetailPanelSource,
    ) ||
    adminModuleDetailPanelSource.includes("#![allow(") ||
    /\b(?:RegistryModuleLifecycleSnapshot|RegistryGovernanceEventSnapshot|RegistryGovernanceEventPayload|RegistryOwnerTransitionPayload)\b/.test(
      [registryGovernanceServiceSource, registryGovernanceReleaseAdapterSource].join(
        "\n",
      ),
    )
  ) {
    fail(
      "automated validation evidence must use one typed, deterministically ordered owner-to-browser contract through the worker, API, GraphQL, and Admin UI, without raw JSON parsing, empty UI placeholders, lint suppression, or an unused duplicate server lifecycle adapter",
    );
  }
  const effectivePolicyViewBoundarySource = [
    read("crates/libs/rustok-api/src/module_policy.rs"),
    read("crates/modules/rustok-modules/src/policy.rs"),
    read("apps/server/src/services/effective_module_policy.rs"),
    read("apps/server/src/services/app_router.rs"),
    read("apps/server/src/graphql/types.rs"),
    read("apps/server/src/graphql/queries.rs"),
    read("apps/server/src/graphql/module_security.rs"),
    read("apps/admin/src/entities/module/model.rs"),
    read("apps/admin/src/features/modules/transport/types.rs"),
    read("apps/admin/src/features/modules/transport/client.rs"),
    read("apps/admin/src/features/modules/transport/native_server_adapter.rs"),
    read("apps/admin/src/shared/context/enabled_modules.rs"),
    read("apps/admin/src/features/modules/components/modules_list.rs"),
  ].join("\n");
  const effectivePolicyAdminSource = [
    read("apps/admin/src/features/modules/transport/types.rs"),
    read("apps/admin/src/features/modules/transport/client.rs"),
    read("apps/admin/src/features/modules/transport/native_server_adapter.rs"),
    read("apps/admin/src/shared/context/enabled_modules.rs"),
  ].join("\n");
  const modulesListSource = read(
    "apps/admin/src/features/modules/components/modules_list.rs",
  );
  const effectivePolicyRegistrySource = [
    read("apps/server/src/graphql/queries.rs"),
    read("apps/admin/src/features/modules/transport/native_server_adapter.rs"),
  ].join("\n");
  const nativeNavigationBody = effectivePolicyAdminSource
    .split("pub async fn module_navigation_slugs_native(")[1]
    ?.split("#[server")[0] ?? "";
  const graphqlNavigationBody = effectivePolicyRegistrySource
    .split("async fn module_navigation(")[1]
    ?.split("async fn module_effective_policy(")[0] ?? "";
  const nextNavigationSource = read("apps/next-admin/src/shared/api/modules.ts");
  if (
    !effectivePolicyViewBoundarySource.includes("ModuleEffectivePolicyView") ||
    !effectivePolicyViewBoundarySource.includes(
      "ModuleEffectivePolicyDecisionView",
    ) ||
    !effectivePolicyViewBoundarySource.includes(
      "ModuleEffectivePolicyDenialReasonView",
    ) ||
    !effectivePolicyViewBoundarySource.includes("ModuleEffectivePolicyReader") ||
    !effectivePolicyViewBoundarySource.includes(
      "ServerEffectiveModulePolicyReader",
    ) ||
    !effectivePolicyViewBoundarySource.includes("with_corequisites(co_requisites)") ||
    !effectivePolicyViewBoundarySource.includes(
      ".with_shared_value(effective_policy_reader)",
    ) ||
    !effectivePolicyViewBoundarySource.includes("ModuleEffectivePolicyGql") ||
    !effectivePolicyViewBoundarySource.includes("module_effective_policy") ||
    !effectivePolicyViewBoundarySource.includes('graphql(name = "ModuleEffectivePolicy")') ||
    !effectivePolicyViewBoundarySource.includes(
      "module_navigation_slugs_native",
    ) ||
    !effectivePolicyViewBoundarySource.includes(
      "fetch_module_navigation_slugs",
    ) ||
    !effectivePolicyViewBoundarySource.includes("enabled_module_slugs()") ||
    !effectivePolicyAdminSource.includes("moduleNavigation(pagination: $pagination, snapshot: $snapshot)") ||
    !nextNavigationSource.includes("moduleNavigation(pagination: $pagination, snapshot: $snapshot)") ||
    !graphqlNavigationBody.includes("auth.tenant_id != tenant.id") ||
    !graphqlNavigationBody.includes("pagination.normalize()") ||
    !graphqlNavigationBody.includes("effective_module_policy_view(ctx)") ||
    graphqlNavigationBody.includes("ensure_modules_read_permission(") ||
    !effectivePolicyRegistrySource.includes("expected != snapshot.as_str()") ||
    !nativeNavigationBody.includes("auth.tenant_id != tenant.id") ||
    !nativeNavigationBody.includes("effective_module_policy_view_native(tenant.id)") ||
    nativeNavigationBody.includes("modules_server_context(") ||
    !effectivePolicyViewBoundarySource.includes("refresh_generation") ||
    !modulesListSource.includes("transport::fetch_modules(") ||
    /(?:fetch_enabled_modules|list_enabled_modules_native|effective_enabled_modules_native|ENABLED_MODULES_QUERY|EnabledModulesResponse|set_module_enabled)\b/.test(
      effectivePolicyAdminSource,
    ) ||
    /module\.enabled\s*=\s*result\.enabled/.test(modulesListSource) ||
    /existing\.enabled\s*=\s*module\.enabled/.test(modulesListSource) ||
    effectivePolicyAdminSource.includes("core_module_slugs") ||
    /registry\.is_core\(module\.slug\(\)\)\s*\|\|\s*enabled_(?:set|modules)\.contains\(module\.slug\(\)\)/.test(
      effectivePolicyRegistrySource,
    ) ||
    /pub\s+struct\s+ModuleEffectivePolicy\b/.test(
      read("apps/admin/src/entities/module/model.rs"),
    )
  ) {
    fail(
      "effective module availability must use owner-issued enabled slugs without requiring operator access for ordinary navigation, and never infer from a partial response",
    );
  }
  const staticLifecycleJournal = readTree(
    staticLifecycleJournalPath,
    "utf8",
  );
  const alloyOwnerSource = readTree(alloyOwnerSourcePath, "utf8");
  const alloyStagingContract = readTree(path.join(root, "crates/modules/rustok-modules/ports/src/alloy_staging.rs"), "utf8");
  const registryPublicationEvidenceMigration = readTree(
    registryPublicationEvidenceMigrationPath,
    "utf8",
  );
  const registryPublicationMigration = readTree(
    registryPublicationMigrationPath,
    "utf8",
  );
  const registryHttpController = readTree(
    registryHttpControllerPath,
    "utf8",
  );
  const alloyServerImport = readTree(alloyServerImportPath, "utf8");
  const alloyHttpController = readTree(alloyHttpControllerPath, "utf8");
  const alloyGraphqlMutation = readTree(
    alloyGraphqlMutationPath,
    "utf8",
  );
  const alloyMcpImport = readTree(alloyMcpImportPath, "utf8");
  const alloyMcpAccess = readTree(alloyMcpAccessPath, "utf8");
  const alloyMcpStdioServer = readTree(alloyMcpStdioServerPath, "utf8");
  const alloyMcpScaffold = read(
    "crates/modules/rustok-mcp/src/alloy_scaffold.rs",
  );
  const serverMcpController = readTree(serverMcpControllerPath, "utf8");
  const alloySandboxRuntime = readTree(alloySandboxRuntimePath, "utf8");
  const alloyTestRunner = readTree(alloyTestRunnerPath, "utf8");
  const alloyReleaseStager = readTree(alloyReleaseStagerPath, "utf8");
  const alloyImportModel = readTree(alloyImportModelPath, "utf8");
  const serverAppRuntime = readTree(serverAppRuntimePath, "utf8");
  const alloyPublicationMigration = readTree(
    alloyPublicationMigrationPath,
    "utf8",
  );
  for (const dependency of [
    "rustok-build-publication",
    "rustok-verification-transport",
    "rustok-worker-transport",
  ]) {
    if (
      !new RegExp(
        `^${dependency.replaceAll("-", "\\-")}(?:\\.workspace)?\\s*=`,
        "m",
      ).test(registryValidationWorkerManifest)
    ) {
      fail(
        `registry validation worker is missing production evidence dependency ${dependency}`,
      );
    }
  }
  for (const dependency of [
    "rustok-server",
    "rustok-ai",
    "rustok-mcp",
    "alloy",
  ]) {
    if (
      new RegExp(
        `^${dependency.replaceAll("-", "\\-")}(?:\\.workspace)?\\s*=`,
        "m",
      ).test(registryValidationWorkerManifest)
    ) {
      fail(
        `registry validation worker must remain independent from product infrastructure: ${dependency}`,
      );
    }
  }
  if (
    !registryValidationWorkerMain.includes(
      "GrpcTrustVerifier::connect_with_tls",
    ) ||
    !registryValidationWorkerMain.includes(".check_readiness()") ||
    !registryValidationWorkerMain.includes(
      "CommandRegistryCredentialBroker::new",
    ) ||
    !registryValidationWorkerMain.includes(
      "ModulePlatformPublicationEvidenceProducer::new",
    )
  ) {
    fail(
      "registry validation worker must compose the credential-scoped OCI reader and readiness-checked mTLS verifier",
    );
  }

  if (
    !alloyOwnerSource.includes("pub context: ModuleCommandContext,") ||
    !alloyOwnerSource.includes("self.context.tenant_id.is_some()") ||
    !alloyOwnerSource.includes(
      "stored_actor_id != command.context.actor_id.to_string()",
    ) ||
    !alloyOwnerSource.includes("PublicationIdempotencyConflict") ||
    !registryPublicationMigration.includes("actor_id UUID NOT NULL") ||
    !registryPublicationMigration.includes("trace_id TEXT NOT NULL") ||
    !registryPublicationMigration.includes("correlation_id UUID NOT NULL") ||
    !registryHttpController.includes(
      "registry_platform_command_context(auth, idempotency_key)",
    )
  ) {
    fail(
      "registry publication approval must use a platform-scoped ModuleCommandContext and bind its actor, trace, and correlation identity in the immutable replay receipt",
    );
  }

  for (const operationKind of ["reject", "request_changes", "hold", "resume"]) {
    if (!alloyOwnerSource.includes(`operation_kind: "${operationKind}"`)) {
      fail(
        `registry publish-request review operation is missing durable context receipt coverage: ${operationKind}`,
      );
    }
  }
  if (
    !alloyOwnerSource.includes("registry_publish_request_review_operations") ||
    !alloyOwnerSource.includes("valid_platform_registry_command_context") ||
    !alloyOwnerSource.includes("lock_publish_request") ||
    !alloyOwnerSource.includes("PublishRequestReviewIdempotencyConflict") ||
    !registryPublicationMigration.includes(
      "CREATE TABLE registry_publish_request_review_operations",
    ) ||
    !registryPublicationMigration.includes(
      "operation_kind IN ('reject', 'request_changes', 'hold', 'resume')",
    ) ||
    !/\.reject_publish_request\(\s*&request_id,\s*&authority,\s*command_context,/s.test(
      registryHttpController,
    ) ||
    !/\.request_changes_publish_request\(\s*&request_id,\s*&authority,\s*command_context,/s.test(
      registryHttpController,
    ) ||
    !/\.hold_publish_request\(\s*&request_id,\s*&authority,\s*command_context,/s.test(
      registryHttpController,
    ) ||
    !/\.resume_publish_request\(\s*&request_id,\s*&authority,\s*command_context,/s.test(
      registryHttpController,
    )
  ) {
    fail(
      "registry publish-request reject, request-changes, hold, and resume commands must use a platform-scoped ModuleCommandContext and one immutable exact-replay receipt ledger",
    );
  }
  if (
    !alloyOwnerSource.includes(
      "pub struct ModuleValidationStageReportCommand",
    ) ||
    !alloyOwnerSource.includes("ValidationStageReportIdempotencyConflict") ||
    !alloyOwnerSource.includes("validation_stage_report_replay") ||
    !alloyOwnerSource.includes("record_validation_stage_report_receipt") ||
    !alloyOwnerSource.includes(
      "valid_platform_registry_command_context(&self.context, &self.actor_principal)",
    ) ||
    !registryPublicationMigration.includes(
      "CREATE TABLE registry_validation_stage_report_operations",
    ) ||
    !/report_validation_stage\(\s*&request_id,\s*&authority,\s*request,\s*command_context,\s*expected_revision,?\s*\)/s.test(
      registryHttpController,
    )
  ) {
    fail(
      "manual registry validation-stage reports must use a platform-scoped ModuleCommandContext and an immutable exact-replay receipt before they mutate the publish-request aggregate",
    );
  }
  if (
    !alloyOwnerSource.includes("registry_validation_job_enqueue_operations") ||
    !alloyOwnerSource.includes("ValidationJobEnqueueIdempotencyConflict") ||
    !alloyOwnerSource.includes("validation_job_enqueue_replay") ||
    !alloyOwnerSource.includes("record_validation_job_enqueue_receipt") ||
    !alloyOwnerSource.includes(
      "valid_platform_registry_command_context(&self.context, &self.actor_principal)",
    ) ||
    !registryPublicationMigration.includes(
      "CREATE TABLE registry_validation_job_enqueue_operations",
    ) ||
    !/\.validate_publish_request\(\s*&request_id,\s*&authority,\s*command_context,\s*expected_revision,\s*request\.retry_rejected,?\s*\)/s.test(
      registryHttpController,
    )
  ) {
    fail(
      "registry validation-job enqueue must use a platform-scoped ModuleCommandContext and durable exact-replay receipt before it mutates the publish-request aggregate",
    );
  }
  if (
    !alloyOwnerSource.includes("registry_release_yank_operations") ||
    !alloyOwnerSource.includes("ReleaseYankIdempotencyConflict") ||
    !alloyOwnerSource.includes("release_yank_replay") ||
    !registryPublicationMigration.includes(
      "CREATE TABLE registry_release_yank_operations",
    ) ||
    !registryPublicationMigration.includes("resulting_status = 'yanked'") ||
    !/\.yank_release\(\s*&request\.slug,\s*&request\.version,\s*expected_revision,\s*\(reason,\s*reason_code\),\s*&authority,\s*command_context,/s.test(
      registryHttpController,
    )
  ) {
    fail(
      "registry release yanking must use a platform-scoped ModuleCommandContext and immutable exact-replay receipt ledger",
    );
  }
  if (
    !alloyOwnerSource.includes("registry_owner_transfer_operations") ||
    !alloyOwnerSource.includes("OwnerTransferIdempotencyConflict") ||
    !alloyOwnerSource.includes("owner_transfer_replay") ||
    alloyOwnerSource.includes("ModuleOwnerBindCommand") ||
    /\bpub\s+async\s+fn\s+bind_owner\s*\(/.test(alloyOwnerSource) ||
    !registryPublicationMigration.includes(
      "CREATE TABLE registry_owner_transfer_operations",
    ) ||
    !/\.transfer_registry_slug_owner\(\s*&request\.slug,\s*auth\.0\.tenant_id,\s*&new_owner,\s*expected_revision,\s*\(reason,\s*reason_code\),\s*&authority,\s*command_context,/s.test(
      registryHttpController,
    )
  ) {
    fail(
      "registry owner transfer must use a platform-scoped ModuleCommandContext and immutable exact-replay receipt ledger",
    );
  }
  if (
    !alloyOwnerSource.includes("registry_publish_request_create_operations") ||
    !alloyOwnerSource.includes("valid_command_context_actor") ||
    !registryPublicationMigration.includes(
      "CREATE TABLE registry_publish_request_create_operations",
    ) ||
    !/\.create_publish_request\(&request,\s*&authority,\s*command_context\)/s.test(
      registryHttpController,
    )
  ) {
    fail(
      "registry publish-request creation must use a typed command context and durable immutable create receipt",
    );
  }
  if (
    !alloyOwnerSource.includes("registry_publish_artifact_operations") ||
    !alloyOwnerSource.includes("PublishArtifactReceipt") ||
    !alloyOwnerSource.includes("publish_artifact_replay") ||
    !alloyOwnerSource.includes("PublishRequestArtifactIdempotencyConflict") ||
    !alloyOwnerSource.includes("current_attachment_revision_sql") ||
    !alloyOwnerSource.includes("locked_publish_artifact_request") ||
    !registryHttpController.includes("required_upload_revision_header(&headers)") ||
    !registryPublicationMigration.includes(
      "CREATE TABLE registry_publish_artifact_operations",
    ) ||
    !/\.upload_publish_artifact\(\s*&request_id,\s*&authority,\s*command_context,\s*RegistryArtifactUpload\s*\{[^}]*\},\s*expected_revision,?\s*\)/s.test(
      registryHttpController,
    )
  ) {
    fail(
      "registry publish-artifact attachment must use a typed command context and durable immutable exact-replay receipt",
    );
  }
  if (
    !alloyOwnerSource.includes("current_publication_stage_sql") ||
    !alloyOwnerSource.includes("require_current_attachment_for_stage") ||
    !alloyOwnerSource.includes("require_current_publication_stage") ||
    alloyOwnerSource.includes("stage.staged_at >= request.submitted_at") ||
    !/RegistryExternalPrebuiltStageInput\s*\{\s*expected_revision:\s*required_registry_expected_revision\(\s*request\.expected_request_revision,?\s*\)\?/s.test(registryHttpController) ||
    !/RegistryPlatformBuildStageInput\s*\{\s*expected_revision:\s*required_registry_expected_revision\(\s*request\.expected_request_revision,?\s*\)\?/s.test(registryHttpController)
  ) {
    fail("registry publication staging must use the latest stage of the exact attachment generation and the caller-reviewed revision");
  }
  if (
    !alloyOwnerSource.includes("ModuleAuthorSignatureEvidenceCommand") ||
    !alloyOwnerSource.includes("record_author_signature_evidence") ||
    !alloyOwnerSource.includes("author_signature_evidence_replay") ||
    !alloyOwnerSource.includes("current_author_signature_sql") ||
    !alloyOwnerSource.includes("current_build_attestation_sql") ||
    !alloyOwnerSource.includes("current_publication_stage_revision_sql") ||
    !alloyOwnerSource.includes("require_publication_stage_witness") ||
    !alloyOwnerSource.includes("stage_receipt_already_exists") ||
    !alloyOwnerSource.includes("require_marketplace_approval_replay") ||
    !alloyOwnerSource.includes("current_platform_admission_sql") ||
    !alloyOwnerSource.includes("published_admission_matches_sql") ||
    alloyOwnerSource.includes("admission.created_at >= request.submitted_at") ||
    alloyOwnerSource.includes("build.created_at >=") ||
    alloyOwnerSource.includes("platform.created_at >=") ||
    alloyOwnerSource.includes("author.created_at >= request.submitted_at") ||
    !/RegistryAuthorSignatureEvidenceInput\s*\{\s*expected_revision:\s*required_registry_expected_revision\(\s*request\.expected_request_revision,?\s*\)\?/s.test(registryHttpController) ||
    !alloyOwnerSource.includes("record_author_signature_evidence_receipt") ||
    !alloyOwnerSource.includes("PublishRequestAuthorSignatureUnauthorized") ||
    !alloyOwnerSource.includes("author_signature.actor_can_manage_modules") ||
    !alloyOwnerSource.includes("artifact_checksum_sha256") ||
    !alloyOwnerSource.includes("signature_digest_sha256 IS NOT NULL") ||
    !alloyOwnerSource.includes(
      "command.signature_digest_sha256.clone().into()",
    ) ||
    alloyOwnerSource.includes("pub async fn record_publication_evidence") ||
    !registryPublicationEvidenceMigration.includes("SignatureDigestSha256") ||
    !registryPublicationEvidenceMigration.includes(
      "chk_registry_publication_evidence_author_signature_digest",
    ) ||
    !registryPublicationMigration.includes(
      "CREATE TABLE registry_author_signature_evidence_operations",
    ) ||
    !registryHttpController.includes(
      "registry_publish_author_signature_path()",
    ) ||
    !registryHttpController.includes(
      "registry_platform_command_context(auth, request.idempotency_key)",
    ) ||
    !/\.record_author_signature_evidence\(\s*&request_id,\s*&authority,/s.test(
      registryHttpController,
    )
  ) {
    fail(
      "author-signature evidence must use the authenticated platform command context, owner-derived artifact digest, immutable signature digest, and durable exact-replay receipt",
    );
  }
  if (
    !alloyOwnerSource.includes("ModuleAlloyAuthoredStageCommand") ||
    !alloyOwnerSource.includes(
      "PublishRequestAlloyAuthoredStagingUnauthorized",
    ) ||
    !alloyOwnerSource.includes("command.actor_can_manage_modules") ||
    !alloyOwnerSource.includes(
      "governance_owner_principal_for_slug(&tx, backend, &slug, true)",
    ) ||
    !alloyReleaseStager.includes(
      "actor_can_manage_modules: command.actor_can_manage_modules",
    ) ||
    !alloyHttpController.includes("actor_can_manage_modules: true") ||
    !alloyGraphqlMutation.includes("actor_can_manage_modules: true")
  ) {
    fail(
      "Alloy-authored staging must carry only the authenticated modules:manage fact and recheck it with the locked request and owner binding before replay or write",
    );
  }
  if (
    !registryValidationWorkerLibrary.includes(
      "CredentialedOciRegistryProvider",
    ) ||
    !registryValidationWorkerLibrary.includes(".produce(command)") ||
    !publicationEvidence.includes(".load_source(&command.request_id)") ||
    !publicationEvidence.includes("async fn verify_published_artifact(") ||
    !publicationEvidence.includes(".registry_for(input.reference)") ||
    !publicationEvidence.includes(".fetch(input.reference, limits)") ||
    !publicationEvidence.includes(".record_build_service_attestation(") ||
    !publicationEvidence.includes(".record_platform_admission(")
  ) {
    fail(
      "production publication evidence must bind owner staging, exact OCI bytes, isolated verification, and reserved owner records",
    );
  }
  const alloyOciPublication = read("crates/modules/rustok-modules/src/oci.rs");
  const alloyTrustContract = read("crates/modules/rustok-modules/src/trust.rs");
  const verificationCosign = read(
    "crates/workers/rustok-verification-worker/src/cosign.rs",
  );
  const sharedSignedPublication = read(
    "crates/utils/rustok-build-publication/src/publication.rs",
  );
  const sharedCosignSigner = read(
    "crates/utils/rustok-build-publication/src/signing.rs",
  );
  const alloyEvidenceProducerStart = publicationEvidence.indexOf(
    "pub struct ModuleAlloyPublicationEvidenceProducer",
  );
  const alloyEvidenceProducerEnd = publicationEvidence.indexOf(
    "fn map_alloy_publication_verification_error",
    alloyEvidenceProducerStart,
  );
  const alloyEvidenceProducer =
    alloyEvidenceProducerStart === -1 || alloyEvidenceProducerEnd === -1
      ? ""
      : publicationEvidence.slice(
          alloyEvidenceProducerStart,
          alloyEvidenceProducerEnd,
        );
  if (
    !alloyOwnerSource.includes("pub struct ModuleAlloyPublicationSource") ||
    !alloyOwnerSource.includes("pub async fn load_alloy_publication_source(") ||
    !alloyOwnerSource.includes(
      "AlloyPublicationEvidenceSourceUnavailable",
    ) ||
    !alloyOwnerSource.includes(
      "alloy_publication_source_requires_the_exact_owner_receipted_descriptor",
    ) ||
    !alloyOciPublication.includes("pub fn from_verified_rhai_workspace(") ||
    !alloyOciPublication.includes("workspace.canonical_bytes()") ||
    !alloyOciPublication.includes(
      "validate_declared_capabilities(&descriptor.capabilities)",
    ) ||
    !alloyOciPublication.includes("canonical_alloy_workspace_provenance(") ||
    !alloyTrustContract.includes("pub struct TrustAlloyWorkspaceProvenance") ||
    !alloyTrustContract.includes(
      "pub expected_alloy_workspace_provenance: Option<TrustAlloyWorkspaceProvenance>",
    ) ||
    !publicationEvidence.includes("pub struct ModuleAlloyPublicationEvidenceCommand") ||
    !alloyEvidenceProducer.includes(
      "expected_alloy_workspace_provenance: Some(&expected_provenance)",
    ) ||
    !alloyEvidenceProducer.includes("record_platform_admission(ModulePlatformAdmissionCommand") ||
    alloyEvidenceProducer.includes("record_build_service_attestation") ||
    !publicationEvidence.includes(
      "alloy_producer_binds_exact_owner_workspace_provenance_without_a_build_attestation",
    ) ||
    !verificationCosign.includes("validate_slsa_with_alloy(") ||
    !verificationCosign.includes("expected_manifest_sha256(&request.reference)") ||
    !verificationCosign.includes(
      "alloy_workspace_slsa_requires_the_exact_owner_receipt_binding",
    ) ||
    !sharedSignedPublication.includes("pub async fn publish_signed_oci_artifact(") ||
    !sharedSignedPublication.includes(
      "CosignAttestationPredicate::SlsaProvenance",
    ) ||
    !sharedSignedPublication.includes(
      "CosignAttestationPredicate::CycloneDx",
    ) ||
    !sharedSignedPublication.includes(
      "publisher.resolve_cosign_signature(target, &artifact)",
    ) ||
    !sharedCosignSigner.includes("pub async fn attest(") ||
    !sharedCosignSigner.includes("normalize_cosign_predicate(predicate, predicate_bytes)") ||
    !sharedCosignSigner.includes('"https://slsa.dev/provenance/v1"') ||
    !sharedCosignSigner.includes('"https://cyclonedx.org/bom"') ||
    !alloyOciPublication.includes("validate_slsa_statement(") ||
    !alloyOciPublication.includes("descriptor_payload_layer_matches(") ||
    alloyOciPublication.includes("async fn publish_referrer(") ||
    !registryValidationWorkerLibrary.includes("async fn publish_alloy_workspace") ||
    !registryValidationWorkerLibrary.includes(
      "OciArtifactPublicationBundle::from_verified_rhai_workspace(",
    ) ||
    !registryValidationWorkerLibrary.includes("publish_signed_oci_artifact(") ||
    !registryValidationWorkerLibrary.includes(".alloy_command(") ||
    !registryValidationWorkerMain.includes(
      "RUSTOK_REGISTRY_VALIDATION_ALLOY_PUBLICATION_REGISTRY",
    ) ||
    !registryValidationWorkerMain.includes(
      "RUSTOK_REGISTRY_VALIDATION_ALLOY_PUBLICATION_REPOSITORY",
    ) ||
    !registryValidationWorkerMain.includes(
      "RUSTOK_REGISTRY_VALIDATION_COSIGN_PROGRAM",
    )
  ) {
    fail(
      "Alloy release publication must recanonicalize the owner receipt, publish one digest-pinned Rhai OCI package, bind source SLSA to the payload before Cosign normalizes its predicate into a manifest-bound attestation, require exact isolated provenance, and record only the owner platform admission",
    );
  }

  for (const dependency of ["rustok-server", "sea-orm"]) {
    if (
      new RegExp(
        `^${dependency.replaceAll("-", "\\-")}(?:\\.workspace)?\\s*=`,
        "m",
      ).test(staticDistributionWorkerManifest)
    ) {
      fail(
        `static distribution worker must remain independent from deployment and owner persistence: ${dependency}`,
      );
    }
  }
  if (staticDistributionWorkerOwnerTypeViolations.length > 0) {
    fail(
      `static distribution worker must emit build evidence only and must not own release or rollout state: ${staticDistributionWorkerOwnerTypeViolations.join(", ")}`,
    );
  }

  for (const functionName of [
    "module_operation_recovery_plan",
    "failed_module_operation_recovery_plans",
    "retry_failed_post_hook_operation",
  ]) {
    if (
      new RegExp(`\\bpub\\s+async\\s+fn\\s+${functionName}\\b`).test(
        recoverySource,
      )
    ) {
      fail(
        `lifecycle recovery primitive must remain owner-internal: ${functionName}`,
      );
    }
  }
  if (
    serverLifecycleSource.includes(
      "module_operation_recovery_plan(db, operation_id)",
    ) ||
    serverLifecycleSource.includes(
      "failed_module_operation_recovery_plans(db, tenant_id, module_slug)",
    ) ||
    !serverLifecycleSource.includes(
      ".recovery_plan(tenant_id, operation_id)",
    ) ||
    !serverLifecycleSource.includes(
      ".failed_recovery_plans(tenant_id, module_slug, limit)",
    )
  ) {
    fail(
      "server lifecycle recovery reads must use the tenant-bound Modules control plane",
    );
  }

  const staticLifecycleContextFields =
    staticLifecycleWriter.match(/pub context: ModuleCommandContext,/g) ?? [];
  if (
    staticLifecycleContextFields.length !== 4 ||
    !staticLifecycleWriter.includes(
      "command.context.tenant_id != Some(command.tenant_id)",
    ) ||
    !staticLifecycleWriter.includes("context: command.context.clone(),") ||
    !recoverySource.includes("pub context: ModuleCommandContext,") ||
    !recoverySource.includes("context: &ModuleCommandContext,") ||
    !recoverySource.includes(
      "module_operation_recovery_plan(db, tenant_id, request.operation_id)",
    ) ||
    !recoverySource.includes(
      "ModuleOperationJournal::find_for_tenant(&snapshot, tenant_id, operation_id)",
    ) ||
    !staticLifecycleJournal.includes("pub trace_id: Option<String>,") ||
    !staticLifecycleJournal.includes("existing.expected_revision != request.expected_revision") ||
    !staticLifecycleJournal.includes("ModuleOperationStoreError::IdempotencyConflict") ||
    !serverLifecycleSource.includes("context: ModuleCommandContext")
  ) {
    fail(
      "static lifecycle toggle, recovery, and settings commands must use a tenant-matched ModuleCommandContext and retain its trace/correlation evidence in durable replay identity",
    );
  }

  if (
    !staticLifecycleWriter.includes("pub struct NativeModuleGrantCommand") ||
    !staticLifecycleWriter.includes("pub acting_tenant_id: Uuid,") ||
    !staticLifecycleWriter.includes("idempotency::OwnerOperationScope::Tenant(tenant_id)") ||
    !staticLifecycleWriter.includes("command.acting_tenant_id,\n                command.context.actor_id,") ||
    !staticLifecycleWriter.includes("TenantModuleStateStore::persist_allowed(&tx,")
  ) {
    fail("native module assignment must bind the acting tenant and actor to a target-scoped Modules receipt");
  }

  if (
    !alloyOwnerSource.includes("pub async fn published_rhai_workspace") ||
    !alloyOwnerSource.includes("published_artifact_contracts()") ||
    !alloyOwnerSource.includes("get_verified(&release.digest)") ||
    !alloyOwnerSource.includes("RHAI_WORKSPACE_MEDIA_TYPE") ||
    !alloyOwnerSource.includes("canonical_bytes()")
  ) {
    fail(
      "published Alloy source must be materialized by the module owner from an active contract and verified canonical CAS bytes",
    );
  }
  if (
    !alloyServerImport.includes("ModuleControlPlane::new") ||
    !alloyServerImport.includes(".published_rhai_workspace(release, &blobs)") ||
    !alloyServerImport.includes(".artifact_blob_store(") ||
    /\b(?:ModuleMarketplace(?:Entry|Version)|ModuleMarketplaceContentProjection|OciArtifactReference|upload_artifact)\b/.test(
      alloyServerImport,
    )
  ) {
    fail(
      "server Alloy source adapter must compose only the owner provider and durable artifact store",
    );
  }
  if (
    !alloyHttpController.includes("pub async fn import_published_release") ||
    !alloyHttpController.includes("AlloyReleaseImporter::new") ||
    !alloyHttpController.includes(
      "let actor_id = release_actor(auth, &tenant)?",
    ) ||
    !alloyHttpController.includes('"/api/alloy/releases/import"')
  ) {
    fail(
      "Alloy HTTP published-release import must require the release actor and use the owner-backed importer",
    );
  }
  if (
    !alloyGraphqlMutation.includes("async fn import_published_release") ||
    !alloyGraphqlMutation.includes("require_release_admin(ctx).await?") ||
    !alloyGraphqlMutation.includes("AlloyReleaseImporter::new")
  ) {
    fail(
      "Alloy GraphQL published-release import must require the release actor and use the owner-backed importer",
    );
  }

  const alloyMcpImportRequest = alloyMcpImport.match(
    /pub struct AlloyPublishedReleaseImportRequest \{([\s\S]*?)\n\}/,
  )?.[1];
  const alloyMcpImportResponse = alloyMcpImport.match(
    /pub struct AlloyPublishedReleaseImportResponse \{([\s\S]*?)\n\}/,
  )?.[1];
  if (
    !alloyMcpImport.includes("TOOL_ALLOY_IMPORT_PUBLISHED_RELEASE") ||
    !alloyMcpImport.includes("AlloyReleaseImporter::new") ||
    !alloyMcpImportRequest ||
    /\b(?:tenant_id|actor_id)\b/.test(alloyMcpImportRequest) ||
    !alloyMcpImportResponse ||
    /\bpub\s+(?:workspace|source)\b/.test(alloyMcpImportResponse)
  ) {
    fail(
      "remote MCP Alloy import must derive tenant and actor at the host boundary and return only redacted draft identity",
    );
  }
  if (
    !alloyMcpAccess.includes("TOOL_ALLOY_IMPORT_PUBLISHED_RELEASE => vec![") ||
    !alloyMcpAccess.includes("Permission::SCRIPTS_MANAGE.to_string()") ||
    !alloyMcpAccess.includes("Permission::MODULES_MANAGE.to_string()")
  ) {
    fail(
      "remote MCP Alloy import must require both scripts.manage and modules.manage",
    );
  }
  if (
    !serverMcpController.includes(
      "execute_remote_alloy_published_release_import",
    ) ||
    !serverMcpController.includes("runtime.0.scoped(tenant_id)") ||
    !serverMcpController.includes(
      "alloy_published_rhai_source_provider_handle(",
    ) ||
    !serverMcpController.includes(
      "import_published_release(runtime.storage, source, tenant_id, actor_id, request)",
    ) ||
    !serverMcpController.includes('"/api/mcp/runtime/tools/call"') ||
    !serverMcpController.includes('"/api/mcp/runtime/tools/stream"')
  ) {
    fail(
      "remote MCP Alloy import must scope the registry to the durable binding and use the owner-backed source provider",
    );
  }
  if (alloyMcpStdioServer.includes("alloy_import_published_release")) {
    fail(
      "generic stdio MCP must not advertise the tenant-bound published Alloy release import",
    );
  }
  const alloyMcpAuthoring = read(
    "crates/modules/rustok-mcp/src/alloy_authoring.rs",
  );
  const alloyAuthoringService = read("crates/modules/alloy/src/authoring.rs");
  if (
    !alloyMcpAuthoring.includes("REMOTE_ALLOY_AUTHORING_TOOL_NAMES") ||
    !alloyMcpAuthoring.includes("TOOL_ALLOY_CREATE_SCRIPT") ||
    !alloyMcpAuthoring.includes("TOOL_ALLOY_RUN_SCRIPT") ||
    !alloyAuthoringService.includes("pub struct AlloyAuthoringService") ||
    !alloyAuthoringService.includes(
      "pub fn from_scoped(runtime: ScopedAlloyRuntime)",
    ) ||
    !alloyAuthoringService.includes("pub struct RedactedAlloyScript") ||
    !alloyAuthoringService.includes("source-redacted") ||
    !alloyAuthoringService.includes(
      "production_scoped_storage_rejects_cross_tenant_authoring",
    ) ||
    !serverMcpController.includes(
      "is_remote_alloy_authoring_tool(&input.tool_name)",
    ) ||
    !serverMcpController.includes("execute_remote_alloy_authoring") ||
    !serverMcpController.includes(
      "AlloyAuthoringService::from_scoped(runtime.0.scoped(tenant_id))",
    ) ||
    !serverMcpController.includes("remote_alloy_authoring_identity") ||
    !serverMcpController.includes(
      "identity.tenant_id.as_deref() != binding.tenant_id.as_deref()",
    ) ||
    !serverMcpController.includes(
      "remote_alloy_authoring_identity(&binding).is_err()",
    ) ||
    !serverMcpController.includes("fn remote_tool_audit_metadata") ||
    !serverMcpController.includes('"source_bearing_alloy_authoring"')
  ) {
    fail(
      "remote MCP Alloy authoring must use the owner-scoped runtime, redact source responses and audit metadata, and prove tenant isolation",
    );
  }
  if (
    alloyMcpStdioServer.includes("REMOTE_ALLOY_AUTHORING_TOOL_NAMES") ||
    alloyMcpStdioServer.includes("TOOL_ALLOY_CREATE_SCRIPT") ||
    alloyMcpStdioServer.includes("TOOL_ALLOY_RUN_SCRIPT")
  ) {
    fail(
      "generic stdio MCP must not advertise remote-only Alloy authoring tools",
    );
  }
  if (
    alloyMcpScaffold.includes("#[allow(") ||
    alloyMcpScaffold.includes("fn render_graphql_") ||
    alloyMcpScaffold.includes("fn render_controllers_") ||
    /[\u0400-\u04FF]/.test(alloyMcpScaffold)
  ) {
    fail(
      "generic MCP module scaffolding must be English-only, lint-clean, and must not create fake transport handlers",
    );
  }
  if (
    !read("crates/modules/rustok-modules/ports/src/installed_parent_policy.rs").includes(
      "pub trait AlloyImportedDraftPolicyProvider",
    ) ||
    !alloySandboxRuntime.includes("evidence.matches_parent(script.tenant_id, parent_release)") ||
    !alloySandboxRuntime.includes(
      "async fn policy_for(&self, script: &Script)",
    ) ||
    !alloySandboxRuntime.includes(".build_test_with_policy(") ||
    !alloySandboxRuntime.includes(
      "imported Alloy draft parent policy provider is unavailable",
    ) ||
    !alloyTestRunner.includes(
      "script.parent_release = lease.source.parent_release.clone()",
    ) ||
    !alloyImportModel.includes(
      "descriptor.runtime_abi != rustok_sandbox::RHAI_SANDBOX_RUNTIME_ABI",
    ) ||
    !read("apps/server/src/services/registry_governance/mod.rs").includes(".artifact_sandbox_policy()") ||
    !read("crates/modules/rustok-modules/src/installation/store/queries.rs").includes("impl AlloyImportedDraftPolicyProvider for SeaOrmArtifactSandboxPolicyResolver") ||
    !read("crates/modules/rustok-modules/src/installation/store/queries.rs").includes("resolve_sandbox_policy_evidence_on(&tx, &artifact, tenant_id)") ||
    !serverAppRuntime.includes(".with_imported_draft_policy_provider(")
  ) {
    fail(
      "imported Alloy drafts must resolve the exact installed parent policy for tests and previews and fail closed without it",
    );
  }
  if (
    !alloyReleaseStager.includes(
      "smoke_script.parent_release = source.parent_release.clone()",
    ) ||
    !alloyReleaseStager.includes(
      "parent_release: source.parent_release.clone()",
    ) ||
    !alloyReleaseStager.includes(
      "sandbox_scenario_digest: smoke_evidence.scenario_digest",
    ) ||
    !alloyStagingContract.includes(
      "pub parent_release: Option<crate::ArtifactReleaseRef>",
    ) ||
    !alloyStagingContract.includes(
      "pub fn alloy_publication_smoke_scenario_digest",
    ) ||
    !alloyOwnerSource.includes("sandbox_scenario_digest") ||
    !alloyReleaseStager.includes("result.matches_command(&owner_command)") ||
    alloyReleaseStager.includes("SeaOrmModuleGovernanceService") ||
    !alloyOwnerSource.includes("active_published_rhai_parent_exists") ||
    !alloyOwnerSource.includes(
      "parent_release.digest == command.source_digest",
    ) ||
    !alloyOwnerSource.includes("parent_release_from_stage_row") ||
    !alloyOwnerSource.includes("lineage: crate::ArtifactSourceLineage") ||
    !alloyPublicationMigration.includes(
      "CREATE TABLE registry_publish_alloy_staging",
    ) ||
    !alloyPublicationMigration.includes("parent_release_digest") ||
    !alloyPublicationMigration.includes("lineage JSONB NOT NULL") ||
    !alloyPublicationMigration.includes("lineage JSON NOT NULL")
  ) {
    fail(
      "imported Alloy forks and fixed publication smoke evidence must remain immutable through owner staging and the published artifact contract",
    );
  }

  for (const owner of ownerBoundaries) {
    const source = readTree(path.join(root, owner.path), "utf8");
    if (!owner.pattern.test(source)) {
      fail(`owner write implementation is missing: ${owner.path}`);
    }
  }

  const bindingStore = readTree(
    path.join(root, "crates/modules/rustok-modules/src/binding_idempotency.rs"),
    "utf8",
  );
  const bindingRlsMigration = readTree(
    path.join(
      root,
      "crates/modules/rustok-modules/src/migrations/m20260720_000032_artifact_binding_operation_rls.rs",
    ),
    "utf8",
  );
  const tenantScopeCalls =
    bindingStore.match(/configure_tenant_scope\s*\(/g)?.length ?? 0;
  if (tenantScopeCalls < 3) {
    fail(
      "artifact binding claim, completion, and abandonment must set transaction-local tenant scope",
    );
  }
  if (
    !bindingRlsMigration.includes("module_artifact_binding_operations_scope") ||
    !bindingRlsMigration.includes("current_setting('rustok.tenant_id', true)")
  ) {
    fail(
      "artifact binding operation persistence must keep its PostgreSQL tenant RLS policy",
    );
  }

  // Supplemental source guard only; runtime and fleet gates remain separate.
  const objectMigration = readTree(
    path.join(ownerRoot, "data_object_migration.rs"), "utf8",
  );
  const objectMigrationSchema = readTree(
    path.join(ownerRoot, "migrations/m20260903_000048_artifact_data_object_copy_operations.rs"), "utf8",
  );
  const recoveryOwner = readTree(
    path.join(ownerRoot, "data_post_purge_recovery.rs"), "utf8",
  );
  for (const fragment of [
    "ArtifactDataObjectMigrationAuthorizer",
    "storage: StorageRuntime",
    "expected_source_namespace_revision",
    "expected_target_namespace_revision",
    "request_digest: crate::idempotency::semantic_request_digest(request)",
    "inventory_digest: digest_json(&inventory)",
    "source_storage_key",
    "target_storage_key",
    "PutMode::Create",
    "self.storage.objects.get",
    "crate::installation::sha256_digest(bytes)",
    "operation.committed",
    "ensure_namespace_not_migration_held_on",
  ]) {
    if (!objectMigration.replace(/\s+/g, "").includes(fragment.replace(/\s+/g, ""))) {
      fail(`object migration must retain its canonical physical-copy contract: ${fragment}`);
    }
  }
  for (const fragment of [
    "module_artifact_data_object_migration_operations",
    "FOREIGN KEY (migration_operation_id,tenant_id,data_owner_id",
    "artifact_data_migration_reference_guard",
    "artifact_data_migration_root_guard",
    "migration_write_guard",
    "Object migration evidence is immutable",
  ]) {
    if (!objectMigrationSchema.replace(/\s+/g, "").includes(fragment.replace(/\s+/g, ""))) {
      fail(`object migration must retain durable reservation/hold schema: ${fragment}`);
    }
  }
  if (!readTree(artifactDataOwnerPath, "utf8").includes("ensure_namespace_not_migration_held_on")
      || !recoveryOwner.includes("ensure_namespace_not_migration_held_on")) {
    fail("purge and recovery serving CAS must reject shared maintenance namespace holds");
  }

  // Supplemental contract guard; these markers do not prove runtime/fleet safety.
  const recordCopier = readTree(path.join(ownerRoot, "data_copier.rs"), "utf8");
  const recordCopySchema = readTree(
    path.join(ownerRoot, "migrations/m20260903_000047_artifact_data_copy_operations.rs"), "utf8",
  );
  for (const fragment of [
    "ArtifactDataCopyAuthorizer", "authorize_copy_on(&transaction", "lock_artifact_data_namespace_on",
    "expected_source_namespace_revision", "expected_target_namespace_revision",
    "crate::idempotency::semantic_request_digest(&request)",
    "validate_authority", "synchronize_artifact_data_indexes", "receipt.next_page_cursor != request.page_cursor",
    "source_state != \"verified\"", "target_state != \"staging\"", "request_json", "receipt_json",
    "reserve_page", "reconcile_pending_pages", "frozen_page_json", "frozen_page_digest",
    "status='committing'", "status='committed'", "ensure_namespace_not_migration_held_on",
    "policy_revision: authority.target_scope.policy_revision",
    "receipt.is_terminal_page != receipt.next_page_cursor.is_none()",
  ]) {
    if (!recordCopier.replace(/\s+/g, "").includes(fragment.replace(/\s+/g, ""))) {
      fail(`record copier must retain its canonical owner transaction contract: ${fragment}`);
    }
  }
  for (const fragment of [
    "UNIQUE(tenant_id,data_owner_id,idempotency_key)", "request_digest", "receipt_digest",
    "frozen_page_json", "frozen_page_digest", "'preparing'", "'committing'", "'committed'",
    "record_copy_hold", "is_terminal_page", "newer.expected_target_namespace_revision>copy.expected_target_namespace_revision",
    "FOREIGN KEY(tenant_id,data_owner_id,source_namespace_instance_id)",
    "FOREIGN KEY(tenant_id,data_owner_id,target_namespace_instance_id)",
    "BEFORE UPDATE OR DELETE", "Artifact record-copy receipts are immutable",
  ]) {
    if (!recordCopySchema.replace(/\s+/g, "").includes(fragment.replace(/\s+/g, ""))) {
      fail(`record copier must retain its immutable exact-replay schema: ${fragment}`);
    }
  }
  if (/ArtifactDataCrossRevisionCopier|CrossRevisionDataCopy|reconcile_stale_intents/.test(recordCopier)
      || /status IN \('intent'/.test(recordCopySchema)) {
    fail("record copier must not retain the superseded API or stale-intent failure sweep");
  }
  if (!objectMigrationSchema.includes("record_copy_hold")
      || !readTree(artifactDataOwnerPath, "utf8").includes("record_copy_hold")) {
    fail("record and object maintenance must share source/target namespace holds");
  }

  console.log(
    "[verify-module-control-plane-write-path] owner boundaries and dependency isolation verified",
  );
} catch (error) {
  if (
    error instanceof Error &&
    error.message.startsWith("[verify-module-control-plane-write-path]")
  ) {
    console.error(error.message);
    process.exit(1);
  }
  throw error;
}
