import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

const gate = fileURLToPath(new URL("./verify-ui-i18n-keys.mjs", import.meta.url));

function run(catalog, rust) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "ui-i18n-keys-"));
  try {
    const pkg = path.join(root, "crates", "ui", "fixture");
    fs.mkdirSync(path.join(pkg, "locales"), { recursive: true });
    fs.mkdirSync(path.join(pkg, "src"), { recursive: true });
    fs.writeFileSync(path.join(pkg, "locales", "en.ftl"), catalog);
    fs.writeFileSync(path.join(pkg, "src", "lib.rs"), rust);
    const result = spawnSync(process.execPath, [gate, "--strict"], {
      cwd: root, encoding: "utf8",
    });
    if (result.error) throw result.error;
    return { status: result.status, output: result.stdout + result.stderr };
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
}

test("a static message value does not inherit sibling attribute requirements", () => {
  const result = run(
    "app-label = Label\n    .hint = { $name }\n",
    'fn render() { t(locale, "app-label", "Label"); }',
  );
  assert.equal(result.status, 0, result.output);
});

test("transitive variables require arguments even with a trailing macro comma", () => {
  const result = run(
    "app-label = { base-label.hint }\nbase-label = Base\n    .hint = { $name }\n",
    'fn render() { module_t!(locale, "app-label", "Label",); }',
  );
  assert.equal(result.status, 1, result.output);
  assert.match(result.output, /declares Fluent variables \[name\]/);
});

test("private term parameters are not public caller variables", () => {
  const result = run(
    '-brand = { $local }\napp-label = { -brand(local: "Brand") }\n',
    'fn render() { t(locale, "app-label", "Label"); }',
  );
  assert.equal(result.status, 0, result.output);
});

test("value lookups cannot resolve an attribute-only message", () => {
  const result = run(
    "app-label =\n    .hint = Hint\n",
    'fn render() { t(locale, "app-label", "Label"); }',
  );
  assert.equal(result.status, 1, result.output);
  assert.match(result.output, /has no value/);
});

test("invalid reference graphs fail the strict key gate", () => {
  const result = run(
    "app-label = { app-label }\n",
    'fn render() { t(locale, "app-label", "Label"); }',
  );
  assert.equal(result.status, 1, result.output);
  assert.match(result.output, /cyclic reference/);
});

test("bound and unbound t macros check transitive declared argument names", () => {
  const catalog = "app-label = { base-label }\nbase-label = { $name } { $group }\n";
  for (const call of [
    't!(translator, "app-label", "Label", name = user, group = group)',
    't!(MESSAGES, locale, "app-label", "Label", "name" => user, "group" => group)',
    'module_t!(locale, "app-label", "Label", name = user, group = group)',
  ]) {
    const result = run(catalog, "fn render() { " + call + "; }");
    assert.equal(result.status, 0, result.output);
  }
  const result = run(catalog,
    'fn render() { t!(translator, "app-label", "Label", name = user); }');
  assert.equal(result.status, 1, result.output);
  assert.match(result.output, /missing declared arguments \[group\]/);
});

test("duplicate and unknown static names are diagnosed together", () => {
  const result = run(
    "app-label = { $name }\n",
    'fn render() { module_t!(locale, "app-label", "Label", "name" => a, "name" => b, "wrong" => c); }',
  );
  assert.equal(result.status, 1, result.output);
  assert.match(result.output, /duplicate arguments \[name\]/);
  assert.match(result.output, /unknown arguments \[wrong\]/);
});

test("dynamic arrow names do not imply absent declared arguments", () => {
  const result = run(
    "app-label = { $name }\n",
    'fn render() { module_t!(locale, "app-label", "Label", dynamic_name => value); }',
  );
  assert.equal(result.status, 0, result.output);
});

test("bound no-argument macro checks its actual key", () => {
  const result = run(
    "app-label = { $name }\n",
    'fn render() { t!(translator, "app-label", "Label"); }',
  );
  assert.equal(result.status, 1, result.output);
  assert.match(result.output, /declares Fluent variables \[name\]/);
});

test("inline argument constructors are checked for exact value and attribute schemas", () => {
  const catalog = "app-label = { $name }\n    .hint = { $hint }\n";
  for (const call of [
    'MESSAGES.format(locale, "app-label", Some(&fluent_args!(name = user)), "Label")',
    'translator.try_format("app-label", Some(&rustok_ui_i18n::try_fluent_args!("name" => user)?))',
    'translator.format_attribute("app-label", "hint", Some(&fluent_args!{hint = text}), "Hint")',
    'MESSAGES.try_format_attribute(locale, "app-label", "hint", Some(&try_fluent_args!(hint = text).unwrap()))',
  ]) {
    const result = run(catalog, "fn render() { " + call + "; }");
    assert.equal(result.status, 0, result.output);
  }
  const wrong = run(catalog,
    'fn render() { MESSAGES.format_attribute(locale, "app-label", "hint", Some(&fluent_args!(name = user)), "Hint"); }');
  assert.equal(wrong.status, 1, wrong.output);
  assert.match(wrong.output, /unknown arguments \[name\]/);
  assert.match(wrong.output, /missing declared arguments \[hint\]/);
});

test("None and empty inline argument sets cannot satisfy declared variables", () => {
  for (const args of ["None", "Option::None", "Some(&fluent_args!())"]) {
    const result = run("app-label = { $name }\n",
      'fn render() { translator.try_format("app-label", ' + args + '); }');
    assert.equal(result.status, 1, result.output);
    assert.match(result.output, /declares Fluent variables \[name\]/);
  }
});

test("dynamic function argument sets are not guessed", () => {
  const result = run("app-label = { $name }\n",
    'fn render() { MESSAGES.format(locale, "app-label", Some(&args), "Label"); }');
  assert.equal(result.status, 0, result.output);
});

test("bound t method selects the value schema", () => {
  const result = run("app-label = { $name }\n",
    'fn render() { translator.t("app-label", "Label"); }');
  assert.equal(result.status, 1, result.output);
  assert.match(result.output, /declares Fluent variables \[name\]/);
});

test("public selector and branch-only names remain in the declared caller contract", () => {
  const catalog = "branch-label = { $choice ->\n    [named] { $name }\n   *[other] Default\n}\n"
    + "app-label = { branch-label }\n";
  const complete = run(catalog,
    'fn render() { module_t!(locale, "app-label", "Label", choice = "other", name = user); }');
  assert.equal(complete.status, 0, complete.output);

  const partial = run(catalog,
    'fn render() { module_t!(locale, "app-label", "Label", choice = "other"); }');
  assert.equal(partial.status, 1, partial.output);
  assert.match(partial.output, /missing declared arguments \[name\]/);

  const absentSelector = run(catalog,
    'fn render() { module_t!(locale, "app-label", "Label", name = user); }');
  assert.equal(absentSelector.status, 1, absentSelector.output);
  assert.match(absentSelector.output, /missing declared arguments \[choice\]/);
});

test("omitted private term selectors do not become public caller requirements", () => {
  const result = run(
    "-brand = { $kind ->\n    [short] Short\n   *[other] Brand\n}\napp-label = { -brand }\n",
    'fn render() { t(locale, "app-label", "Label"); }',
  );
  assert.equal(result.status, 0, result.output);
});
