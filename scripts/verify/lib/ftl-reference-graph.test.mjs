import assert from "node:assert/strict";
import test from "node:test";
import { parseFtl, patternReferences, referenceGraphProblems } from "./ftl.mjs";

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
  assert.deepEqual(referenceGraphProblems(entries), [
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
  assert.deepEqual(referenceGraphProblems(entries), []);
  const cyclic = parseFtl(
    "app = { -brand.gender ->\n    [safe] Safe\n   *[other] { leaf }\n}\n"
    + "-brand = Brand\n    .gender = { app }\nleaf = Leaf\n",
  );
  assert.equal(referenceGraphProblems(cyclic.entries).length, 1);
  assert.match(referenceGraphProblems(cyclic.entries)[0], /cyclic reference/);
});

test("long chains use an iterative worklist", () => {
  const source = Array.from({ length: 12000 }, (_, i) =>
    "node-" + i + " = " + (i === 11999 ? "Leaf" : "{ node-" + (i + 1) + " }"),
  ).join("\n");
  assert.deepEqual(referenceGraphProblems(parseFtl(source).entries), []);
});
