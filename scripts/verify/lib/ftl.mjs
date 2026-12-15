/**
 * Minimal but structurally faithful Project Fluent reader for repository gates.
 *
 * The previous i18n verifiers matched `^id\s*=` line by line, which cannot see
 * attributes (`.aria-label`), terms (`-brand`), multiline patterns, or select
 * expressions. Every gate that compares catalogs now shares this reader so the
 * JS side observes the same structure that `rustok-ui-i18n` validates in Rust.
 *
 * This is deliberately not a full FTL parser: it does not build an AST for
 * placeable expressions. It extracts the entry/attribute skeleton plus the raw
 * pattern text, which is what parity and reference checks need.
 */

const ENTRY_RE = /^(-?)([a-zA-Z][a-zA-Z0-9_-]*)[ \t]*=(.*)$/;
const ATTRIBUTE_RE = /^[ \t]+\.([a-zA-Z][a-zA-Z0-9_-]*)[ \t]*=(.*)$/;
const COMMENT_RE = /^#{1,3}(?:[ \t].*)?$/;

/**
 * @typedef {{ kind: 'message'|'term', id: string, line: number,
 *             value: string|null, attributes: Map<string, string>,
 *             comment: string }} FtlEntry
 */

/**
 * Parses FTL source into entries.
 *
 * @param {string} source
 * @returns {{ entries: FtlEntry[], junkLines: number[] }}
 */
