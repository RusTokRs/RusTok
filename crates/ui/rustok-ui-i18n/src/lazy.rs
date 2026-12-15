/*
 * Copyright (c) 2026 RusTokRs.
 *
 * This file is part of RusTok.
 * Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
 * See the LICENSE file in the project root for full license terms.
 *
 * You may not remove or alter this copyright notice or license header.
 */

use std::collections::BTreeMap;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use fluent_bundle::FluentArgs;

use unic_langid::LanguageIdentifier;

use crate::bundle::{build_fluent_bundle_from_parsed, check_catalog_limits};
use crate::error::{BundleBuildError, I18nError};
use crate::locale::{locale_candidates, parse_language_identifier};
use crate::messages::{
    ConcurrentFluentBundle, MessagePart, PreparedUiMessages, ResolvedMessage, SchemaVariablePolicy,
    UiMessages,
    effective_locale, normalize_default_locale, resolve_candidates_with_provider,
    try_resolve_candidates_with_provider,
};

struct LazyBundle {
    langid: LanguageIdentifier,
    source: &'static str,
    bundle: OnceLock<Result<ConcurrentFluentBundle, BundleBuildError>>,
    diagnostic_logged: AtomicBool,
    // Report a default configuration failure only if this resource is unusable.
    missing_default: Option<BundleBuildError>,
}

impl LazyBundle {
    const fn new(langid: LanguageIdentifier, source: &'static str) -> Self {
        Self {
            langid,
            source,
            bundle: OnceLock::new(),
            diagnostic_logged: AtomicBool::new(false),
            missing_default: None,
        }
    }

    fn load(&self, locale: &str) -> Option<&ConcurrentFluentBundle> {
        let result = self.bundle.get_or_init(|| {
            build_fluent_bundle_from_parsed(self.langid.clone(), locale, self.source)
        });

        if let Err(error) = result {
            // Do not hold a one-time initialization lock during subscriber code.
            if !self.diagnostic_logged.swap(true, Ordering::Relaxed) {
                tracing::error!(%error, locale, "Skipping invalid lazily loaded Fluent bundle");
                if let Some(error) = &self.missing_default {
                    tracing::error!(%error, default_locale = locale, "Configured Fluent default locale is absent from the usable catalog");
                }
            }
        }

        result.as_ref().ok()
    }

    fn loaded_error(&self) -> Option<&BundleBuildError> {
        self.bundle.get().and_then(|result| result.as_ref().err())
    }

    fn known_errors(&self) -> [Option<&BundleBuildError>; 2] {
        // Observe the result once per entry: concurrent loading cannot expose
        // the missing-default error without its cause.
        match self.loaded_error() {
            Some(error) => [Some(error), self.missing_default.as_ref()],
            None => [None, None],
        }
    }

    fn is_loaded(&self) -> bool {
        self.bundle.get().is_some_and(Result::is_ok)
    }
}

struct LazyCatalogIndex {
    entries: BTreeMap<String, LazyBundle>,
    diagnostics: Vec<BundleBuildError>,
}

impl LazyCatalogIndex {
    fn new(default_locale: &str, bundles: &'static [(&'static str, &'static str)]) -> Self {
        let mut entries = BTreeMap::new();
        let mut diagnostics = Vec::new();

        if let Err(error) = check_catalog_limits(bundles) {
            diagnostics.push(error);
            // Keep default-configuration diagnostics consistent with eager
            // initialization when the entire declaration envelope is rejected.
            match normalize_default_locale(default_locale) {
                Ok(locale) => diagnostics.push(BundleBuildError::MissingDefaultLocale { locale }),
                Err(error) => diagnostics.push(error),
            }
            return Self {
                entries,
                diagnostics,
            };
        }

        for &(locale, source) in bundles {
            match parse_language_identifier(locale) {
                Ok(langid) => {
                    let normalized = langid.to_string();
                    match entries.entry(normalized) {
                        std::collections::btree_map::Entry::Vacant(entry) => {
                            entry.insert(LazyBundle::new(langid, source));
                        }
                        std::collections::btree_map::Entry::Occupied(entry) => {
                            diagnostics.push(BundleBuildError::DuplicateLocale {
                                locale: entry.key().clone(),
                            });
                        }
                    }
                }
                Err(error) => diagnostics.push(error),
            }
        }

        match normalize_default_locale(default_locale) {
            Ok(normalized) => {
                let missing = BundleBuildError::MissingDefaultLocale {
                    locale: normalized.clone(),
                };
                if let Some(entry) = entries.get_mut(&normalized) {
                    entry.missing_default = Some(missing);
                } else {
                    diagnostics.push(missing);
                }
            }
            Err(error) => diagnostics.push(error),
        }

        Self {
            entries,
            diagnostics,
        }
    }
}

