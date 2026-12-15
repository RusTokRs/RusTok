use std::collections::{BTreeMap, BTreeSet};

use regex::Regex;

macro_rules! re {
    ($pattern:expr) => {{
        static REGEX: std::sync::LazyLock<Regex> =
            std::sync::LazyLock::new(|| Regex::new($pattern).expect("valid SQL rule"));
        &*REGEX
    }};
}

fn close(open: u8) -> Option<u8> {
    match open {
        b'(' => Some(b')'),
        b'[' => Some(b']'),
        b'{' => Some(b'}'),
        _ => None,
    }
}

/// Candidate column-filtered triggers in SQL literals, reported at `AFTER`.
/// Migration ordering, database dialect, and BEFORE triggers require owner review.
pub(super) fn column_update_triggers(code: &str, syntax: &str) -> Vec<usize> {
    let trigger = re!(
        r"(?is)\bCREATE\s+(?:OR\s+REPLACE\s+)?(?:CONSTRAINT\s+)?TRIGGER\s+[^;]{1,512}?\b(AFTER\s+UPDATE\s+OF\s+[^;]{1,512}?\s+ON\b)"
    );
    trigger
        .captures_iter(code)
        .filter_map(|capture| {
            let create = capture.get(0)?;
            let after = capture.get(1)?;
            // Rust literals are present in code but masked in syntax. Rust comments
            // are masked in both, so this also excludes source-code comments.
            (syntax.as_bytes().get(create.start()) == Some(&b' ')
                && syntax.as_bytes().get(after.start()) == Some(&b' '))
            .then_some(after.start())
        })
        .collect()
}

fn literal(value: &str) -> bool {
    let value = value.trim();
    if matches!(value, "true" | "false")
        || re!(r"^[+-]?\d[\d_]*(?:[iu](?:\d+|size))?$").is_match(value)
    {
        return true;
    }
    // Checking just the first and last quote also accepts expressions such
    // as "prefix".to_owned() + input + "suffix".
    syn::parse_str::<syn::LitStr>(value).is_ok()
}

fn dynamic_format(code: &str, syntax: &str, opening: usize) -> bool {
    let mut closings = match syntax.as_bytes().get(opening).and_then(|byte| close(*byte)) {
        Some(value) => vec![value],
        None => return false,
    };
    let mut arguments = Vec::new();
    let mut start = opening + 1;
    for (offset, delimiter) in syntax.bytes().enumerate().skip(start) {
        if let Some(end) = close(delimiter) {
            closings.push(end);
        } else if closings.last() == Some(&delimiter) {
            closings.pop();
            if closings.is_empty() {
                arguments.push(code[start..offset].trim());
                break;
            }
        } else if delimiter == b',' && closings.len() == 1 {
            arguments.push(code[start..offset].trim());
            start = offset + 1;
        }
    }
    if !closings.is_empty() || arguments.is_empty() {
        return false;
    }
    let mut explicit_names = BTreeSet::new();
    for argument in arguments.iter().skip(1) {
        let mut value = *argument;
        if value.is_empty() {
            continue;
        }
        if let Some(capture) = re!(r"^\s*([A-Za-z_]\w*)\s*=\s*").captures(value) {
            explicit_names.insert(capture[1].to_owned());
            // INVARIANT: capture matched, group 0 always present.
            value = &value[capture.get(0).expect("assignment exists").end()..];
        }
        if !literal(value) {
            return true;
        }
    }
    let template = arguments[0].replace("{{", "").replace("}}", "");
    re!(r"\{([A-Za-z_]\w*)[:}]")
        .captures_iter(&template)
        .any(|capture| !explicit_names.contains(&capture[1]))
}

