import 'locale_tag.dart';
import 'likely_subtags.dart';

part 'parent_locales_data.dart';

/// Generates a deduplicated, ordered list of candidate locale tags for resolution.
///
/// Order of precedence:
/// 1. Requested catalog locale from most-specific to least-specific.
/// 2. Default locale chain.
/// 3. Platform canonical fallback (`en`).
///
/// Invalid tags contribute no candidates; valid default/platform chains still
/// apply when [locale] is invalid.
List<String> localeCandidates({
  String? locale,
  String defaultLocale = 'en',
  String platformFallback = 'en',
}) {
  final candidates = <String>[];
  if (locale != null) {
    for (final candidate in localeFallbackChain(locale)) {
      _pushUnique(candidates, candidate);
    }
  }
  for (final candidate in localeFallbackChain(defaultLocale)) {
    _pushUnique(candidates, candidate);
  }
  for (final candidate in localeFallbackChain(platformFallback)) {
    _pushUnique(candidates, candidate);
  }
  return List.unmodifiable(candidates);
}

/// Generates the fallback chain for a single locale without default/platform fallbacks.
///
/// For `zh-TW` this yields `zh-TW`, `zh-Hant-TW`, `zh-Hant`, `zh`.
/// Every known scriptless regional locale may gain script candidates from CLDR.
/// Exact catalog identities stay first; language-only locales do not gain an
/// invented region. Unknown locales retain structural fallback only. Explicit
/// `Zzzz`/`ZZ` catalog keys are tried first, then treated as absent for fallback.
/// A CLDR-equivalent regional spelling is tried with the complete variant set
/// and again after removing all variants together: `en-Latn-GB` can find `en-GB`, but `az-Latn-IR` cannot
/// find the Arabic-script `az-IR` catalog through this equivalence.
List<String> localeFallbackChain(String locale) {
  final candidates = <String>[];
  final tag = LocaleTag.tryParse(locale);
  if (tag == null) return const [];

  // Unknown markers retain literal catalog priority but are absent for
  // inference. Never infer a region: catalog identity is not maximization.
  final script = tag.script == 'Zzzz' ? null : tag.script;
  final region = tag.region == 'ZZ' ? null : tag.region;
  final regionalScript = region == null ? null : maximizeLocale(
    LocaleTag(language: tag.language, region: region),
  )?.script;

  // Variants form one specificity layer. Never manufacture a partial-variant
  // parent based on the arbitrary ordering of an unordered set.
  // Keep the existing CLDR-equivalent regional spelling policy at both layers.
  for (final variants in <List<String>>[
    tag.variants,
    if (tag.variants.isNotEmpty) const <String>[],
  ]) {
    _pushUnique(candidates, LocaleTag(
      language: tag.language, script: tag.script, region: tag.region,
      variants: variants,
    ).toCatalogTag());
    _pushUnique(candidates, LocaleTag(
      language: tag.language, script: script, region: region,
      variants: variants,
    ).toCatalogTag());
    if (region != null && regionalScript != null &&
        (script == null || script == regionalScript)) {
      _pushUnique(candidates, LocaleTag(
        language: tag.language,
        script: script == null ? regionalScript : null,
        region: region,
        variants: variants,
      ).toCatalogTag());
    }
  }

  // CLDR same-language regional inheritance follows exact/equivalent
  // spellings but precedes generic structural parents.
  if (region != null) {
    _pushRegionalParents(candidates, tag.language, script, region);
  }

  // Strip region after all regional variants/equivalents. A language-only
  // request stays generic; no likely country is added to its candidate chain.
  final parentScript = script ?? regionalScript;
  if (parentScript != null) {
    _pushUnique(candidates, LocaleTag(
      language: tag.language, script: parentScript,
    ).toCatalogTag());
  }
  _pushUnique(candidates, LocaleTag(language: tag.language).toCatalogTag());

  return List.unmodifiable(candidates);
}

void _pushRegionalParents(
  List<String> candidates,
  String language,
  String? script,
  String region,
) {
  final seen = <String>{};
  var currentRegion = region;
  var currentScript = script;
  while (true) {
    final bare = LocaleTag(language: language, region: currentRegion);
    final likely = maximizeLocale(bare)?.script;
    final effective = currentScript ?? likely;
    final full = LocaleTag(
      language: language, script: effective, region: currentRegion,
    ).toCatalogTag();
    if (!seen.add(full)) return;

    // Script-specific CLDR entries (zh-Hant-MO) win. A scriptless entry
    // may only be used for a region's ordinary script, never a conflicting
    // explicit script (e.g. en-Cyrl-GB must not select en-001).
    final parent = _regionalParents[full] ??
        (currentScript == null || currentScript == likely
            ? _regionalParents[bare.toCatalogTag()]
            : null);
    if (parent == null) return;
    final parsed = LocaleTag.tryParse(parent);
    if (parsed == null || parsed.language != language ||
        parsed.region == null || parsed.region == currentRegion) return;
    final parentScript = parsed.script ?? maximizeLocale(parsed)?.script;
    if (effective != null && parentScript != effective) return;
    _pushUnique(candidates, parsed.toCatalogTag());
    currentRegion = parsed.region!;
    currentScript = parsed.script;
  }
}

void _pushUnique(List<String> list, String value) {
  if (value.length <= maxLocaleTagLength && !list.contains(value)) {
    list.add(value);
  }
}
