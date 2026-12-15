use std::path::Path;

use rustok_doctor::{Confidence, scan_source};

#[test]
fn reports_narrow_logic_candidates() {
    let source = r#"
fn logic(a: bool, b: bool, x: i32, y: i32) {
    let _ = a && a;
    let _ = a || !a;
    let _ = (x == y) && (x != y);
    let _ = x == x;
    if a { first(); } else if a { second(); }
    let _ = if a { x } else { x };
    validate_input(x);
    let _ = auth.can_access(x);
    x + y;
    let limit = config.limit;
    let limit = 42;
    state = 1;
    state = 2;
}
fn failure(result: Result<(), Error>) -> Result<(), Error> {
    if result.is_err() { return Ok(()); }
    if result.is_ok() { return Err(Error); }
    result
}
async fn admission() {
    let _ = validate_input(1).await;
}
"#;
    let findings = scan_source(Path::new("src/service.rs"), source);
    for (id, lines) in [
        ("P-RUST-REPEATED-CONDITION", &[3, 7][..]),
        ("P-RUST-CONTRADICTORY-CONDITION", &[4, 5][..]),
        ("P-RUST-SELF-COMPARISON", &[6][..]),
        ("P-RUST-IDENTICAL-VALUE-BRANCHES", &[8][..]),
        ("P-RUST-IGNORED-VALIDATION-RESULT", &[9, 10, 23][..]),
        ("P-RUST-DISCARDED-CALCULATION", &[11][..]),
        ("P-RUST-CONFIG-SHADOWED-BY-LITERAL", &[13][..]),
        ("P-RUST-IMMEDIATE-STATE-OVERWRITE", &[15][..]),
        ("P-RUST-INVERTED-RESULT-GUARD", &[18, 19][..]),
    ] {
        let matching: Vec<_> = findings.iter().filter(|f| f.pattern_id == id).collect();
        assert_eq!(matching.iter().map(|f| f.line).collect::<Vec<_>>(), lines, "{id}");
        assert!(matching.iter().all(|f| f.confidence == Confidence::Heuristic), "{id}");
    }
}

#[test]
fn preserves_distinct_effectful_and_handled_expressions() {
    let source = r#"
fn logic(a: bool, b: bool, x: i32, y: i32) {
    let _ = a && b;
    let _ = check() && check();
    let _ = check() == check();
    let _ = x == y;
    if a { first(); } else if b { second(); }
    if check() { first(); } else if check() { second(); }
    let _ = if a { x } else { y };
    let _ = if a { mutate(); x } else { x };
    validate_input(x)?;
    if auth.can_access(x) { execute(); }
    let _valid = validate_input(x);
    let value = x + y;
    state = 1;
    observe(state);
    state = 2;
    let limit = config.limit;
    observe(limit);
    let limit = 42;
}
fn failure(result: Result<(), Error>) -> Result<(), Error> {
    if result.is_err() { return Err(Error); }
    if result.is_ok() { return Ok(()); }
    result
}
#[cfg(test)]
mod tests {
    fn example(a: bool) { let _ = a && a; validate_input(1); }
}
"#;
    let ids = [
        "P-RUST-REPEATED-CONDITION", "P-RUST-CONTRADICTORY-CONDITION",
        "P-RUST-SELF-COMPARISON", "P-RUST-IDENTICAL-VALUE-BRANCHES",
        "P-RUST-IGNORED-VALIDATION-RESULT", "P-RUST-DISCARDED-CALCULATION",
        "P-RUST-CONFIG-SHADOWED-BY-LITERAL", "P-RUST-IMMEDIATE-STATE-OVERWRITE",
        "P-RUST-INVERTED-RESULT-GUARD",
    ];
    for path in ["src/service.rs", "tests/logic.rs"] {
        assert!(scan_source(Path::new(path), source).iter().all(|f| !ids.contains(&f.pattern_id)));
    }
    assert!(scan_source(Path::new("tests/logic.rs"), "fn sample(a: bool) { let _ = a && a; }")
        .iter().all(|f| !ids.contains(&f.pattern_id)));
}