/// A thread-safe embedded Fluent catalog that parses each locale bundle on first use.
///
/// Locale declarations are indexed and canonicalized together, but FTL resources are
/// not parsed until their locale appears in a lookup fallback chain. This keeps startup
/// parsing and resident bundle state proportional to the locales actually requested.
/// The embedded `include_str!` bytes still contribute to native/WASM binary size; hosts
/// that need downloadable catalogs require a separate storage/loading adapter.
///
/// Lazy resolution is intentionally fail-soft, matching [`UiMessages`]: malformed
/// bundles are skipped and lookup continues to the next candidate. Call [`Self::validate`]
/// in CI or [`Self::prepare`] at fail-closed startup to validate every embedded locale.
pub struct LazyUiMessages {
    default_locale: &'static str,
    bundles: &'static [(&'static str, &'static str)],
    index: OnceLock<LazyCatalogIndex>,
    diagnostics_logged: AtomicBool,
}

impl std::fmt::Debug for LazyUiMessages {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LazyUiMessages")
            .field("default_locale", &self.default_locale)
            .field(
                "declared_locales",
                &self.declared_locales().collect::<Vec<_>>(),
            )
            .field("loaded_locales", &self.loaded_locales().collect::<Vec<_>>())
            .finish()
    }
}

impl LazyUiMessages {
    /// Creates a locale-lazy catalog from compile-time embedded locale/source pairs.
    pub const fn new(
        default_locale: &'static str,
        bundles: &'static [(&'static str, &'static str)],
    ) -> Self {
        Self {
            default_locale,
            bundles,
            index: OnceLock::new(),
            diagnostics_logged: AtomicBool::new(false),
        }
    }

    fn index(&self) -> &LazyCatalogIndex {
        let index = self
            .index
            .get_or_init(|| LazyCatalogIndex::new(self.default_locale, self.bundles));

        // Claim log emission before calling external tracing subscribers.
        // Reentrant or concurrent diagnostic reads must not wait for logging.
        // The OnceLock already publishes the complete immutable report.
        if !self.diagnostics_logged.swap(true, Ordering::Relaxed) {
            for diagnostic in &index.diagnostics {
                tracing::error!(%diagnostic, "Invalid lazy Fluent catalog declaration");
            }
        }

        index
    }

    fn bundle(&self, locale: &str) -> Option<&ConcurrentFluentBundle> {
        self.index().entries.get(locale)?.load(locale)
    }

