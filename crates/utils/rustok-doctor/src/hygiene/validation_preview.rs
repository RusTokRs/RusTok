//! D04.2 fixture consumer. The production lexical rule is not replaced.
use std::ops::Range;

use syn::{Expr, spanned::Spanned};

use crate::{
    catalog::rule::CHECK_THEN_UNWRAP,
    dataflow::{self, GuardOutcome, SourceMap},
};

#[derive(Debug, PartialEq, Eq)]
struct Candidate {
    rule_id: &'static str,
    guard: Range<usize>,
    sink: Range<usize>,
    outcome: GuardOutcome,
    uncertain: bool,
}

#[derive(Default)]
struct Preview {
    candidates: Vec<Candidate>,
    incomplete: bool,
}

fn guard_receiver(expr: &Expr) -> Option<&Expr> {
    // Recognize the name only as a review candidate. Negated predicates
    // are selected too, but unsupported CFG operand mapping is incomplete.
    let expr = match expr {
        Expr::Unary(unary) if unary.attrs.is_empty()
            && matches!(&unary.op, syn::UnOp::Not(_)) => unary.expr.as_ref(),
        _ => expr,
    };
    let Expr::MethodCall(call) = expr else { return None; };
    (call.attrs.is_empty() && call.turbofish.is_none() && call.args.is_empty()
        && (call.method == "is_some" || call.method == "is_ok"))
        .then_some(call.receiver.as_ref())
}

fn sink_receiver(expr: &Expr) -> Option<&Expr> {
    let Expr::MethodCall(call) = expr else { return None; };
    (call.attrs.is_empty() && call.turbofish.is_none()
        && ((call.method == "unwrap" && call.args.is_empty())
            || (call.method == "expect" && call.args.len() == 1)))
        .then_some(call.receiver.as_ref())
}

fn preview(original: &str) -> Result<Preview, syn::Error> {
    let file = syn::parse_file(original)?;
    let Some(map) = SourceMap::new(original, &file) else {
        return Ok(Preview { incomplete: true, ..Preview::default() });
    };
    let mut result = Preview::default();
    let incomplete = dataflow::visit_guarded_receivers(&file, guard_receiver, sink_receiver,
        |guard, sink, outcome, uncertain| {
            let (Some(guard), Expr::MethodCall(call)) = (map.range(guard.span()), sink) else {
                result.incomplete = true;
                return;
            };
            let Some(sink) = map.range(call.method.span()) else {
                result.incomplete = true;
                return;
            };
            result.candidates.push(Candidate {
                rule_id: CHECK_THEN_UNWRAP.id(), guard, sink, outcome, uncertain,
            });
        });
    result.incomplete |= incomplete;
    result.candidates.sort_by_key(|candidate| (candidate.sink.start, candidate.guard.start));
    result.candidates.dedup();
    Ok(result)
}

#[test]
fn direct_check_then_unwrap_preserves_rule_and_source_ranges() {
    let text = r#"fn f(value: Option<u8>) {
    if value.is_some() { value.unwrap(); }
}"#;
    let result = preview(text).unwrap();
    assert!(!result.incomplete);
    assert_eq!(result.candidates.len(), 1);
    let candidate = &result.candidates[0];
    assert_eq!(candidate.rule_id, "P-CHECK-THEN-UNWRAP");
    assert_eq!(&text[candidate.guard.clone()], "value.is_some()");
    assert_eq!(&text[candidate.sink.clone()], "unwrap");
    assert_eq!(candidate.outcome, GuardOutcome::True);
    assert!(candidate.uncertain);
    let legacy = crate::scan_source(std::path::Path::new("src/service.rs"), text);
    assert_eq!(legacy.iter().filter(|finding| finding.pattern_id == CHECK_THEN_UNWRAP.id()).count(), 1);
}

#[test]
fn false_branch_and_merged_outcome_are_not_positive_guard_proofs() {
    let text = r#"fn f(value: Result<u8, E>) {
    if value.is_ok() {} else { value.expect("error"); }
    value.unwrap();
}"#;
    let result = preview(text).unwrap();
    assert!(!result.incomplete);
    assert_eq!(result.candidates.len(), 2);
    assert_eq!(result.candidates[0].outcome, GuardOutcome::False);
    assert_eq!(result.candidates[1].outcome, GuardOutcome::Merged);
}

#[test]
fn same_spelling_shadow_and_reassignment_do_not_pair_old_check() {
    let text = r#"fn f(mut value: Option<u8>, other: Option<u8>) {
    if value.is_some() {
        { let value = other; value.unwrap(); }
        value = other;
        value.unwrap();
    }
}"#;
    let result = preview(text).unwrap();
    assert!(result.candidates.is_empty());
}

#[test]
fn non_dominating_check_and_detached_unwrap_do_not_pair() {
    let text = r#"fn f(value: Option<u8>, flag: bool) {
    if flag { if value.is_some() {} }
    value.unwrap();
    return;
    if value.is_some() { value.unwrap(); }
}"#;
    let result = preview(text).unwrap();
    assert!(result.candidates.is_empty());
}

#[test]
fn branch_alternative_definitions_are_incomplete_not_a_safety_proof() {
    let text = r#"fn f(mut value: Option<u8>, other: Option<u8>, flag: bool) {
    if value.is_some() {
        if flag { value = other; }
        value.unwrap();
    }
}"#;
    let result = preview(text).unwrap();
    assert!(result.incomplete);
    assert!(result.candidates.is_empty());
}
