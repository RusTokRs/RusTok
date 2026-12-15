/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use fluent_bundle::FluentResource;
use fluent_bundle::concurrent::FluentBundle;
use unic_langid::LanguageIdentifier;

use crate::datetime::DateTimeCache;
use crate::decimal::{checked_number, format_fluent_value};
use crate::dimension::DimensionCache;
use crate::error::BundleBuildError;
use crate::locale::parse_language_identifier;
use crate::messages::{
    CatalogSchemas, LocaleSchema, MAX_CATALOG_SCHEMA_UNITS, charge_retained_catalog_schema,
    extract_entry_schemas,
};

/// Maximum UTF-8 source bytes in one FTL resource.
pub const MAX_FTL_RESOURCE_BYTES: usize = 4 * 1024 * 1024;
/// Maximum aggregate source bytes across all declarations in one catalog.
pub const MAX_FTL_CATALOG_BYTES: usize = 32 * 1024 * 1024;
/// Maximum number of declarations (including invalid or duplicate locales).
pub const MAX_CATALOG_DECLARATIONS: usize = 512;

pub(crate) fn check_resource_size(locale: &str, source: &str) -> Result<(), BundleBuildError> {
    if source.len() > MAX_FTL_RESOURCE_BYTES {
        return Err(BundleBuildError::ResourceTooLarge {
            locale: locale.to_string(),
            length: source.len(),
            max_bytes: MAX_FTL_RESOURCE_BYTES,
        });
    }
    Ok(())
}

/// Check the entire declaration envelope before indexing or parsing any entry.
/// Count duplicate and invalid declarations too, so eager and lazy catalogs
/// enforce the same policy without depending on loading order.
pub(crate) fn check_catalog_limits(bundles: &[(&str, &str)]) -> Result<(), BundleBuildError> {
    if bundles.len() > MAX_CATALOG_DECLARATIONS {
        return Err(BundleBuildError::TooManyCatalogDeclarations {
            count: bundles.len(),
            max_count: MAX_CATALOG_DECLARATIONS,
        });
    }
    let total = bundles
        .iter()
        .fold(0usize, |sum, (_, source)| sum.saturating_add(source.len()));
    if total > MAX_FTL_CATALOG_BYTES {
        return Err(BundleBuildError::CatalogTooLarge {
            length: total,
            max_bytes: MAX_FTL_CATALOG_BYTES,
        });
    }
    Ok(())
}

/// Registered function identities shared with strict catalog schema validation.
pub(crate) const NUMBER_FUNCTION: &str = "NUMBER";
pub(crate) const DATETIME_FUNCTION: &str = "DATETIME";
pub(crate) const CURRENCY_FUNCTION: &str = "CURRENCY";
pub(crate) const PERCENT_FUNCTION: &str = "PERCENT";
pub(crate) const UNIT_FUNCTION: &str = "UNIT";
pub(crate) const RELATIVE_TIME_FUNCTION: &str = "RELATIVETIME";
pub(crate) const LIST_FUNCTION: &str = "LIST";

/// A thread-safe, sorted map of normalized locale tags to their concurrent `FluentBundle`.
pub type FluentCatalog = BTreeMap<String, FluentBundle<FluentResource>>;

/// Result of lenient catalog construction with inspectable skipped-entry diagnostics.
///
/// The catalog contains every valid first-wins locale entry. `diagnostics()` keeps
/// the typed reasons for malformed, oversized, duplicate, or otherwise invalid
/// entries that were skipped while preserving the existing fail-soft rendering
/// semantics.
#[must_use = "inspect diagnostics or consume the resulting catalog"]
pub struct FluentCatalogBuildReport {
    catalog: FluentCatalog,
    diagnostics: Vec<BundleBuildError>,
}

impl FluentCatalogBuildReport {
    /// Returns the successfully built lenient catalog.
    pub fn catalog(&self) -> &FluentCatalog {
        &self.catalog
    }

    /// Returns typed diagnostics for every skipped input entry, in input order.
    pub fn diagnostics(&self) -> &[BundleBuildError] {
        &self.diagnostics
    }

    pub(crate) fn push_diagnostic(&mut self, error: BundleBuildError) {
        self.diagnostics.push(error);
    }

