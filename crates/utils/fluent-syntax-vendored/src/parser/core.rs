use super::{
    comment,
    errors::{ErrorKind, ParserError},
    slice::Slice,
};
use crate::ast;

pub type Result<T> = std::result::Result<T, ParserError>;

// Bound recursive grammar descent independently of the runtime placeable budget.
const MAX_NESTING_DEPTH: usize = 64;

pub struct Parser<S> {
    pub(super) source: S,
    pub(super) ptr: usize,
    pub(super) length: usize,
    nesting_depth: usize,
}

impl<'s, S> Parser<S>
where
    S: Slice<'s>,
{
    pub fn new(source: S) -> Self {
        let length = source.as_ref().len();
        // Accept one file-leading UTF-8 BOM without shifting source spans.
        // All later offsets still refer to the original input.
        let ptr = if source.as_ref().starts_with('\u{feff}') { 3 } else { 0 };
        Self {
            source,
            ptr,
            length,
            nesting_depth: 0,
        }
    }

    // Restore the counter on both success and parse errors so error recovery
    // can continue with a fresh budget for subsequent entries.
    pub(super) fn with_nesting<T>(
        &mut self,
        parse: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        if self.nesting_depth >= MAX_NESTING_DEPTH {
            return error!(
                ErrorKind::NestingLimitExceeded {
                    max_depth: MAX_NESTING_DEPTH
                },
                self.ptr
            );
        }
        self.nesting_depth += 1;
        let result = parse(self);
        self.nesting_depth -= 1;
        result
    }

    // Parser offsets are byte-based, but tooling must be able to slice the
    // original UTF-8 source with every returned diagnostic, including EOF.
    pub(super) fn normalize_error_range(&self, error: &mut ParserError) {
        let source = self.source.as_ref();
        let mut start = error.pos.start.min(source.len());
        let mut end = error.pos.end.min(source.len()).max(start);
        while !source.is_char_boundary(start) {
            start -= 1;
        }
        while !source.is_char_boundary(end) {
            end += 1;
        }
        error.pos = start..end;
    }

    pub fn parse(
        mut self,
    ) -> std::result::Result<ast::Resource<S>, (ast::Resource<S>, Vec<ParserError>)> {
        let mut errors = vec![];

        let mut body = vec![];

        self.skip_blank_block();
        let mut last_comment = None;
        let mut last_blank_count = 0;

        while self.ptr < self.length {
            let entry_start = self.ptr;
            let mut entry = self.get_entry(entry_start);

            if let Some(comment) = last_comment.take() {
                match entry {
                    Ok(ast::Entry::Message(ref mut msg)) if last_blank_count < 2 => {
                        msg.comment = Some(comment);
                    }
                    Ok(ast::Entry::Term(ref mut term)) if last_blank_count < 2 => {
                        term.comment = Some(comment);
                    }
                    _ => {
                        body.push(ast::Entry::Comment(comment));
                    }
                }
            }

            match entry {
                Ok(ast::Entry::Comment(comment)) => {
                    last_comment = Some(comment);
                }
                Ok(entry) => {
                    body.push(entry);
                }
                Err(mut err) => {
                    self.normalize_error_range(&mut err);
                    self.skip_to_next_entry_start();
                    err.slice = Some(entry_start..self.ptr);
                    errors.push(err);
                    let content = self.source.slice(entry_start..self.ptr);
                    body.push(ast::Entry::Junk { content });
                }
            }
            last_blank_count = self.skip_blank_block();
        }

        if let Some(last_comment) = last_comment.take() {
            body.push(ast::Entry::Comment(last_comment));
        }
        if errors.is_empty() {
            Ok(ast::Resource { body })
        } else {
            Err((ast::Resource { body }, errors))
        }
    }

    fn get_entry(&mut self, entry_start: usize) -> Result<ast::Entry<S>> {
        let entry = match get_current_byte!(self) {
            Some(b'#') => {
                let (comment, level) = self.get_comment()?;
                match level {
                    comment::Level::Regular => ast::Entry::Comment(comment),
                    comment::Level::Group => ast::Entry::GroupComment(comment),
                    comment::Level::Resource => ast::Entry::ResourceComment(comment),
                    comment::Level::None => unreachable!(),
                }
            }
            Some(b'-') => ast::Entry::Term(self.get_term(entry_start)?),
            _ => ast::Entry::Message(self.get_message(entry_start)?),
        };
        Ok(entry)
    }

    pub fn get_message(&mut self, entry_start: usize) -> Result<ast::Message<S>> {
        let id = self.get_identifier()?;
        self.skip_blank_inline();
        self.expect_byte(b'=')?;
        let pattern = self.get_pattern()?;

        self.skip_blank_block();

        let attributes = self.get_attributes()?;

        if pattern.is_none() && attributes.is_empty() {
            let entry_id = id.name.as_ref().to_owned();
            return error!(
                ErrorKind::ExpectedMessageField { entry_id },
                entry_start, self.ptr
            );
        }

        Ok(ast::Message {
            id,
            value: pattern,
            attributes,
            comment: None,
        })
    }

    pub fn get_term(&mut self, entry_start: usize) -> Result<ast::Term<S>> {
        self.expect_byte(b'-')?;
        let id = self.get_identifier()?;
        self.skip_blank_inline();
        self.expect_byte(b'=')?;
        self.skip_blank_inline();

        let value = self.get_pattern()?;

        self.skip_blank_block();

        let attributes = self.get_attributes()?;

        if let Some(value) = value {
            Ok(ast::Term {
                id,
                value,
                attributes,
                comment: None,
            })
        } else {
            error!(
                ErrorKind::ExpectedTermField {
                    entry_id: id.name.as_ref().to_owned()
                },
                entry_start, self.ptr
            )
        }
    }

    fn get_attributes(&mut self) -> Result<Vec<ast::Attribute<S>>> {
        let mut attributes = vec![];

        loop {
            let line_start = self.ptr;
            self.skip_blank_inline();
            if !self.take_byte_if(b'.') {
                self.ptr = line_start;
                break;
            }

            match self.get_attribute() {
                Ok(attr) => attributes.push(attr),
                Err(err)
                    if matches!(
                        &err.kind,
                        ErrorKind::NestingLimitExceeded { .. }
                            | ErrorKind::TooManyCallArguments { .. }
                            | ErrorKind::InvalidUnicodeEscapeSequence(_)
                            | ErrorKind::UnknownEscapeSequence(_)
                    ) =>
                {
                    return Err(err);
                }
                Err(_) => {
                    self.ptr = line_start;
                    break;
                }
            }
        }
        Ok(attributes)
    }

    fn get_attribute(&mut self) -> Result<ast::Attribute<S>> {
        let id = self.get_identifier()?;
        self.skip_blank_inline();
        self.expect_byte(b'=')?;
        let pattern = self.get_pattern()?;

        match pattern {
            Some(pattern) => Ok(ast::Attribute { id, value: pattern }),
            None => error!(ErrorKind::MissingValue, self.ptr),
        }
    }

    pub(super) fn get_identifier_unchecked(&mut self) -> ast::Identifier<S> {
        let mut ptr = self.ptr;

        while matches!(get_byte!(self, ptr), Some(b) if b.is_ascii_alphanumeric() || *b == b'-' || *b == b'_')
        {
            ptr += 1;
        }

        let name = self.source.slice(self.ptr - 1..ptr);
        self.ptr = ptr;

        ast::Identifier { name }
    }

    pub(super) fn get_identifier(&mut self) -> Result<ast::Identifier<S>> {
        if !self.is_identifier_start() {
            return error!(
                ErrorKind::ExpectedCharRange {
                    range: "a-zA-Z".to_string()
                },
                self.ptr
            );
        }
        self.ptr += 1;
        Ok(self.get_identifier_unchecked())
    }

    pub(super) fn get_attribute_accessor(&mut self) -> Result<Option<ast::Identifier<S>>> {
        if self.take_byte_if(b'.') {
            let ident = self.get_identifier()?;
            Ok(Some(ident))
        } else {
            Ok(None)
        }
    }

    fn get_variant_key(&mut self) -> Result<ast::VariantKey<S>> {
        self.skip_blank();

        let key = if self.is_number_start() {
            ast::VariantKey::NumberLiteral {
                value: self.get_number_literal()?,
            }
        } else {
            ast::VariantKey::Identifier {
                name: self.get_identifier()?.name,
            }
        };

        self.skip_blank();

        self.expect_byte(b']')?;

        Ok(key)
    }

    pub(super) fn get_variants(&mut self) -> Result<Vec<ast::Variant<S>>> {
        let mut variants = Vec::with_capacity(2);
        let mut has_default = false;

        loop {
            let default = self.take_byte_if(b'*');
            if default {
                // A default marker is not a variant. Do not satisfy the
                // required-default invariant until its key is present.
                self.expect_byte(b'[')?;
                if has_default {
                    return error!(ErrorKind::MultipleDefaultVariants, self.ptr);
                }
                has_default = true;
            } else if !self.take_byte_if(b'[') {
                break;
            }

            let key = self.get_variant_key()?;

            let value = self.get_pattern()?;

            if let Some(value) = value {
                variants.push(ast::Variant {
                    key,
                    value,
                    default,
                });
                self.skip_blank();
            } else {
                return error!(ErrorKind::MissingValue, self.ptr);
            }
        }

        if has_default {
            Ok(variants)
        } else {
            error!(ErrorKind::MissingDefaultVariant, self.ptr)
        }
    }

    pub(super) fn get_placeable(&mut self) -> Result<ast::Expression<S>> {
        self.with_nesting(Self::get_placeable_inner)
    }

    fn get_placeable_inner(&mut self) -> Result<ast::Expression<S>> {
        self.skip_blank();
        let exp = self.get_expression()?;
        self.skip_blank_inline();
        self.expect_byte(b'}')?;

        let invalid_expression_found = match &exp {
            ast::Expression::Inline(ast::InlineExpression::TermReference { attribute, .. }) => {
                attribute.is_some()
            }
            _ => false,
        };
        if invalid_expression_found {
            return error!(ErrorKind::TermAttributeAsPlaceable, self.ptr);
        }

        Ok(exp)
    }
}

