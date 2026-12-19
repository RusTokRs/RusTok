use crate::catalog::rule::*;

use std::collections::BTreeSet;

use syn::punctuated::Punctuated;
use syn::spanned::Spanned;
use syn::visit::{self, Visit};
use syn::{Attribute, Block, Expr, Lit, LitStr, Macro, Meta, Stmt, Token};

use super::rust_patterns::{conditional_statement, path_matches};
use super::{AstFinding, Severity, is_test_item, last_segment};

pub(super) fn scan(file: &syn::File, test_file: bool) -> Vec<AstFinding> {
    let mut visitor = SuppressionVisitor {
        test_context: test_file || is_test_item(&file.attrs),
        broad_attributes: BTreeSet::new(),
        findings: Vec::new(),
    };
    visitor.visit_file(file);
    visitor.findings
}

struct SuppressionVisitor {
    test_context: bool,
    broad_attributes: BTreeSet<(usize, usize)>,
    findings: Vec<AstFinding>,
}

impl SuppressionVisitor {
    fn mark_broad(&mut self, attrs: &[Attribute]) {
        self.broad_attributes.extend(attrs.iter().map(|attribute| {
            let start = attribute.span().start();
            (start.line, start.column)
        }));
    }

    fn check_lint_level(&mut self, meta: &Meta, broad_scope: bool) {
        let Meta::List(list) = meta else {
            return;
        };
        let is_conditional = list.path.is_ident("cfg_attr");
        let is_allow = list.path.is_ident("allow");
        let is_expect = list.path.is_ident("expect");
        if !is_conditional && !is_allow && !is_expect {
            return;
        }
        let Ok(arguments) = list.parse_args_with(Punctuated::<Meta, Token![,]>::parse_terminated)
        else {
            return;
        };
        if is_conditional {
            for attr in arguments.iter().skip(1) {
                self.check_lint_level(attr, broad_scope);
            }
            return;
        }
        let lints: Vec<_> = arguments
            .iter()
            .filter_map(|arg| match arg {
                Meta::Path(path) => Some(
                    path.segments
                        .iter()
                        .map(|part| part.ident.to_string())
                        .collect::<Vec<_>>()
                        .join("::"),
                ),
                _ => None,
            })
            .collect();
        if lints.is_empty() {
            return;
        }

        let has_reason = arguments.iter().any(|arg| {
            matches!(arg, Meta::NameValue(reason) if reason.path.is_ident("reason")
                && matches!(&reason.value, Expr::Lit(value)
                    if matches!(&value.lit, Lit::Str(text) if !text.value().trim().is_empty())))
        });
        let blanket = lints.iter().any(|lint| {
            matches!(
                lint.as_str(),
                "warnings"
                    | "unused"
                    | "unfulfilled_lint_expectations"
                    | "clippy::all"
                    | "clippy::complexity"
                    | "clippy::correctness"
                    | "clippy::nursery"
                    | "clippy::pedantic"
                    | "clippy::perf"
                    | "clippy::restriction"
                    | "clippy::style"
                    | "clippy::suspicious"
            )
        });
        if !broad_scope && !blanket && has_reason {
            return;
        }

        let legacy = lints.iter().all(|lint| {
            matches!(
                lint.as_str(),
                "dead_code" | "deprecated" | "unused_imports" | "unused_mut" | "unused_variables"
            )
        });
        let (pattern_id, rule_name) =
            if broad_scope && legacy && lints.iter().any(|lint| lint != "deprecated") {
                (DEAD_TWIN, "Broad Dead-Code or Unused Lint Suppression")
            } else if legacy {
                (
                    STALE_ALLOW_LINT,
                    "Dead-Code, Unused, or Deprecated Lint Suppression",
                )
            } else {
                (LINT_SUPPRESSION, "Broad or Unexplained Lint Suppression")
            };
        let detail = if blanket {
            "suppresses a lint group or hides unfulfilled lint expectations"
        } else if broad_scope {
            "suppresses diagnostics across this file, module, impl, or trait"
        } else {
            "has no nonempty lint reason"
        };
        self.findings.push(AstFinding {
            line: list.path.span().start().line,
            pattern_id,
            rule_name,
            severity: Severity::Medium,
            message: format!("#[{}({})] {detail}.", list.path.segments[0].ident, lints.join(", ")),
            suggested_fix: "Address the underlying lint. For a required exception, name the specific lint on the smallest affected item and explain the reason. Use #[expect(...)] when the lint is expected to fire.".into(),
        });
    }

    fn check_test_branch(&mut self, block: &Block) {
        if !self.test_context {
            return;
        }
        let Some(statement @ Stmt::Expr(Expr::Return(exit), _)) = block.stmts.last() else {
            return;
        };
        if conditional_statement(statement) {
            return;
        }
        let Some(result) = successful_return(exit.expr.as_deref()) else {
            return;
        };
        let Some(log_line) = block.stmts.iter().find_map(skip_log_line) else {
            return;
        };
        self.findings.push(AstFinding {
            line: exit.span().start().line,
            pattern_id: TEST_SKIP_AS_PASS,
            rule_name: "Test Skip Reported as Success",
            severity: Severity::High,
            message: format!(
                "The skip at line {log_line} exits this branch through `{result}`. Check whether the calling test passes without running its scenario."
            ),
            suggested_fix: "Run the affected test without its external dependency using 'cargo test -p <crate> <test_name> -- --show-output'. Check whether the runner reports a pass. If this is optional infrastructure, mark the test ignored by default, explicitly enable it in the configured run, and return a setup error when an enabled test lacks its prerequisite.".into(),
        });
    }
}

