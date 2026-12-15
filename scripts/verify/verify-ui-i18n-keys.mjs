#!/usr/bin/env node
/**
 * UI i18n key-inventory gate.
 *
 * Verifies that every statically spelled message key used by Rust UI code
 * exists in the owning package's `en` catalog, and that every statically
 * spelled Fluent attribute exists on that message.
 *
 * Differences from the original implementation, each of which was a real gap:
 *   - packages are discovered by the presence of a catalog, not by assuming a
 *     `crates/modules/<m>/{admin,storefront}` layout, so `apps/*`,
 *     `crates/ui/*` and flat module crates are covered too;
 *   - `#[cfg(test)]` modules are removed by brace matching instead of
 *     truncating the file at the first occurrence, which used to hide every
 *     production call site placed after an inline test module;
 *   - `format(...)`, `format_attribute(...)`, `try_format*(...)`,
 *     `t_for_locale(...)` and `module_t!(...)` are recognised, not only
 *     `t(...)` / `t!(...)`;
 *   - Fluent attributes are validated against the catalog.
 */

import fs from "node:fs";
import path from "node:path";

import { analyzeReferenceGraph, parseFtl } from "./lib/ftl.mjs";


const workspaceRoot = process.cwd();
const isStrict = process.argv.includes("--strict");
// `--report-missing` emits `package\tkey\tfallback` for every uncataloged
// reference so a catalog can be reconstructed from real call sites.
const reportMissing = process.argv.includes("--report-missing");
const scanRoots = ["apps", "crates", "packages"];
const skippedDirNames = new Set(["node_modules", "target", "dist", "out"]);
const catalogDirNames = new Set(["locales", "messages"]);

/**
 * Ratchet for call sites that still resolve a variable-bearing message through
 * a module-local helper which takes a pre-resolved template string. Each entry
 * is a known legacy site: the gate fails on anything NOT listed, and also fails
 * when a listed entry disappears, so the baseline can only shrink.
 */
const ARGUMENT_BASELINE_PATH = path.join(
  workspaceRoot,
  "scripts",
  "verify",
  "ui-i18n-argument-baseline.json",
);

/** Call shapes and the zero-based argument index that carries the key. */
const FUNCTION_CALLS = new Map([
  ["t", { key: 1, fallback: 2, arity: 3, bound: true }],
  ["t_for_locale", { key: 1, fallback: 2, arity: 3 }],
  ["format", { key: 1, fallback: 3, argument: 2, arity: 4, bound: true }],
  ["try_format", { key: 1, argument: 2, arity: 3, bound: true }],
  ["try_format_with_locale", { key: 1, argument: 2, arity: 3, bound: true }],
  ["format_attribute", { key: 1, attribute: 2, fallback: 4, argument: 3, arity: 5, bound: true }],
  ["try_format_attribute", { key: 1, attribute: 2, argument: 3, arity: 4, bound: true }],
]);

const MACRO_CALLS = new Map([
  ["t", { key: 2, fallback: 3, argumentsFrom: 4 }],
  ["module_t", { key: 1, fallback: 2, argumentsFrom: 3 }],
]);

function walk(dir, onFile) {
  if (!fs.existsSync(dir)) return;
  const stack = [dir];
  while (stack.length > 0) {
    const current = stack.pop();
    for (const entry of fs.readdirSync(current, { withFileTypes: true })) {
      const full = path.join(current, entry.name);
      if (entry.isDirectory()) {
        if (skippedDirNames.has(entry.name) || entry.name.startsWith(".")) continue;
        stack.push(full);
        continue;
      }
      onFile(full, entry.name);
    }
  }
}

/**
 * Removes `#[cfg(test)]`-gated modules by matching braces, keeping the rest of
 * the file intact. Offsets of surviving code are preserved by replacing the
 * removed span with spaces so reported line numbers stay accurate.
 */
function stripTestModules(source) {
  let result = source;
  for (;;) {
    const attributeIndex = result.indexOf("#[cfg(test)]");
    if (attributeIndex < 0) break;

    const braceIndex = result.indexOf("{", attributeIndex);
    if (braceIndex < 0) {
      result = blankSpan(result, attributeIndex, result.length);
      break;
    }

    let depth = 0;
    let end = result.length;
    for (let index = braceIndex; index < result.length; index += 1) {
      const character = result[index];
      if (character === "{") depth += 1;
      else if (character === "}") {
        depth -= 1;
        if (depth === 0) {
          end = index + 1;
          break;
        }
      }
    }
    result = blankSpan(result, attributeIndex, end);
  }
  return result;
}

