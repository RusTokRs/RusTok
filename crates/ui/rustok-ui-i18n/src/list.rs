/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

//! Bounded locale-aware string list presentation.

use fluent_bundle::{FluentArgs, FluentValue};
use fluent_syntax::{ast, unicode::unescape_unicode_to_string};
use icu_list::ListFormatter;
use icu_list::options::{ListFormatterOptions, ListLength};
use icu_locale::Locale;

use crate::formatting::{FormattingFailure, mark_format_failure};
use crate::normalize_unicode_locale;

const MAX_ITEMS: usize = 32;
const MAX_ITEM_BYTES: usize = 16 * 1024;

#[derive(Clone, Copy)]
enum ListKind {
    Conjunction,
    Disjunction,
    Unit,
}

fn options(named: &FluentArgs<'_>) -> Option<(ListKind, ListLength)> {
    let mut kind = ListKind::Conjunction;
    let mut length = ListLength::Wide;
    for (key, value) in named.iter() {
        let FluentValue::String(value) = value else {
            return None;
        };
        match key {
            "type" => {
                kind = match value.as_ref() {
                    "conjunction" => ListKind::Conjunction,
                    "disjunction" => ListKind::Disjunction,
                    "unit" => ListKind::Unit,
                    _ => return None,
                };
            }
            "style" => {
                length = match value.as_ref() {
                    "long" => ListLength::Wide,
                    "short" => ListLength::Short,
                    "narrow" => ListLength::Narrow,
                    _ => return None,
                };
            }
            _ => return None,
        }
    }
    Some((kind, length))
}

pub(crate) fn valid_list_call(arguments: &ast::CallArguments<&str>) -> bool {
    if arguments.positional.len() > MAX_ITEMS {
        return false;
    }
    let mut named = FluentArgs::new();
    for argument in &arguments.named {
        let ast::InlineExpression::StringLiteral { value } = &argument.value else {
            return false;
        };
        named.set(argument.name.name, unescape_unicode_to_string(value));
    }
    if options(&named).is_none() {
        return false;
    }
    let mut bytes = 0usize;
    for argument in &arguments.positional {
        match argument {
            ast::InlineExpression::NumberLiteral { .. }
            | ast::InlineExpression::FunctionReference { .. } => return false,
            ast::InlineExpression::StringLiteral { value } => {
                bytes = bytes.saturating_add(unescape_unicode_to_string(value).len());
            }
            _ => {}
        }
    }
    bytes <= MAX_ITEM_BYTES
}

pub(crate) fn format_list<'a>(
    locale: &str,
    positional: &[FluentValue<'a>],
    named: &FluentArgs<'_>,
) -> FluentValue<'a> {
    let result = (|| {
        let (kind, length) = options(named)?;
        if positional.len() > MAX_ITEMS {
            return None;
        }
        let mut items = Vec::with_capacity(positional.len());
        let mut bytes = 0usize;
        for value in positional {
            let FluentValue::String(value) = value else {
                return None;
            };
            bytes = bytes.saturating_add(value.len());
            if bytes > MAX_ITEM_BYTES {
                return None;
            }
            items.push(value.as_ref());
        }
        let locale = normalize_unicode_locale(locale)?.parse::<Locale>().ok()?;
        let prefs = (&locale).into();
        let options = ListFormatterOptions::default().with_length(length);
        let formatter = match kind {
            ListKind::Conjunction => ListFormatter::try_new_and(prefs, options),
            ListKind::Disjunction => ListFormatter::try_new_or(prefs, options),
            ListKind::Unit => ListFormatter::try_new_unit(prefs, options),
        }
        .ok()?;
        Some(formatter.format_to_string(items.into_iter()))
    })();
    match result {
        Some(display) => display.into(),
        None => {
            // Reuse the existing display-function failure channel.
            mark_format_failure(FormattingFailure::Number);
            FluentValue::Error
        }
    }
}
