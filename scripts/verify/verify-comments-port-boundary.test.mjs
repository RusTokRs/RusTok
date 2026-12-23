#!/usr/bin/env node

import test from "node:test";
import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { spawnSync } from "node:child_process";
import { isCurrentCommentsThreadContract, matchesBlogCommentsOperations } from "./lib/comments-fba-contract.mjs";

const verifier = path.resolve("scripts/verify/verify-comments-port-boundary.mjs");
const registryPath = "crates/modules/rustok-comments/contracts/comments-fba-registry.json";
const evidencePath =
  "crates/modules/rustok-comments/contracts/evidence/comments-contract-test-static-matrix.json";
const sharedPolicyPath = "crates/libs/rustok-api/src/ports.rs";
const providerPath = "crates/modules/rustok-comments/src/ports.rs";
const providerApiPath = "crates/modules/rustok-comments/ports/src/thread.rs";
const publicReadPath = "crates/modules/rustok-comments/src/public_read.rs";
const dtoPath = "crates/modules/rustok-comments/ports/src/dto.rs";
const portableManifestPath = "crates/modules/rustok-comments/ports/Cargo.toml";
const richtextPath = "crates/modules/rustok-comments/src/richtext.rs";
const planPath = "crates/modules/rustok-comments/docs/implementation-plan.md";
const verifierPath = "scripts/verify/verify-comments-port-boundary.mjs";
const selfTestPath = "scripts/verify/verify-comments-port-boundary.test.mjs";

const operations = [
  "create_comment",
  "get_comment",
  "list_comments_for_target",
  "list_public_comments_for_target",
  "update_comment",
  "set_comment_status",
  "set_thread_status",
  "delete_comment",
];
const writeOperations = [
  "create_comment",
  "update_comment",
  "set_comment_status",
  "set_thread_status",
  "delete_comment",
];
const readOperations = [
  "get_comment",
  "list_comments_for_target",
  "list_public_comments_for_target",
];

function write(root, relativePath, content) {
  const target = path.join(root, relativePath);
  mkdirSync(path.dirname(target), { recursive: true });
  writeFileSync(target, content);
}

function operationSource(operation, { missingWritePolicy, publicBypass, missingPrincipalBinding } = {}) {
  const writeOperation = writeOperations.includes(operation);
  const policy = writeOperation
    ? missingWritePolicy && operation === "create_comment"
      ? ""
      : "context.require_policy(PortCallPolicy::write())?;"
    : "context.require_policy(PortCallPolicy::read())?;";
  if (operation === "list_public_comments_for_target") {
    return `
      async fn list_public_comments_for_target(
        &self,
        context: PortContext,
        target_type: String,
        target_id: Uuid,
        filter: ListCommentsFilter,
        fallback_locale: Option<String>,
      ) -> Result<(Vec<CommentListItem>, u64), PortError> {
        ${policy}
        ${
          publicBypass
            ? "self.list_comments_for_target(context, target_type, target_id, filter, fallback_locale).await"
            : "crate::public_read::list_public_comments_for_target(&self.db, tenant_id, &target_type, target_id, filter, fallback_locale.as_deref()).await.map_err(comments_error_to_port_error)"
        }
      }
    `;
  }
  return `
    async fn ${operation}(&self, context: PortContext) -> Result<CommentRecord, PortError> {
      ${policy}
      ${writeOperation && !missingPrincipalBinding ? "bind_idempotency_actor(&context, &request);" : ""}
      self.service.${operation}().await.map_err(comments_error_to_port_error)
    }
  `;
}

