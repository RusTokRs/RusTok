//! D04.2 fixture consumer. The production lexical rule is not replaced.
use std::ops::Range;

use syn::{Expr, spanned::Spanned};

use crate::{
    catalog::rule::{CHECK_THEN_UNWRAP, RUST_INVERTED_RESULT_GUARD},
    dataflow::{self, GuardOutcome, GuardSink, SourceMap},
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

// Name-based review only: neither receiver type nor Not is resolved.
// Polarity describes the conventional Option/Result contract.
fn predicate(mut expr: &Expr) -> Option<(&syn::ExprMethodCall, bool)> {
    let mut negated = false;
    for _ in 0..128 {
        match expr {
            Expr::Paren(value) if value.attrs.is_empty() => expr = &value.expr,
            Expr::Group(value) if value.attrs.is_empty() => expr = &value.expr,
            Expr::Unary(value) if value.attrs.is_empty()
                && matches!(&value.op, syn::UnOp::Not(_)) => {
                    negated = !negated;
                    expr = &value.expr;
                }
            Expr::MethodCall(call) if call.attrs.is_empty() && call.turbofish.is_none()
                && call.args.is_empty() => {
                    let positive = if call.method == "is_some" || call.method == "is_ok" {
                        true
                    } else if call.method == "is_none" || call.method == "is_err" {
                        false
                    } else { return None; };
                    return Some((call, positive != negated));
                }
            _ => return None,
        }
    }
    None
}

fn guard_receiver(expr: &Expr) -> Option<&Expr> {
    predicate(expr).map(|(call, _)| call.receiver.as_ref())
}

fn returned_status(expr: &Expr) -> Option<bool> {
    let Expr::Return(ret) = expr else { return None; };
    if !ret.attrs.is_empty() { return None; }
    let Expr::Call(call) = ret.expr.as_deref()? else { return None; };
    if !call.attrs.is_empty() || call.args.len() != 1 { return None; }
    let Expr::Path(path) = call.func.as_ref() else { return None; };
    if path.qself.is_some() || !path.attrs.is_empty() { return None; }
    let constructor = path.path.get_ident()?;
    if constructor == "Err" { return Some(false); }
    (constructor == "Ok" && matches!(call.args.first(),
        Some(Expr::Tuple(tuple)) if tuple.attrs.is_empty() && tuple.elems.is_empty()))
        .then_some(true)
}

fn sink_receiver(expr: &Expr) -> Option<GuardSink<'_>> {
    if returned_status(expr).is_some() { return Some(GuardSink::Exit); }
    let Expr::MethodCall(call) = expr else { return None; };
    (call.attrs.is_empty() && call.turbofish.is_none()
        && ((call.method == "unwrap" && call.args.is_empty())
            || (call.method == "expect" && call.args.len() == 1)))
        .then_some(GuardSink::Receiver(call.receiver.as_ref()))
}