export function parseFtl(source) {
  const lines = source.split(/\r?\n/);
  /** @type {FtlEntry[]} */
  const entries = [];
  const junkLines = [];

  /** @type {FtlEntry|null} */
  let current = null;
  /** @type {string|null} */
  let currentAttribute = null;
  /** Comment lines seen since the last entry, attached to the next one. */
  let pendingComment = [];

  const commit = () => {
    if (!current) return;
    if (current.value !== null && current.value.trim() === "") {
      current.value = null;
    }
    entries.push(current);
    current = null;
    currentAttribute = null;
  };

  for (let index = 0; index < lines.length; index += 1) {
    const line = lines[index];
    const lineNumber = index + 1;

    if (line.trim() === "") {
      commit();
      pendingComment = [];
      continue;
    }

    if (COMMENT_RE.test(line)) {
      commit();
      pendingComment.push(line.replace(/^#{1,3}[ \t]?/, ""));
      continue;
    }

    const attributeMatch = ATTRIBUTE_RE.exec(line);
    if (attributeMatch && current) {
      currentAttribute = attributeMatch[1];
      const previous = current.attributes.get(currentAttribute);
      current.attributes.set(
        currentAttribute,
        previous === undefined
          ? attributeMatch[2]
          : `${previous}\n${attributeMatch[2]}`,
      );
      if (previous !== undefined) {
        current.duplicateAttributes ??= new Set();
        current.duplicateAttributes.add(currentAttribute);
      }
      continue;
    }

    const entryMatch = ENTRY_RE.exec(line);
    if (entryMatch) {
      commit();
      current = {
        kind: entryMatch[1] === "-" ? "term" : "message",
        id: entryMatch[2],
        line: lineNumber,
        value: entryMatch[3],
        attributes: new Map(),
        comment: pendingComment.join("\n"),
      };
      pendingComment = [];
      continue;
    }

    if (current && (/^[ \t]+\S/.test(line) || line === "}")) {
      if (currentAttribute) {
        current.attributes.set(
          currentAttribute,
          `${current.attributes.get(currentAttribute)}\n${line}`,
        );
      } else {
        current.value = `${current.value ?? ""}\n${line}`;
      }
      continue;
    }

    commit();
    junkLines.push(lineNumber);
  }

  commit();
  return { entries, junkLines };
}

/** Removes `{"literal"}` placeables so their contents are not scanned. */
function stripStringLiterals(pattern) {
  return pattern.replace(/\{\s*"(?:[^"\\]|\\.)*"\s*\}/g, " ");
}

/**
 * Returns the external variables (`$name`) referenced by a raw pattern.
 *
 * @param {string|null|undefined} pattern
 * @returns {Set<string>}
 */
export function patternVariables(pattern) {
  return scanPattern(pattern).variables;
}

/** Extract exact pattern references, excluding text, strings and call names.
 * This lightweight scanner is not a replacement for the runtime FTL parser.
 */
export function patternReferences(pattern) {
  const { messages, terms } = scanPattern(pattern);
  return { messages, terms };
}

function scanPattern(pattern) {
  const messages = new Set();
  const terms = new Set();
  const variables = new Set();
  const problems = [];
  if (!pattern) return { messages, terms, variables, problems };
  const modes = [];
  const identifier = /(\$|-)?([a-zA-Z][a-zA-Z0-9_-]*)(?:\.([a-zA-Z][a-zA-Z0-9_-]*))?/y;
  const number = /-?[0-9]+(?:\.[0-9]+)?/y;
  for (let i = 0; i < pattern.length;) {
    const ch = pattern[i];
    if (ch === "{") { modes.push("expression"); i++; continue; }
    if (ch === "}") {
      if (modes.length === 0) problems.push("unmatched closing brace");
      else modes.pop();
      i++;
      continue;
    }
    if (modes.at(-1) !== "expression") { i++; continue; }
    if (ch === '"') {
      i++;
      let closed = false;
      while (i < pattern.length) {
        if (pattern[i] === "\\") i += 2;
        else if (pattern[i++] === '"') { closed = true; break; }
      }
      if (!closed) problems.push("unterminated string literal");
      continue;
    }
    if (pattern.startsWith("->", i)) {
      modes[modes.length - 1] = "text";
      i += 2;
      continue;
    }
    number.lastIndex = i;
    if (number.exec(pattern)) { i = number.lastIndex; continue; }
    identifier.lastIndex = i;
    const match = identifier.exec(pattern);
    if (!match) { i++; continue; }
    i = identifier.lastIndex;
    const [, prefix, name, attribute] = match;
    const target = name + (attribute ? "." + attribute : "");
    let next = i;
    while (next < pattern.length && /\s/.test(pattern[next])) next++;
    if (prefix === "$") { variables.add(name); continue; }
    if (prefix === "-") terms.add(target);
    else if (pattern[next] !== "(" && pattern[next] !== ":") messages.add(target);
  }
  if (modes.length > 0) problems.push("unclosed placeable");
  return { messages, terms, variables, problems };
}

const MAX_SCHEMA_EXPANSION_UNITS = 16 * 1024 * 1024;

/** Validate exact pattern edges and extract transitive public caller schemas.
 * Invalid graphs never produce partial schemas. Term bodies are checked for
 * missing references and cycles, but their variables stay in local scope.
 */
export function analyzeReferenceGraph(entries) {
  const graph = new Map();
  const problems = [];
  // Rust Fluent uses one namespace for messages, terms and its registered
  // NUMBER / DATETIME functions. Keep the workspace authoring gate strict,
  // rather than accepting a catalog that the Rust runtime would discard.
  const identities = new Map([["NUMBER", "function NUMBER"], ["DATETIME", "function DATETIME"]]);
  for (const entry of entries) {
    const owner = (entry.kind === "term" ? "-" : "") + entry.id;
    if (identities.has(entry.id)) {
      problems.push("'" + owner + "' conflicts with existing identifier '" + identities.get(entry.id) + "'");
      continue;
    }
    identities.set(entry.id, owner);
    if (entry.duplicateAttributes?.size) {
      for (const attribute of entry.duplicateAttributes) {
        problems.push("duplicate attribute '" + owner + "." + attribute + "'");
      }
    }
    if (entry.value === null && (entry.kind === "term" || entry.attributes.size === 0)) {
      problems.push("'" + owner + "' requires a " + (entry.kind === "term" ? "term value" : "value or attribute"));
    }
    for (const { part, pattern } of entryPatterns(entry)) {
      const key = owner + (part === "value" ? "" : part);
      if (pattern.trim() === "") {
        problems.push("'" + key + "' has an empty pattern");
        continue;
      }
      const { messages, terms, variables, problems: patternProblems } = scanPattern(pattern);
      for (const problem of patternProblems) problems.push("'" + key + "': " + problem);
      graph.set(key, {
        targets: new Set([...messages, ...Array.from(terms, term => "-" + term)]),
        variables,
      });
    }
  }
  // Malformed patterns and duplicate identities must not export schemas
  // or produce misleading dependency diagnostics against incomplete input.
  if (problems.length > 0) return { problems, schemas: null };
  for (const [key, { targets }] of graph) {
    for (const target of targets) {
      if (!graph.has(target)) problems.push("'" + key + "' references missing pattern '" + target + "'");
    }
  }
  const active = new Set();
  const complete = new Set();
  const finished = [];
  for (const root of graph.keys()) {
    if (complete.has(root)) continue;
    const stack = [{ key: root, edges: graph.get(root).targets.values() }];
    active.add(root);
    while (stack.length) {
      const frame = stack.at(-1);
      const edge = frame.edges.next();
      if (edge.done) {
        active.delete(frame.key);
        complete.add(frame.key);
        finished.push(frame.key);
        stack.pop();
        continue;
      }
      const target = edge.value;
      if (!graph.has(target) || complete.has(target)) continue;
      if (active.has(target)) {
        problems.push("cyclic reference: '" + frame.key + "' references active ancestor '" + target + "'");
        continue;
      }
      active.add(target);
      stack.push({ key: target, edges: graph.get(target).targets.values() });
    }
  }
  if (problems.length > 0) return { problems, schemas: null };

  const schemas = new Map();
  let remaining = MAX_SCHEMA_EXPANSION_UNITS;
  const charge = (variable) => {
    // Fluent identifiers are ASCII. Count both union attempts and exported
    // public variables, matching the Rust and next-fluent logical budget.
    remaining -= 64 + variable.length;
    return remaining >= 0;
  };
  const limit = () => ({
    problems: ["Fluent schema expansion exceeds the 16777216-unit budget."],
    schemas: null,
  });
  for (const key of finished) {
    if (key.startsWith("-")) continue;
    const { targets, variables } = graph.get(key);
    const schema = new Set();
    for (const variable of variables) {
      if (!charge(variable)) return limit();
      schema.add(variable);
    }
    for (const target of targets) {
      if (target.startsWith("-")) continue;
      for (const variable of schemas.get(target)) {
        if (!charge(variable)) return limit();
        schema.add(variable);
      }
    }
    for (const variable of schema) {
      if (!charge(variable)) return limit();
    }
    schemas.set(key, schema);
  }
  return { problems, schemas };
}

/**
 * Returns the selector variables of every select expression in a pattern.
 *
 * `{ $count -> ... }` yields `count`. Selectors that are not plain variable
 * references (for example `{ NUMBER($n) -> ... }`) yield their inner variable
 * so plural parity can still be compared across locales.
 *
 * @param {string|null|undefined} pattern
 * @returns {Set<string>}
 */
export function selectorVariables(pattern) {
  const selectors = new Set();
  if (!pattern) return selectors;
  for (const match of stripStringLiterals(pattern).matchAll(
    /\{\s*([^{}]*?)\s*->/g,
  )) {
    const variable = /\$([a-zA-Z][a-zA-Z0-9_-]*)/.exec(match[1]);
    if (variable) selectors.add(variable[1]);
  }
  return selectors;
}

/**
 * Returns every CLDR plural/ordinal category named by a select expression's
 * variants, keyed by selector variable.
 *
 * @param {string|null|undefined} pattern
 * @returns {Set<string>}
 */
export function variantKeys(pattern) {
  const keys = new Set();
  if (!pattern) return keys;
  for (const match of stripStringLiterals(pattern).matchAll(
    /^\s*\*?\[\s*([a-zA-Z0-9_-]+)\s*\]/gm,
  )) {
    keys.add(match[1]);
  }
  return keys;
}

/** Convenience: every pattern of an entry, value first then attributes. */
export function entryPatterns(entry) {
  const patterns = [];
  if (entry.value !== null) patterns.push({ part: "value", pattern: entry.value });
  for (const [name, pattern] of entry.attributes) {
    patterns.push({ part: `.${name}`, pattern });
  }
  return patterns;
}
