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


// D04.1 migration fixture producer. It deliberately does not enter the
// public finding pipeline; the lexical rule remains the sole reporter.
#[cfg(test)]
mod flow_preview {
    use super::dynamic_format;
    use crate::{catalog::rule::RAW_SQL_INTERP, dataflow, source};
    use std::{cell::Cell, ops::Range};
    use syn::{Expr, spanned::Spanned};

    #[derive(Debug, PartialEq, Eq)]
    struct Candidate {
        rule_id: &'static str,
        sink: Range<usize>,
        formats: Vec<Range<usize>>,
    }

    #[derive(Default)]
    struct Preview {
        candidates: Vec<Candidate>,
        incomplete: bool,
    }

    // These are syntactic candidates only: a macro of this name may be
    // shadowed, and the method receiver's type is not resolved.
    fn format_argument(mut expr: &Expr) -> Option<&syn::ExprMacro> {
        for _ in 0..128 {
            match expr {
                Expr::Paren(value) if value.attrs.is_empty() => expr = &value.expr,
                Expr::Group(value) if value.attrs.is_empty() => expr = &value.expr,
                Expr::Reference(value) if value.attrs.is_empty() && value.mutability.is_none() => {
                    expr = &value.expr;
                }
                Expr::Macro(value) if value.attrs.is_empty() => {
                    let path = &value.mac.path;
                    let mut segments = path.segments.iter();
                    let first = segments.next()?;
                    let valid = if first.ident == "format" {
                        path.leading_colon.is_none() && segments.next().is_none()
                    } else if first.ident == "std" || first.ident == "alloc" {
                        segments.next().is_some_and(|part| part.ident == "format")
                            && segments.next().is_none()
                    } else {
                        false
                    };
                    return valid.then_some(value);
                }
                _ => return None,
            }
        }
        None
    }

    fn preview(original: &str) -> Result<Preview, syn::Error> {
        let file = syn::parse_file(original)?;
        let Some(map) = dataflow::SourceMap::new(original, &file) else {
            return Ok(Preview { incomplete: true, ..Preview::default() });
        };
        let views = source::lex(original);
        let mut result = Preview::default();
        // Bound classification work across definitions and direct arguments.
        let remaining = Cell::new(500_000usize);
        let incomplete = Cell::new(false);
        let classify = |expr: &Expr| -> Option<(usize, usize)> {
            let value = format_argument(expr)?;
            let Some(format) = map.range(value.mac.span()) else {
                incomplete.set(true);
                return None;
            };
            let Some(left) = remaining.get().checked_sub(format.len()) else {
                remaining.set(0);
                incomplete.set(true);
                return None;
            };
            remaining.set(left);
            let code = &views.code[format.clone()];
            let syntax = &views.syntax[format.clone()];
            let Some(opening) = syntax.find(['(', '[', '{']) else {
                incomplete.set(true);
                return None;
            };
            dynamic_format(code, syntax, opening).then_some((format.start, format.end))
        };
        fn select(expr: &Expr) -> Option<&Expr> {
            let Expr::MethodCall(call) = expr else { return None; };
            if call.method != "execute_unprepared" || call.args.len() != 1 {
                return None;
            }
            call.args.first()
        }
        // Name/shape candidates only: the engine retains unknown effects,
        // and neither String identity nor overloaded AddAssign is proven.
        fn select_append(expr: &Expr) -> Option<(&Expr, &Expr)> {
            match expr {
                Expr::MethodCall(call) if call.attrs.is_empty()
                    && call.method == "push_str" && call.turbofish.is_none()
                    && call.args.len() == 1 =>
                    Some((call.receiver.as_ref(), call.args.first()?)),
                Expr::Binary(binary) if binary.attrs.is_empty()
                    && matches!(binary.op, syn::BinOp::AddAssign(_)) =>
                    Some((binary.left.as_ref(), binary.right.as_ref())),
                _ => None,
            }
        }
        let flow_incomplete = dataflow::visit_completed_calls(&file, classify, Some(select_append), select, |expr, properties| {
            let Expr::MethodCall(call) = expr else { return; };
            let Some(sink) = map.range(call.method.span()) else {
                incomplete.set(true);
                return;
            };
            let formats = properties.into_iter().map(|(start, end)| start..end).collect();
            result.candidates.push(Candidate { rule_id: RAW_SQL_INTERP.id(), sink, formats });
        });
        result.incomplete |= flow_incomplete || incomplete.get();
        result.candidates.sort_by_key(|candidate| candidate.sink.start);
        result.candidates.dedup_by_key(|candidate| candidate.sink.start);
        Ok(result)
    }