fn preview(original: &str) -> Result<Preview, syn::Error> {
    let file = syn::parse_file(original)?;
    let Some(map) = SourceMap::new(original, &file) else {
        return Ok(Preview { incomplete: true, ..Preview::default() });
    };
    let mut result = Preview::default();
    let incomplete = dataflow::visit_guarded_receivers(&file, guard_receiver, sink_receiver,
        |guard, sink, outcome, uncertain| {
            let (rule_id, sink_span) = match sink {
                Expr::MethodCall(call) => (CHECK_THEN_UNWRAP.id(), call.method.span()),
                Expr::Return(_) => {
                    let Some((check, positive)) = predicate(guard) else { return; };
                    if check.method != "is_ok" && check.method != "is_err" { return; }
                    let expected = match outcome {
                        GuardOutcome::True => positive,
                        GuardOutcome::False => !positive,
                        GuardOutcome::Merged => return,
                    };
                    if returned_status(sink) != Some(!expected) { return; }
                    (RUST_INVERTED_RESULT_GUARD.id(), sink.span())
                }
                _ => return,
            };
            let (Some(guard), Some(sink)) = (map.range(guard.span()), map.range(sink_span)) else {
                result.incomplete = true;
                return;
            };
            result.candidates.push(Candidate { rule_id, guard, sink, outcome, uncertain });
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

#[test]
fn negated_and_negative_predicates_retain_syntactic_outcomes() {
    let text = r#"fn f(value: Option<u8>) {
    if !value.is_some() { value.unwrap(); }
    if value.is_none() { value.expect("none"); }
}"#;
    let result = preview(text).unwrap();
    assert!(!result.incomplete);
    assert_eq!(result.candidates.iter().filter(|candidate|
        candidate.outcome == GuardOutcome::True).count(), 2);
    assert!(result.candidates.iter().any(|candidate| &text[candidate.guard.clone()] == "!value.is_some()"));
}

#[test]
fn short_circuit_shared_successor_is_not_a_proven_guard_outcome() {
    let text = r#"fn f(value: Option<u8>, flag: bool) {
    if value.is_some() || flag { value.unwrap(); }
    if value.is_some() && flag { value.unwrap(); }
}"#;
    let result = preview(text).unwrap();
    let first = result.candidates.iter().find(|candidate|
        candidate.sink.start == text.find("unwrap").unwrap()).unwrap();
    assert_eq!(first.outcome, GuardOutcome::Merged);
    let last = result.candidates.iter().find(|candidate|
        candidate.sink.start == text.rfind("unwrap").unwrap()
        && candidate.guard.start == text.rfind("value.is_some()").unwrap()).unwrap();
    assert_eq!(last.outcome, GuardOutcome::True);
}

#[test]
fn rejecting_early_return_leaves_false_branch_at_later_unwrap() {
    let text = r#"fn f(value: Option<u8>) {
    if value.is_none() { return; }
    value.unwrap();
}"#;
    let result = preview(text).unwrap();
    assert!(!result.incomplete);
    assert_eq!(result.candidates.len(), 1);
    assert_eq!(result.candidates[0].outcome, GuardOutcome::False);
}

#[test]
fn opposite_result_returns_reuse_rule_identity_and_predicate_polarity() {
    let text = r#"fn f(value: Result<(), E>) -> Result<(), E> {
    if value.is_err() { return Ok(()); }
    if !value.is_ok() { return Ok(()); }
    if value.is_ok() { return Err(error); }
    return Ok(());
}"#;
    let result = preview(text).unwrap();
    assert!(!result.incomplete);
    // Earlier guards can dominate subsequent returns; inspect the direct
    // condition/return pairs independently of other review candidates.
    for (guard, sink) in [("value.is_err()", "return Ok(())"), ("!value.is_ok()", "return Ok(())"),
        ("value.is_ok()", "return Err(error)")] {
        assert!(result.candidates.iter().any(|candidate|
            candidate.rule_id == RUST_INVERTED_RESULT_GUARD.id()
            && candidate.outcome == GuardOutcome::True
            && &text[candidate.guard.clone()] == guard
            && &text[candidate.sink.clone()] == sink));
    }
}

#[test]
fn conventional_returns_and_merged_result_guard_do_not_report_inversion() {
    let text = r#"fn f(value: Result<(), E>, flag: bool) -> Result<(), E> {
    if value.is_err() { return Err(error); }
    if flag || value.is_ok() { return Ok(()); }
    return Ok(());
}"#;
    let result = preview(text).unwrap();
    assert!(result.candidates.is_empty());
}

#[test]
fn result_replacement_invalidates_old_guard_for_return() {
    let text = r#"fn f(mut value: Result<(), E>, other: Result<(), E>) -> Result<(), E> {
    if value.is_err() {
        value = other;
        return Ok(());
    }
    Ok(())
}"#;
    let result = preview(text).unwrap();
    assert!(result.candidates.is_empty());
}