pub(super) fn check(
    code: &str,
    syntax: &str,
    depth: usize,
    bindings: &mut BTreeMap<usize, BTreeMap<String, bool>>,
) -> bool {
    let declaration = re!(r"^\s*let\s+(?:mut\s+)?([A-Za-z_]\w*)(?:\s*:\s*[^=;]+)?\s*=\s*")
        .captures(syntax);
    let is_declaration = declaration.is_some();
    let assignment = declaration
        .or_else(|| re!(r"^\s*([A-Za-z_]\w*)\s*=\s*").captures(syntax));
    let format_call = re!(r"(?:(?:std|alloc)::)?format\s*!\s*[({\[]");
    if let Some(assignment) = assignment {
        let name = &assignment[1];
        // INVARIANT: assignment matched, group 0 always present.
        let after = assignment.get(0).expect("assignment exists").end();
        // An equality comparison is not an assignment.
        if !syntax[after..].starts_with('=') {
            let format = format_call
                .find_at(syntax, after)
                .filter(|found| found.start() == after);
            let existing_depth = bindings.iter().rev()
                .find_map(|(scope_depth, scope)| scope.contains_key(name).then_some(*scope_depth));
            // Read the nearest source binding before introducing a shadow or
            // updating the destination. Restrict propagation to a complete,
            // direct alias expression; arbitrary calls are not modeled.
            let alias = re!(r"^\s*&?\s*([A-Za-z_]\w*)\s*(?:\.\s*clone\s*\(\s*\)\s*)?;")
                .captures(&syntax[after..])
                .and_then(|capture| {
                    bindings.values().rev().find_map(|scope| scope.get(&capture[1]).copied())
                });
            // Keep declaration ownership even for initially unknown values.
            if is_declaration || format.is_some() || existing_depth.is_some() || alias.is_some() {
                let dynamic = format.map_or_else(
                    || alias.unwrap_or(false),
                    |found| dynamic_format(code, syntax, found.end() - 1),
                );
                if is_declaration {
                    bindings.entry(depth).or_default().insert(name.to_owned(), dynamic);
                } else if let Some(owner_depth) = existing_depth {
                    // Assignment updates the existing binding, not a new shadow.
                    // A nested write may be conditional: do not erase earlier
                    // dynamic evidence on a path we cannot prove executes.
                    let scope = bindings.entry(owner_depth).or_default();
                    if owner_depth == depth || dynamic {
                        scope.insert(name.to_owned(), dynamic);
                    }
                } else {
                    bindings.entry(depth).or_default().insert(name.to_owned(), dynamic);
                }
            }
        }
    }
    // Track only direct, leading string-shaped mutations. In particular,
    // an append in a nested scope can add dynamic evidence to an outer
    // binding, but a conditional clear cannot prove it is gone.
    let push = re!(r"^\s*([A-Za-z_]\w*)\s*\.\s*push_str\s*\(\s*&?\s*").captures(syntax);
    let append = re!(r"^\s*([A-Za-z_]\w*)\s*\+=\s*&?\s*").captures(syntax);
    let is_push = push.is_some();
    if let Some(mutation) = push.or(append) {
        let name = &mutation[1];
        // INVARIANT: a matched capture has group zero.
        let after = mutation.get(0).expect("mutation exists").end();
        let value = &syntax[after..];
        let dynamic = format_call.find_at(syntax, after)
            .filter(|found| found.start() == after)
            .is_some_and(|found| dynamic_format(code, syntax, found.end() - 1))
            || {
                let alias = if is_push {
                    re!(r"^([A-Za-z_]\w*)\s*,?\s*\)\s*;").captures(value)
                } else {
                    re!(r"^([A-Za-z_]\w*)\s*;").captures(value)
                };
                alias.is_some_and(|capture| {
                    bindings.values().rev().find_map(|scope| scope.get(&capture[1]))
                        .copied().unwrap_or(false)
                })
            };
        if dynamic {
            let owner = bindings.iter().rev()
                .find_map(|(scope_depth, scope)| scope.contains_key(name).then_some(*scope_depth))
                .unwrap_or(depth);
            bindings.entry(owner).or_default().insert(name.to_owned(), true);
        }
    }
    if let Some(clear) = re!(r"^\s*([A-Za-z_]\w*)\s*\.\s*clear\s*\(\s*\)\s*;").captures(syntax) {
        let name = &clear[1];
        if let Some((owner, scope)) = bindings.iter_mut().rev()
            .find(|(_, scope)| scope.contains_key(name))
            && *owner == depth
        {
            scope.insert(name.to_owned(), false);
        }
    }
    let first_line_end = syntax.find('\n').unwrap_or(syntax.len());
    for call in re!(r"\.\s*execute_unprepared\s*\(\s*&?\s*").find_iter(syntax) {
        if call.start() > first_line_end {
            break;
        }
        if let Some(found) = format_call
            .find_at(syntax, call.end())
            .filter(|found| found.start() == call.end())
            && dynamic_format(code, syntax, found.end() - 1)
        {
            return true;
        }
        if let Some(argument) = re!(r"^([A-Za-z_]\w*)\s*,?\s*\)").captures(&syntax[call.end()..]) {
            for scope in bindings.values().rev() {
                if let Some(dynamic) = scope.get(&argument[1]) {
                    if *dynamic {
                        return true;
                    }
                    break;
                }
            }
        }
    }
    false
}