function blankSpan(source, start, end) {
  const removed = source.slice(start, end).replace(/[^\n]/g, " ");
  return source.slice(0, start) + removed + source.slice(end);
}

/** Splits a call's argument list on top-level commas. */
function splitArguments(source, openParenIndex) {
  const args = [];
  let depth = 0;
  let current = "";
  let index = openParenIndex;
  let inString = false;
  let escaped = false;

  for (; index < source.length; index += 1) {
    const character = source[index];

    if (inString) {
      current += character;
      if (escaped) escaped = false;
      else if (character === "\\") escaped = true;
      else if (character === '"') inString = false;
      continue;
    }

    if (character === '"') {
      inString = true;
      current += character;
      continue;
    }
    if (character === "(" || character === "[" || character === "{") {
      depth += 1;
      if (index === openParenIndex) continue;
      current += character;
      continue;
    }
    if (character === ")" || character === "]" || character === "}") {
      depth -= 1;
      if (depth === 0) {
        // A trailing comma is not an additional argument.
        if (current.trim() !== "") args.push(current);
        return { args, endIndex: index };
      }
      current += character;
      continue;
    }
    if (character === "," && depth === 1) {
      args.push(current);
      current = "";
      continue;
    }
    current += character;
  }

  return null;
}

const STRING_LITERAL_RE = /^\s*"((?:[^"\\]|\\.)*)"\s*$/;

function literalOf(argument) {
  if (argument === undefined) return null;
  const match = STRING_LITERAL_RE.exec(argument);
  return match ? match[1] : null;
}

// Only recognize names that can be proved from the source. In the arrow
// form even a bare identifier is a dynamic expression, not a literal name.
function macroArgumentName(argument) {
  const assignment = /^\s*([a-zA-Z_][a-zA-Z0-9_]*)\s*=(?!=|>)/.exec(argument);
  if (assignment) return assignment[1];
  const arrow = /^\s*"([a-zA-Z][a-zA-Z0-9_-]*)"\s*=>/.exec(argument);
  return arrow ? arrow[1] : null;
}

function looksLikeNamedArgument(argument) {
  return macroArgumentName(argument) !== null
    || /^\s*[a-zA-Z_][a-zA-Z0-9_]*\s*=>/.test(argument);
}

function macroArgumentNames(args) {
  const names = args.map(macroArgumentName);
  return {
    known: names.filter(name => name !== null),
    complete: names.every(name => name !== null),
  };
}