    fn try_resolve_part<'args>(
        &self,
        locale: Option<&str>,
        key: &str,
        part: MessagePart<'_>,
        args: Option<&FluentArgs<'args>>,
    ) -> Result<ResolvedMessage, I18nError> {
        let candidates = locale_candidates(locale, self.default_locale);
        try_resolve_candidates_with_provider(
            &candidates,
            effective_locale(&candidates),
            key,
            part,
            args,
            |candidate| self.bundle(candidate),
        )
    }

    fn resolve_part<'args>(
        &self,
        locale: Option<&str>,
        key: &str,
        part: MessagePart<'_>,
        args: Option<&FluentArgs<'args>>,
    ) -> Option<ResolvedMessage> {
        let candidates = locale_candidates(locale, self.default_locale);
        resolve_candidates_with_provider(&candidates, key, part, args, |candidate| {
            self.bundle(candidate)
        })
    }

    /// Strictly validates all embedded locale declarations, resources, and schemas.
    pub fn validate(&self) -> Result<(), BundleBuildError> {
        UiMessages::new(self.default_locale, self.bundles).validate()
    }

    /// Validates every embedded locale with an explicit caller-variable policy.
    pub fn validate_with_schema_policy(
        &self,
        policy: SchemaVariablePolicy,
    ) -> Result<(), BundleBuildError> {
        UiMessages::new(self.default_locale, self.bundles).validate_with_schema_policy(policy)
    }

    /// Builds an eager fail-closed catalog after validating every embedded locale.
    pub fn prepare(&self) -> Result<PreparedUiMessages, BundleBuildError> {
        UiMessages::new(self.default_locale, self.bundles).prepare()
    }

    /// Builds an eager fail-closed catalog using an explicit caller-variable policy.
    pub fn prepare_with_schema_policy(
        &self,
        policy: SchemaVariablePolicy,
    ) -> Result<PreparedUiMessages, BundleBuildError> {
        UiMessages::new(self.default_locale, self.bundles).prepare_with_schema_policy(policy)
    }

    /// Iterates canonical declared locale identities without parsing their FTL resources.
    ///
    /// A locale can still fail when first loaded if its resource is malformed. Use
    /// [`Self::validate`] when every declaration must be proven usable beforehand.
    pub fn declared_locales(&self) -> impl ExactSizeIterator<Item = &str> {
        self.index().entries.keys().map(String::as_str)
    }

    /// Iterates locales whose Fluent resources have already loaded successfully.
    pub fn loaded_locales(&self) -> impl Iterator<Item = &str> {
        self.index()
            .entries
            .iter()
            .filter(|(_, entry)| entry.is_loaded())
            .map(|(locale, _)| locale.as_str())
    }

    /// Returns locale declaration and default-locale diagnostics without parsing FTL resources.
    pub fn declaration_diagnostics(&self) -> &[BundleBuildError] {
        &self.index().diagnostics
    }

    /// Returns declaration diagnostics discovered during lazy catalog initialization.
    ///
    /// This compatibility-shaped accessor is declaration-only, even after a
    /// locale has failed to load. See [`Self::known_diagnostics`] for all observed
    /// failures and [`Self::validate`] for a complete fail-closed check.
    pub fn initialization_diagnostics(&self) -> &[BundleBuildError] {
        self.declaration_diagnostics()
    }

    /// Iterates resource errors from attempted loads in canonical locale order.
    /// Does not include declaration or default-configuration errors; use
    /// [`Self::known_diagnostics`] for those.
    pub fn loaded_bundle_diagnostics(&self) -> impl Iterator<Item = &BundleBuildError> {
        self.index()
            .entries
            .values()
            .filter_map(LazyBundle::loaded_error)
    }

    /// Iterates declaration and observed resource/configuration diagnostics
    /// without loading additional resources.
    ///
    /// Declaration errors come first in input order, then observed resource
    /// errors in canonical locale order. A failed declared default also yields
    /// `MissingDefaultLocale` immediately after its resource error. An unattempted
    /// default is not presumed missing. Concurrent loads may become visible
    /// during iteration; this is not an atomic catalog snapshot.
    /// Cross-locale schema parity and unattempted loads require [`Self::validate`].
    pub fn known_diagnostics(&self) -> impl Iterator<Item = &BundleBuildError> {
        let index = self.index();
        index.diagnostics.iter().chain(
            index
                .entries
                .values()
                .flat_map(|entry| entry.known_errors().into_iter().flatten()),
        )
    }

    /// Precomputes one locale fallback chain while retaining per-locale lazy loading.
    pub fn for_locale(&self, locale: Option<&str>) -> LazyUiLocaleTranslator<'_> {
        LazyUiLocaleTranslator {
            messages: self,
            candidates: locale_candidates(locale, self.default_locale),
        }
    }

    /// Resolves a simple translation with an explicit literal fallback.
    pub fn t(&self, locale: Option<&str>, key: &str, fallback: &str) -> String {
        self.format(locale, key, None, fallback)
    }

    /// Alias for [`Self::t`] retained for module-facade symmetry.
    pub fn t_for_locale(&self, locale: Option<&str>, key: &str, fallback: &str) -> String {
        self.t(locale, key, fallback)
    }

    /// Strictly resolves and formats a message.
    pub fn try_format<'args>(
        &self,
        locale: Option<&str>,
        key: &str,
        args: Option<&FluentArgs<'args>>,
    ) -> Result<String, I18nError> {
        self.try_resolve_part(locale, key, MessagePart::Value, args)
            .map(ResolvedMessage::into_value)
    }

    /// Strictly formats a message and preserves its canonical source locale.
    pub fn try_format_with_locale<'args>(
        &self,
        locale: Option<&str>,
        key: &str,
        args: Option<&FluentArgs<'args>>,
    ) -> Result<ResolvedMessage, I18nError> {
        self.try_resolve_part(locale, key, MessagePart::Value, args)
    }

    /// Strictly resolves and formats a Fluent message attribute.
    pub fn try_format_attribute<'args>(
        &self,
        locale: Option<&str>,
        key: &str,
        attribute: &str,
        args: Option<&FluentArgs<'args>>,
    ) -> Result<String, I18nError> {
        self.try_resolve_part(locale, key, MessagePart::Attribute(attribute), args)
            .map(ResolvedMessage::into_value)
    }

    /// Resolves a message with an explicit literal fallback.
    pub fn format<'args>(
        &self,
        locale: Option<&str>,
        key: &str,
        args: Option<&FluentArgs<'args>>,
        fallback: &str,
    ) -> String {
        self.resolve_part(locale, key, MessagePart::Value, args)
            .map(ResolvedMessage::into_value)
            .unwrap_or_else(|| fallback.to_string())
    }

    /// Resolves a Fluent attribute with an explicit literal fallback.
    pub fn format_attribute<'args>(
        &self,
        locale: Option<&str>,
        key: &str,
        attribute: &str,
        args: Option<&FluentArgs<'args>>,
        fallback: &str,
    ) -> String {
        self.resolve_part(locale, key, MessagePart::Attribute(attribute), args)
            .map(ResolvedMessage::into_value)
            .unwrap_or_else(|| fallback.to_string())
    }
}