#[cfg(test)]
mod bom_tests {
    use crate::ast::Entry;
    use crate::parser::{parse, parse_runtime};

    #[test]
    fn leading_bom_is_ignored_without_shifting_diagnostic_offsets() {
        let source = "\u{feff}first = First\r\nsecond = Second\r\n";
        for parsed in [parse(source), parse_runtime(source)] {
            let resource = parsed.unwrap();
            assert!(matches!(
                &resource.body[0],
                Entry::Message(message) if message.id.name == "first"
            ));
            assert_eq!(resource.body.len(), 2);
        }

        let broken = "\u{feff}bad = { 😀 }\r\nsafe = Safe\r\n";
        for parsed in [parse(broken), parse_runtime(broken)] {
            let (resource, errors) = parsed.unwrap_err();
            assert_eq!(errors.len(), 1);
            assert_eq!(broken.get(errors[0].pos.clone()), Some("😀"));
            assert_eq!(errors[0].slice.as_ref().unwrap().start, 3);
            assert!(resource.body.iter().any(|entry| matches!(
                entry, Entry::Message(message) if message.id.name == "safe"
            )));
        }

        for source in ["\u{feff}", "\u{feff}# Comment\r\n"] {
            assert!(parse(source).is_ok());
            assert!(parse_runtime(source).is_ok());
        }
        for source in ["\u{feff}\u{feff}first = First\n", "first = First\n\u{feff}second = Second\n"] {
            assert!(parse(source).is_err());
            assert!(parse_runtime(source).is_err());
        }
    }
}