    #[test]
    fn direct_dynamic_formats_reuse_rule_identity_and_original_spans() {
        let text = r##"fn f(db: Db, value: i32) {
    db.execute_unprepared(&format!("SELECT {}", value));
    db.execute_unprepared(&std::format!(r#"SELECT {id}"#, id = value));
    db.execute_unprepared(&format!("SELECT {value}"));
}"##;
        let result = preview(text).unwrap();
        assert!(!result.incomplete);
        assert_eq!(result.candidates.len(), 3);
        for candidate in result.candidates {
            assert_eq!(candidate.rule_id, "P-RAW-SQL-INTERP");
            assert_eq!(&text[candidate.sink], "execute_unprepared");
            assert_eq!(candidate.formats.len(), 1);
            assert!(text[candidate.formats[0].clone()].contains("format!"));
        }
    }

    #[test]
    fn static_formats_and_unrelated_calls_do_not_become_candidates() {
        let text = r#"fn f(db: Db, value: i32) {
    db.execute_unprepared(&format!("SELECT {}", 1));
    db.execute_unprepared(&format!("SELECT {id}", id = "literal"));
    db.execute_unprepared(&format!("SELECT '{{value}}'"));
    db.execute_prepared(&format!("SELECT {}", value));
    db.execute_unprepared("SELECT 1");
}"#;
        let result = preview(text).unwrap();
        assert!(!result.incomplete);
        assert!(result.candidates.is_empty());
    }

