import test from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, mkdirSync, writeFileSync, rmSync, symlinkSync } from "node:fs";
import { join } from "node:path";
import { tmpdir } from "node:os";
import { lintNativeModule, resolveNativeModule } from "./native-module-layout.mjs";

function fixture(run) {
  const root = mkdtempSync(join(tmpdir(), "rustok-native-layout-"));
  const modulePath = "crates/modules/rustok-sample";
  const writeRoot = (path, value) => {
    const full = join(root, path);
    mkdirSync(join(full, ".."), { recursive: true });
    writeFileSync(full, value);
  };
  const write = (path, value) => writeRoot(path, value);
  const path = (name) => join(modulePath, name);
  write("modules.toml",
    '[modules]\nsample = { crate = "rustok-sample", source = "path", path = "' + modulePath + '" }\n');
  write(path("Cargo.toml"), '[package]\nname = "rustok-sample"\n');
  write(path("rustok-module.toml"),
    '[module]\nslug = "sample"\nui_classification = "no_ui"\n[crate]\nentry_type = "SampleModule"\n');
  write(path("src/lib.rs"),
    'mod module;\npub use module::SampleModule;\n#[cfg(test)]\nmod tests;\n');
  write(path("src/module.rs"),
    'pub struct SampleModule;\nimpl RusToKModule for SampleModule {}\n');
  write(path("src/tests/mod.rs"), "mod contract;\n");
  write(path("src/tests/contract.rs"), "#[test]\nfn contract() {}\n");
  try {
    return run({
      root,
      write: (name, value) => write(path(name), value),
      writeRoot,
      path: (name) => path(name),
    });
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}

function lint(ctx) {
  return lintNativeModule(ctx.root, ctx.path("."), "sample");
}

function writeCliAdapter(ctx) {
  ctx.write("rustok-module.toml",
    '[module]\nslug = "sample"\nui_classification = "no_ui"\n[crate]\nentry_type = "SampleModule"\n' +
    '[provides.cli]\nfactory = "rustok_sample_cli::command_provider"\n');
  ctx.write("cli/Cargo.toml", '[package]\nname = "rustok-sample-cli"\n');
  ctx.write("cli/src/lib.rs",
    'mod provider;\nmod commands;\npub use provider::command_provider;\n#[cfg(test)]\nmod tests;\n');
  ctx.write("cli/src/provider.rs", 'impl CommandProvider for SampleProvider {}\n');
  ctx.write("cli/src/commands/mod.rs", 'mod inspect;\n');
  ctx.write("cli/src/commands/inspect.rs", 'pub(crate) fn execute() {}\n');
  ctx.write("cli/src/tests/mod.rs", 'mod contract;\n');
  ctx.write("cli/src/tests/contract.rs", '#[test]\nfn contract() {}\n');
}

function lintCli(ctx) {
  return lintNativeModule(ctx.root, ctx.path("."), "sample", { cli: true });
}

function writeFfaSurface(ctx, side) {
  const crateName = "rustok-sample-" + side;
  ctx.write(side + "/Cargo.toml", '[package]\nname = "' + crateName + '"\n');
  ctx.write(side + "/src/lib.rs",
    'mod core;\nmod model;\nmod i18n;\nmod transport;\nmod ui;\npub use ui::Surface;\n#[cfg(test)]\nmod tests;\n');
  ctx.write(side + "/src/core/mod.rs", "pub enum State { Pending }\n");
  ctx.write(side + "/src/model.rs", "pub struct OwnerModel;\n");
  ctx.write(side + "/src/i18n.rs", "pub fn t() {}\n");
  ctx.write(side + "/src/transport/mod.rs",
    'mod graphql_adapter;\nmod native_server_adapter;\n' +
    'pub async fn fetch_owner_capability() -> Result<(), ()> { graphql_adapter::fetch_owner_capability().await }\n' +
    'pub async fn fetch_native_owner_capability() -> Result<(), ()> { native_server_adapter::fetch_owner_capability().await }\n');
  ctx.write(side + "/src/transport/graphql_adapter.rs",
    "pub async fn fetch_owner_capability() -> Result<(), ()> { Err(()) }\n");
  ctx.write(side + "/src/transport/native_server_adapter.rs",
    "pub async fn fetch_owner_capability() -> Result<(), ()> { Err(()) }\n");
  ctx.write(side + "/src/ui/mod.rs", "mod leptos;\npub use leptos::Surface;\n");
  ctx.write(side + "/src/ui/leptos.rs", "#[component]\npub fn Surface() {}\n");
  ctx.write(side + "/src/tests/mod.rs", "mod contract;\n");
  ctx.write(side + "/src/tests/contract.rs", "#[test]\nfn contract() {}\n");
  ctx.write(side + "/locales/en.ftl", "sample-state = Pending\n");
}

function writeNextSurface(ctx, side, packageName, routeSegment) {
  const host = side === "admin" ? "next-admin" : "next-frontend";
  const packageDir = side === "admin" ? "sample-admin" : "rustok-sample";
  const main = side === "admin" ? "./src/index.ts" : "./src/index.tsx";
  const packageRoot = "apps/" + host + "/packages/" + packageDir;
  ctx.writeRoot(packageRoot + "/package.json", JSON.stringify({ name: packageName, main }));
  ctx.writeRoot(packageRoot + "/" + main.replace(/^\.\//, ""), "export const Page = () => null;\n");
  const hostIndex = side === "admin"
    ? "apps/next-admin/src/modules/index.ts"
    : "apps/next-frontend/src/modules/index.ts";
  const hostImport = side === "admin"
    ? 'import "' + packageName + '";\n'
    : 'import "../../packages/' + packageDir + '/src";\n';
  ctx.writeRoot(hostIndex, hostImport);
  const route = side === "admin"
    ? "apps/next-admin/src/app/dashboard/" + routeSegment + "/page.tsx"
    : "apps/next-frontend/src/app/[locale]/" + routeSegment + "/page.tsx";
  ctx.writeRoot(route, 'import { Page } from "' + packageName + '";\nexport default Page;\n');
}

test("a minimal native module omits unused responsibility directories", () => {
  fixture((ctx) => {
    assert.equal(
      resolveNativeModule(ctx.root, "sample").replaceAll("\\", "/"),
      ctx.path("").replaceAll("\\", "/")
    );
    assert.deepEqual(lint(ctx), []);
  });
});

test("backend contracts may require a server feature but must always require test cfg", () => {
  fixture((ctx) => {
    for (const cfg of ['all(test, feature = "server")', 'all(feature = "server", test,)']) {
      ctx.write("src/lib.rs",
        'mod module;\npub use module::SampleModule;\n#[cfg(' + cfg + ')]\nmod tests;\n');
      assert.deepEqual(lint(ctx), []);
    }
    for (const cfg of ['any(test, feature = "server")', 'feature = "server"', 'not(test)']) {
      ctx.write("src/lib.rs",
        'mod module;\npub use module::SampleModule;\n#[cfg(' + cfg + ')]\nmod tests;\n');
      assert(lint(ctx).some((error) => error.includes("missing cfg(test) tests module")), cfg);
    }
  });
});

test("integration source uses canonical names and package source size limits", () => {
  fixture((ctx) => {
    ctx.write("tests/integration/main.rs", "mod posts;\n");
    ctx.write("tests/integration/posts.rs", "#[test]\nfn publishes_post() {}\n");
    assert.deepEqual(lint(ctx), []);

    ctx.write("tests/integration/posts.rs", " ".repeat(32 * 1024 + 1));
    ctx.write("tests/contract-fixtures/BadName.rs", "pub struct Fixture;\n");
    const failures = lint(ctx).join("\n");
    assert.match(failures, /posts\.rs: 32769 bytes exceeds canonical source limit of 32768/);
    assert.match(failures, /BadName\.rs: Rust source paths must use snake_case/);
  });
});

test("shared integration fixtures stay outside Cargo's test target entrypoints", () => {
  fixture((ctx) => {
    ctx.write("tests/owner.rs", "mod support;\n#[test]\nfn owner_contract() {}\n");
    ctx.write("tests/support/mod.rs", "pub fn fixture() {}\n");
    assert.deepEqual(lint(ctx), []);

    ctx.write("tests/support.rs", "pub fn fixture() {}\n");
    ctx.write("tests/support/main.rs", "pub fn fixture() {}\n");
    const failures = lint(ctx).join("\n");
    assert.match(failures, /tests[/\\]support\.rs: reserved integration test entrypoint/);
    assert.match(failures, /tests[/\\]support[/\\]main\.rs: reserved integration test entrypoint/);
  });
});

test("nested Rust source has one reachable entrypoint per module", () => {
  fixture((ctx) => {
    ctx.write("src/lib.rs",
      "mod module;\npub use module::SampleModule;\nmod services;\n#[cfg(test)]\nmod tests;\n");
    ctx.write("src/services/mod.rs", "mod post;\n");
    ctx.write("src/services/post.rs", "mod commands;\n");
    ctx.write("src/services/post/commands/mod.rs", "#[path = \"publish.rs\"]\nmod publication;\n");
    ctx.write("src/services/post/commands/publish.rs", "fn publish() {}\n");
    assert.deepEqual(lint(ctx), []);

    ctx.write("src/services/post/commands/drafts.rs", "fn drafts() {}\n");
    assert.match(lint(ctx).join("\n"), /drafts\.rs: Rust source is not reachable/);
    ctx.write("src/services/post/commands/mod.rs",
      "#[path = \"publish.rs\"]\nmod publication;\nmod drafts;\nmod missing;\n");
    assert.match(lint(ctx).join("\n"), /mod missing has no source file/);

    ctx.write("src/services/post/commands/missing.rs", "// No implementation.\n");
    assert.match(lint(ctx).join("\n"), /missing\.rs: empty Rust module/);

    ctx.write("src/services/post/mod.rs", "pub struct Duplicate;\n");
    assert.match(lint(ctx).join("\n"), /mod post has two source entrypoints/);
  });
});

test("a mounted facade keeps its literal Rust source reachable", () => {
  fixture((ctx) => {
    ctx.write("src/lib.rs",
      "mod module;\npub use module::SampleModule;\nmod services;\n#[cfg(test)]\nmod tests;\n");
    ctx.write("src/services/mod.rs", "mod mounted;\n");
    ctx.write("src/services/mounted.rs", 'mod owner { include!("owner.rs"); }\n');
    assert.match(lint(ctx).join("\n"), /included Rust source is missing: owner\.rs/);
    ctx.write("src/services/owner.rs", "pub fn execute() {}\n");
    assert.deepEqual(lint(ctx), []);
  });
});

test("the module-local CLI layout is reusable without UI or a runtime binding", () => {
  fixture((ctx) => {
    assert.match(lintCli(ctx).join("\n"), /module-local CLI source directory is missing/);
    writeCliAdapter(ctx);
    assert.deepEqual(lintCli(ctx), []);
    assert.deepEqual(lint(ctx), []);

    ctx.write("cli/src/commands/mod.rs", 'mod inspect;\nmod list;\n');
    ctx.write("cli/src/commands/list/mod.rs", 'mod page;\n');
    ctx.write("cli/src/commands/list/page.rs", 'pub(crate) fn execute() {}\n');
    assert.deepEqual(lintCli(ctx), []);

    ctx.write("cli/src/commands/list/unwired.rs", 'pub(crate) fn execute() {}\n');
    assert.match(lint(ctx).join("\n"), /unwired\.rs: Rust source is not reachable/);
  });
});

test("module-local CLI validation ties the provider to the owner Cargo package", () => {
  fixture((ctx) => {
    writeCliAdapter(ctx);
    ctx.write("cli/Cargo.toml", '[package]\nname = "rustok-other-cli"\n');
    assert.match(lintCli(ctx).join("\n"), /Cargo package name must be rustok-sample-cli/);

    ctx.write("cli/Cargo.toml", '[package]\nname = "rustok-sample-cli"\n');
    const baseManifest = '[module]\nslug = "sample"\nui_classification = "no_ui"\n' +
      '[crate]\nentry_type = "SampleModule"\n[provides.cli]\n';
    for (const declaration of [
      '# factory = "rustok_sample_cli::command_provider"\n',
      'factory = "rustok_other_cli::command_provider"\n',
      'factory = ""\nprovider = "rustok_sample_cli::Provider"\n',
      'factory = "rustok_sample_cli::command_provider"\nprovider = "rustok_sample_cli::Provider"\n',
    ]) {
      ctx.write("rustok-module.toml", baseManifest + declaration);
      assert.match(lintCli(ctx).join("\n"), /must select one factory or provider from rustok-sample-cli/);
    }
    ctx.write("rustok-module.toml", baseManifest + 'provider = "rustok_sample_cli::Provider"\n');
    assert.deepEqual(lintCli(ctx), []);
  });
});

test("module-local CLI validation rejects unused source slots and empty or unwired commands and tests", () => {
  fixture((ctx) => {
    writeCliAdapter(ctx);
    ctx.write("cli/src/lib.rs",
      'mod provider;\n// mod commands;\nmod tests;\nfn dispatch_here() {}\n');
    ctx.write("cli/src/runtime.rs", 'fn bind() {}\n');
    ctx.write("cli/src/bin/cli.rs", 'fn main() {}\n');
    ctx.write("cli/src/commands/inspect.rs", '// command not implemented\n');
    ctx.write("cli/src/commands/unwired.rs", 'pub(crate) fn execute() {}\n');
    ctx.write("cli/src/tests/contract.rs", '// #[test]\n');
    const failures = lintCli(ctx).join("\n");
    assert.match(failures, /CLI lib\.rs must remain a module and re-export facade/);
    assert.match(failures, /CLI lib\.rs must declare commands/);
    assert.match(failures, /CLI lib\.rs must declare the runtime binding/);
    assert.match(failures, /noncanonical CLI source slot/);
    assert.match(failures, /CLI command module inspect requires one nonempty source entrypoint/);
    assert.match(failures, /CLI command source is not wired by commands\/mod\.rs/);
    assert.match(failures, /CLI contract tests must be wired through cfg\(test\) and mod contract/);
    assert.match(failures, /CLI contract test file has no tests/);
  });
});

test("the owner standalone binary does not require a library module", () => {
  fixture((ctx) => {
    ctx.write("src/bin/service.rs", "fn main() {}\n");
    assert.deepEqual(lint(ctx), []);
    ctx.write("src/bin/extra.rs", "fn main() {}\n");
    assert.match(lint(ctx).join("\n"), /only src\/bin\/service.rs/);
  });
});

test("unknown and non-path module registry entries are rejected", () => {
  fixture((ctx) => {
    assert.throws(() => resolveNativeModule(ctx.root, "missing"), /Unknown native/);
    ctx.writeRoot("modules.toml",
      '[modules]\nsample = { crate = "rustok-sample", source = "registry" }\n');
    assert.throws(() => resolveNativeModule(ctx.root, "sample"), /not a native local path/);
  });
});

test("embedded lint checks canonical local identity without registering the module", () => {
  fixture((ctx) => {
    const mode = { embedded: true };
    assert.throws(() => resolveNativeModule(ctx.root, "sample", mode), /registered/);
    ctx.writeRoot("modules.toml", "[modules]\n");
    assert.throws(() => resolveNativeModule(ctx.root, "sample"), /Unknown native/);
    assert.throws(() => resolveNativeModule(ctx.root, "../sample", mode), /snake_case/);
    const modulePath = resolveNativeModule(ctx.root, "sample", mode);
    assert.equal(modulePath, ctx.path("."));
    assert.deepEqual(lintNativeModule(ctx.root, modulePath, "sample", mode), []);

    ctx.write("Cargo.toml", '[package]\nname = "rustok-other"\n');
    assert.match(lintNativeModule(ctx.root, modulePath, "sample", mode).join("\n"),
      /embedded path and Cargo package\.name must match/);
  });
});

test("private persistence and canonical root slots are enforced", () => {
  fixture((ctx) => {
    ctx.write("src/lib.rs",
      'mod module;\npub use module::SampleModule;\npub mod entities;\n#[cfg(test)]\nmod tests;\n');
    ctx.write("src/contract_tests.rs", "pub fn wrong() {}\n");
    const failures = lint(ctx).join("\n");
    assert.match(failures, /entities must remain private/);
    assert.match(failures, /noncanonical src\/ root Rust file; move or merge into src\/tests\/contract\.rs/);
  });
});

test("legacy root OpenAPI source points to the existing HTTP slot", () => {
  fixture((ctx) => {
    ctx.write("src/openapi.rs", "pub fn openapi_document() {}\n");
    assert.match(lint(ctx).join("\n"), /move or merge into src\/controllers\/openapi\.rs/);

    ctx.write("src/rest/mod.rs", "pub fn mount_routes() {}\n");
    assert.match(lint(ctx).join("\n"), /move or merge into src\/rest\/openapi\.rs/);
  });
});

test("domain and application boundaries reject transport dependencies", () => {
  fixture((ctx) => {
    ctx.write("src/domain/mod.rs", "use sea_orm::EntityTrait;\n");
    ctx.write("src/services/mod.rs", "use axum::Router;\n");
    ctx.write("src/lib.rs",
      'mod module;\nmod domain;\nmod services;\npub use module::SampleModule;\n#[cfg(test)]\nmod tests;\n');
    const failures = lint(ctx).join("\n");
    assert.match(failures, /forbidden SeaORM/);
    assert.match(failures, /forbidden Axum/);
  });
});

test("source file size and module registration are checked", () => {
  fixture((ctx) => {
    ctx.write("src/module.rs", " ".repeat(32769));
    ctx.write("src/tests/contract.rs", "");
    const failures = lint(ctx).join("\n");
    assert.match(failures, /exceeds canonical source limit/);
    assert.match(failures, /missing native RusToKModule implementation/);
    assert.match(failures, /contract test file has no tests/);
  });
});

test("declared UI requires actual FFA structure independent of Next.js", () => {
  fixture((ctx) => {
    ctx.write("rustok-module.toml",
      '[module]\nslug = "sample"\nui_classification = "admin_only"\n[crate]\nentry_type = "SampleModule"\n' +
      '[provides.admin_ui]\nleptos_crate = "rustok-sample-admin"\n');
    const failures = lint(ctx).join("\n");
    assert.match(failures, /admin: declared UI package directory is missing/);
    assert.doesNotMatch(failures, /Next.js package metadata/);
  });
});

test("an unmounted Leptos FFA draft does not claim Next.js readiness", () => {
  fixture((ctx) => {
    ctx.write("rustok-module.toml",
      '[module]\nslug = "sample"\nui_classification = "future_ui"\n' +
      '[crate]\nentry_type = "SampleModule"\n');
    writeFfaSurface(ctx, "admin");
    assert.deepEqual(lint(ctx), []);
  });
});

test("fake UI actions and Leptos in pure core fail FFA lint", () => {
  fixture((ctx) => {
    ctx.write("rustok-module.toml",
      '[module]\nslug = "sample"\nui_classification = "admin_only"\n[crate]\nentry_type = "SampleModule"\n' +
      '[provides.admin_ui]\nleptos_crate = "rustok-sample-admin"\n');
    ctx.write("admin/Cargo.toml", '[package]\nname = "rustok-sample-admin"\n');
    ctx.write("admin/src/lib.rs",
      'mod model;\nmod core;\nmod transport;\nmod ui;\n#[cfg(test)]\nmod tests;\n');
    ctx.write("admin/src/model.rs", "pub struct Model;\n");
    ctx.write("admin/src/i18n.rs", "pub fn t() {}\n");
    ctx.write("admin/src/core.rs", "use leptos::prelude::*;\n");
    ctx.write("admin/src/transport/mod.rs", "pub fn fetch() {}\n");
    ctx.write("admin/src/ui/mod.rs", "let sample_rows = vec![];\n");
    ctx.write("admin/src/ui/leptos.rs", "pub fn render() {}\n");
    ctx.write("admin/src/tests/mod.rs", "mod contract;\n");
    ctx.write("admin/src/tests/contract.rs", "#[test]\nfn contract() {}\n");
    ctx.write("admin/locales/en.ftl", "sample-title = Sample\n");
    const failures = lint(ctx).join("\n");
    assert.match(failures, /forbidden Leptos dependency in FFA core/);
    assert.match(failures, /fake CRUD\/sample content/);
  });
});

test("path traversal is never accepted as a module root", () => {
  fixture((ctx) => {
    assert.match(lintNativeModule(ctx.root, "../outside", "sample").join("\n"), /escapes/);
  });
});

test("live UI classification requires both its package and provides metadata", () => {
  fixture((ctx) => {
    ctx.write("rustok-module.toml",
      '[module]\nslug = "sample"\nui_classification = "admin_only"\n' +
      '[crate]\nentry_type = "SampleModule"\n');
    const failures = lint(ctx).join("\n");
    assert.match(failures, /declared admin UI package is missing/);
    assert.match(failures, /live admin UI requires \[provides\.admin_ui\]/);
  });
});

test("future_ui cannot claim live provides metadata", () => {
  fixture((ctx) => {
    ctx.write("rustok-module.toml",
      '[module]\nslug = "sample"\nui_classification = "future_ui"\n' +
      '[crate]\nentry_type = "SampleModule"\n' +
      '[provides.admin_ui]\nleptos_crate = "rustok-sample-admin"\n');
    assert.match(lint(ctx).join("\n"), /\[provides\.admin_ui\] contradicts future_ui/);
  });
});

test("no_ui rejects both unadvertised packages and invented live provides metadata", () => {
  fixture((ctx) => {
    ctx.write("admin/Cargo.toml", '[package]\nname = "rustok-sample-admin"\n');
    ctx.write("rustok-module.toml",
      '[module]\nslug = "sample"\nui_classification = "no_ui"\n' +
      '[crate]\nentry_type = "SampleModule"\n' +
      '[provides.admin_ui]\nleptos_crate = "rustok-sample-admin"\n');
    const failures = lint(ctx).join("\n");
    assert.match(failures, /\[provides\.admin_ui\] contradicts no_ui/);
    assert.match(failures, /no_ui forbids unadvertised admin UI package/);
  });
});

test("native Cargo identity must match the registered crate name", () => {
  fixture((ctx) => {
    ctx.write("Cargo.toml", '[package]\nname = "rustok-other"\n');
    assert.match(lint(ctx).join("\n"), /Cargo package.name must match modules.toml crate identity/);
  });
});

test("native module package names may differ from slugs when modules.toml declares them", () => {
  fixture((ctx) => {
    ctx.writeRoot("modules.toml",
      '[modules]\nsample = { crate = "sample-runtime", source = "path", path = "' +
      ctx.path(".") + '" }\n');
    ctx.write("Cargo.toml", '[package]\nname = "sample-runtime"\n');
    assert.deepEqual(lint(ctx), []);
  });
});

test("capability_only is a valid headless native module classification", () => {
  fixture((ctx) => {
    ctx.write("rustok-module.toml",
      '[module]\nslug = "sample"\nui_classification = "capability_only"\n' +
      '[crate]\nentry_type = "SampleModule"\n');
    assert.deepEqual(lint(ctx), []);
  });
});

test("declared support sub-crates are not mistaken for live FFA surfaces", () => {
  fixture((ctx) => {
    ctx.write("rustok-module.toml",
      '[module]\nslug = "sample"\nui_classification = "future_ui"\n' +
      '[crate]\nentry_type = "SampleModule"\n' +
      '[provides.storefront_support]\nleptos_crate = "rustok-sample-storefront-support"\n');
    ctx.write("storefront/Cargo.toml",
      '[package]\nname = "rustok-sample-storefront-support"\n');
    ctx.write("storefront/src/lib.rs", "pub struct ReactionBar;\n#[cfg(test)]\nmod contract_tests;\n");
    ctx.write("storefront/src/contract_tests.rs", "#[test] fn support_contract() {}\n");
    assert.deepEqual(lint(ctx), []);
  });
});

test("the opposite-side support crate is valid beside a single live surface", () => {
  fixture((ctx) => {
    ctx.write("rustok-module.toml",
      '[module]\nslug = "sample"\nui_classification = "admin_only"\n' +
      '[crate]\nentry_type = "SampleModule"\n' +
      '[provides.admin_ui]\nleptos_crate = "rustok-sample-admin"\n' +
      'next_package = "@rustok/sample-admin"\nroute_segment = "sample"\nnav_label = "Sample"\n' +
      '[provides.storefront_support]\nleptos_crate = "rustok-sample-storefront-support"\n');
    ctx.write("admin/Cargo.toml", '[package]\nname = "rustok-sample-admin"\n');
    ctx.write("admin/src/lib.rs",
      'mod model;\nmod core;\nmod transport;\nmod ui;\nmod i18n;\npub use ui::Admin;\n#[cfg(test)]\nmod tests;\n');
    ctx.write("admin/src/model.rs", "pub struct Model;\n");
    ctx.write("admin/src/core/mod.rs", "pub struct Core;\n");
    ctx.write("admin/src/transport/mod.rs",
      "mod native_server_adapter;\npub async fn fetch_owner_capability() -> Result<(), ()> { native_server_adapter::fetch_owner_capability().await }\n");
    ctx.write("admin/src/transport/native_server_adapter.rs",
      "pub async fn fetch_owner_capability() -> Result<(), ()> { Err(()) }\n");
    ctx.write("admin/src/ui/mod.rs", "mod leptos;\npub use leptos::Admin;\n");
    ctx.write("admin/src/ui/leptos.rs", "#[component]\npub fn Admin() {}\n");
    ctx.write("admin/src/i18n.rs", "pub fn t() {}\n");
    ctx.write("admin/src/tests/mod.rs", "mod contract;\n");
    ctx.write("admin/src/tests/contract.rs", "#[test]\nfn contract() {}\n");
    ctx.write("docs/implementation-plan.md", "single-adapter state, GraphQL, native parity plan pending\n");
    ctx.write("admin/locales/en.ftl", "sample-title = Sample\n");
    ctx.write("storefront/Cargo.toml",
      '[package]\nname = "rustok-sample-storefront-support"\n');
    ctx.write("storefront/src/lib.rs", "pub struct Support;\n");
    writeNextSurface(ctx, "admin", "@rustok/sample-admin", "sample");
    assert.deepEqual(lint(ctx), []);
  });
});

test("support crates cannot impersonate no_ui or capability_only modules", () => {
  for (const classification of ["no_ui", "capability_only"]) {
    fixture((ctx) => {
      ctx.write("rustok-module.toml",
        '[module]\nslug = "sample"\nui_classification = "' + classification + '"\n' +
        '[crate]\nentry_type = "SampleModule"\n' +
        '[provides.storefront_support]\nleptos_crate = "rustok-sample-storefront-support"\n');
      ctx.write("storefront/Cargo.toml",
        '[package]\nname = "rustok-sample-storefront-support"\n');
      ctx.write("storefront/src/lib.rs", "pub struct Support;\n");
      assert.match(lint(ctx).join("\n"), /storefront_support is incompatible/);
    });
  }
});

test("a sub-crate cannot be declared as both a UI surface and a support package", () => {
  fixture((ctx) => {
    ctx.write("rustok-module.toml",
      '[module]\nslug = "sample"\nui_classification = "admin_only"\n' +
      '[crate]\nentry_type = "SampleModule"\n' +
      '[provides.admin_ui]\nleptos_crate = "rustok-sample-admin"\n' +
      '[provides.admin_support]\nleptos_crate = "rustok-sample-admin"\n');
    ctx.write("admin/Cargo.toml", '[package]\nname = "rustok-sample-admin"\n');
    ctx.write("admin/src/lib.rs", "pub struct Surface;\n");
    assert.match(lint(ctx).join("\n"), /cannot be both provides\.admin_ui and provides\.admin_support/);
  });
});

test("optional runtime.rs is allowed only when wired by the crate facade", () => {
  fixture((ctx) => {
    ctx.write("src/runtime.rs", "pub struct Runtime;\n");
    assert.match(lint(ctx).join("\n"), /runtime\.rs must be declared/);
    ctx.write("src/lib.rs",
      'mod module;\nmod runtime;\npub use module::SampleModule;\n#[cfg(test)]\nmod tests;\n');
    assert.deepEqual(lint(ctx), []);
  });
});

test("unknown responsibility directories and empty optional slots are rejected", () => {
  fixture((ctx) => {
    ctx.write("src/helpers/mod.rs", "pub fn helper() {}\n");
    ctx.write("src/integrations/mod.rs", "//! Placeholder only.\n");
    ctx.write("src/lib.rs",
      'mod module;\nmod integrations;\npub use module::SampleModule;\n#[cfg(test)]\nmod tests;\n');
    const failures = lint(ctx).join("\n");
    assert.match(failures, /unrecognized native responsibility directory/);
    assert.match(failures, /empty responsibility slot is forbidden/);
  });
});

test("optional responsibility directories require their canonical mod.rs entrypoint", () => {
  fixture((ctx) => {
    ctx.write("src/domain/model.rs", "pub struct Model;\n");
    assert.match(lint(ctx).join("\n"), /responsibility directory requires mod\.rs/);
  });
});

test("Rust comments and string literals cannot fake dependencies or module implementations", () => {
  fixture((ctx) => {
    ctx.write("src/module.rs",
      '// impl RusToKModule for SampleModule {}\n' +
      'pub struct SampleModule;\n');
    ctx.write("src/domain/mod.rs",
      '/* outer comment /* nested use sea_orm::EntityTrait; */ still a comment */\n' +
      'const DOC: &str = "use sea_orm::EntityTrait;";\n' +
      'pub struct Pure;\n');
    const failures = lint(ctx).join("\n");
    assert.match(failures, /missing native RusToKModule implementation/);
    assert.doesNotMatch(failures, /forbidden SeaORM/);
  });
});

test("symlinks are rejected instead of followed through native source trees", (t) => {
  fixture((ctx) => {
    ctx.write("src/domain/mod.rs", "pub struct Domain;\n");
    const target = join(ctx.root, "outside.rs");
    ctx.writeRoot("outside.rs", "pub struct Outside;\n");
    try {
      symlinkSync(target, join(ctx.root, ctx.path("src/domain/outside.rs")));
    } catch (err) {
      if (err.code === "EPERM") {
        t.skip("symlinks require elevated privileges on Windows");
        return;
      }
      throw err;
    }
    assert.match(lint(ctx).join("\n"), /symlinks are forbidden/);
  });
});

test("Leptos UI code cannot bypass the transport facade through raw adapters", () => {
  fixture((ctx) => {
    ctx.write("rustok-module.toml",
      '[module]\nslug = "sample"\nui_classification = "admin_only"\n' +
      '[crate]\nentry_type = "SampleModule"\n' +
      '[provides.admin_ui]\nleptos_crate = "rustok-sample-admin"\n');
    ctx.write("admin/Cargo.toml", '[package]\nname = "rustok-sample-admin"\n');
    ctx.write("admin/src/lib.rs",
      'mod model;\nmod core;\nmod transport;\nmod ui;\nmod i18n;\npub use ui::Admin;\n#[cfg(test)]\nmod tests;\n');
    ctx.write("admin/src/model.rs", "pub struct Model;\n");
    ctx.write("admin/src/core/mod.rs", "pub struct Core;\n");
    ctx.write("admin/src/transport/mod.rs",
      "mod native_server_adapter;\npub async fn fetch_owner_capability() -> Result<(), ()> { native_server_adapter::fetch_owner_capability().await }\n");
    ctx.write("admin/src/transport/native_server_adapter.rs",
      "pub async fn fetch_owner_capability() -> Result<(), ()> { Err(()) }\n");
    ctx.write("admin/src/ui/mod.rs", "mod leptos;\npub use leptos::Admin;\n");
    ctx.write("admin/src/ui/leptos.rs",
      "#[component]\npub fn Admin() {}\nuse crate::transport::native_server_adapter::request;\n");
    ctx.write("admin/src/i18n.rs", "pub fn t() {}\n");
    ctx.write("admin/src/tests/mod.rs", "mod contract;\n");
    ctx.write("admin/src/tests/contract.rs", "#[test]\nfn contract() {}\n");
    ctx.write("docs/implementation-plan.md", "single-adapter state, GraphQL, native parity plan pending\n");
    ctx.write("admin/src/contract_tests.rs", "#[test]\nfn legacy_contract() {}\n");
    ctx.write("admin/locales/en.ftl", "sample-title = Sample\n");
    const failures = lint(ctx).join("\n");
    assert.match(failures, /UI must use the module transport facade/);
    assert.doesNotMatch(failures, /contract_tests\.rs.*belong in src\/tests\/contract\.rs/);
  });
});


test("optional error.rs is a canonical root responsibility when wired", () => {
  fixture((ctx) => {
    ctx.write("src/error.rs", "pub struct DomainError;\n");
    assert.match(lint(ctx).join("\n"), /error\.rs must be declared/);
    ctx.write("src/lib.rs",
      'mod module;\nmod error;\npub use module::SampleModule;\n#[cfg(test)]\nmod tests;\n');
    assert.deepEqual(lint(ctx), []);
  });
});

test("native lib.rs rejects business definitions instead of acting as a dumping ground", () => {
  fixture((ctx) => {
    ctx.write("src/lib.rs",
      'mod module;\npub use module::SampleModule;\npub fn create() {}\n#[cfg(test)]\nmod tests;\n');
    assert.match(lint(ctx).join("\n"), /lib\.rs must remain a thin module\/re-export facade/);
  });
});

test("an optional responsibility directory must be wired through lib.rs", () => {
  fixture((ctx) => {
    ctx.write("src/domain/mod.rs", "pub struct Domain;\n");
    assert.match(lint(ctx).join("\n"), /responsibility directory is not declared by lib\.rs/);
  });
});

test("FFA model remains framework-independent", () => {
  fixture((ctx) => {
    ctx.write("rustok-module.toml",
      '[module]\nslug = "sample"\nui_classification = "admin_only"\n' +
      '[crate]\nentry_type = "SampleModule"\n' +
      '[provides.admin_ui]\nleptos_crate = "rustok-sample-admin"\n');
    ctx.write("admin/Cargo.toml", '[package]\nname = "rustok-sample-admin"\n');
    ctx.write("admin/src/lib.rs",
      'mod model;\nmod core;\nmod transport;\nmod ui;\nmod i18n;\npub use ui::Admin;\n#[cfg(test)]\nmod tests;\n');
    ctx.write("admin/src/model.rs",
      "use leptos_ui_routing::use_route_query_value;\nuse sea_orm::EntityTrait;\n");
    ctx.write("admin/src/core/mod.rs", "pub struct Core;\n");
    ctx.write("admin/src/transport/mod.rs",
      "mod native_server_adapter;\npub async fn fetch_owner_capability() -> Result<(), ()> { native_server_adapter::fetch_owner_capability().await }\n");
    ctx.write("admin/src/transport/native_server_adapter.rs",
      "pub async fn fetch_owner_capability() -> Result<(), ()> { Err(()) }\n");
    ctx.write("admin/src/ui/mod.rs", "mod leptos;\npub use leptos::Admin;\n");
    ctx.write("admin/src/ui/leptos.rs", "#[component]\npub fn Admin() {}\n");
    ctx.write("admin/src/i18n.rs", "pub fn t() {}\n");
    ctx.write("admin/src/tests/mod.rs", "mod contract;\n");
    ctx.write("admin/src/tests/contract.rs", "#[test]\nfn contract() {}\n");
    ctx.write("docs/implementation-plan.md", "single-adapter state, GraphQL, native parity plan pending\n");
    ctx.write("admin/locales/en.ftl", "sample-title = Sample\n");
    assert.match(lint(ctx).join("\n"), /forbidden Leptos dependency in FFA model/);
    assert.match(lint(ctx).join("\n"), /forbidden SeaORM dependency in FFA model/);
  });
});


test("root error.rs and error/ cannot both claim the same responsibility", () => {
  fixture((ctx) => {
    ctx.write("src/error.rs", "pub struct Error;\n");
    ctx.write("src/error/mod.rs", "pub struct ErrorModule;\n");
    ctx.write("src/lib.rs",
      'mod module;\nmod error;\npub use module::SampleModule;\n#[cfg(test)]\nmod tests;\n');
    assert.match(lint(ctx).join("\n"), /use either error\.rs or error\//);
  });
});


test("DTO and port contracts cannot import persistence or transport frameworks", () => {
  fixture((ctx) => {
    ctx.write("src/dto/mod.rs", "use async_graphql::InputObject;\n");
    ctx.write("src/ports/mod.rs", "use sea_orm::DatabaseConnection;\n");
    ctx.write("src/lib.rs",
      'mod module;\nmod dto;\nmod ports;\npub use module::SampleModule;\n#[cfg(test)]\nmod tests;\n');
    const failures = lint(ctx).join("\n");
    assert.match(failures, /forbidden GraphQL dependency/);
    assert.match(failures, /forbidden SeaORM dependency/);
  });
});

test("persistence entities may use SeaORM but cannot depend on transport frameworks", () => {
  fixture((ctx) => {
    ctx.write("src/entities/mod.rs", "use sea_orm::EntityTrait;\nuse axum::Router;\n");
    ctx.write("src/lib.rs",
      'mod module;\nmod entities;\npub use module::SampleModule;\n#[cfg(test)]\nmod tests;\n');
    const failures = lint(ctx).join("\n");
    assert.match(failures, /forbidden Axum dependency/);
    assert.doesNotMatch(failures, /forbidden SeaORM dependency/);
  });
});

test("service code cannot depend on migration tooling", () => {
  fixture((ctx) => {
    ctx.write("src/services/mod.rs", "use sea_orm_migration::MigrationTrait;\n");
    ctx.write("src/lib.rs",
      'mod module;\nmod services;\npub use module::SampleModule;\n#[cfg(test)]\nmod tests;\n');
    assert.match(lint(ctx).join("\n"), /forbidden SeaORM migrations dependency/);
  });
});


test("native module paths cannot traverse a symlinked ancestor directory", (t) => {
  fixture((ctx) => {
    const modules = join(ctx.root, "crates/modules");
    rmSync(modules, { recursive: true, force: true });
    try {
      symlinkSync(join(ctx.root, "outside-modules"), modules);
    } catch (err) {
      if (err.code === "EPERM") {
        t.skip("symlinks require elevated privileges on Windows");
        return;
      }
      throw err;
    }
    assert.match(lint(ctx).join("\n"), /native module path cannot traverse symlinks/);
  });
});


test("service dependency direction ignores test-only migration fixtures", () => {
  fixture((ctx) => {
    ctx.write("src/services/mod.rs",
      "pub mod post;\n#[cfg(test)]\nmod tag_tenant_integrity_tests;\n");
    ctx.write("src/services/post/mod.rs",
      "pub struct PostService;\n#[cfg(test)]\nmod tests;\n");
    ctx.write("src/services/post/tests.rs", "use sea_orm_migration::MigrationTrait;\n");
    ctx.write("src/services/tag_tenant_integrity_tests.rs",
      "use sea_orm_migration::SchemaManager;\n");
    ctx.write("src/lib.rs",
      'mod module;\nmod services;\npub use module::SampleModule;\n#[cfg(test)]\nmod tests;\n');
    assert.deepEqual(lint(ctx), []);
  });
});


test("test-named files without cfg(test) wiring remain production dependencies", () => {
  fixture((ctx) => {
    ctx.write("src/services/mod.rs", "mod tag_tenant_integrity_tests;\n");
    ctx.write("src/services/tag_tenant_integrity_tests.rs",
      "use sea_orm_migration::SchemaManager;\n");
    ctx.write("src/lib.rs",
      'mod module;\nmod services;\npub use module::SampleModule;\n#[cfg(test)]\nmod tests;\n');
    assert.match(lint(ctx).join("\n"), /forbidden SeaORM migrations dependency/);
  });
});


test("a tests directory without cfg(test) module wiring remains production source", () => {
  fixture((ctx) => {
    ctx.write("src/services/mod.rs", "mod tests;\n");
    ctx.write("src/services/tests/production.rs",
      "use sea_orm_migration::SchemaManager;\n");
    ctx.write("src/lib.rs",
      'mod module;\nmod services;\npub use module::SampleModule;\n#[cfg(test)]\nmod tests;\n');
    assert.match(lint(ctx).join("\n"), /forbidden SeaORM migrations dependency/);
  });
});

test("live admin UI requires a Next.js package and host route", () => {
  fixture((ctx) => {
    ctx.write("rustok-module.toml",
      '[module]\nslug = "sample"\nui_classification = "admin_only"\n' +
      '[crate]\nentry_type = "SampleModule"\n' +
      '[provides.admin_ui]\nleptos_crate = "rustok-sample-admin"\n' +
      'next_package = "@rustok/sample-admin"\nroute_segment = "sample"\nnav_label = "Sample"\n');
    writeFfaSurface(ctx, "admin");
    const failures = lint(ctx).join("\n");
    assert.match(failures, /Next.js package '@rustok\/sample-admin' is missing/);
  });
});

test("live admin UI passes only with matching Next.js package, host registry and route", () => {
  fixture((ctx) => {
    ctx.write("rustok-module.toml",
      '[module]\nslug = "sample"\nui_classification = "admin_only"\n' +
      '[crate]\nentry_type = "SampleModule"\n' +
      '[provides.admin_ui]\nleptos_crate = "rustok-sample-admin"\n' +
      'next_package = "@rustok/sample-admin"\nroute_segment = "sample"\nnav_label = "Sample"\n');
    writeFfaSurface(ctx, "admin");
    writeNextSurface(ctx, "admin", "@rustok/sample-admin", "sample");
    assert.deepEqual(lint(ctx), []);
    ctx.writeRoot("apps/next-admin/src/modules/index.ts", 'import "@rustok/sample-admin/register";\n');
    assert.match(lint(ctx).join("\n"), /Next.js \/register source is missing/);
    ctx.writeRoot("apps/next-admin/packages/sample-admin/src/register.ts", 'export {};\n');
    assert.deepEqual(lint(ctx), []);
  });
});

test("live storefront UI requires its Next.js package, host registry and localized route", () => {
  fixture((ctx) => {
    ctx.write("rustok-module.toml",
      '[module]\nslug = "sample"\nui_classification = "storefront_only"\n' +
      '[crate]\nentry_type = "SampleModule"\n' +
      '[provides.storefront_ui]\nleptos_crate = "rustok-sample-storefront"\n' +
      'next_package = "@rustok/sample-frontend"\nroute_segment = "sample"\nslot = "home_after_catalog"\npage_title = "Sample"\n');
    writeFfaSurface(ctx, "storefront");
    writeNextSurface(ctx, "storefront", "@rustok/sample-frontend", "sample");
    assert.deepEqual(lint(ctx), []);
  });
});

test("FFA lib and test facades must wire every canonical source file", () => {
  fixture((ctx) => {
    ctx.write("rustok-module.toml",
      '[module]\nslug = "sample"\nui_classification = "future_ui"\n' +
      '[crate]\nentry_type = "SampleModule"\n');
    writeFfaSurface(ctx, "admin");
    ctx.write("admin/src/lib.rs",
      'mod core;\nmod i18n;\nmod transport;\nmod ui;\npub use ui::Surface;\n#[cfg(test)]\nmod tests;\n');
    ctx.write("admin/src/tests/mod.rs", "");
    const failures = lint(ctx).join("\n");
    assert.match(failures, /FFA lib.rs must declare required module model/);
    assert.match(failures, /tests\/mod.rs must declare contract.rs/);
  });
});

test("FFA crate facade must re-export the root UI component", () => {
  fixture((ctx) => {
    ctx.write("rustok-module.toml",
      '[module]\nslug = "sample"\nui_classification = "future_ui"\n' +
      '[crate]\nentry_type = "SampleModule"\n');
    writeFfaSurface(ctx, "admin");
    ctx.write("admin/src/lib.rs",
      'mod core;\nmod model;\nmod i18n;\nmod transport;\nmod ui;\n#[cfg(test)]\nmod tests;\n');
    ctx.write("admin/src/ui/mod.rs", "mod leptos;\n");
    const failures = lint(ctx).join("\n");
    assert.match(failures, /must re-export the root UI component from ui/);
  });
});

test("FFA crate facade accepts a public composed root defined in ui/mod.rs", () => {
  fixture((ctx) => {
    ctx.write("rustok-module.toml",
      '[module]\nslug = "sample"\nui_classification = "future_ui"\n[crate]\nentry_type = "SampleModule"\n');
    writeFfaSurface(ctx, "admin");
    ctx.write("admin/src/ui/mod.rs",
      "mod leptos;\nuse leptos::Surface as Editor;\n#[component]\npub fn Surface() { view! { <Editor /> } }\n");
    assert.deepEqual(lint(ctx), []);

    const facade = "mod core;\nmod model;\nmod i18n;\nmod transport;\nmod ui;\n#[cfg(test)]\nmod tests;\n";
    ctx.write("admin/src/lib.rs", facade + "pub use crate::ui::{\nSurface as Admin,\n};\n");
    assert.deepEqual(lint(ctx), []);
    ctx.write("admin/src/lib.rs", facade + "// pub use ui::Surface;\npub use ui::Unrelated;\n");
    assert.match(lint(ctx).join("\n"), /Leptos root component must be re-exported/);
    ctx.write("admin/src/lib.rs", facade + "pub use ui::Surface as _;\n");
    assert.match(lint(ctx).join("\n"), /Leptos root component must be re-exported/);

    ctx.write("admin/src/lib.rs", facade + "pub use ui::Surface;\n");
    ctx.write("admin/src/ui/mod.rs", "mod leptos;\n/* #[component]\npub fn Surface() {} */\n");
    assert.match(lint(ctx).join("\n"), /Leptos root component must be re-exported/);
  });
});

test("empty FFA i18n, locale catalogs and contract tests are rejected", () => {
  fixture((ctx) => {
    ctx.write("rustok-module.toml",
      '[module]\nslug = "sample"\nui_classification = "future_ui"\n' +
      '[crate]\nentry_type = "SampleModule"\n');
    writeFfaSurface(ctx, "admin");
    ctx.write("admin/src/model.rs", "//! empty\n");
    ctx.write("admin/src/core/mod.rs", "//! empty\n");
    ctx.write("admin/src/i18n.rs", "//! empty\n");
    ctx.write("admin/src/tests/contract.rs", "//! no tests\n");
    rmSync(join(ctx.root, ctx.path("admin/locales/en.ftl")), { force: true });
    const failures = lint(ctx).join("\n");
    assert.match(failures, /model.rs must contain a real transport-neutral model/);
    assert.match(failures, /FFA core cannot be an empty facade/);
    assert.match(failures, /i18n entrypoint cannot be empty/);
    assert.match(failures, /localization directory has no FTL\/JSON catalog/);
    assert.match(failures, /UI contract test file has no tests/);
  });
});

test("future_ui support packages are not misclassified as FFA draft surfaces", () => {
  fixture((ctx) => {
    ctx.write("rustok-module.toml",
      '[module]\nslug = "sample"\nui_classification = "future_ui"\n' +
      '[crate]\nentry_type = "SampleModule"\n' +
      '[provides.storefront_support]\nleptos_crate = "rustok-sample-storefront-support"\n');
    ctx.write("storefront/Cargo.toml",
      '[package]\nname = "rustok-sample-storefront-support"\n');
    ctx.write("storefront/src/lib.rs", "pub struct Support;\n");
    assert.deepEqual(lint(ctx), []);
  });
});

test("future_ui draft single-adapter state requires a documented exception", () => {
  fixture((ctx) => {
    ctx.write("rustok-module.toml",
      '[module]\nslug = "sample"\nui_classification = "future_ui"\n' +
      '[crate]\nentry_type = "SampleModule"\n');
    writeFfaSurface(ctx, "admin");
    ctx.write("admin/src/transport/mod.rs",
      "mod native_server_adapter;\npub async fn fetch_owner_capability() -> Result<(), ()> { native_server_adapter::fetch_owner_capability().await }\n");
    assert.match(lint(ctx).join("\n"), /FFA package with a single adapter must document the canonical single-adapter exception/);
  });
});

test("future_ui draft single-adapter state passes with its documented exception", () => {
  fixture((ctx) => {
    ctx.write("rustok-module.toml",
      '[module]\nslug = "sample"\nui_classification = "future_ui"\n' +
      '[crate]\nentry_type = "SampleModule"\n');
    writeFfaSurface(ctx, "admin");
    rmSync(join(ctx.root, ctx.path("admin/src/transport/graphql_adapter.rs")));
    ctx.write("admin/src/transport/mod.rs",
      "mod native_server_adapter;\npub async fn fetch_owner_capability() -> Result<(), ()> { native_server_adapter::fetch_owner_capability().await }\n");
    ctx.write("docs/implementation-plan.md",
      "single-adapter state, native-only internal operator/bootstrap surface, no GraphQL/REST contract yet, parity or exemption plan pending\n");
    assert.deepEqual(lint(ctx), []);
  });
});

test("a live single-adapter UI requires the documented exception", () => {
  fixture((ctx) => {
    ctx.write("rustok-module.toml",
      '[module]\nslug = "sample"\nui_classification = "admin_only"\n' +
      '[crate]\nentry_type = "SampleModule"\n' +
      '[provides.admin_ui]\nleptos_crate = "rustok-sample-admin"\n' +
      'next_package = "@rustok/sample-admin"\nroute_segment = "sample"\nnav_label = "Sample"\n');
    writeFfaSurface(ctx, "admin");
    ctx.write("admin/src/transport/mod.rs",
      "mod native_server_adapter;\npub async fn fetch_owner_capability() -> Result<(), ()> { native_server_adapter::fetch_owner_capability().await }\n");
    writeNextSurface(ctx, "admin", "@rustok/sample-admin", "sample");
    assert.match(lint(ctx).join("\n"), /FFA package with a single adapter must document the canonical single-adapter exception/);
  });
});

test("live adapters cannot retain MissingOwnerContract or unfinished macro stubs", () => {
  fixture((ctx) => {
    ctx.write("rustok-module.toml",
      '[module]\nslug = "sample"\nui_classification = "admin_only"\n' +
      '[crate]\nentry_type = "SampleModule"\n' +
      '[provides.admin_ui]\nleptos_crate = "rustok-sample-admin"\n' +
      'next_package = "@rustok/sample-admin"\nroute_segment = "sample"\nnav_label = "Sample"\n');
    writeFfaSurface(ctx, "admin");
    ctx.write("admin/src/transport/graphql_adapter.rs",
      "pub async fn fetch_owner_capability() -> Result<(), ()> { Err(MissingOwnerContract) }\n");
    ctx.write("admin/src/transport/native_server_adapter.rs",
      "pub async fn fetch_owner_capability() -> Result<(), ()> { todo!() }\n");
    writeNextSurface(ctx, "admin", "@rustok/sample-admin", "sample");
    const failures = lint(ctx).join("\n");
    assert.match(failures, /live UI transport adapter still returns the MissingOwnerContract scaffold placeholder/);
    assert.match(failures, /transport adapter contains an unfinished todo!\/unimplemented! stub/);
  });
});

test("a declared adapter that the transport facade never reaches is rejected", () => {
  fixture((ctx) => {
    ctx.write("rustok-module.toml",
      '[module]\nslug = "sample"\nui_classification = "future_ui"\n' +
      '[crate]\nentry_type = "SampleModule"\n');
    writeFfaSurface(ctx, "admin");
    ctx.write("admin/src/transport/mod.rs",
      "mod graphql_adapter;\nmod native_server_adapter;\n" +
      "pub async fn fetch_owner_capability() -> Result<(), ()> { graphql_adapter::fetch_owner_capability().await }\n");
    assert.match(lint(ctx).join("\n"), /every declared native\/GraphQL adapter must be reached by an owner operation/);
  });
});

test("transport adapters must expose public operations to their facade", () => {
  fixture((ctx) => {
    ctx.write("rustok-module.toml",
      '[module]\nslug = "sample"\nui_classification = "future_ui"\n' +
      '[crate]\nentry_type = "SampleModule"\n');
    writeFfaSurface(ctx, "admin");
    ctx.write("admin/src/transport/graphql_adapter.rs",
      "async fn fetch_owner_capability() -> Result<(), ()> { Err(()) }\n");
    assert.match(lint(ctx).join("\n"), /declared transport adapter has no callable owner operation/);
  });
});

test("direct lib.rs re-export requires a visible ui::leptos module", () => {
  fixture((ctx) => {
    ctx.write("rustok-module.toml",
      '[module]\nslug = "sample"\nui_classification = "future_ui"\n' +
      '[crate]\nentry_type = "SampleModule"\n');
    writeFfaSurface(ctx, "admin");
    ctx.write("admin/src/lib.rs",
      'mod core;\nmod model;\nmod i18n;\nmod transport;\nmod ui;\npub use ui::leptos::Surface;\n#[cfg(test)]\nmod tests;\n');
    ctx.write("admin/src/ui/mod.rs", "mod leptos;\n");
    assert.match(lint(ctx).join("\n"), /ui\/leptos module must be visible when lib.rs re-exports it directly/);
  });
});

test("declared transport adapters must contain callable operations", () => {
  fixture((ctx) => {
    ctx.write("rustok-module.toml",
      '[module]\nslug = "sample"\nui_classification = "future_ui"\n' +
      '[crate]\nentry_type = "SampleModule"\n');
    writeFfaSurface(ctx, "admin");
    ctx.write("admin/src/transport/graphql_adapter.rs", "pub struct EmptyAdapter;\n");
    assert.match(lint(ctx).join("\n"), /graphql_adapter.rs: declared transport adapter has no callable owner operation/);
  });
});

test("transport.rs resolves its child adapters inside transport/", () => {
  fixture((ctx) => {
    ctx.write("rustok-module.toml",
      '[module]\nslug = "sample"\nui_classification = "future_ui"\n' +
      '[crate]\nentry_type = "SampleModule"\n');
    writeFfaSurface(ctx, "admin");
    rmSync(join(ctx.root, ctx.path("admin/src/transport/mod.rs")));
    ctx.write("admin/src/transport.rs",
      'mod graphql_adapter;\nmod native_server_adapter;\n' +
      'pub async fn reconcile_catalog() -> Result<(), ()> { graphql_adapter::reconcile_catalog().await }\n' +
      'pub async fn reconcile_catalog_native() -> Result<(), ()> { native_server_adapter::reconcile_catalog().await }\n');
    assert.deepEqual(lint(ctx), []);

    rmSync(join(ctx.root, ctx.path("admin/src/transport/graphql_adapter.rs")));
    ctx.write("admin/src/graphql_adapter.rs",
      "pub async fn reconcile_catalog() -> Result<(), ()> { Err(()) }\n");
    assert.match(lint(ctx).join("\n"), /transport[\\/]graphql_adapter\.rs: required file missing/);
  });
});

test("ambiguous Rust transport declarations are rejected", () => {
  fixture((ctx) => {
    ctx.write("rustok-module.toml",
      '[module]\nslug = "sample"\nui_classification = "future_ui"\n' +
      '[crate]\nentry_type = "SampleModule"\n');
    writeFfaSurface(ctx, "admin");
    ctx.write("admin/src/transport.rs",
      "mod graphql_adapter; mod native_server_adapter;\n" +
      "pub fn fetch() { graphql_adapter::fetch(); native_server_adapter::fetch(); }\n");
    ctx.write("admin/src/transport/graphql_adapter/mod.rs", "pub fn fetch() {}\n");
    const failures = lint(ctx).join("\n");
    assert.match(failures, /both transport\.rs and transport\/mod\.rs/);
    assert.match(failures, /graphql_adapter has both a file and a directory entrypoint/);
  });
});

test("Next.js layout inspects owner source and excludes installed dependencies", (t) => {
  fixture((ctx) => {
    ctx.write("rustok-module.toml",
      '[module]\nslug = "sample"\nui_classification = "admin_only"\n' +
      '[crate]\nentry_type = "SampleModule"\n[provides.admin_ui]\n' +
      'leptos_crate = "rustok-sample-admin"\nnext_package = "@rustok/sample-admin"\n' +
      'route_segment = "sample"\nnav_label = "Sample"\n');
    writeFfaSurface(ctx, "admin");
    writeNextSurface(ctx, "admin", "@rustok/sample-admin", "sample");
    const packageRoot = "apps/next-admin/packages/sample-admin";
    const dependency = packageRoot + "/node_modules/dependency/index.ts";
    ctx.writeRoot(dependency, "export const dependency = true;\n");
    ctx.writeRoot(packageRoot + "/node_modules/.bin/.keep", "");
    try {
      symlinkSync(join(ctx.root, dependency), join(ctx.root, packageRoot, "node_modules/.bin/tool"));
    } catch (error) {
      if (process.platform === "win32" && error.code === "EPERM") {
        t.skip("symlinks require elevated privileges on Windows");
        return;
      }
      throw error;
    }
    assert.deepEqual(lint(ctx), []);

    symlinkSync(join(ctx.root, dependency), join(ctx.root, packageRoot, "src/linked.ts"));
    assert.match(lint(ctx).join("\n"), /src[/\\]linked\.ts: symlinks are forbidden/);
    ctx.writeRoot(packageRoot + "/package.json", JSON.stringify({
      name: "@rustok/sample-admin",
      main: "./node_modules/dependency/index.ts",
    }));
    assert.match(lint(ctx).join("\n"), /main entry points into installed dependencies/);
  });
});

test("comment-only Next.js package mentions do not satisfy host and route imports", () => {
  fixture((ctx) => {
    ctx.write("rustok-module.toml",
      '[module]\nslug = "sample"\nui_classification = "admin_only"\n' +
      '[crate]\nentry_type = "SampleModule"\n' +
      '[provides.admin_ui]\nleptos_crate = "rustok-sample-admin"\n' +
      'next_package = "@rustok/sample-admin"\nroute_segment = "sample"\nnav_label = "Sample"\n');
    writeFfaSurface(ctx, "admin");
    writeNextSurface(ctx, "admin", "@rustok/sample-admin", "sample");
    ctx.writeRoot("apps/next-admin/src/modules/index.ts",
      "// import '@rustok/sample-admin';\nexport {};\n");
    ctx.writeRoot("apps/next-admin/src/app/dashboard/sample/page.tsx",
      "// import { Page } from '@rustok/sample-admin';\nexport default function Page() {}\n");
    const failures = lint(ctx).join("\n");
    assert.match(failures, /Next.js host module registry does not import declared package/);
    assert.match(failures, /Next.js route must import declared package/);
  });
});

test("native contract tests must be wired through src/tests/mod.rs", () => {
  fixture((ctx) => {
    ctx.write("src/tests/mod.rs", "");
    assert.match(lint(ctx).join("\n"), /src\/tests\/mod.rs must declare contract.rs/);
  });
});

test("live Next.js route and host registry must import the declared package", () => {
  fixture((ctx) => {
    ctx.write("rustok-module.toml",
      '[module]\nslug = "sample"\nui_classification = "admin_only"\n' +
      '[crate]\nentry_type = "SampleModule"\n' +
      '[provides.admin_ui]\nleptos_crate = "rustok-sample-admin"\n' +
      'next_package = "@rustok/sample-admin"\nroute_segment = "sample"\nnav_label = "Sample"\n');
    writeFfaSurface(ctx, "admin");
    const packageRoot = "apps/next-admin/packages/sample-admin";
    ctx.writeRoot(packageRoot + "/package.json",
      JSON.stringify({ name: "@rustok/sample-admin", main: "./src/index.ts" }));
    ctx.writeRoot(packageRoot + "/src/index.ts", "export const Page = () => null;\n");
    ctx.writeRoot("apps/next-admin/src/modules/index.ts", "export {};\n");
    ctx.writeRoot("apps/next-admin/src/app/dashboard/sample/page.tsx", "export default function Page() {}\n");
    const failures = lint(ctx).join("\n");
    assert.match(failures, /Next.js host module registry does not import declared package/);
    assert.match(failures, /Next.js route must import declared package/);
  });
});