/// A borrowed lazy catalog bound to one precomputed locale fallback chain.
pub struct LazyUiLocaleTranslator<'a> {
    messages: &'a LazyUiMessages,
    candidates: Vec<String>,
}

impl<'a> LazyUiLocaleTranslator<'a> {
    /// Returns the canonical fallback candidates reused by this translator.
    pub fn candidates(&self) -> &[String] {
        &self.candidates
    }

    fn try_resolve_part<'args>(
        &self,
        key: &str,
        part: MessagePart<'_>,
        args: Option<&FluentArgs<'args>>,
    ) -> Result<ResolvedMessage, I18nError> {
        try_resolve_candidates_with_provider(
            &self.candidates,
            effective_locale(&self.candidates),
            key,
            part,
            args,
            |candidate| self.messages.bundle(candidate),
        )
    }

    fn resolve_part<'args>(
        &self,
        key: &str,
        part: MessagePart<'_>,
        args: Option<&FluentArgs<'args>>,
    ) -> Option<ResolvedMessage> {
        resolve_candidates_with_provider(&self.candidates, key, part, args, |candidate| {
            self.messages.bundle(candidate)
        })
    }

    pub fn try_resolve(&self, key: &str) -> Result<String, I18nError> {
        self.try_format(key, None)
    }

    pub fn resolve(&self, key: &str) -> Option<String> {
        self.resolve_part(key, MessagePart::Value, None)
            .map(ResolvedMessage::into_value)
    }

    /// Resolves a message and preserves its canonical source locale.
    pub fn resolve_with_locale(&self, key: &str) -> Option<ResolvedMessage> {
        self.resolve_part(key, MessagePart::Value, None)
    }

    pub fn t(&self, key: &str, fallback: &str) -> String {
        self.format(key, None, fallback)
    }

    pub fn try_format<'args>(
        &self,
        key: &str,
        args: Option<&FluentArgs<'args>>,
    ) -> Result<String, I18nError> {
        self.try_resolve_part(key, MessagePart::Value, args)
            .map(ResolvedMessage::into_value)
    }

    /// Strictly formats a message and preserves its canonical source locale.
    pub fn try_format_with_locale<'args>(
        &self,
        key: &str,
        args: Option<&FluentArgs<'args>>,
    ) -> Result<ResolvedMessage, I18nError> {
        self.try_resolve_part(key, MessagePart::Value, args)
    }

    pub fn try_format_attribute<'args>(
        &self,
        key: &str,
        attribute: &str,
        args: Option<&FluentArgs<'args>>,
    ) -> Result<String, I18nError> {
        self.try_resolve_part(key, MessagePart::Attribute(attribute), args)
            .map(ResolvedMessage::into_value)
    }

    pub fn format<'args>(
        &self,
        key: &str,
        args: Option<&FluentArgs<'args>>,
        fallback: &str,
    ) -> String {
        self.resolve_part(key, MessagePart::Value, args)
            .map(ResolvedMessage::into_value)
            .unwrap_or_else(|| fallback.to_string())
    }

    pub fn format_attribute<'args>(
        &self,
        key: &str,
        attribute: &str,
        args: Option<&FluentArgs<'args>>,
        fallback: &str,
    ) -> String {
        self.resolve_part(key, MessagePart::Attribute(attribute), args)
            .map(ResolvedMessage::into_value)
            .unwrap_or_else(|| fallback.to_string())
    }
}
