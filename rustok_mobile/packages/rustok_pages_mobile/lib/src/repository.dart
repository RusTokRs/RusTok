// Copyright (c) 2026 RusTokRs.
//
// This file is part of RusTok.
// Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
// See the LICENSE file in the project root for full license terms.
// You may not remove or alter this copyright notice.

/// Published landing pages: one read of `pageBySlug` carrying the page
/// identity, its translation metadata and the sanitized landing artifact.
///
/// The package mirrors the Next.js `@rustok/pages-frontend` client
/// semantics (`api/page-query.ts` + `api/pages.ts`):
///
/// - A partial GraphQL response with errors is a failed read, never a
///   missing page; only an explicit `null` proves absence.
/// - The status vocabulary is closed (`draft`/`published`/`archived`) — an
///   unknown token fails the read instead of being rendered.
/// - Translation and landing fields are validated on arrival: a malformed
///   landing is a failed read, not an empty page.
/// - The authoring `body` document is never selected: only the reviewed
///   publish output (`landing`) travels to the storefront, exactly like
///   Next's `STOREFRONT_PAGE_QUERY`.
library;

import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:graphql/client.dart';

/// One read of a published page, mirroring Next's `PageDetail`.
class PublishedPage {
  const PublishedPage({
    required this.id,
    required this.version,
    required this.status,
    required this.effectiveLocale,
    required this.translation,
    required this.landing,
  });

  final String id;
  final int version;
  final String status;
  final String? effectiveLocale;
  final PageTranslation? translation;

  /// `null` when the page has no published landing for the effective
  /// locale on the request channel.
  final PublishedLanding? landing;
}

class PageTranslation {
  const PageTranslation({
    required this.locale,
    required this.title,
    required this.slug,
    required this.metaTitle,
    required this.metaDescription,
  });

  factory PageTranslation.fromJson(Map<String, dynamic> json) => PageTranslation(
        locale: _required(json['locale'], 'Page translation locale'),
        title: _optional(json['title']),
        slug: _optional(json['slug']),
        metaTitle: _optional(json['metaTitle']),
        metaDescription: _optional(json['metaDescription']),
      );

  final String locale;
  final String? title;
  final String? slug;
  final String? metaTitle;
  final String? metaDescription;
}

/// The sanitized body markup and stylesheet stored by the reviewed
/// publish (`GqlPublishedLanding` on the server).
class PublishedLanding {
  const PublishedLanding({
    required this.locale,
    required this.html,
    required this.css,
    required this.artifactHash,
  });

  factory PublishedLanding.fromJson(Map<String, dynamic> json) => PublishedLanding(
        locale: _required(json['locale'], 'Published landing locale'),
        html: _required(json['html'], 'Published landing HTML', allowEmpty: true),
        css: _required(json['css'], 'Published landing CSS', allowEmpty: true),
        artifactHash: _required(json['artifactHash'], 'Published landing artifact hash'),
      );

  final String locale;
  final String html;
  final String css;
  final String artifactHash;
}

/// The assigned published home: SEO fields plus the non-null landing that
/// the storefront renders in place of the built-in home
/// (`GqlPublishedHomePage` on the server).
class PublishedHomePage {
  const PublishedHomePage({
    required this.title,
    required this.description,
    required this.landing,
  });

  final String? title;
  final String? description;
  final PublishedLanding landing;
}

abstract interface class PagesRepository {
  /// Returns the published page for [slug], or `null` when no page
  /// matches (Next's explicit-null absence contract).
  Future<PublishedPage?> page(String slug);

  /// Returns the assigned published home, or `null` when none exists.
  /// The home is optional: callers preserve the built-in home on any
  /// failure, exactly like Next's `loadAssignedHome`.
  Future<PublishedHomePage?> home();

  /// The released section homepage for an admitted module (`SHOP`,
  /// `BLOG`, `FORUM`), or `null` when none is published. The read is
  /// optional by construction: only an explicit `null` proves absence —
  /// every transport failure throws, exactly like Next's
  /// `readStorefrontSectionHome`.
  Future<PublishedLanding?> sectionHome(String section);
}

final pagesRepositoryProvider = Provider<PagesRepository>((ref) => throw StateError(
      'The host must provide the Pages repository and tenant context.',
    ));

/// The only page content the storefront renders: identity, SEO fields and
/// the published landing. `tenantId` mirrors the Next read; the authoring
/// `body` stays owner-owned.
const pagesPageQuery = r'''
query MobilePage($slug: String!, $locale: String, $tenantId: UUID) {
  pageBySlug(slug: $slug, locale: $locale, tenantId: $tenantId) {
    id version status effectiveLocale
    translation { locale title slug metaTitle metaDescription }
    landing { locale html css artifactHash }
  }
}''';

/// The assigned home is a public projection, never an authoring document —
/// mirroring Next's `STOREFRONT_HOME_PAGE_QUERY` (locale only; the tenant
/// travels in the request headers).
const storefrontHomePageQuery = r'''
query MobileStorefrontHome($locale: String) {
  storefrontHomePage(locale: $locale) {
    title description landing { locale html css artifactHash }
  }
}''';