    /// Returns whether every supplied catalog entry was accepted.
    pub fn is_clean(&self) -> bool {
        self.diagnostics.is_empty()
    }

    /// Consumes the report and returns only the successfully built catalog.
    pub fn into_catalog(self) -> FluentCatalog {
        self.catalog
    }

    /// Consumes the report and returns both catalog and diagnostics.
    pub fn into_parts(self) -> (FluentCatalog, Vec<BundleBuildError>) {
        (self.catalog, self.diagnostics)
    }
}

pub(crate) fn build_fluent_bundle_from_parsed(
    langid: LanguageIdentifier,
    normalized_locale: &str,
    ftl_source: &str,
) -> Result<FluentBundle<FluentResource>, BundleBuildError> {
    build_fluent_bundle_with_schema(langid, normalized_locale, ftl_source).map(|(bundle, _)| bundle)
}

fn build_fluent_bundle_with_schema(
    langid: LanguageIdentifier,
    normalized_locale: &str,
    ftl_source: &str,
) -> Result<(FluentBundle<FluentResource>, LocaleSchema), BundleBuildError> {
    check_resource_size(normalized_locale, ftl_source)?;
    let mut bundle = FluentBundle::new_concurrent(vec![langid]);
    bundle.set_use_isolating(true);
    bundle.set_formatter(Some(format_fluent_value));
    let dimensions = Arc::new(DimensionCache::new(normalized_locale));
    let number_dimensions = Arc::clone(&dimensions);
    bundle
        .add_function(NUMBER_FUNCTION, move |positional, named| {
            checked_number(&number_dimensions, positional, named)
        })
        .map_err(|error| BundleBuildError::AddResource {
            locale: normalized_locale.to_string(),
            errors: vec![error],
        })?;
    for (name, style) in [
        (CURRENCY_FUNCTION, "currency"),
        (PERCENT_FUNCTION, "percent"),
        (UNIT_FUNCTION, "unit"),
        (RELATIVE_TIME_FUNCTION, "relative"),
    ] {
        let dimensions = Arc::clone(&dimensions);
        bundle
            .add_function(name, move |positional, named| {
                dimensions.format(positional, named, Some(style))
            })
            .map_err(|error| BundleBuildError::AddResource {
                locale: normalized_locale.to_string(),
                errors: vec![error],
            })?;
    }
    let list_locale = normalized_locale.to_string();
    bundle
        .add_function(LIST_FUNCTION, move |positional, named| {
            crate::list::format_list(&list_locale, positional, named)
        })
        .map_err(|error| BundleBuildError::AddResource {
            locale: normalized_locale.to_string(),
            errors: vec![error],
        })?;
    let datetime = DateTimeCache::new(normalized_locale);
    bundle
        .add_function(DATETIME_FUNCTION, move |positional, named| {
            datetime.format(positional, named)
        })
        .map_err(|error| BundleBuildError::AddResource {
            locale: normalized_locale.to_string(),
            errors: vec![error],
        })?;
    let resource = FluentResource::try_new(ftl_source.to_string()).map_err(|(_, errors)| {
        BundleBuildError::FluentParse {
            locale: normalized_locale.to_string(),
            errors: errors.into_iter().map(|e| format!("{e:?}")).collect(),
        }
    })?;
    let schemas = extract_entry_schemas(normalized_locale, resource.entries());
    // Retain Fluent's established AddResource diagnostic for conflicts in
    // its identifier namespace, including registered functions.
    bundle
        .add_resource(resource)
        .map_err(|errors| BundleBuildError::AddResource {
            locale: normalized_locale.to_string(),
            errors,
        })?;
    Ok((bundle, schemas?))
}

/// Builds a concurrent `FluentBundle` from raw FTL source string.
///
/// Locale tags are normalized before parsing, so underscore-separated tags such
/// as `ru_RU` are accepted consistently with `normalize_locale_tag`. The same raw
/// 64-byte locale-input contract used by runtime lookup is enforced before trim or
/// normalization work, preventing padded inputs from bypassing the bound. Oversized
/// errors report only lengths and never retain the untrusted locale payload.
///
/// Unicode directional isolation is explicitly enabled. Fluent therefore wraps
/// interpolated values with FSI/PDI markers where appropriate, preventing mixed
/// LTR/RTL arguments from changing the surrounding message direction.
pub fn build_fluent_bundle(
    locale: &str,
    ftl_source: &str,
) -> Result<FluentBundle<FluentResource>, BundleBuildError> {
    let langid = parse_language_identifier(locale)?;
    let normalized = langid.to_string();
    build_fluent_bundle_from_parsed(langid, &normalized, ftl_source)
}

