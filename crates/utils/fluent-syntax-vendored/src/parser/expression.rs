use super::errors::{ErrorKind, ParserError};
use super::{core::Parser, core::Result, slice::Slice};
use crate::ast;

impl<'s, S> Parser<S>
where
    S: Slice<'s>,
{
    pub(super) fn get_expression(&mut self) -> Result<ast::Expression<S>> {
        let exp = self.get_inline_expression(false)?;

        self.skip_blank();

        if !self.is_current_byte(b'-') || !self.is_byte_at(b'>', self.ptr + 1) {
            if let ast::InlineExpression::TermReference { ref attribute, .. } = exp
                && attribute.is_some()
            {
                return error!(ErrorKind::TermAttributeAsPlaceable, self.ptr);
            }
            return Ok(ast::Expression::Inline(exp));
        }

        match exp {
            ast::InlineExpression::MessageReference { ref attribute, .. } => {
                if attribute.is_none() {
                    return error!(ErrorKind::MessageReferenceAsSelector, self.ptr);
                } else {
                    return error!(ErrorKind::MessageAttributeAsSelector, self.ptr);
                }
            }
            ast::InlineExpression::TermReference { ref attribute, .. } => {
                if attribute.is_none() {
                    return error!(ErrorKind::TermReferenceAsSelector, self.ptr);
                }
            }
            ast::InlineExpression::StringLiteral { .. }
            | ast::InlineExpression::NumberLiteral { .. }
            | ast::InlineExpression::VariableReference { .. }
            | ast::InlineExpression::FunctionReference { .. } => {}
            _ => {
                return error!(ErrorKind::ExpectedSimpleExpressionAsSelector, self.ptr);
            }
        };

        self.ptr += 2; // ->

        self.skip_blank_inline();
        if !self.skip_eol() {
            return error!(
                ErrorKind::ExpectedCharRange {
                    range: "\n | \r\n".to_string()
                },
                self.ptr
            );
        }
        self.skip_blank();

        let variants = self.get_variants()?;

        Ok(ast::Expression::Select {
            selector: exp,
            variants,
        })
    }

    pub(super) fn get_inline_expression(
        &mut self,
        only_literal: bool,
    ) -> Result<ast::InlineExpression<S>> {
        match get_current_byte!(self) {
            Some(b'"') => {
                self.ptr += 1; // "
                let start = self.ptr;
                while let Some(b) = get_current_byte!(self) {
                    match b {
                        b'\\' => match get_byte!(self, self.ptr + 1) {
                            Some(b'\\') | Some(b'{') | Some(b'"') => self.ptr += 2,
                            Some(b'u') => {
                                self.ptr += 2;
                                self.skip_unicode_escape_sequence(4)?;
                            }
                            Some(b'U') => {
                                self.ptr += 2;
                                self.skip_unicode_escape_sequence(6)?;
                            }
                            _ => {
                                let start = self.ptr;
                                let suffix = &self.source.as_ref()[start + 1..];
                                let end = start + 1 + suffix.chars().next().map_or(0, char::len_utf8);
                                let seq = self.source.as_ref()[start + 1..end].to_owned();
                                return error!(ErrorKind::UnknownEscapeSequence(seq), start, end);
                            }
                        },
                        b'"' => {
                            break;
                        }
                        b'\n' => {
                            return error!(ErrorKind::UnterminatedStringLiteral, self.ptr);
                        }
                        _ => self.ptr += 1,
                    }
                }

                self.expect_byte(b'"')?;
                let slice = self.source.slice(start..self.ptr - 1);
                Ok(ast::InlineExpression::StringLiteral { value: slice })
            }
            Some(b) if b.is_ascii_digit() => {
                let num = self.get_number_literal()?;
                Ok(ast::InlineExpression::NumberLiteral { value: num })
            }
            // A signed number is a literal in both positional and named
            // arguments. Only term references are forbidden in literal-only
            // contexts.
            Some(b'-') => {
                self.ptr += 1; // -
                if self.is_identifier_start() {
                    if only_literal {
                        return error!(ErrorKind::ExpectedLiteral, self.ptr - 1);
                    }
                    self.ptr += 1;
                    let id = self.get_identifier_unchecked();
                    let attribute = self.get_attribute_accessor()?;
                    let arguments = self.get_call_arguments()?;
                    Ok(ast::InlineExpression::TermReference {
                        id,
                        attribute,
                        arguments,
                    })
                } else {
                    self.ptr -= 1;
                    let num = self.get_number_literal()?;
                    Ok(ast::InlineExpression::NumberLiteral { value: num })
                }
            }
            Some(b'$') if !only_literal => {
                self.ptr += 1; // $
                let id = self.get_identifier()?;
                Ok(ast::InlineExpression::VariableReference { id })
            }
            Some(b) if !only_literal && b.is_ascii_alphabetic() => {
                self.ptr += 1;
                let id = self.get_identifier_unchecked();
                let arguments = self.get_call_arguments()?;
                if let Some(arguments) = arguments {
                    if !Self::is_callee(&id.name) {
                        return error!(ErrorKind::ForbiddenCallee, self.ptr);
                    }

                    Ok(ast::InlineExpression::FunctionReference { id, arguments })
                } else {
                    let attribute = self.get_attribute_accessor()?;
                    Ok(ast::InlineExpression::MessageReference { id, attribute })
                }
            }
            Some(b'{') if !only_literal => {
                self.ptr += 1; // {
                let exp = self.get_placeable()?;
                Ok(ast::InlineExpression::Placeable {
                    expression: Box::new(exp),
                })
            }
            _ if only_literal => error!(ErrorKind::ExpectedLiteral, self.ptr),
            _ => error!(ErrorKind::ExpectedInlineExpression, self.ptr),
        }
    }

    pub fn get_call_arguments(&mut self) -> Result<Option<ast::CallArguments<S>>> {
        self.skip_blank();
        if !self.take_byte_if(b'(') {
            return Ok(None);
        }

        self.with_nesting(Self::get_call_arguments_inner).map(Some)
    }

    fn get_call_arguments_inner(&mut self) -> Result<ast::CallArguments<S>> {
        const MAX_CALL_ARGUMENTS: usize = 64;
        let mut positional = vec![];
        let mut named = vec![];
        let mut argument_names = vec![];

        self.skip_blank();

        while self.ptr < self.length {
            if self.is_current_byte(b')') {
                break;
            }

            if positional.len() + named.len() >= MAX_CALL_ARGUMENTS {
                return error!(
                    ErrorKind::TooManyCallArguments {
                        max_count: MAX_CALL_ARGUMENTS
                    },
                    self.ptr
                );
            }

            let expr = self.get_inline_expression(false)?;

            if let ast::InlineExpression::MessageReference {
                ref id,
                attribute: None,
            } = expr
            {
                self.skip_blank();
                if self.is_current_byte(b':') {
                    if argument_names.contains(&id.name) {
                        return error!(
                            ErrorKind::DuplicatedNamedArgument(id.name.as_ref().to_owned()),
                            self.ptr
                        );
                    }
                    self.ptr += 1;
                    self.skip_blank();
                    let val = self.get_inline_expression(true)?;

                    argument_names.push(id.name.clone());
                    named.push(ast::NamedArgument {
                        name: ast::Identifier {
                            name: id.name.clone(),
                        },
                        value: val,
                    });
                } else {
                    if !argument_names.is_empty() {
                        return error!(ErrorKind::PositionalArgumentFollowsNamed, self.ptr);
                    }
                    positional.push(expr);
                }
            } else {
                if !argument_names.is_empty() {
                    return error!(ErrorKind::PositionalArgumentFollowsNamed, self.ptr);
                }
                positional.push(expr);
            }

            self.skip_blank();
            if self.is_current_byte(b')') {
                break;
            }
            // Whitespace is not an argument separator. Keep trailing commas.
            self.expect_byte(b',')?;
            self.skip_blank();
        }

        self.expect_byte(b')')?;

        Ok(ast::CallArguments { positional, named })
    }
}