/// A module's released section homepage: only the reviewed publish
/// artifact travels, mirroring Next's `STOREFRONT_SECTION_HOME_QUERY`
/// (the section enum and locale are the only inputs; the tenant travels
/// in the request headers).
const storefrontSectionHomeQuery = r'''
query MobileStorefrontSectionHome($section: StorefrontSection!, $locale: String) {
  storefrontSectionHome(section: $section, locale: $locale) { locale html css artifactHash }
}''';

class GraphQlPagesRepository implements PagesRepository {
  GraphQlPagesRepository({
    required this.client,
    String? tenantId,
    this.resolveTenantId,
    required this.locale,
  }) : tenantId = tenantId;

  final GraphQLClient client;
  final String? tenantId;
  final Future<String> Function()? resolveTenantId;
  final String locale;

  Future<String> _tenantId() async {
    final id = tenantId ?? await resolveTenantId?.call();
    if (id == null || id.trim().isEmpty) {
      throw StateError('A storefront tenant ID is required.');
    }
    return id;
  }

  @override
  Future<PublishedPage?> page(String slug) async {
    final data = await _query(pagesPageQuery, <String, dynamic>{
      'slug': slug,
      'locale': locale,
      'tenantId': await _tenantId(),
    });
    if (!data.containsKey('pageBySlug')) {
      throw const FormatException('Page response is incomplete');
    }
    if (data['pageBySlug'] == null) return null;
    final payload = _object(data['pageBySlug'], 'Page');
    final status = _required(payload['status'], 'Page status');
    // Next's read rejects any status outside the published vocabulary.
    if (!const {'draft', 'published', 'archived'}.contains(status)) {
      throw const FormatException('Page status is invalid');
    }
    final translationRaw = payload['translation'];
    PageTranslation? translation;
    if (translationRaw != null) {
      if (translationRaw is! Map<String, dynamic>) {
        throw const FormatException('Page translation response is invalid');
      }
      translation = PageTranslation.fromJson(translationRaw);
    }
    final landingRaw = payload['landing'];
    PublishedLanding? landing;
    if (landingRaw != null) {
      if (landingRaw is! Map<String, dynamic>) {
        throw const FormatException('Published landing response is invalid');
      }
      landing = PublishedLanding.fromJson(landingRaw);
    }
    final version = payload['version'];
    if (version is! int) throw const FormatException('Page version is invalid');
    final id = _required(payload['id'], 'Page ID');
    final effectiveLocale = _optional(payload['effectiveLocale']);
    return PublishedPage(
      id: id,
      version: version,
      status: status,
      effectiveLocale: effectiveLocale,
      translation: translation,
      landing: landing,
    );
  }

  @override
  Future<PublishedHomePage?> home() async {
    final data = await _query(storefrontHomePageQuery, <String, dynamic>{
      'locale': locale,
    });
    if (!data.containsKey('storefrontHomePage')) {
      throw const FormatException('Home response is incomplete');
    }
    if (data['storefrontHomePage'] == null) return null;
    final payload = _object(data['storefrontHomePage'], 'Published home');
    if (!payload.containsKey('title') || !payload.containsKey('description')) {
      throw const FormatException('Published home response is invalid');
    }
    if (payload['title'] != null && payload['title'] is! String) {
      throw const FormatException('Published home response is invalid');
    }
    if (payload['description'] != null && payload['description'] is! String) {
      throw const FormatException('Published home response is invalid');
    }
    if (payload['landing'] is! Map<String, dynamic>) {
      throw const FormatException('Published landing response is invalid');
    }
    return PublishedHomePage(
      title: payload['title'] as String?,
      description: payload['description'] as String?,
      landing: PublishedLanding.fromJson(payload['landing'] as Map<String, dynamic>),
    );
  }

  @override
  Future<PublishedLanding?> sectionHome(String section) async {
    final Map<String, dynamic> data;
    try {
      data = await _query(storefrontSectionHomeQuery, <String, dynamic>{
        'section': section,
        'locale': locale,
      });
    } catch (_) {
      // A partial response (`response.errors`) is a failed read, never a
      // missing landing — Next throws `Published section home query failed`.
      throw const FormatException('Published section home query failed');
    }
    if (!data.containsKey('storefrontSectionHome')) {
      throw const FormatException('Section home response is incomplete');
    }
    if (data['storefrontSectionHome'] == null) return null;
    final payload = _object(data['storefrontSectionHome'], 'Published section home');
    return PublishedLanding.fromJson(payload);
  }

  Future<Map<String, dynamic>> _query(String document, Map<String, dynamic> variables) async {
    final result = await client.query(QueryOptions(
      document: gql(document),
      variables: variables,
      fetchPolicy: FetchPolicy.networkOnly,
    ));
    if (result.hasException) throw result.exception!;
    return _object(result.data, 'GraphQL response');
  }
}

String _required(Object? value, String name, {bool allowEmpty = false}) {
  if (value is String && (allowEmpty || value.trim().isNotEmpty)) return value;
  throw FormatException('$name response is invalid');
}

String? _optional(Object? value) => value is String && value.trim().isNotEmpty ? value.trim() : null;

Map<String, dynamic> _object(Object? value, String name) {
  if (value is Map<String, dynamic>) return value;
  throw FormatException('$name response is invalid');
}