#[cfg(test)]
mod select_default_tests {
    use crate::ast::Entry;
    use crate::parser::{ErrorKind, parse, parse_runtime};

    #[test]
    fn a_default_marker_must_introduce_an_actual_variant() {
        for source in [
            "value = { $n ->\n   *}\nsafe = Safe\n",
            "value = { $n ->\n    [one] One\n   *}\nsafe = Safe\n",
            "value = { $n ->\n    [one] One\n   *\n}\nsafe = Safe\n",
        ] {
            for result in [parse(source), parse_runtime(source)] {
                let (resource, errors) = result.expect_err("dangling default marker");
                assert_eq!(errors.len(), 1);
                assert_eq!(errors[0].kind, ErrorKind::ExpectedToken('['));
                assert!(resource.body.iter().any(|entry| matches!(
                    entry, Entry::Message(message) if message.id.name == "safe"
                )));
                assert!(!resource.body.iter().any(|entry| matches!(
                    entry, Entry::Message(message) if message.id.name == "value"
                )));
            }
        }
    }

    #[test]
    fn actual_default_variants_are_still_required_and_unique() {
        for source in [
            "value = { $n ->\n   *[other] Other\n}\n",
            "value = { $n ->\n   *[other] Other\n    [one] One\n}\n",
        ] {
            assert!(parse(source).is_ok(), "{source}");
            assert!(parse_runtime(source).is_ok(), "{source}");
        }
        for (source, kind) in [
            ("value = { $n ->\n    [one] One\n}\n", ErrorKind::MissingDefaultVariant),
            ("value = { $n ->\n   *[one] One\n   *[other] Other\n}\n", ErrorKind::MultipleDefaultVariants),
        ] {
            for result in [parse(source), parse_runtime(source)] {
                let (_, errors) = result.expect_err("invalid default variants");
                assert_eq!(errors[0].kind, kind);
            }
        }
    }
}