    #[test]
    fn completed_cfg_excludes_detached_calls_and_retains_branch_candidates() {
        let text = r#"fn f(db: Db, flag: bool, value: i32) {
    if flag { db.execute_unprepared(&format!("SELECT {}", value)); }
    return;
    db.execute_unprepared(&format!("DELETE {}", value));
}"#;
        let result = preview(text).unwrap();
        assert!(!result.incomplete);
        assert_eq!(result.candidates.len(), 1);
        assert!(text[result.candidates[0].formats[0].clone()].contains("SELECT"));
    }

    #[test]
    fn same_line_sinks_are_distinct_and_public_report_stays_lexical() {
        let text = r#"fn f(db: Db, value: i32) {
    db.execute_unprepared(&format!("SELECT {}", value)); db.execute_unprepared(&format!("SELECT {}", value));
}"#;
        let result = preview(text).unwrap();
        assert!(!result.incomplete);
        assert_eq!(result.candidates.len(), 2);
        assert_ne!(result.candidates[0].sink, result.candidates[1].sink);
        let findings = crate::scan_source(std::path::Path::new("src/service.rs"), text);
        assert_eq!(findings.iter().filter(|finding| finding.pattern_id == RAW_SQL_INTERP.id()).count(), 1);
    }

    #[test]
    fn local_assignment_borrow_and_clone_keep_format_origin() {
        let text = r#"fn f(db: Db, value: i32) {
    let mut sql = "SELECT 1";
    sql = format!("SELECT {}", value);
    let copied = sql;
    let cloned = copied.clone();
    let borrowed = &cloned;
    db.execute_unprepared(borrowed);
    db.execute_unprepared(&cloned);
}"#;
        let result = preview(text).unwrap();
        assert!(!result.incomplete);
        assert_eq!(result.candidates.len(), 2);
        for candidate in result.candidates {
            assert_eq!(candidate.formats.len(), 1);
            assert_eq!(&text[candidate.formats[0].clone()], r#"format!("SELECT {}", value)"#);
        }
    }

    #[test]
    fn literal_replacement_and_shadowing_do_not_resurrect_old_value() {
        let text = r#"fn f(db: Db, value: i32) {
    let mut sql = format!("SELECT {}", value);
    { let sql = "SELECT 1"; db.execute_unprepared(sql); }
    db.execute_unprepared(&sql);
    sql = "SELECT 2";
    db.execute_unprepared(sql);
}"#;
        let result = preview(text).unwrap();
        assert!(!result.incomplete);
        assert_eq!(result.candidates.len(), 1);
        assert!(text[result.candidates[0].sink.end..].starts_with("(&sql)"));
    }

    #[test]
    fn branch_join_retains_all_positive_format_origins() {
        let text = r#"fn f(db: Db, flag: bool, value: i32) {
    let sql;
    if flag { sql = format!("SELECT {}", value); }
    else { sql = format!("DELETE {}", value); }
    db.execute_unprepared(&sql);
}"#;
        let result = preview(text).unwrap();
        assert!(!result.incomplete);
        assert_eq!(result.candidates.len(), 1);
        assert_eq!(result.candidates[0].formats.len(), 2);
        assert!(text[result.candidates[0].formats[0].clone()].contains("SELECT"));
        assert!(text[result.candidates[0].formats[1].clone()].contains("DELETE"));
    }

    #[test]
    fn zero_iteration_and_backedge_keep_possible_positive_not_a_proof() {
        let text = r#"fn f(db: Db, flag: bool, value: i32) {
    let mut sql = "SELECT 1";
    while flag { sql = format!("SELECT {}", value); }
    db.execute_unprepared(&sql);
}"#;
        let result = preview(text).unwrap();
        assert!(!result.incomplete);
        assert_eq!(result.candidates.len(), 1);
    }

    #[test]
    fn append_candidates_keep_direct_and_local_fragment_origins() {
        let text = r#"fn f(db: Db, value: i32) {
    let mut sql = "SELECT";
    sql.push_str(&format!(" {}", value));
    let fragment = format!(" WHERE id = {}", value);
    sql += &fragment;
    db.execute_unprepared(&sql);
}"#;
        let result = preview(text).unwrap();
        assert!(!result.incomplete);
        assert_eq!(result.candidates.len(), 1);
        assert_eq!(result.candidates[0].formats.len(), 2);
    }

    #[test]
    fn append_to_inner_shadow_does_not_add_evidence_to_outer_receiver() {
        let text = r#"fn f(db: Db, value: i32) {
    let sql = "SELECT 1";
    { let mut sql = "SELECT"; sql.push_str(&format!(" {}", value));
      db.execute_unprepared(&sql); }
    db.execute_unprepared(&sql);
}"#;
        let result = preview(text).unwrap();
        assert!(!result.incomplete);
        assert_eq!(result.candidates.len(), 1);
    }

    #[test]
    fn conditional_and_loop_appends_keep_possible_origins() {
        let text = r#"fn f(db: Db, flag: bool, value: i32) {
    let mut sql = "SELECT";
    if flag { sql.push_str(&format!(" {}", value)); }
    while flag { sql += &format!(" {}", value); }
    db.execute_unprepared(&sql);
}"#;
        let result = preview(text).unwrap();
        assert!(!result.incomplete);
        assert_eq!(result.candidates.len(), 1);
        assert_eq!(result.candidates[0].formats.len(), 2);
    }

    #[test]
    fn static_append_and_unknown_clear_do_not_invent_or_erase_evidence() {
        let text = r#"fn f(db: Db, value: i32) {
    let mut sql = "SELECT";
    sql.push_str(" 1");
    db.execute_unprepared(&sql);
    sql += &format!(" {}", value);
    sql.clear();
    db.execute_unprepared(&sql);
}"#;
        let result = preview(text).unwrap();
        assert!(!result.incomplete);
        assert_eq!(result.candidates.len(), 1);
        assert_eq!(result.candidates[0].sink.start, text.rfind("execute_unprepared").unwrap());
    }

    #[test]
    fn append_through_mutable_alias_reaches_original_sql_after_scope_exit() {
        let text = r#"fn f(db: Db, value: i32) {
    let mut sql = ::std::string::String::new();
    {
        let alias = &mut sql;
        alias.push_str(&format!("SELECT {}", value));
    }
    db.execute_unprepared(&sql);
}"#;
        let result = preview(text).unwrap();
        assert!(!result.incomplete);
        assert_eq!(result.candidates.len(), 1);
        assert_eq!(result.candidates[0].formats.len(), 1);
    }

    #[test]
    fn alias_replacement_does_not_send_append_to_old_target() {
        let text = r#"fn f(db: Db, value: i32) {
    let mut first = ::std::string::String::new();
    let mut second = ::std::string::String::new();
    let mut alias = &mut first;
    alias = &mut second;
    alias.push_str(&format!("SELECT {}", value));
    db.execute_unprepared(&first);
    db.execute_unprepared(&second);
}"#;
        let result = preview(text).unwrap();
        assert!(!result.incomplete);
        assert_eq!(result.candidates.len(), 1);
        assert_eq!(result.candidates[0].sink.start, text.rfind("execute_unprepared").unwrap());
    }

    #[test]
    fn parse_failure_is_not_an_empty_completed_scan() {
        assert!(preview("fn f( {").is_err());
    }
}