#[cfg(test)]
mod tests {
    use crate::parser::{parse, parse_runtime};

    #[test]
    fn named_arguments_accept_signed_numbers_but_not_term_references() {
        for source in [
            "value = { NUMBER($n, maximumFractionDigits: -0) }\n",
            "value = { -term(n: -2.5) }\n",
            "value = { -term(n: 0) }\n",
        ] {
            assert!(parse(source).is_ok(), "{source}");
            assert!(parse_runtime(source).is_ok(), "{source}");
        }

        for source in [
            "value = { -term(n: -other) }\n",
            "value = { -term(n: $n) }\n",
            "value = { -term(n: -) }\n",
            "value = { -term(n: -2.) }\n",
        ] {
            assert!(parse(source).is_err(), "{source}");
            assert!(parse_runtime(source).is_err(), "{source}");
        }
    }

    #[test]
    fn call_arguments_require_commas_and_literal_named_values() {
        for source in [
            "value = { NUMBER($n, minimumFractionDigits: 2,) }\n",
            "value = { -term(first: \"x\", second: -2.5) }\n",
            "value = { FUNCTION(other, INNER(),) }\n",
            "value = { FUNCTION() }\n",
            "value = { FUNCTION(1,\n    2) }\n",
        ] {
            assert!(parse(source).is_ok(), "{source}");
            assert!(parse_runtime(source).is_ok(), "{source}");
        }
        for source in [
            "value = { NUMBER($n minimumFractionDigits: 2) }\n",
            "value = { FUNCTION(1 2) }\n",
            "value = { FUNCTION(1,, 2) }\n",
            "value = { -term(first: \"x\" second: 2) }\n",
            "value = { -term(n: other) }\n",
            "value = { -term(n: other.label) }\n",
            "value = { -term(n: NUMBER(2)) }\n",
        ] {
            assert!(parse(source).is_err(), "{source}");
            assert!(parse_runtime(source).is_err(), "{source}");
        }
    }
}