/// Strictly builds an immutable, concurrent `FluentCatalog`.
///
/// Unlike [`build_fluent_catalog`], this function never skips invalid input:
/// malformed/oversized locale tags, invalid FTL resources, and duplicate
/// normalized locale keys are returned to the caller as errors.
pub fn try_build_fluent_catalog(
    bundles: &[(&str, &str)],
) -> Result<FluentCatalog, BundleBuildError> {
    try_build_fluent_catalog_with_schemas(bundles).map(|(catalog, _)| catalog)
}

pub(crate) fn try_build_fluent_catalog_with_schemas(
    bundles: &[(&str, &str)],
) -> Result<(FluentCatalog, CatalogSchemas), BundleBuildError> {
    check_catalog_limits(bundles)?;
    let mut catalog = FluentCatalog::new();
    let mut schemas = CatalogSchemas::new();
    let mut remaining = MAX_CATALOG_SCHEMA_UNITS;

    for (locale, ftl_source) in bundles {
        let langid = parse_language_identifier(locale)?;
        let normalized = langid.to_string();
        if catalog.contains_key(&normalized) {
            return Err(BundleBuildError::DuplicateLocale { locale: normalized });
        }

        let (bundle, schema) = build_fluent_bundle_with_schema(langid, &normalized, ftl_source)?;
        charge_retained_catalog_schema(&normalized, &mut remaining, &schema)?;
        schemas.insert(normalized.clone(), schema);
        catalog.insert(normalized, bundle);
    }

    Ok((catalog, schemas))
}

/// Builds an immutable, concurrent `FluentCatalog` using lenient UI semantics.
///
/// This preserves the convenience API: invalid entries are skipped, the first input
/// entry for each normalized locale identity wins even when its FTL payload is invalid,
/// and only successfully built first entries appear in the usable catalog. Later
/// duplicate identities are always diagnosed and skipped.
/// Call [`build_fluent_catalog_report`] when the same fail-soft behavior also needs
/// typed, inspectable initialization diagnostics. Call [`try_build_fluent_catalog`]
/// when any invalid input must fail closed.
pub fn build_fluent_catalog(bundles: &[(&str, &str)]) -> FluentCatalog {
    build_fluent_catalog_report(bundles).into_catalog()
}

/// Builds a lenient catalog while retaining typed diagnostics for skipped input.
///
/// The rendering semantics are identical to [`build_fluent_catalog`]. Normalized
/// locale identity is reserved by the first parseable input before its FTL payload
/// is parsed, so later duplicates cannot silently replace a malformed first entry.
/// This builder is completely pure and free of logging side effects: every skipped-entry
/// error is collected into diagnostics in input order for the caller to inspect
/// or log.
pub fn build_fluent_catalog_report(bundles: &[(&str, &str)]) -> FluentCatalogBuildReport {
    let mut catalog = FluentCatalog::new();
    let mut seen_locales = BTreeSet::new();
    let mut diagnostics = Vec::new();

    if let Err(error) = check_catalog_limits(bundles) {
        diagnostics.push(error);
        return FluentCatalogBuildReport {
            catalog,
            diagnostics,
        };
    }

    for (locale, ftl_source) in bundles {
        let langid = match parse_language_identifier(locale) {
            Ok(langid) => langid,
            Err(error) => {
                diagnostics.push(error);
                continue;
            }
        };
        let normalized = langid.to_string();

        if !seen_locales.insert(normalized.clone()) {
            let error = BundleBuildError::DuplicateLocale { locale: normalized };
            diagnostics.push(error);
            continue;
        }

        match build_fluent_bundle_from_parsed(langid, &normalized, ftl_source) {
            Ok(bundle) => {
                catalog.insert(normalized, bundle);
            }
            Err(error) => {
                diagnostics.push(error);
            }
        }
    }

    FluentCatalogBuildReport {
        catalog,
        diagnostics,
    }
}
