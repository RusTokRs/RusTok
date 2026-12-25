#!/usr/bin/env node

import { test } from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";

const scriptPath = path.resolve(
  path.dirname(fileURLToPath(import.meta.url)),
  "verify-channel-lifecycle-invariants.mjs",
);
const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");

const FIXTURE_FILES = [
  "crates/modules/rustok-channel/src/migrations/m20261126_000013_channel_lifecycle_invariants.rs",
  "crates/modules/rustok-channel/src/services/channel_service.rs",
  "crates/modules/rustok-channel/src/error.rs",
  "crates/modules/rustok-channel/src/ports.rs",
  "crates/modules/rustok-channel/src/entities/channel.rs",
  "crates/modules/rustok-channel/src/entities/channel_target.rs",
  "apps/server/src/controllers/channel.rs",
  "crates/modules/rustok-channel/tests/lifecycle_invariants_sqlite.rs",
  "crates/modules/rustok-channel/tests/lifecycle_invariants_postgres.rs",
  "crates/modules/rustok-commerce/src/controllers/store/mod.rs",
  "crates/modules/rustok-channel/src/translation_target.rs",
  "crates/modules/rustok-channel/admin/src/transport/native_server_adapter.rs",
  "crates/modules/rustok-channel/src/migrations/m20261213_000018_unique_channel_target_identity.rs",
  "crates/modules/rustok-channel/src/homepage_assignments.rs",
  "crates/modules/rustok-channel/src/homepage_web_routing.rs",
  "crates/modules/rustok-auth/src/oauth_reference.rs",
  "crates/modules/rustok-auth/ports/Cargo.toml",
  "apps/server/src/services/host_runtime.rs",
  "crates/modules/rustok-channel/Cargo.toml",
  "crates/modules/rustok-events-module/Cargo.toml",
  "crates/modules/rustok-channel/admin/src/ui/leptos/channel_card.rs",
  "crates/modules/rustok-channel/tests/index_identity_postgres.rs",
];

function buildFixture(mutate = () => {}) {
  const root = mkdtempSync(path.join(tmpdir(), "channel-lifecycle-invariants-"));
  const originals = new Map();
  for (const relativePath of FIXTURE_FILES) {
    const source = readFileSync(path.join(repoRoot, relativePath), "utf8");
    originals.set(relativePath, source);
    const target = path.join(root, relativePath);
    mkdirSync(path.dirname(target), { recursive: true });
    writeFileSync(target, source);
  }
  mutate({
    root,
    write(relativePath, content) {
      assert.notEqual(content, originals.get(relativePath), `mutation must change ${relativePath}`);
      const target = path.join(root, relativePath);
      mkdirSync(path.dirname(target), { recursive: true });
      writeFileSync(target, content);
    },
    original(relativePath) {
      return originals.get(relativePath);
    },
  });
  return root;
}

function run(root) {
  return spawnSync(process.execPath, [scriptPath], {
    encoding: "utf8",
    env: { ...process.env, RUSTOK_VERIFY_REPO_ROOT: root },
  });
}