#[cfg(test)]
mod unicode_diagnostic_tests {
    use crate::ast::Entry;
    use crate::parser::{ErrorKind, parse, parse_runtime};

    #[test]
    fn all_reported_error_ranges_are_valid_utf8_slices() {
        for source in [
            "value = { 😀 }\nsafe = Safe\n",
            "value = { NUMBER(1, é) }\nsafe = Safe\n",
            "value = { \"\\u12😀\" }\nsafe = Safe\n",
            "value = {",
            "value = { \"unterminated",
            "😀 = Invalid\nsafe = Safe\n",
        ] {
            for result in [parse(source), parse_runtime(source)] {
                let (_, errors) = result.expect_err("invalid FTL");
                assert!(!errors.is_empty());
                for error in errors {
                    assert!(source.get(error.pos.clone()).is_some(), "{source:?}: {error:?}");
                    assert!(source.get(error.slice.unwrap()).is_some());
                }
            }
        }
    }

    #[test]
    fn unknown_escapes_preserve_complete_scalar_and_attribute_diagnostic() {
        for (escape, payload) in [("\\q", "q"), ("\\é", "é"), ("\\😀", "😀")] {
            for prefix in ["value = { \"", "value = Value\n    .label = { \""] {
                let source = format!("{prefix}{escape}\" }}\nsafe = Safe\n");
                for result in [parse(source.as_str()), parse_runtime(source.as_str())] {
                    let (resource, errors) = result.expect_err("unknown escape");
                    assert_eq!(errors.len(), 1);
                    assert_eq!(errors[0].kind, ErrorKind::UnknownEscapeSequence(payload.to_owned()));
                    assert_eq!(source.get(errors[0].pos.clone()), Some(escape));
                    assert!(resource.body.iter().any(|entry| matches!(
                        entry, Entry::Message(message) if message.id.name == "safe"
                    )));
                }
            }
        }
        let source = "value = { \"\\";
        for result in [parse(source), parse_runtime(source)] {
            let (_, errors) = result.expect_err("truncated escape");
            assert_eq!(errors[0].kind, ErrorKind::UnknownEscapeSequence(String::new()));
            assert_eq!(source.get(errors[0].pos.clone()), Some("\\"));
        }
    }
}
