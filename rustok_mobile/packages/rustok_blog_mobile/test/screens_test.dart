import 'dart:async';

import 'package:flutter/material.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:rustok_blog_mobile/rustok_blog_mobile.dart';

void main() {
  const summary = BlogPostSummary(id: 'post', title: 'Article', slug: 'article');
  const comment = BlogComment(id: 'one', content: 'First comment');
  BlogPostDetail detail({String slug = 'article', List<BlogComment> comments = const [], int total = 0,
    String availability = 'AVAILABLE'}) => BlogPostDetail(post: BlogPostSummary(id: 'post', title: 'Article', slug: slug),
      content: 'Article body', comments: comments, commentTotal: total, commentsAvailability: availability);

  Future<void> mount(WidgetTester tester, _Blog repository, Widget screen) async {
    await tester.pumpWidget(ProviderScope(overrides: [blogRepositoryProvider.overrideWithValue(repository)],
      child: MaterialApp(home: Scaffold(body: screen))));
    await tester.pumpAndSettle();
  }

  testWidgets('empty list remains refreshable and a repeated cursor stops pagination', (tester) async {
    final repository = _Blog();
    await mount(tester, repository, BlogScreen(onOpenPost: (_) {}));
    expect(find.text('No published articles yet.'), findsOneWidget);
    expect(find.byType(RefreshIndicator), findsOneWidget);
    repository.listPage = const BlogPostPage(items: [summary], nextCursor: 'cursor');
    await tester.drag(find.byType(ListView), const Offset(0, 400));
    await tester.pumpAndSettle();
    expect(find.text('Article'), findsOneWidget);
    repository.listPage = const BlogPostPage(items: [summary], nextCursor: 'cursor');
    await tester.tap(find.text('Load more'));
    await tester.pumpAndSettle();
    expect(find.text('Load more'), findsNothing);
    expect(repository.cursors, [null, null, 'cursor']);
  });

  testWidgets('list failures are distinct from empty and retry without losing the cursor', (tester) async {
    final repository = _Blog()..listPage = const BlogPostPage(items: [summary], nextCursor: 'cursor');
    await mount(tester, repository, BlogScreen(onOpenPost: (_) {}));
    repository.failList = true;
    await tester.tap(find.text('Load more'));
    await tester.pumpAndSettle();
    expect(find.text('Article'), findsOneWidget);
    expect(find.text('Blog is unavailable'), findsOneWidget);
    repository.failList = false;
    repository.listPage = const BlogPostPage(items: [], nextCursor: null);
    await tester.tap(find.text('Retry'));
    await tester.pumpAndSettle();
    expect(repository.cursors, [null, 'cursor', 'cursor']);
    expect(find.text('Load more'), findsNothing);
  });

  testWidgets('a failed refresh keeps posts and retries the first page before replacing them', (tester) async {
    final repository = _Blog()..listPage = const BlogPostPage(items: [summary], nextCursor: 'old-cursor');
    await mount(tester, repository, BlogScreen(onOpenPost: (_) {}));
    expect(find.text('Article'), findsOneWidget);
    repository.failList = true;
    await tester.drag(find.byType(ListView), const Offset(0, 400));
    await tester.pumpAndSettle();
    expect(find.text('Article'), findsOneWidget);
    expect(find.text('Blog is unavailable'), findsOneWidget);
    expect(repository.cursors, [null, null]);
    repository.failList = false;
    repository.listPage = const BlogPostPage(items: [BlogPostSummary(id: 'new', title: 'New article', slug: 'new')],
      nextCursor: 'new-cursor');
    await tester.tap(find.text('Retry'));
    await tester.pumpAndSettle();
    expect(repository.cursors, [null, null, null]);
    expect(find.text('Article'), findsNothing);
    expect(find.text('New article'), findsOneWidget);
    expect(find.text('Load more'), findsOneWidget);
    await tester.tap(find.text('Load more'));
    await tester.pumpAndSettle();
    expect(repository.cursors, [null, null, null, 'new-cursor']);
  });

  testWidgets('article remains visible when comments pagination fails and retries the same page', (tester) async {
    final repository = _Blog();
    repository.detailer = (slug, page) async {
      if (page == 1) return detail(comments: const [comment], total: 21);
      if (repository.failComments) throw StateError('network');
      return detail(comments: const [BlogComment(id: 'two', content: 'Second comment')], total: 21);
    };
    await mount(tester, repository, BlogPostScreen(slug: 'article', onBack: () {}, onCanonicalSlug: (_) {}));
    expect(find.text('Article body'), findsOneWidget);
    expect(find.text('First comment'), findsOneWidget);
    repository.failComments = true;
    await tester.tap(find.text('More comments'));
    await tester.pumpAndSettle();
    expect(find.text('Article body'), findsOneWidget);
    expect(find.text('First comment'), findsOneWidget);
    expect(find.text('Comments are unavailable'), findsOneWidget);
    repository.failComments = false;
    await tester.tap(find.text('Retry comments'));
    await tester.pumpAndSettle();
    expect(find.text('Second comment'), findsOneWidget);
    expect(repository.pages, [1, 2, 2]);
    expect(find.text('More comments'), findsNothing);
  });

  testWidgets('disabled comments are absent and degraded comments can be retried without hiding the article', (tester) async {
    final repository = _Blog()..detailer = (slug, page) async => detail(availability: 'DISABLED', total: 100);
    await mount(tester, repository, BlogPostScreen(slug: 'article', onBack: () {}, onCanonicalSlug: (_) {}));
    expect(find.text('Article body'), findsOneWidget);
    expect(find.text('Comments'), findsNothing);
    expect(find.text('More comments'), findsNothing);
    repository.detailer = (slug, page) async => detail(availability: 'TIMEOUT');
    await tester.pumpWidget(const SizedBox.shrink());
    await mount(tester, repository, BlogPostScreen(slug: 'article', onBack: () {}, onCanonicalSlug: (_) {}));
    expect(find.text('Comments timed out. Try again.'), findsOneWidget);
    repository.detailer = (slug, page) async => detail(availability: 'READ_ONLY', comments: const [comment], total: 1);
    await tester.tap(find.text('Retry comments'));
    await tester.pumpAndSettle();
    expect(find.text('Comments are read-only.'), findsOneWidget);
    expect(find.text('First comment'), findsOneWidget);
    expect(repository.pages, [1, 1, 1]);
  });

  testWidgets('canonical redirects happen once and null remains distinct from failure', (tester) async {
    final repository = _Blog()..detailer = (slug, page) async => detail(slug: 'canonical');
    final redirects = <String>[];
    await mount(tester, repository, BlogPostScreen(slug: 'old', onBack: () {}, onCanonicalSlug: redirects.add));
    expect(redirects, ['canonical']);
    await tester.pump();
    expect(redirects, ['canonical']);
    repository.detailer = (slug, page) async => null;
    await tester.pumpWidget(const SizedBox.shrink());
    await mount(tester, repository, BlogPostScreen(slug: 'missing', onBack: () {}, onCanonicalSlug: (_) {}));
    expect(find.text('Article not found'), findsOneWidget);
    repository.detailer = (slug, page) async => throw StateError('network');
    await tester.pumpWidget(const SizedBox.shrink());
    await mount(tester, repository, BlogPostScreen(slug: 'error', onBack: () {}, onCanonicalSlug: (_) {}));
    expect(find.text('Blog is unavailable'), findsOneWidget);
    expect(find.text('Article not found'), findsNothing);
  });

  testWidgets('late responses from an old slug cannot replace the current article', (tester) async {
    final repository = _Blog();
    final gate = Completer<BlogPostDetail?>();
    repository.detailer = (slug, page) => slug == 'old' ? gate.future : Future.value(detail(slug: slug));
    await tester.pumpWidget(ProviderScope(overrides: [blogRepositoryProvider.overrideWithValue(repository)],
      child: MaterialApp(home: Scaffold(body: BlogPostScreen(slug: 'old', onBack: () {}, onCanonicalSlug: (_) {})))));
    await tester.pump();
    await tester.pumpWidget(ProviderScope(overrides: [blogRepositoryProvider.overrideWithValue(repository)],
      child: MaterialApp(home: Scaffold(body: BlogPostScreen(slug: 'new', onBack: () {}, onCanonicalSlug: (_) {})))));
    await tester.pumpAndSettle();
    expect(find.text('Article body'), findsOneWidget);
    gate.complete(detail(slug: 'old'));
    await tester.pumpAndSettle();
    expect(find.text('Article body'), findsOneWidget);
    expect(repository.slugs, ['old', 'new']);
  });
}

class _Blog implements BlogRepository {
  BlogPostPage listPage = const BlogPostPage(items: []);
  Future<BlogPostDetail?> Function(String, int)? detailer;
  bool failList = false;
  bool failComments = false;
  final cursors = <String?>[];
  final pages = <int>[];
  final slugs = <String>[];

  @override
  Future<BlogPostPage> list({String? after, String? tag, String? categoryId}) async {
    cursors.add(after);
    if (failList) throw StateError('network');
    return listPage;
  }
  @override
  Future<BlogPostDetail?> post(String slug, {int commentsPage = 1}) async {
    slugs.add(slug); pages.add(commentsPage);
    if (detailer != null) return detailer!(slug, commentsPage);
    return null;
  }
}