function fixture({
  missingOperation = false,
  storageInContract = false,
  missingApiOperation = false,
  missingWritePolicy = false,
  publicBypass = false,
  missingApprovedFilter = false,
  unscopedPublicRead = false,
  missingErrorMapping = false,
  missingPrincipalBinding = false,
  promoteRemoteProfile = false,
  promoteRuntime = false,
} = {}) {
  const root = mkdtempSync(path.join(tmpdir(), "rustok-comments-port-boundary-"));
  const fixtureOperations = missingOperation
    ? operations.filter((operation) => operation !== "get_comment")
    : operations;
  const apiOperations = missingApiOperation
    ? operations.filter((operation) => operation !== "get_comment")
    : operations;
  const sourceProfiles = promoteRemoteProfile
    ? ["in_process", "remote_adapter_placeholder"]
    : ["in_process"];
  const pendingProfiles = promoteRemoteProfile ? [] : ["remote_adapter_placeholder"];
  const runtimeStatus = promoteRuntime ? "executed" : "pending";

  write(
    root,
    sharedPolicyPath,
    `
      pub struct PortCallPolicy { requires_deadline: bool, requires_idempotency_key: bool }
      impl PortCallPolicy {
        pub const fn read() -> Self { Self { requires_deadline: true, requires_idempotency_key: false } }
        pub const fn write() -> Self { Self { requires_deadline: true, requires_idempotency_key: true } }
      }
      fn require_policy() { self.require_write_semantics(); self.require_read_semantics(); }
    `,
  );

  write(root, portableManifestPath, `name = "rustok-comments-ports"
[dependencies]
rustok-api.workspace = true
${storageInContract ? "sea-orm.workspace = true" : ""}`);
  write(
    root,
    providerApiPath,
    `
      use rustok_api::{PortContext, PortError};
      pub trait CommentsThreadPort: Send + Sync {
        ${apiOperations.map((operation) => `async fn ${operation}(&self);`).join("\n")}
      }
    `,
  );
  write(
    root,
    providerPath,
    `
      pub use rustok_comments_ports::thread::*;
      use rustok_api::{PortContext, PortError};
      struct InProcessCommentsThreadProvider { db: DatabaseConnection, service: CommentsService }
      use rustok_api::PortActor;
      struct CommentsIdempotencyRequest<'a, T> { actor: &'a PortActor, request: &'a T }
      fn bind_idempotency_actor<'a, T: serde::Serialize>(context: &'a PortContext, request: &'a T) -> CommentsIdempotencyRequest<'a, T> { CommentsIdempotencyRequest { actor: &context.actor, request } }
      pub fn in_process_comments_thread_port() {
        CommentsService::with_event_bus(db.clone(), event_bus);
      }
      impl CommentsThreadPort for InProcessCommentsThreadProvider {
        ${fixtureOperations
          .map((operation) =>
            operationSource(operation, { missingWritePolicy, publicBypass, missingPrincipalBinding }),
          )
          .join("\n")}
      }
      fn parse_tenant_id(context: &PortContext) {}
      fn comments_error_to_port_error(error: CommentsError) {
        CommentsError::Database(source);
        ${missingErrorMapping ? "" : 'PortError::unavailable("comments.database", source.to_string());'}
        CommentsError::EventPublication(message);
        PortErrorKind::NotFound;
        PortErrorKind::Conflict;
        PortErrorKind::Forbidden;
        PortError::validation("comments.validation", message);
      }
    `,
  );

  write(
    root,
    publicReadPath,
    `
      comment_thread::Column::TenantId.eq(tenant_id);
      comment_thread::Column::TargetType.eq(target_type);
      comment_thread::Column::TargetId.eq(target_id);
      comment::Column::TenantId.eq(tenant_id);
      comment::Column::DeletedAt.is_null();
      ${missingApprovedFilter ? "" : "comment::Column::Status.eq(StoredCommentStatus::Approved);"}
      filter.per_page.clamp(1, MAX_PUBLIC_COMMENTS_PER_PAGE);
      IsolationLevel::RepeatableRead;
      AccessMode::ReadOnly;
      .one(&txn);
      .paginate(&txn, per_page);
      .all(&txn);
      txn.commit().await?;
      ${unscopedPublicRead ? ".all(db);" : ""}
      project_comment_body(&resolved.body)?;
      projection.plain_text.chars().take(200);
    `,
  );

  write(
    root,
    dtoPath,
    `
      pub body: RichTextDocument
      pub body: Option<RichTextDocument>
      pub body: RichTextView
      pub body_text: String
      pub body_preview: String
    `,
  );

  write(
    root,
    richtextPath,
    `
      serialize_comment_body(document: RichTextDocument)
      validate_and_normalize(document, RichTextProfile::Comment)
      project_comment_body(raw: &str)
      parse_json(raw, RichTextProfile::Comment)
      plain_text(&document, RichTextProfile::Comment)
      project(&document, RichTextProfile::Comment)
    `,
  );

  const cases = operations.map((operation) => ({
    operation,
    assertions: ["typed_port_error_mapping", "context_deadline_preserved", ...(writeOperations.includes(operation) ? ["idempotency_principal_bound"] : [])],
    runtime_evidence: "pending",
  }));
  const fallbackSmoke = {
    status: "planned",
    profiles: ["embedded_native"],
    degraded_modes: ["hide_comment_form", "show_cached_thread_snapshot"],
    runtime_evidence: "pending",
  };

  write(
    root,
    evidencePath,
    JSON.stringify({
      schema_version: 2,
      module: "comments",
      surface: "comments_thread_port_boundary",
      role: "provider",
      generated_from: registryPath,
      status: "source_verified_no_compile",
      compile_policy: "not_run_by_request",
      runtime_status: runtimeStatus,
      source_contract: {
        shared_port_policy: sharedPolicyPath,
        provider_port: providerPath,
        provider_api: providerApiPath,
        public_projection: publicReadPath,
        dto: dtoPath,
        richtext: richtextPath,
        provider_registry: registryPath,
      },
      profiles: {
        source_verified: sourceProfiles,
        pending: pendingProfiles,
      },
      cases,
      fallback_smoke: fallbackSmoke,
    }),
  );

  write(
    root,
    registryPath,
    JSON.stringify({
      schema_version: 5,
      module: "comments",
      role: "provider",
      status: "boundary_ready",
      contract_id: "comments.thread",
      ports: [
        {
          name: "CommentsThreadPort",
          operations,
          write_operations: writeOperations,
          read_operations: readOperations,
          idempotency_binding: ["tenant_scope", "owner", "operation", "idempotency_key", "actor", "request_payload"],
        },
      ],
      verification_chain: {
        source_gates: {
          comments_port_boundary: {
            package_script: "verify:comments:port-boundary",
            test_package_script: "test:verify:comments:port-boundary",
            verifier: verifierPath,
            self_test: selfTestPath,
            evidence: evidencePath,
          },
        },
      },
      contract_tests: {
        status: "source_verified_no_compile",
        runtime_status: runtimeStatus,
        runner: verifierPath,
        source_profiles: sourceProfiles,
        pending_profiles: pendingProfiles,
        cases,
        fallback_smoke: fallbackSmoke,
      },
    }),
  );

  write(
    root,
    "package.json",
    JSON.stringify({
      scripts: {
        "verify:comments:port-boundary": `node ${verifierPath}`,
        "test:verify:comments:port-boundary": `node ${selfTestPath}`,
      },
    }),
  );
  write(
    root,
    planPath,
    "comments-contract-test-static-matrix.json verify:comments:port-boundary test:verify:comments:port-boundary source_verified_no_compile remote adapter remains pending",
  );

  return root;
}

