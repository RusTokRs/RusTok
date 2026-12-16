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

  Future<void> mount(WidgetTester tester, _Blog repository, Widget screen,
      {bool authenticated = false}) async {
    await tester.pumpWidget(ProviderScope(overrides: [
      blogRepositoryProvider.overrideWithValue(repository),
      blogAuthenticatedProvider.overrideWithValue(authenticated),
    ], child: MaterialApp(home: Scaffold(body: screen))));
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

  testWidgets('a guest sees the composer sign-in notice instead of the form',
      (tester) async {
    final repository = _Blog()..detailer = (slug, page) async => detail();
    await mount(tester, repository,
        BlogPostScreen(slug: 'article', onBack: () {}, onCanonicalSlug: (_) {}),
        authenticated: false);
    expect(find.byKey(const Key('blog-comment-composer')), findsOneWidget);
    expect(find.text('Sign in to publish a comment.'), findsOneWidget);
    expect(find.byKey(const Key('blog-comment-body')), findsNothing);
    expect(find.byKey(const Key('blog-comment-submit')), findsNothing);
  });

  testWidgets('the composer gates empty bodies before any request',
      (tester) async {
    final repository = _Blog()..detailer = (slug, page) async => detail();
    await mount(tester, repository,
        BlogPostScreen(slug: 'article', onBack: () {}, onCanonicalSlug: (_) {}),
        authenticated: true);
    expect(find.byKey(const Key('blog-comment-submit')), findsOneWidget);

    await tester.tap(find.byKey(const Key('blog-comment-submit')));
    await tester.pump();
    expect(find.text('Enter a comment before publishing.'), findsOneWidget);
    expect(repository.commentCalls, isEmpty);
  });

  testWidgets('a signed-in submit posts the comment and confirms with the owner copy',
      (tester) async {
    final repository = _Blog()..detailer = (slug, page) async => detail();
    await mount(tester, repository,
        BlogPostScreen(slug: 'article', onBack: () {}, onCanonicalSlug: (_) {}),
        authenticated: true);

    await tester.enterText(
        find.byKey(const Key('blog-comment-body')), 'Nice write-up!\n\nThanks');
    await tester.tap(find.byKey(const Key('blog-comment-submit')));
    await tester.pumpAndSettle();

    expect(repository.commentCalls, hasLength(1));
    final call = repository.commentCalls.single;
    expect(call['postId'], 'post');
    expect(call['content'], 'Nice write-up!\n\nThanks');
    expect(call['commandId'], isNotEmpty);
    expect(call['parentCommentId'], isNull);
    expect(
        find.text('Your comment was submitted for moderation.'), findsOneWidget);
    expect(find.text('The comment could not be submitted.'), findsNothing);
    expect(
        tester.widget<TextField>(find.byKey(const Key('blog-comment-body')))
            .controller!
            .text,
        isEmpty);
  });

  testWidgets('a failed submit surfaces the submit copy and keeps the draft',
      (tester) async {
    final repository = _Blog()
      ..detailer = (slug, page) async => detail()
      ..failComment = true;
    await mount(tester, repository,
        BlogPostScreen(slug: 'article', onBack: () {}, onCanonicalSlug: (_) {}),
        authenticated: true);

    await tester.enterText(
        find.byKey(const Key('blog-comment-body')), 'Draft stays');
    await tester.tap(find.byKey(const Key('blog-comment-submit')));
    await tester.pumpAndSettle();

    expect(find.text('The comment could not be submitted.'), findsOneWidget);
    expect(repository.commentCalls, hasLength(1));
    expect(
        tester.widget<TextField>(find.byKey(const Key('blog-comment-body')))
            .controller!
            .text,
        'Draft stays');
  });

  testWidgets('reply selects a parent comment and the banner cancels it',
      (tester) async {
    final repository = _Blog()
      ..detailer = (slug, page) async =>
          detail(comments: const [comment], total: 1);
    await mount(tester, repository,
        BlogPostScreen(slug: 'article', onBack: () {}, onCanonicalSlug: (_) {}),
        authenticated: true);
    expect(find.byKey(const Key('blog-comment-reply-banner')), findsNothing);

    await tester.tap(find.byKey(const Key('blog-comment-reply-one')));
    await tester.pumpAndSettle();
    expect(find.byKey(const Key('blog-comment-reply-banner')), findsOneWidget);
    expect(find.text('Replying to comment'), findsOneWidget);

    await tester.tap(find.text('Cancel'));
    await tester.pump();
    expect(find.byKey(const Key('blog-comment-reply-banner')), findsNothing);

    await tester.tap(find.byKey(const Key('blog-comment-reply-one')));
    await tester.pumpAndSettle();
    await tester.enterText(
        find.byKey(const Key('blog-comment-body')), 'A threaded reply');
    await tester.tap(find.byKey(const Key('blog-comment-submit')));
    await tester.pumpAndSettle();
    expect(repository.commentCalls.single['parentCommentId'], 'one');
  });

  testWidgets('a read-only thread never renders the composer or reply actions',
      (tester) async {
    final repository = _Blog()
      ..detailer = (slug, page) async =>
          detail(availability: 'READ_ONLY', comments: const [comment], total: 1);
    await mount(tester, repository,
        BlogPostScreen(slug: 'article', onBack: () {}, onCanonicalSlug: (_) {}),
        authenticated: true);
    expect(find.byKey(const Key('blog-comment-composer')), findsNothing);
    expect(find.byKey(const Key('blog-comment-reply-one')), findsNothing);
    expect(find.text('Comments are read-only.'), findsOneWidget);
  });
}

class _Blog implements BlogRepository {
  BlogPostPage listPage = const BlogPostPage(items: []);
  Future<BlogPostDetail?> Function(String, int)? detailer;
  bool failList = false;
  bool failComments = false;
  bool failComment = false;
  String createdCommentId = 'comment-new';
  final cursors = <String?>[];
  final pages = <int>[];
  final slugs = <String>[];
  final commentCalls = <Map<String, Object?>>[];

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
  @override
  Future<String> createBlogComment({
    required String postId,
    required String content,
    required String commandId,
    String? parentCommentId,
  }) async {
    commentCalls.add(<String, Object?>{
      'postId': postId,
      'content': content,
      'commandId': commandId,
      'parentCommentId': parentCommentId,
    });
    if (failComment) throw StateError('network');
    return createdCommentId;
  }
}
