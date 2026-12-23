import { existsSync, readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const repoRoot = fileURLToPath(new URL("../../", import.meta.url));
const contractPath = path.join(
  repoRoot,
  "crates/modules/rustok-reactions/contracts/reactions-foundation.json",
);
const contract = JSON.parse(readFileSync(contractPath, "utf8"));

function fail(message) {
  throw new Error(`Reactions foundation verification failed: ${message}`);
}

function read(relativePath) {
  const absolute = path.join(repoRoot, relativePath);
  if (!existsSync(absolute)) fail(`missing required file ${relativePath}`);
  return readFileSync(absolute, "utf8");
}

if (contract.schema_version !== 2) fail("unsupported contract schema version");
if (contract.module !== "reactions") fail("contract module must be reactions");
if (contract.contract !== "reactions_foundation_v2") {
  fail("unexpected contract identity");
}

for (const relativePath of contract.required_files) read(relativePath);

const ownerCargo = read("crates/modules/rustok-reactions/Cargo.toml");
const apiCargo = read(`${contract.api_crate}/Cargo.toml`);
const nativeCargo = read(`${contract.native_composition_crate}/Cargo.toml`);
for (const dependency of contract.forbidden_api_dependencies) {
  if (apiCargo.includes(dependency)) fail(`portable contract imports forbidden dependency ${dependency}`);
}
for (const required of ["rustok-reactions-ports.workspace = true", "rustok-reactions-embedded.workspace = true"]) {
  if (!ownerCargo.includes(required)) fail(`owner is not bound to ${required}`);
}
if (!nativeCargo.includes("rustok-reactions-ports.workspace = true") || nativeCargo.includes("rustok-reactions =")) {
  fail("native factory composition must depend on the port, never the owner implementation");
}
const ownerSource = [
  read("crates/modules/rustok-reactions/src/lib.rs"),
  read(`${contract.api_crate}/src/model.rs`),
  read("crates/modules/rustok-reactions/src/module.rs"),
  read(`${contract.api_crate}/src/provider.rs`),
  read(`${contract.native_composition_crate}/src/lib.rs`),
  read("crates/modules/rustok-reactions/src/service.rs"),
].join("\n");

for (const symbol of contract.required_api_symbols) {
  if (!ownerSource.includes(symbol)) fail(`Reactions is missing ${symbol}`);
}
for (const limit of contract.required_limits) {
  if (!ownerSource.includes(limit)) fail(`Reactions is missing bound ${limit}`);
}
for (const dependency of contract.forbidden_owner_dependencies) {
  if (ownerCargo.includes(dependency)) {
    fail(`owner imports forbidden producer/transport dependency ${dependency}`);
  }
}

for (const fragment of [
  "tenant_id",
  "subject_revision",
  "command_id",
  "actor_id",
  "ReactionSelectionPolicy",
  "register_reaction_subject_provider",
  "materialize_reaction_subject_registry",
]) {
  if (!ownerSource.includes(fragment)) fail(`Reactions API is missing ${fragment}`);
}

for (const fragment of [
  "ReactionsModule",
  "ensure_reaction_subject_registry",
  "ensure_reaction_subject_factory_registry",
  '&["events"]',
  "impl ReactionReadPort for ReactionsService",
  "impl ReactionWritePort for ReactionsService",
]) {
  if (!ownerSource.includes(fragment)) fail(`owner boundary is missing ${fragment}`);
}

for (const forbiddenPath of [
  "crates/modules/rustok-reactions/admin",
]) {
  if (existsSync(path.join(repoRoot, forbiddenPath))) {
    fail(`foundation unexpectedly contains ${forbiddenPath}`);
  }
}

const modules = read("modules.toml");
if (!/^reactions\s*=\s*\{[^\n]*crate\s*=\s*"rustok-reactions"/mu.test(modules)) {
  fail("modules.toml does not register the reactions owner");
}
const defaultEnabled = modules.match(/default_enabled\s*=\s*\[[\s\S]*?\]/mu)?.[0] ?? "";
if (/"reactions"/u.test(defaultEnabled)) {
  fail("reactions must remain outside default_enabled");
}

const manifest = read("crates/modules/rustok-reactions/rustok-module.toml");
for (const fragment of [
  'slug = "reactions"',
  'entry_type = "ReactionsModule"',
  'events = { version_req = ">=0.1.0" }',
]) {
  if (!manifest.includes(fragment)) fail(`module manifest is missing ${fragment}`);
}

const forumPlan = read("crates/modules/rustok-forum/docs/implementation-plan.md");
for (const fragment of [
  "| Reaction catalog, actor reactions and aggregate reaction counts | `rustok-reactions` |",
  "| `FORUM-18` | `in_progress` |",
  "Forum provider factory supports `topic` and `reply`",
  "optional `mod-reactions`",
  "Existing Forum votes remain Forum semantics",
]) {
  if (!forumPlan.includes(fragment)) fail(`Forum plan is missing ${fragment}`);
}

const forumOwnership = JSON.parse(
  read("crates/modules/rustok-forum/contracts/forum-shared-capability-ownership.json"),
);
if (forumOwnership.required_shared_owners.reactions !== "rustok-reactions") {
  fail("Forum ownership contract does not name the active Reactions owner");
}

console.log("Reactions neutral capability foundation verified.");
