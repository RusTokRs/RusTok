import fs from "node:fs";
import path from "node:path";

const root = process.cwd();
const failures = [];
const read = (relative) => fs.readFileSync(path.join(root, relative), "utf8");
const files = {
  apiCargo: "crates/modules/rustok-moderation/ports/Cargo.toml",
  apiModel: "crates/modules/rustok-moderation/ports/src/model.rs",
  apiProvider: "crates/modules/rustok-moderation/ports/src/subject.rs",
  nativeProvider: "crates/modules/rustok-moderation/embedded/src/provider.rs",
  apiOperations: "crates/modules/rustok-moderation/ports/src/operations.rs",
  ownerCargo: "crates/modules/rustok-moderation/Cargo.toml",
  ownerDomain: "crates/modules/rustok-moderation/ports/src/domain.rs",
  ownerPorts: "crates/modules/rustok-moderation/src/ports.rs",
  ownerService: "crates/modules/rustok-moderation/src/service.rs",
  decide: "crates/modules/rustok-moderation/src/commands/case_decide.rs",
  entity: "crates/modules/rustok-moderation/src/entities/moderation_decision_effect.rs",
  migration: "crates/modules/rustok-moderation/src/migrations/m20260723_000003_create_moderation_decision_effects.rs",
};

for (const relative of Object.values(files)) {
  if (!fs.existsSync(path.join(root, relative))) {
    failures.push(`missing moderation API artifact: ${relative}`);
  }
}

const requireMarkers = (relative, markers) => {
  const source = read(relative);
  for (const marker of markers) {
    if (!source.includes(marker)) {
      failures.push(`${relative}: missing marker ${JSON.stringify(marker)}`);
    }
  }
};

if (failures.length === 0) {
  const apiCargo = read(files.apiCargo);
  for (const forbidden of ["rustok-moderation =", "rustok-moderation-embedded", "sea-orm", "rustok-core", '"runtime"', '"server"']) {
    if (apiCargo.includes(forbidden)) {
      failures.push(`${files.apiCargo}: neutral API contains forbidden owner dependency ${JSON.stringify(forbidden)}`);
    }
  }

  requireMarkers(files.apiModel, [
    "ModerationSubjectKind",
    "ModerationScopeRef",
    "ModerationDecisionEffect",
    "MODERATION_DECISION_EFFECT_SCHEMA_V1",
    "SuspendSubject",
    "effective_until",
    "MAX_MODERATION_EFFECT_CAPABILITIES",
    "validate_for_decision_kind",
    "ApplyModerationDecisionCommand",
    "ModerationDecisionApplication",
  ]);
  requireMarkers(files.apiProvider, [
    "ModerationSubjectCommandPort",
    "ModerationSubjectAdapterKey",
    "module: String",
    "kind: ModerationSubjectKind",
    "pub fn module(&self)",
  ]);
  requireMarkers(files.apiOperations, ["ModerationCommandPort", "ModerationReadPort", "ModerationRecoveryCommandPort"]);
  requireMarkers(files.nativeProvider, [
    "ModerationSubjectAdapterRegistry",
    "ModerationSubjectAdapterFactoryRegistry",
    "DuplicateAdapter",
    "DuplicateFactory",
    "FactoryKeyMismatch",
    "require_registration_owner",
    "ConflictingRegistration",
    "register_bound_arc",
    "materialize_moderation_subject_adapter_registry",
  ]);
  for (const forbidden of ["pub module: String", "pub kind: ModerationSubjectKind"]) {
    if (read(files.apiProvider).includes(forbidden)) {
      failures.push(`${files.apiProvider}: adapter key bypasses validated construction with ${JSON.stringify(forbidden)}`);
    }
  }
  requireMarkers(files.ownerCargo, ['name = "rustok-moderation"']);
  requireMarkers(files.ownerDomain, [
    "pub use crate::model",
    "pub effect: ModerationDecisionEffect",
    "pub effect: Option<ModerationDecisionEffect>",
  ]);
  requireMarkers(files.ownerPorts, ["pub use rustok_moderation_ports::", "ModerationSubjectCommandPort"]);
  if (read(files.ownerPorts).includes("pub trait ModerationSubjectCommandPort")) {
    failures.push(`${files.ownerPorts}: owner crate redeclares the neutral subject port`);
  }
  requireMarkers(files.decide, [
    "validate_for_decision_kind",
    '"version": 2',
    '"effect": &command.effect',
    "moderation_decision_effect::ActiveModel",
    "effect_schema_version",
    "Some((command.decision_kind, command.effect))",
  ]);
  requireMarkers(files.ownerService, [
    "parse_stored_effect",
    "stored moderation decision effect version does not match its envelope",
    "stored moderation decision effect kind does not match decision kind",
    "validate_for_decision_kind(effect_kind)",
    "effect: Option<(ModerationDecisionKind, ModerationDecisionEffect)>",
  ]);
  requireMarkers(files.entity, [
    'table_name = "moderation_decision_effects"',
    "schema_version",
    "effect_kind",
    "effect_payload",
  ]);
  requireMarkers(files.migration, [
    "ModerationDecisionEffects::Table",
    "ux_moderation_decisions_tenant_id",
    "fk_moderation_decision_effects_tenant_decision",
    "schema_version >= 1",
  ]);
}

if (failures.length > 0) {
  console.error("Moderation neutral API boundary verification failed:");
  for (const failure of failures) console.error(`- ${failure}`);
  process.exit(1);
}

console.log("Moderation neutral API, sealed registry, typed effect, owner bridge, hash binding, persistence, and stored-integrity source checks passed.");
