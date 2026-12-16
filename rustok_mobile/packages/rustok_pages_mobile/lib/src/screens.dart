// Copyright (c) 2026 RusTokRs.
//
// This file is part of RusTok.
// Licensed under the Business Source License 1.1 with RusTok Additional Use Grant.
// See the LICENSE file in the project root for full license terms.
// You may not remove or alter this copyright notice.

import 'package:flutter/material.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';

import 'renderer.dart';
import 'repository.dart';
import 'section_home_slots.dart';

// Copy verbatim from the Next storefront not-found/error routes
// (`src/app/[locale]/not-found.tsx` and `error.tsx`).
const _copyPageNotFound = 'Page not found';
const _copyNotFoundHint =
    'Sorry, the page you are looking for doesn\'t exist, was removed, or is temporarily unavailable.';
const _copyStorefrontHome = 'Storefront Home';
const _copySearchCatalog = 'Search Catalog';
const _copyErrorTitle = 'Something went wrong';
const _copyErrorHint = 'We could not complete your request. Please try again.';
const _copyTryAgain = 'Try again';
const _copyGoToHome = 'Go to Home';

/// One published landing page: the reviewed publish output rendered as
/// native widgets. Only a published page with a landing renders — a
/// draft, archived or landing-less page resolves to the not-found state,
/// exactly like the Next route's `if (!landing) notFound()`.
class PageScreen extends ConsumerStatefulWidget {
  const PageScreen({
    super.key,
    required this.slug,
    required this.onBack,
    required this.onOpenPath,
  });

  final String slug;
  final VoidCallback onBack;

  /// Host routing for internal `/…` targets (not-found buttons and links
  /// inside the landing markup).
  final ValueChanged<String> onOpenPath;

  @override
  ConsumerState<PageScreen> createState() => _PageScreenState();
}

class _PageScreenState extends ConsumerState<PageScreen> {
  PublishedPage? _page;
  bool _loading = true;
  bool _failed = false;
  int _request = 0;

  @override
  void initState() {
    super.initState();
    _load();
  }

  @override
  void didUpdateWidget(PageScreen oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.slug != widget.slug) {
      _request++;
      _page = null;
      _failed = false;
      _load();
    }
  }

  @override
  void dispose() {
    _request++;
    super.dispose();
  }

  Future<void> _load() async {
    final slug = widget.slug;
    final request = ++_request;
    setState(() {
      _loading = true;
      _failed = false;
    });
    try {
      final page = await ref.read(pagesRepositoryProvider).page(slug);
      if (!mounted || request != _request || widget.slug != slug) return;
      setState(() {
        _page = page;
        _loading = false;
      });
    } catch (_) {
      if (!mounted || request != _request) return;
      setState(() {
        _page = null;
        _loading = false;
        _failed = true;
      });
    }
  }

  PublishedLanding? get _visibleLanding {
    final page = _page;
    if (page == null) return null;
    if (page.status != 'published') return null;
    return page.landing;
  }

  @override
  Widget build(BuildContext context) {
    if (_loading && _page == null) {
      return Scaffold(
        key: const Key('page-screen'),
        appBar: AppBar(title: Text(widget.slug)),
        body: const Center(
          child: Padding(
            padding: EdgeInsets.all(24),
            child: Text('Loading…'),
          ),
        ),
      );
    }
    if (_failed) {
      return Scaffold(
        key: const Key('page-screen'),
        appBar: AppBar(title: Text(widget.slug)),
        body: Center(
          child: Column(
            mainAxisSize: MainAxisSize.min,
            children: <Widget>[
              Text(
                _copyErrorTitle,
                key: const Key('page-error'),
                style: Theme.of(context).textTheme.titleLarge,
              ),
              const SizedBox(height: 8),
              Text(_copyErrorHint, textAlign: TextAlign.center),
              const SizedBox(height: 16),
              TextButton(
                key: const Key('page-retry'),
                onPressed: _load,
                child: const Text(_copyTryAgain),
              ),
              TextButton(
                onPressed: () => widget.onOpenPath('/'),
                child: const Text(_copyGoToHome),
              ),
            ],
          ),
        ),
      );
    }
    final landing = _visibleLanding;
    if (landing == null) {
      // Next renders nothing for a missing landing: `if (!landing) notFound()`.
      return Scaffold(
        key: const Key('page-screen'),
        appBar: AppBar(title: Text(widget.slug)),
        body: Center(
          child: Column(
            mainAxisSize: MainAxisSize.min,
            children: <Widget>[
              Text(
                _copyPageNotFound,
                key: const Key('page-not-found'),
                style: Theme.of(context).textTheme.headlineSmall,
              ),
              const SizedBox(height: 8),
              Padding(
                padding: const EdgeInsets.symmetric(horizontal: 24),
                child: Text(_copyNotFoundHint, textAlign: TextAlign.center),
              ),
              const SizedBox(height: 16),
              TextButton(
                onPressed: () => widget.onOpenPath('/'),
                child: const Text(_copyStorefrontHome),
              ),
              TextButton(
                onPressed: () => widget.onOpenPath('/search'),
                child: const Text(_copySearchCatalog),
              ),
            ],
          ),
        ),
      );
    }
    final translation = _page?.translation;
    final title = translation?.title ?? translation?.metaTitle ?? widget.slug;
    final nodes = parseLandingHtml(landing.html);
    return Scaffold(
      key: const Key('page-screen'),
      appBar: AppBar(title: Text(title)),
      body: ListView(
        padding: const EdgeInsets.all(16),
        children: <Widget>[
          buildLandingView(nodes, onOpenPath: widget.onOpenPath),
        ],
      ),
    );
  }
}