impl<'ast> Visit<'ast> for SuppressionVisitor {
    fn visit_file(&mut self, file: &'ast syn::File) {
        self.mark_broad(&file.attrs);
        visit::visit_file(self, file);
    }

    fn visit_item_mod(&mut self, item: &'ast syn::ItemMod) {
        self.mark_broad(&item.attrs);
        let previous = self.test_context;
        self.test_context |= is_test_item(&item.attrs);
        visit::visit_item_mod(self, item);
        self.test_context = previous;
    }

    fn visit_item_impl(&mut self, item: &'ast syn::ItemImpl) {
        self.mark_broad(&item.attrs);
        let previous = self.test_context;
        self.test_context |= is_test_item(&item.attrs);
        visit::visit_item_impl(self, item);
        self.test_context = previous;
    }

    fn visit_item_trait(&mut self, item: &'ast syn::ItemTrait) {
        self.mark_broad(&item.attrs);
        visit::visit_item_trait(self, item);
    }

    fn visit_item_fn(&mut self, item: &'ast syn::ItemFn) {
        let previous = self.test_context;
        self.test_context |= is_test_item(&item.attrs);
        visit::visit_item_fn(self, item);
        self.test_context = previous;
    }

    fn visit_impl_item_fn(&mut self, item: &'ast syn::ImplItemFn) {
        let previous = self.test_context;
        self.test_context |= is_test_item(&item.attrs);
        visit::visit_impl_item_fn(self, item);
        self.test_context = previous;
    }

    fn visit_trait_item_fn(&mut self, item: &'ast syn::TraitItemFn) {
        let previous = self.test_context;
        self.test_context |= is_test_item(&item.attrs);
        visit::visit_trait_item_fn(self, item);
        self.test_context = previous;
    }

    fn visit_attribute(&mut self, attribute: &'ast Attribute) {
        let start = attribute.span().start();
        self.check_lint_level(
            &attribute.meta,
            self.broad_attributes.contains(&(start.line, start.column)),
        );
    }

    fn visit_local(&mut self, local: &'ast syn::Local) {
        if let Some((_, alternative)) = local.init.as_ref().and_then(|init| init.diverge.as_ref())
            && let Expr::Block(alternative) = alternative.as_ref()
        {
            self.check_test_branch(&alternative.block);
        }
        visit::visit_local(self, local);
    }

    fn visit_expr_if(&mut self, branch: &'ast syn::ExprIf) {
        self.check_test_branch(&branch.then_branch);
        if let Some((_, alternative)) = &branch.else_branch
            && let Expr::Block(alternative) = alternative.as_ref()
        {
            self.check_test_branch(&alternative.block);
        }
        visit::visit_expr_if(self, branch);
    }
}

fn successful_return(expr: Option<&Expr>) -> Option<&'static str> {
    let Some(expr) = expr else {
        return Some("return");
    };
    let Expr::Call(call) = expr else {
        return None;
    };
    let Expr::Path(function) = call.func.as_ref() else {
        return None;
    };
    if function.qself.is_some()
        || call.args.len() != 1
        || !path_matches(
            &function.path,
            &[
                "Ok",
                "Result::Ok",
                "std::result::Result::Ok",
                "core::result::Result::Ok",
            ],
        )
    {
        return None;
    }
    match call.args.first()? {
        Expr::Tuple(unit) if unit.elems.is_empty() => Some("return Ok(())"),
        Expr::Path(path)
            if path.qself.is_none()
                && path_matches(
                    &path.path,
                    &[
                        "None",
                        "Option::None",
                        "std::option::Option::None",
                        "core::option::Option::None",
                    ],
                ) =>
        {
            Some("return Ok(None)")
        }
        _ => None,
    }
}

fn skip_log_line(statement: &Stmt) -> Option<usize> {
    if conditional_statement(statement) {
        return None;
    }
    let call = match statement {
        Stmt::Macro(statement) => &statement.mac,
        Stmt::Expr(Expr::Macro(expr), _) => &expr.mac,
        Stmt::Expr(Expr::Block(expr), _) => return expr.block.stmts.iter().find_map(skip_log_line),
        _ => return None,
    };
    skip_message(call).then(|| call.span().start().line)
}

fn skip_message(call: &Macro) -> bool {
    if !matches!(
        last_segment(&call.path).as_deref(),
        Some("println" | "eprintln" | "warn" | "info")
    ) {
        return false;
    }
    // Read the first string literal at the macro's top level.
    call.tokens
        .clone()
        .into_iter()
        .filter_map(|token| syn::parse2::<LitStr>(token.into()).ok())
        .next()
        .is_some_and(|literal| {
            literal
                .value()
                .split(|ch: char| !ch.is_ascii_alphabetic())
                .any(|word| {
                    ["skip", "skipping", "skipped"]
                        .iter()
                        .any(|verb| word.eq_ignore_ascii_case(verb))
                })
        })
}