function run(root) {
  return spawnSync(process.execPath, [verifier], {
    cwd: path.resolve("."),
    env: { ...process.env, RUSTOK_VERIFY_REPO_ROOT: root },
    encoding: "utf8",
  });
}

function expectRejected(options, pattern) {
  const root = fixture(options);
  try {
    const result = run(root);
    assert.notEqual(result.status, 0, result.stdout);
    if (pattern) assert.match(result.stderr, pattern);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}

test("accepts the Comments in-process provider source boundary", () => {
  const root = fixture();
  try {
    const result = run(root);
    assert.equal(result.status, 0, result.stderr || result.stdout);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("rejects a missing provider operation", () => {
  expectRejected({ missingOperation: true }, /missing async fn get_comment/);
});


test("rejects a missing API contract operation", () => {
  expectRejected({ missingApiOperation: true }, /missing async fn get_comment/);
});

test("rejects a write operation without shared policy", () => {
  expectRejected({ missingWritePolicy: true }, /create_comment.*missing context\.require_policy/);
});

test("rejects a write operation without principal-bound idempotency", () => {
  expectRejected({ missingPrincipalBinding: true }, /principal binding.*missing bind_idempotency_actor/);
});

test("rejects public reads that delegate to the authenticated list", () => {
  expectRejected({ publicBypass: true }, /public projection/);
});

test("rejects public projection without approved-only filtering", () => {
  expectRejected({ missingApprovedFilter: true }, /CommentStatus::Approved/);
});

test("rejects missing typed database error mapping", () => {
  expectRejected({ missingErrorMapping: true }, /comments\.database/);
});

test("rejects source promotion of the remote placeholder", () => {
  expectRejected({ promoteRemoteProfile: true }, /source-verified profile drift|source profile drift/);
});

test("rejects runtime promotion without retained execution", () => {
  expectRejected({ promoteRuntime: true }, /execution policy drift|contract-test status\/runner drift/);
});

test("rejects public snapshot queries outside the owner transaction", () => {
  expectRejected({ unscopedPublicRead: true }, /public snapshot queries must share the owner read transaction/);
});

test("Comments provider, runtime smoke and Blog use only the current contract", () => {
  const readJson = (file) => JSON.parse(readFileSync(file, "utf8"));
  const provider = readJson(registryPath);
  const smoke = readJson(provider.evidence.runtime_order_smoke);
  const blog = readJson("crates/modules/rustok-blog/contracts/blog-fba-registry.json");
  const dependency = blog.provider_dependencies.find((entry) => entry.module === "comments");
  for (const entry of [provider, smoke, dependency]) {
    assert.equal(isCurrentCommentsThreadContract(entry), true);
    assert.equal(isCurrentCommentsThreadContract({ ...entry, contract_version: "legacy" }), false);
    assert.equal(isCurrentCommentsThreadContract({ ...entry, contract_id: "comments.thread.v2" }), false);
  }
  assert.equal(matchesBlogCommentsOperations(blog, dependency, provider), true);
  assert.ok(!dependency.operations.includes("set_thread_status"), "Blog does not claim owner-only thread moderation");
  const missing = structuredClone(provider);
  const port = missing.ports.find((entry) => entry.name === dependency.port);
  port.operations = port.operations.filter((operation) => operation !== dependency.operations[0]);
  assert.equal(matchesBlogCommentsOperations(blog, dependency, missing), false);
  assert.equal(matchesBlogCommentsOperations(blog, {
    ...dependency,
    operations: [...dependency.operations, "set_thread_status"],
  }, provider), false);
});


test("rejects storage in the portable Comments package", () => {
  expectRejected({ storageInContract: true }, /forbidden sea-orm/);
});