/// The published section-home decoration: web's `PublishedSectionHome`
/// tri-state as a native widget. A published landing renders through the
/// structural renderer with the shop-catalog slots sunk at their
/// markers; a missing (or empty) landing falls back to [fallback]; any
/// read failure surfaces [unavailable] with a retry. The decoration is
/// optional by construction — it can never block the page that hosts it.
class SectionHomeDecoration extends ConsumerStatefulWidget {
  const SectionHomeDecoration({
    super.key,
    required this.section,
    required this.onOpenPath,
    required this.fallback,
    required this.unavailable,
    this.shopCatalog,
  });

  /// The `StorefrontSection` wire value (`SHOP`, `BLOG`, `FORUM`).
  final String section;

  /// Host routing for internal `/…` targets inside the landing markup.
  final ValueChanged<String> onOpenPath;

  /// Rendered when the module has no published landing (or an empty one).
  final Widget fallback;

  /// Rendered when the read fails; the callback retries the fetch.
  final Widget Function(VoidCallback onRetry) unavailable;

  /// Live shop-catalog content sunk into published markers (SHOP only).
  final ShopCatalogBlocks? shopCatalog;

  @override
  ConsumerState<SectionHomeDecoration> createState() =>
      _SectionHomeDecorationState();
}

class _SectionHomeDecorationState extends ConsumerState<SectionHomeDecoration> {
  PublishedLanding? _landing;
  bool _loading = true;
  bool _failed = false;
  int _request = 0;

  @override
  void initState() {
    super.initState();
    _load();
  }

  @override
  void didUpdateWidget(SectionHomeDecoration oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.section != widget.section) _load();
  }

  @override
  void dispose() {
    _request++;
    super.dispose();
  }

  void _retry() => _load();

  Future<void> _load() async {
    final request = ++_request;
    setState(() {
      _loading = true;
      _failed = false;
    });
    try {
      final landing =
          await ref.read(pagesRepositoryProvider).sectionHome(widget.section);
      if (!mounted || request != _request) return;
      setState(() {
        _landing = landing;
        _loading = false;
      });
    } catch (_) {
      if (!mounted || request != _request) return;
      setState(() {
        _landing = null;
        _loading = false;
        _failed = true;
      });
    }
  }

  @override
  Widget build(BuildContext context) {
    if (_failed) return widget.unavailable(_retry);
    final landing = _landing;
    if (landing == null) {
      return _loading
          ? const Center(
              child: Padding(
                padding: EdgeInsets.all(24),
                child: CircularProgressIndicator(),
              ),
            )
          : widget.fallback;
    }
    if (landing.html.trim().isEmpty) return widget.fallback;
    final nodes = parseLandingHtml(landing.html);
    final slots = widget.shopCatalog == null
        ? null
        : resolveShopCatalogSlots(
            readShopCatalogPlan(nodes),
            widget.shopCatalog!,
          );
    return buildLandingView(
      nodes,
      onOpenPath: widget.onOpenPath,
      shopCatalog: slots,
    );
  }
}