function expectFailure(mutate, expectedFragment) {
  const root = buildFixture(mutate);
  try {
    const result = run(root);
    assert.equal(result.status, 1, `expected failure, got ${result.status}`);
    assert.match(result.stderr, new RegExp(expectedFragment.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")));
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}

const MIGRATION = FIXTURE_FILES[0];
const SERVICE = FIXTURE_FILES[1];
const ENTITY_CHANNEL = FIXTURE_FILES[4];
const CONTROLLER = FIXTURE_FILES[6];

test("passes on the current repository state", () => {
  const root = buildFixture();
  try {
    const result = run(root);
    assert.equal(result.status, 0, result.stderr);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("fails when a partial unique index loses its predicate", () => {
  expectFailure(({ write, original }) => {
    write(
      MIGRATION,
      original(MIGRATION)
        .replace("    WHERE is_primary;", "    ;")
        .replace("    WHERE is_primary = 1;", "    ;"),
    );
  }, "uq_channel_targets_channel_primary partial");
});

test("fails when the composite tenant/channel foreign key is dropped", () => {
  expectFailure(({ write, original }) => {
    write(
      MIGRATION,
      original(MIGRATION).replace(
        /FOREIGN KEY \(tenant_id, channel_id\)[\s\S]*?ON DELETE CASCADE;/,
        "FOREIGN KEY (channel_id) REFERENCES channels (id) ON DELETE CASCADE;",
      ),
    );
  }, "composite tenant/channel FK");
});

test("fails when the legacy repair runs after the index is created", () => {
  expectFailure(({ write, original }) => {
    const source = original(MIGRATION);
    const repair = source.indexOf("WITH ranked_primary AS (");
    const index = source.indexOf("CREATE UNIQUE INDEX IF NOT EXISTS uq_channel_targets_channel_primary");
    const reordered =
      source.slice(0, repair) +
      source.slice(index) +
      source.slice(repair, index) +
      source.slice(index);
    write(MIGRATION, reordered);
  }, "repair order");
});

test("fails when channels.status is not dropped", () => {
  expectFailure(({ write, original }) => {
    write(
      MIGRATION,
      original(MIGRATION).replace("ALTER TABLE channels DROP COLUMN IF EXISTS status;", ""),
    );
  }, "postgres up() retires channels.status");
});

test("fails when down() stops restoring the retired column", () => {
  expectFailure(({ write, original }) => {
    write(
      MIGRATION,
      original(MIGRATION).replace("ColumnDef::new(Channels::Status)", "ColumnDef::new(Channels::Name)"),
    );
  }, "down() restores channels.status");
});

test("fails when default promotion stops mapping the unique violation", () => {
  expectFailure(({ write, original }) => {
    write(
      SERVICE,
      original(SERVICE).replace(
        'map_unique_violation(error, "promote the tenant default channel")',
        "ChannelError::Database(error)",
      ),
    );
  }, "default promotion must map conflicts");
});

test("fails when deactivation promotes a default outside its transaction", () => {
  expectFailure(({ write, original }) => {
    write(
      SERVICE,
      original(SERVICE).replace(
        "self.promote_locked_channel(&txn, successor, now)",
        "self.promote_locked_channel(&self.db, successor, now)",
      ),
    );
  }, "set_channel_active must promote the successor after the old default is retired");
});

test("fails when the default pointer is set before it is cleared", () => {
  expectFailure(({ write, original }) => {
    const source = original(SERVICE);
    const start = source.indexOf("async fn replace_default_channel(");
    const clear = source.indexOf("        let previous = channel::Entity::find()", start);
    const promote = source.indexOf("        let promoted = self.promote_locked_channel(&txn, target, now).await?;", clear);
    const after = source.indexOf("\n", promote) + 1;
    assert.ok(start >= 0 && start < clear && clear < promote && promote < after);
    write(
      SERVICE,
      source.slice(0, clear) +
        source.slice(promote, after) +
        source.slice(clear, promote) +
        source.slice(after),
    );
  }, "manual default replacement demotes the old default before promoting the new one");
});

test("fails when remove_resolution_rule goes back to ActiveModel::delete", () => {
  expectFailure(({ write, original }) => {
    write(
      SERVICE,
      original(SERVICE).replace(
        /let deleted = channel_resolution_policy_rule::Entity::delete_many\(\)[\s\S]*?await\?;/,
        "channel_resolution_policy_rule::ActiveModel::from(rule).delete(&self.db).await?;",
      ),
    );
  }, "ActiveModel::delete()");
});

test("fails when update_channel stops validating the settings shape", () => {
  expectFailure(({ write, original }) => {
    write(
      SERVICE,
      original(SERVICE).replace(
        "input.settings.map(normalize_channel_settings).transpose()?",
        "input.settings",
      ),
    );
  }, "validate the settings shape");
});

test("fails when the channels entity reintroduces a status column", () => {
  expectFailure(({ write, original }) => {
    write(
      ENTITY_CHANNEL,
      original(ENTITY_CHANNEL).replace("pub is_active: bool,", "pub is_active: bool,\n    pub status: String,"),
    );
  }, "must not declare a status column");
});

test("fails when any non-migration file reads channels.status", () => {
  expectFailure(({ write }) => {
    write(
      "crates/modules/rustok-channel/src/services/legacy_reader.rs",
      "pub fn legacy() -> &'static str { \"SELECT channels.status FROM channels\" }\n",
    );
  }, "retired channels.status column");
});

test("fails when a target write goes back to a blanket TargetAlreadyExists", () => {
  expectFailure(({ write, original }) => {
    write(
      SERVICE,
      original(SERVICE).replace(
        /return Err\(\s*classify_target_conflict\([\s\S]*?\.await,?\s*\);/,
        "return Err(ChannelError::TargetAlreadyExists(target_type.as_str().to_string(), target_value.clone()));",
      ),
    );
  }, "must not answer every unique violation as TargetAlreadyExists");
});

test("fails when non-web claims are not channel-scoped", () => {
  expectFailure(({ write, original }) => {
    write(
      SERVICE,
      original(SERVICE).replace(
        "if target_type != ChannelTargetType::WebDomain {",
        "if target_type == ChannelTargetType::WebDomain {",
      ),
    );
  }, "non-web duplicate claims must be channel-scoped");
});

test("fails when a bind upsert reads the row back outside its transaction", () => {
  expectFailure(({ write, original }) => {
    write(
      SERVICE,
      original(SERVICE).replace(
        "let model = selection\n            .one(&txn)",
        "let model = selection\n            .one(&self.db)",
      ),
    );
  }, "must read the row back from the same transaction");
});

test("fails when the SQLite lifecycle suite loses a case", () => {
  const LIFECYCLE_TEST = FIXTURE_FILES[7];
  expectFailure(({ write, original }) => {
    write(
      LIFECYCLE_TEST,
      original(LIFECYCLE_TEST).replace(
        "async fn removing_a_resolution_rule_twice_answers_not_found()",
        "async fn renamed_case()",
      ),
    );
  }, "removing_a_resolution_rule_twice_answers_not_found");
});

test("fails when a foreign OAuth app answers 400 instead of 404", () => {
  expectFailure(({ write, original }) => {
    write(
      CONTROLLER,
      original(CONTROLLER)
        .replace("ChannelError::NotFound(_) => Error::NotFound,", 'ChannelError::NotFound(_) => Error::BadRequest("OAuth app does not belong to the current tenant".to_string()),'),
    );
  }, "must not answer 400");
});

test("fails when the PostgreSQL suite stops proving the composite FK", () => {
  const POSTGRES_TEST = FIXTURE_FILES[8];
  expectFailure(({ write, original }) => {
    write(
      POSTGRES_TEST,
      original(POSTGRES_TEST).replace('"fk_channel_targets_tenant_channel"', '"some_other_constraint"'),
    );
  }, "must prove the composite tenant/channel FK");
});

test("fails when the storefront read turns a channel conflict into a 500", () => {
  const COMMERCE_STORE = FIXTURE_FILES[9];
  expectFailure(({ write, original }) => {
    write(
      COMMERCE_STORE,
      original(COMMERCE_STORE).replace("PortErrorKind::Conflict => (\n            StatusCode::SERVICE_UNAVAILABLE,\n            \"commerce_store_channel_conflict\"", "PortErrorKind::Conflict => (\n            StatusCode::INTERNAL_SERVER_ERROR,\n            \"commerce_store_channel_conflict\""),
    );
  }, "a channel conflict on a storefront read is a retry");
});

test("fails when REST stops answering 409 for the typed conflict", () => {
  expectFailure(({ write, original }) => {
    write(
      CONTROLLER,
      original(CONTROLLER).replace("ChannelError::Conflict(_) =>", "ChannelError::Validation(_) =>"),
    );
  }, "REST maps the conflict");
});


test("fails when a compatibility wrapper bypasses the checked writer", () => {
  expectFailure(({ write, original }) => {
    write(SERVICE, original(SERVICE).replace(
      "self.add_target_checked(channel_id, input, None)",
      "self.add_target_unchecked(channel_id, input)",
    ));
  }, "add_target delegates to the checked owner writer");
});

test("fails when a checked target writer bypasses lifecycle admission", () => {
  expectFailure(({ write, original }) => {
    write(SERVICE, original(SERVICE).replace(
      ".begin_channel_child_write(tenant_id, channel_id)",
      ".begin_unchecked_write(tenant_id, channel_id)",
    ));
  }, "add_target admits the parent before touching targets");
});

test("fails when the stale locale check is removed", () => {
  expectFailure(({ write, original }) => {
    write(SERVICE, original(SERVICE).replace(
      'require_rule_field(\n                    "locale",',
      'ignore_rule_field(\n                    "locale",',
    ));
  }, "locale predicate compares the exact observed catalog value");
});


test("fails when the non-web uniqueness index loses its channel scope", () => {
  const identityMigration = FIXTURE_FILES[12];
  expectFailure(({ write, original }) => {
    write(identityMigration, original(identityMigration).replace(
      "(channel_id, target_type, value)", "(target_type, value)",
    ));
  }, "non-web target identity is channel-scoped in storage");
});

test("fails when REST child mutation re-discovers owner namespace", () => {
  expectFailure(({ write, original }) => {
    const file = "apps/server/src/controllers/channel.rs";
    write(file, original(file).replace(
      ".add_target_for_tenant_checked(tenant.id, channel_id,",
      ".add_target_checked(channel_id,",
    ));
  }, "carries admitted scope into add_target");
});

test("fails when the native policy writer loses admitted namespace", () => {
  expectFailure(({ write, original }) => {
    const file = "crates/modules/rustok-channel/admin/src/transport/native_server_adapter.rs";
    write(file, original(file).replace(
      ".remove_resolution_rule_for_tenant(tenant.id, policy_set_uuid,",
      ".remove_resolution_rule(policy_set_uuid,",
    ));
  }, "carries admitted scope into remove_resolution_rule");
});


test("fails when target deletion leaves its homepage profile behind", () => {
  expectFailure(({ write, original }) => {
    const source = original(SERVICE);
    const start = source.indexOf("pub async fn delete_target_for_tenant_checked(");
    write(SERVICE, source.slice(0, start) + source.slice(start).replace(
      "remove_target_homepage_profile_on", "ignore_target_homepage_profile_on",
    ));
  }, "target deletion retires its homepage profile");
});

test("fails when a stale Web routing target silently inherits", () => {
  expectFailure(({ write, original }) => {
    const file = "crates/modules/rustok-channel/src/homepage_web_routing.rs";
    write(file, original(file) + "\nenum WebRoutingTargetPolicy { InheritIfMissing }\n");
  }, "stale Web routing target must not inherit");
});


test("fails when Channel depends directly on the Tenant engine", () => {
  const manifest = "crates/modules/rustok-channel/Cargo.toml";
  expectFailure(({ write, original }) => {
    write(manifest, original(manifest).replace("[dependencies]", "[dependencies]\nrustok-tenant.workspace = true"));
  }, "must not require the Tenant engine");
});

test("fails when Channel reads Auth storage directly", () => {
  expectFailure(({ write, original }) => {
    write(SERVICE, 'const PRIVATE_QUERY: &str = "SELECT id FROM oauth_apps";\n' + original(SERVICE));
  }, "must not directly query private namespace or Auth tables");
});


test("fails when retired Channel module management reports success", () => {
  expectFailure(({ write, original }) => {
    write(CONTROLLER, original(CONTROLLER).replace("StatusCode::GONE", "StatusCode::OK"));
  }, "Retired module bindings must not report mutation success");
});

test("fails when Channel admin reintroduces per-channel module management", () => {
  const card = "crates/modules/rustok-channel/admin/src/ui/leptos/channel_card.rs";
  expectFailure(({ write, original }) => {
    write(card, original(card) + "\ntransport::bind_module(token, tenant, id, &payload);");
  }, "Channel admin must not manage module availability");
});

test("rejects absent selected Auth participant and substituted admission proof", () => {
  expectFailure(({ original, write }) => {
    write(SERVICE, original(SERVICE).replace("active.matches(tenant_id, oauth_app_id)", "active.app_id == oauth_app_id"));
  }, "OAuth admission verifies the selected provider's exact identity");
  expectFailure(({ original, write }) => {
    write(SERVICE, original(SERVICE).replace("verify_pinned_oauth_applications(tenant_id, &app_ids, &pinned)", "pinned.len() == app_ids.len()"));
  }, "OAuth parent pin verifies the exact ordered proof");
});

test("fails when a host accepts OAuth directory without the exact tenant proof", () => {
  for (const [file, label] of [
    [CONTROLLER, "REST admin verifies the selected OAuth directory scope"],
    ["crates/modules/rustok-channel/admin/src/transport/native_server_adapter.rs", "Native admin verifies the selected OAuth directory scope"],
  ]) {
    expectFailure(({ original, write }) => {
      write(file, original(file).replace(".verify_scope(tenant.id)", ".verify_scope(Uuid::nil())"));
    }, label);
  }
});

const POSTGRES_FIXTURE = "crates/modules/rustok-channel/tests/lifecycle_invariants_postgres.rs";
const STANDALONE_FIXTURE = "crates/modules/rustok-channel/tests/index_identity_postgres.rs";

test("fails if a lifecycle scope bypasses database ownership", () => {
  expectFailure(({ write, original }) => {
    write(POSTGRES_FIXTURE, original(POSTGRES_FIXTURE).replace("with_postgres_database(&admin_url, &name,", "unowned_scope(&admin_url, &name,"));
  }, "all four Channel PostgreSQL scopes must use exclusive fixture ownership");
});

test("fails if a lock contender can detach", () => {
  expectFailure(({ write, original }) => {
    write(POSTGRES_FIXTURE, original(POSTGRES_FIXTURE).replace("spawn_fixture_task(async move", "tokio::spawn(async move"));
  }, "Channel PostgreSQL fixture bypass: tokio::spawn(");
});

test("fails if standalone Channel child is not registered", () => {
  expectFailure(({ write, original }) => {
    write(STANDALONE_FIXTURE, original(STANDALONE_FIXTURE).replace("fixture.spawn_child(&mut command)", "command.spawn()"));
  }, "standalone Channel fixture bypass: .spawn()?");
});
