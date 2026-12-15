import assert from "node:assert/strict";
import test from "node:test";
import { parseFtl, patternReferences, patternVariables, analyzeReferenceGraph } from "./ftl.mjs";

test("exact dependencies ignore literals, functions and variant text", () => {
  const pattern = 'Text { WRAP(shared.label, -brand(case: "fake { ignored }"), NUMBER($count)) }'
    + '\n{ -brand.gender ->\n    [short] shared plain text\n   *[other] { real }\n}';
  const { messages, terms } = patternReferences(pattern);
  assert.deepEqual([...messages], ["shared.label", "real"]);
  assert.deepEqual([...terms], ["brand", "brand.gender"]);
});

test("missing values and attributes are not hidden by existing owners", () => {
  const { entries, junkLines } = parseFtl(
    "owner =\n    .label = Label\n-brand = Brand\n"
    + "app = { owner } { owner.title } { -brand.gender ->\n"
    + "    [short] Short\n   *[other] Other\n}\n",
  );
  assert.deepEqual(junkLines, []);
  assert.deepEqual(analyzeReferenceGraph(entries).problems, [
    "'app' references missing pattern 'owner'",
    "'app' references missing pattern 'owner.title'",
    "'app' references missing pattern '-brand.gender'",
  ]);
});

test("shared dependencies are valid but nested cycles are not", () => {
  const { entries } = parseFtl(
    "root = { NUMBER(shared.label) } { leaf }\n"
    + "shared = Value\n    .label = { leaf }\nleaf = Leaf\n",
  );
  assert.deepEqual(analyzeReferenceGraph(entries).problems, []);
  const cyclic = parseFtl(
    "app = { -brand.gender ->\n    [safe] Safe\n   *[other] { leaf }\n}\n"
    + "-brand = Brand\n    .gender = { app }\nleaf = Leaf\n",
  );
  assert.equal(analyzeReferenceGraph(cyclic.entries).problems.length, 1);
  assert.match(analyzeReferenceGraph(cyclic.entries).problems[0], /cyclic reference/);
});

test("long chains use an iterative worklist", () => {
  const source = Array.from({ length: 12000 }, (_, i) =>
    "node-" + i + " = " + (i === 11999 ? "Leaf" : "{ node-" + (i + 1) + " }"),
  ).join("\n");
  assert.deepEqual(analyzeReferenceGraph(parseFtl(source).entries).problems, []);
});

test("public schemas inherit exact references, not private term parameters", () => {
  const { entries } = parseFtl(
    "base = { $name }\n    .label = { $caption }\n"
    + "-private = { $local } { base }\n"
    + "middle = { base.label }\n"
    + "app = { middle } { -private(local: \"value\") } { $extra }\n",
  );
  const { problems, schemas } = analyzeReferenceGraph(entries);
  assert.deepEqual(problems, []);
  assert.deepEqual([...schemas.get("app")].sort(), ["caption", "extra"]);
  assert.deepEqual([...schemas.get("base")], ["name"]);
  assert.equal(schemas.has("-private"), false);
});

test("variables in text and quoted function arguments are not caller requirements", () => {
  assert.deepEqual([...patternVariables('Text $cash { FUNC("$literal", $actual) }')], ["actual"]);
});

test("invalid graphs do not export incomplete public schemas", () => {
  for (const source of ["app = { missing }\n", "app = { app }\n"]) {
    const result = analyzeReferenceGraph(parseFtl(source).entries);
    assert.ok(result.problems.length > 0);
    assert.equal(result.schemas, null);
  }
});

test("schema expansion has the same acyclic boundary as Rust and next-fluent", () => {
  const chain = count => Array.from({ length: count }, (_, index) => {
    const id = String(index).padStart(4, "0");
    const previous = String(index - 1).padStart(4, "0");
    return "node-" + id + " = { $var-" + id + " }"
      + (index === 0 ? "" : " { node-" + previous + " }");
  }).join("\n");
  const accepted = analyzeReferenceGraph(parseFtl(chain(482)).entries);
  assert.deepEqual(accepted.problems, []);
  assert.equal(accepted.schemas.get("node-0481").size, 482);
  const rejected = analyzeReferenceGraph(parseFtl(chain(483)).entries);
  assert.match(rejected.problems[0], /schema expansion exceeds/);
  assert.equal(rejected.schemas, null);
});

test("workspace graph rejects shared identifier collisions before schema export", () => {
  for (const source of [
    "brand = Brand\n-brand = Term\n",
    "-brand = Term\nbrand = Brand\n",
    "NUMBER = Reserved\n",
    "-DATETIME = Reserved\n",
    "app-label = Old\n    .label = Old\napp-label = New\n",
    "-brand = Old\n-brand = New\n",
  ]) {
    const result = analyzeReferenceGraph(parseFtl(source).entries);
    assert.equal(result.schemas, null, source);
    assert.match(result.problems[0], /conflicts with existing identifier/, source);
  }
});

test("duplicate attributes cannot leak a merged caller schema", () => {
  const result = analyzeReferenceGraph(parseFtl(
    "app-label = Label\n    .hint = { $old }\n    .hint = { $new }\n",
  ).entries);
  assert.equal(result.schemas, null);
  assert.deepEqual(result.problems, ["duplicate attribute 'app-label.hint'"]);
});

test("structurally malformed patterns do not export caller schemas", () => {
  for (const [source, diagnostic] of [
    ["empty =\n", /requires a value or attribute/],
    ["-brand =\n    .label = Label\n", /requires a term value/],
    ["app-label = Label\n    .hint =\n", /empty pattern/],
    ["app-label = { $name\n", /unclosed placeable/],
    ["app-label = Text }\n", /unmatched closing brace/],
    ['app-label = { FUNC("unterminated) }\n', /unterminated string literal/],
  ]) {
    const result = analyzeReferenceGraph(parseFtl(source).entries);
    assert.equal(result.schemas, null, source);
    assert.match(result.problems.join("\n"), diagnostic, source);
  }
});

test("quoted braces and attribute-only messages remain valid", () => {
  const source = 'app-label =\n    .hint = { "}" } { "{" } { $name }\n';
  const { problems, schemas } = analyzeReferenceGraph(parseFtl(source).entries);
  assert.deepEqual(problems, []);
  assert.deepEqual([...schemas.get("app-label.hint")], ["name"]);
  assert.equal(schemas.has("app-label"), false);
});