// Recognize only self-contained argument constructors. Variables, helper
// results and other expressions may contain arbitrary names at runtime.
function inlineArgumentNames(argument) {
  const expression = argument.trim();
  if (/^(?:(?:::)?(?:core|std)::option::Option::|Option::)?None$/.test(expression)) {
    return { known: [], complete: true };
  }

  const prefix = /^(?:(?:::)?(?:core|std)::option::Option::|Option::)?Some\s*\(\s*&\s*(?:(?:::)?[a-zA-Z_][a-zA-Z0-9_]*::)*(fluent_args|try_fluent_args)\s*!\s*([({[])/.exec(expression);
  if (!prefix) return null;
  const parsed = splitArguments(expression, prefix[0].length - 1);
  if (!parsed) return null;

  const suffix = expression.slice(parsed.endIndex + 1).trim();
  if (prefix[1] === "fluent_args" && suffix !== ")") return null;
  if (prefix[1] === "try_fluent_args"
      && !/^(?:\?|\.\s*unwrap\s*\(\s*\))\s*\)$/.test(suffix)) return null;
  return macroArgumentNames(parsed.args);
}

const CALL_RE = /\b([a-zA-Z_][a-zA-Z0-9_]*)\s*(!?)\s*\(/g;

function extractOccurrences(source) {
  const code = stripTestModules(source);
  const occurrences = [];

  CALL_RE.lastIndex = 0;
  let match;
  while ((match = CALL_RE.exec(code)) !== null) {
    const [, name, bang] = match;
    let spec = bang ? MACRO_CALLS.get(name) : FUNCTION_CALLS.get(name);
    if (!spec) continue;

    const openParenIndex = code.indexOf("(", match.index + name.length);
    const parsed = splitArguments(code, openParenIndex);
    if (!parsed) continue;

    if (!bang) {
      if (parsed.args.length === spec.arity - 1 && spec.bound
          && code.slice(0, match.index).trimEnd().endsWith(".")) {
        spec = { ...spec, key: spec.key - 1 };
        for (const field of ["fallback", "attribute", "argument"]) {
          if (spec[field] !== undefined) spec[field]--;
        }
      } else if (parsed.args.length !== spec.arity) {
        continue;
      }
    }

    // t!(translator, key, fallback, ...) is distinct from the unbound
    // t!(catalog, locale, key, fallback, ...) form.
    if (bang && name === "t") {
      if (parsed.args.length === 3
          || (parsed.args.length > 3 && looksLikeNamedArgument(parsed.args[3]))) {
        spec = { key: 1, fallback: 2, argumentsFrom: 3 };
      } else if (parsed.args.length < 4) {
        continue;
      } else if (literalOf(parsed.args[1]) !== null
          && literalOf(parsed.args[2]) !== null
          && literalOf(parsed.args[3]) === null) {
        // An expression-valued fallback or dynamic argument name may be
        // ambiguous. Do not invent a key for this unsupported call shape.
        continue;
      }
    }

    const key = literalOf(parsed.args[spec.key]);
    if (key === null) continue;
    if (!key.includes(".") && !key.includes("-")) continue;
    if (!/^[a-zA-Z][a-zA-Z0-9_.-]*$/.test(key)) continue;

    const attribute = spec.attribute === undefined
      ? null : literalOf(parsed.args[spec.attribute]);
    // A dynamic attribute cannot be resolved to a specific pattern statically.
    if (spec.attribute !== undefined && attribute === null) continue;

    const argumentNames = spec.argumentsFrom !== undefined
      ? macroArgumentNames(parsed.args.slice(spec.argumentsFrom))
      : spec.argument !== undefined ? inlineArgumentNames(parsed.args[spec.argument]) : null;

    occurrences.push({
      line: code.slice(0, match.index).split("\n").length,
      call: bang ? `${name}!` : name,
      key,
      kebabKey: key.replaceAll(".", "-"),
      attribute,
      fallback:
        spec.fallback === undefined ? null : literalOf(parsed.args[spec.fallback]),
      argumentNames,
      // Unknown argument expressions may supply names; do not guess.
      suppliesArguments: spec.argumentsFrom !== undefined
        ? parsed.args.length > spec.argumentsFrom
        : spec.argument !== undefined
          && (argumentNames === null || !argumentNames.complete || argumentNames.known.length > 0),
    });
  }

  return occurrences;
}

function readCatalog(filePath) {
  const { entries, junkLines } = parseFtl(fs.readFileSync(filePath, "utf8"));
  const messages = new Map();
  const problems = junkLines.map(line => "unparsable catalog line " + line);
  const owners = new Set();
  for (const entry of entries) {
    const owner = (entry.kind === "term" ? "-" : "") + entry.id;
    if (owners.has(owner)) problems.push("duplicate catalog entry " + owner);
    owners.add(owner);
    if (entry.duplicateAttributes?.size) {
      problems.push("duplicate catalog attributes on " + owner);
    }
    if (entry.kind !== "message") continue;
    messages.set(entry.id, entry);
  }
  const graph = analyzeReferenceGraph(entries);
  for (const problem of graph.problems) problems.push(problem);
  return { messages, problems, schemas: problems.length === 0 ? graph.schemas : null };
}

/**
 * A package is any directory that owns a catalog directory containing
 * `en.ftl`. Its Rust sources are the `src` tree next to that catalog.
 */
function discoverPackages() {
  const packages = new Map();

  for (const relativeRoot of scanRoots) {
    walk(path.join(workspaceRoot, relativeRoot), (filePath, fileName) => {
      if (fileName !== "en.ftl") return;
      const catalogDir = path.dirname(filePath);
      if (!catalogDirNames.has(path.basename(catalogDir))) return;

      const packageDir = path.dirname(catalogDir);
      const sourceDir = path.join(packageDir, "src");
      if (!fs.existsSync(sourceDir)) return;

      packages.set(packageDir, {
        name: path.relative(workspaceRoot, packageDir).split(path.sep).slice(-2).join("/"),
        sourceDir,
        catalog: filePath,
        isRustPackage: fs.existsSync(path.join(packageDir, "Cargo.toml")),
      });
    });
  }

  return [...packages.values()].sort((left, right) => left.name.localeCompare(right.name));
}

const argumentBaseline = new Set(
  fs.existsSync(ARGUMENT_BASELINE_PATH)
    ? JSON.parse(fs.readFileSync(ARGUMENT_BASELINE_PATH, "utf8")).sites
    : [],
);
const observedBaseline = new Set();

/**
 * A package that ships a catalog but never loads it is shipping dead weight
 * while its UI hardcodes copy. Both signals are cheap and precise:
 *   - no `declare_module_i18n!` / `UiMessages::new` anywhere under `src`;
 *   - a `let russian = ..` two-language branch in a catalog-owning package.
 */
const CATALOG_LOADERS =
  /declare_module_i18n!|UiMessages::new|LazyUiMessages::new/;
const HARDCODED_LOCALE_BRANCH = /\blet\s+russian\s*=/;

function inspectCatalogWiring(pkg) {
  let loadsCatalog = false;
  let hardcodesLocale = false;
  walk(pkg.sourceDir, (filePath, fileName) => {
    if (!fileName.endsWith(".rs")) return;
    const source = fs.readFileSync(filePath, "utf8");
    if (CATALOG_LOADERS.test(source)) loadsCatalog = true;
    if (HARDCODED_LOCALE_BRANCH.test(source)) hardcodesLocale = true;
  });
  return { loadsCatalog, hardcodesLocale };
}

const packages = discoverPackages();
if (packages.length === 0) {
  console.error("No UI i18n packages discovered.");
  process.exit(1);
}

let hasError = false;
let totalChecked = 0;
let totalMissing = 0;

const wiringBaseline = new Set(
  fs.existsSync(ARGUMENT_BASELINE_PATH)
    ? JSON.parse(fs.readFileSync(ARGUMENT_BASELINE_PATH, "utf8")).unwiredCatalogs ?? []
    : [],
);
const observedWiring = new Set();

for (const pkg of packages) {
  const { messages: catalog, problems, schemas } = readCatalog(pkg.catalog);
  const missing = [];
  if (problems.length > 0) {
    hasError = true;
    console.error(`FAIL ${pkg.name}: invalid catalog reference graph`);
    for (const problem of problems) console.error("  " + problem);
    // Continue checking key identities, but never use an incomplete schema.
  }

  // Only Rust packages load catalogs through this crate; the Next apps use
  // @rustok/next-fluent and legitimately have no Rust loader.
  const wiring = pkg.isRustPackage
    ? inspectCatalogWiring(pkg)
    : { loadsCatalog: true, hardcodesLocale: false };
  if (!wiring.loadsCatalog || wiring.hardcodesLocale) {
    const reasons = [];
    if (!wiring.loadsCatalog) {
      reasons.push(
        `ships ${catalog.size} catalog key(s) but never loads them ` +
          `(no declare_module_i18n! / UiMessages::new under src)`,
      );
    }
    if (wiring.hardcodesLocale) {
      reasons.push("hardcodes a two-language `let russian = ..` branch");
    }
    if (wiringBaseline.has(pkg.name)) {
      observedWiring.add(pkg.name);
    } else {
      hasError = true;
      console.error(`FAIL ${pkg.name}: ${reasons.join("; ")}`);
    }
  }

  walk(pkg.sourceDir, (filePath, fileName) => {
    if (!fileName.endsWith(".rs")) return;
    if (fileName === "i18n.rs") return;

    for (const occurrence of extractOccurrences(fs.readFileSync(filePath, "utf8"))) {
      totalChecked += 1;

      const message =
        catalog.get(occurrence.kebabKey) ?? catalog.get(occurrence.key) ?? null;

      if (message === null) {
        missing.push({
          file: path.relative(workspaceRoot, filePath),
          line: occurrence.line,
          detail: `key "${occurrence.key}" (lookup: "${occurrence.kebabKey}")`,
          kebabKey: occurrence.kebabKey,
          fallback: occurrence.fallback,
        });
        continue;
      }

      if (occurrence.attribute !== null && !message.attributes.has(occurrence.attribute)) {
        missing.push({
          file: path.relative(workspaceRoot, filePath),
          line: occurrence.line,
          detail: `attribute "${occurrence.key}.${occurrence.attribute}"`,
        });
        continue;
      }

      if (occurrence.attribute === null && message.value === null) {
        missing.push({
          file: path.relative(workspaceRoot, filePath),
          line: occurrence.line,
          detail: `message "${occurrence.key}" has no value`,
        });
        continue;
      }

      // Only the selected value or attribute contributes caller variables.
      // A reference can introduce variables transitively; sibling attributes
      // and private term parameters must not introduce false requirements.
      const patternKey = message.id + (occurrence.attribute === null
        ? "" : "." + occurrence.attribute);
      const variables = schemas?.get(patternKey);
      // Keep the existing no-argument legacy ratchet separate. For named
      // macro arguments compare the statically known names to the same
      // declared schema used by next-fluent type generation. This is a
      // branch-independent authoring contract, not a prediction that every
      // variable will be read on every runtime path. Term-local variables
      // are excluded by graph analysis. Dynamic name expressions prevent
      // a sound missing-name conclusion.
      if (variables && occurrence.suppliesArguments && occurrence.argumentNames) {
        const { known, complete } = occurrence.argumentNames;
        const seen = new Set();
        const duplicates = new Set();
        const unknown = new Set();
        for (const name of known) {
          if (seen.has(name)) duplicates.add(name);
          seen.add(name);
          if (!variables.has(name)) unknown.add(name);
        }
        const absent = complete ? [...variables].filter(name => !seen.has(name)) : [];
        const issues = [
          ...(duplicates.size ? ["duplicate arguments [" + [...duplicates].sort().join(", ") + "]"] : []),
          ...(unknown.size ? ["unknown arguments [" + [...unknown].sort().join(", ") + "]"] : []),
          ...(absent.length ? ["missing declared arguments [" + absent.sort().join(", ") + "]"] : []),
        ];
        if (issues.length) {
          missing.push({
            file: path.relative(workspaceRoot, filePath),
            line: occurrence.line,
            detail: `"${occurrence.key}" ${issues.join("; ")} in \`${occurrence.call}\``,
          });
        }
      }
      if (variables?.size > 0 && !occurrence.suppliesArguments) {
        const baselineId = `${pkg.name} ${occurrence.key}`;
        if (argumentBaseline.has(baselineId)) {
          observedBaseline.add(baselineId);
          continue;
        }
        missing.push({
          file: path.relative(workspaceRoot, filePath),
          line: occurrence.line,
          detail:
            `"${occurrence.key}" declares Fluent variables ` +
            `[${[...variables].sort().join(", ")}] but is resolved through ` +
            `\`${occurrence.call}\` without arguments`,
        });
      }
    }
  });

  if (missing.length === 0) {
    console.log(`OK   ${pkg.name} (${catalog.size} catalog keys)`);
    continue;
  }

  hasError = true;
  totalMissing += missing.length;
  if (reportMissing) {
    const seen = new Set();
    for (const item of missing) {
      if (!item.kebabKey || seen.has(item.kebabKey)) continue;
      seen.add(item.kebabKey);
      process.stdout.write(
        `${pkg.name}\t${item.kebabKey}\t${item.fallback ?? ""}\n`,
      );
    }
    continue;
  }
  console.warn(
    `${isStrict ? "FAIL" : "WARN"} ${pkg.name}: ${missing.length} uncataloged reference(s)`,
  );
  for (const item of missing.slice(0, 10)) {
    console.warn(`  ${item.file}:${item.line} - ${item.detail}`);
  }
  if (missing.length > 10) {
    console.warn(`  ... and ${missing.length - 10} more`);
  }
}

const staleWiring = [...wiringBaseline]
  .filter((entry) => !observedWiring.has(entry))
  .sort();
if (staleWiring.length > 0) {
  hasError = true;
  console.error(
    `\nFAIL stale unwiredCatalogs entries in ${path.relative(workspaceRoot, ARGUMENT_BASELINE_PATH)}:`,
  );
  for (const entry of staleWiring) {
    console.error(`  ${entry} - now wired; delete it from the baseline`);
  }
}

const staleBaseline = [...argumentBaseline]
  .filter((entry) => !observedBaseline.has(entry))
  .sort();

if (staleBaseline.length > 0) {
  hasError = true;
  console.error(
    `\nFAIL stale entries in ${path.relative(workspaceRoot, ARGUMENT_BASELINE_PATH)}:`,
  );
  for (const entry of staleBaseline) {
    console.error(`  ${entry} - fixed or removed; delete it from the baseline`);
  }
}

console.log(
  `\nValidated ${totalChecked} UI key occurrences across ${packages.length} packages. ` +
    `(${totalMissing} uncataloged references, ${observedBaseline.size}/${argumentBaseline.size} ` +
    `baselined legacy interpolation sites, ${observedWiring.size}/${wiringBaseline.size} baselined unwired catalogs)`,
);

if (isStrict && hasError) {
  process.exit(1);
}
