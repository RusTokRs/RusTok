import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter_riverpod/flutter_riverpod.dart';

import 'repository.dart';

const _commentsPerPage = 20;
const _maxCommentsPage = 10000;

// Comment composer copy (verbatim Comments.composer-* / Blog-comments-*
// en.ftl keys; the Reply banner text is the web composer's literal span).
const _copyCommentTitle = 'Join the discussion';
const _copyCommentEditorLabel = 'Comment';
const _copyCommentHint = 'Write a useful, respectful comment.';
const _copyCommentSubmit = 'Submit comment';
const _copyCommentSubmitting = 'Submitting...';
const _copyCommentSuccess = 'Your comment was submitted for moderation.';
const _copyCommentSignInRequired = 'Sign in to publish a comment.';
const _copyCommentEmptyError = 'Enter a comment before publishing.';
const _copyCommentSubmitError = 'The comment could not be submitted.';
const _copyCommentReplyingTo = 'Replying to comment';
const _copyCommentReply = 'Reply';
const _copyCancel = 'Cancel';

class BlogScreen extends ConsumerStatefulWidget {
  const BlogScreen({super.key, required this.onOpenPost});
  final ValueChanged<String> onOpenPost;

  @override
  ConsumerState<BlogScreen> createState() => _BlogScreenState();
}

class _BlogScreenState extends ConsumerState<BlogScreen> {
  final _posts = <BlogPostSummary>[];
  final _seen = <String>{};
  final _cursors = <String>{};
  String? _cursor;
  bool _loading = true;
  bool _hasMore = true;
  bool _retryRefresh = false;
  int _request = 0;
  Object? _error;

  @override
  void initState() { super.initState(); _load(); }
  @override
  void dispose() { _request++; super.dispose(); }

  Future<void> _load({bool refresh = false}) async {
    final request = ++_request;
    final cursor = refresh ? null : _cursor;
    if (cursor != null) _cursors.add(cursor);
    setState(() { _loading = true; _error = null; _retryRefresh = refresh; });
    try {
      final page = await ref.read(blogRepositoryProvider).list(after: cursor);
      if (!mounted || request != _request) return;
      setState(() {
        if (refresh) { _posts.clear(); _seen.clear(); _cursors.clear(); _cursor = null; }
        for (final post in page.items) { if (_seen.add(post.id)) _posts.add(post); }
        final next = page.nextCursor;
        _hasMore = next != null && next.isNotEmpty && next != cursor && !_cursors.contains(next) && page.items.isNotEmpty;
        _cursor = _hasMore ? next : null;
        _retryRefresh = false;
      });
    } catch (error) {
      if (mounted && request == _request) setState(() { _error = error; _retryRefresh = refresh; });
    } finally {
      if (mounted && request == _request) setState(() => _loading = false);
    }
  }

  @override
  Widget build(BuildContext context) => RefreshIndicator(
    onRefresh: () => _load(refresh: true),
    child: ListView(physics: const AlwaysScrollableScrollPhysics(), padding: const EdgeInsets.all(16), children: [
      Text('Blog', style: Theme.of(context).textTheme.headlineMedium),
      const SizedBox(height: 12),
      if (_loading && _posts.isEmpty) const Center(child: CircularProgressIndicator()),
      if (_error != null) _BlogError(onRetry: () => _load(refresh: _retryRefresh)),
      if (!_loading && _error == null && _posts.isEmpty) const Text('No published articles yet.'),
      for (final post in _posts) Card(child: ListTile(title: Text(post.title),
        subtitle: Text(post.excerpt ?? post.categoryName ?? ''), trailing: const Icon(Icons.chevron_right),
        onTap: post.slug == null ? null : () => widget.onOpenPost(post.slug!))),
      if (_loading && _posts.isNotEmpty) const Center(child: CircularProgressIndicator()),
      if (!_loading && _error == null && _hasMore)
        TextButton(onPressed: _load, child: const Text('Load more')),
    ]),
  );
}

class BlogPostScreen extends ConsumerStatefulWidget {
  const BlogPostScreen({super.key, required this.slug, required this.onBack,
    required this.onCanonicalSlug});
  final String slug;
  final VoidCallback onBack;
  final ValueChanged<String> onCanonicalSlug;

  @override
  ConsumerState<BlogPostScreen> createState() => _BlogPostScreenState();
}

class _BlogPostScreenState extends ConsumerState<BlogPostScreen> {
  int _page = 1;
  int _request = 0;
  int? _failedCommentsPage;
  BlogPostDetail? _detail;
  final _comments = <BlogComment>[];
  final _commentIds = <String>{};
  bool _loading = true;
  bool _commentsLoading = false;
  bool _commentsExhausted = false;
  Object? _error;
  String? _commentsError;
  String? _redirectedSlug;

  // Comment composer state, ported from the Next CommentComposer: one
  // journal per screen, a single reply target and explicit error/success
  // copy instead of raw GraphQL messages.
  final _commentBody = TextEditingController();
  final _journal = BlogCommentSubmissionJournal();
  final _composerKey = GlobalKey(debugLabel: 'blog-comment-composer');
  String? _replyToId;
  bool _submitting = false;
  String? _commentError;
  bool _commentSuccess = false;

  @override
  void initState() { super.initState(); _load(); }
  @override
  void didUpdateWidget(BlogPostScreen oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.slug != widget.slug) {
      _request++;
      _page = 1; _failedCommentsPage = null; _detail = null; _comments.clear(); _commentIds.clear();
      _commentsExhausted = false; _commentsLoading = false; _commentsError = null; _redirectedSlug = null;
      _replyToId = null; _submitting = false; _commentError = null; _commentSuccess = false;
      _commentBody.clear();
      _load();
    }
  }
  @override
  void dispose() { _request++; _commentBody.dispose(); super.dispose(); }

  /// Mirrors the Next `canReplyToBlogComments`: only an available thread
  /// accepts new comments; read-only and degraded states never render the
  /// composer.
  bool _commentsReplyable(String availability) => availability == 'AVAILABLE';

  void _startReply(String commentId) {
    setState(() {
      _replyToId = commentId;
      _commentError = null;
      _commentSuccess = false;
    });
    WidgetsBinding.instance.addPostFrameCallback((_) {
      final composer = _composerKey.currentContext;
      if (composer != null) {
        Scrollable.ensureVisible(
          composer,
          duration: const Duration(milliseconds: 250),
          curve: Curves.easeOut,
        );
      }
    });
  }

  /// Submit order from the Next composer: session render, empty body,
  /// submission journal, then the request — each gate before any I/O.
  Future<void> _submitComment() async {
    if (_submitting) return;
    if (!ref.read(blogAuthenticatedProvider)) {
      setState(() { _commentError = _copyCommentSignInRequired; _commentSuccess = false; });
      return;
    }
    final content = _commentBody.text;
    final document = blogPlainTextDocument(content);
    if ((document['content'] as List<Object?>).isEmpty) {
      setState(() { _commentError = _copyCommentEmptyError; _commentSuccess = false; });
      return;
    }
    final detail = _detail;
    if (detail == null) return;
    final commandId = _journal.commandIdFor(
      '${detail.post.id}:${_replyToId ?? 'root'}',
      jsonEncode(document),
      blogNewCommandId,
    );
    if (commandId == null) {
      setState(() { _commentError = _copyCommentSubmitError; _commentSuccess = false; });
      return;
    }
    final parentCommentId = _replyToId;
    final request = ++_request;
    setState(() {
      _submitting = true;
      _commentError = null;
      _commentSuccess = false;
    });
    try {
      await ref.read(blogRepositoryProvider).createBlogComment(
        postId: detail.post.id,
        content: content,
        commandId: commandId,
        parentCommentId: parentCommentId,
      );
      if (!mounted || request != _request) return;
      _journal.acknowledge(commandId);
      setState(() {
        _submitting = false;
        _commentSuccess = true;
        _replyToId = null;
        _commentBody.clear();
      });
      // The Next composer refreshes the route after a successful submit.
      await _load();
    } catch (_) {
      if (!mounted || request != _request) return;
      setState(() {
        _submitting = false;
        _commentError = _copyCommentSubmitError;
        _commentSuccess = false;
      });
    }
  }

  Future<void> _load({int? commentsPage}) async {
    final slug = widget.slug;
    final page = commentsPage ?? 1;
    final request = ++_request;
    setState(() {
      if (commentsPage == null) { _loading = true; _error = null; }
      else { _commentsLoading = true; _commentsError = null; }
    });
    try {
      final detail = await ref.read(blogRepositoryProvider).post(slug, commentsPage: page);
      if (!mounted || request != _request || widget.slug != slug) return;
      if (detail == null) {
        setState(() {
          _detail = null; _comments.clear(); _commentIds.clear(); _page = 1; _commentsExhausted = false;
          _failedCommentsPage = null; _commentsError = null;
        });
        return;
      }
      setState(() {
        final reset = commentsPage == null || _detail == null || _detail!.post.id != detail.post.id;
        if (reset) { _comments.clear(); _commentIds.clear(); _commentsExhausted = false; }
        _detail = detail;
        _page = page;
        _failedCommentsPage = null;
        if (_commentsVisible(detail.commentsAvailability)) {
          var added = 0;
          for (final comment in detail.comments) { if (_commentIds.add(comment.id)) { _comments.add(comment); added++; } }
          if (commentsPage != null && commentsPage > 1 && added == 0) _commentsExhausted = true;
        } else { _comments.clear(); _commentIds.clear(); }
      });
      final canonical = detail.post.slug?.trim();
      if (canonical != null && canonical.isNotEmpty && canonical != slug && _redirectedSlug != slug) {
        _redirectedSlug = slug;
        WidgetsBinding.instance.addPostFrameCallback((_) {
          if (mounted && widget.slug == slug && widget.slug != canonical) widget.onCanonicalSlug(canonical);
        });
      }
    } catch (error) {
      if (mounted && request == _request) setState(() {
        if (commentsPage == null) _error = error;
        else { _commentsError = 'Comments are unavailable'; _failedCommentsPage = page; }
      });
    } finally {
      if (mounted && request == _request) setState(() {
        if (commentsPage == null) _loading = false; else _commentsLoading = false;
      });
    }
  }

  /// The composer box: the Next section renders the sign-in notice when the
  /// session gate is closed and the form otherwise, with the reply banner
  /// above the field.
  Widget _commentComposer(BuildContext context) {
    final authenticated = ref.watch(blogAuthenticatedProvider);
    return Container(
      key: _composerKey,
      padding: const EdgeInsets.all(16),
      decoration: BoxDecoration(
        border: Border.all(color: Theme.of(context).dividerColor),
        borderRadius: BorderRadius.circular(16),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Text(_copyCommentTitle, style: Theme.of(context).textTheme.titleMedium),
          if (!authenticated) ...[
            const SizedBox(height: 12),
            Text(
              _copyCommentSignInRequired,
              key: const Key('blog-comment-signin'),
              style: Theme.of(context).textTheme.bodyMedium,
            ),
          ] else ...[
            if (_replyToId != null) ...[
              const SizedBox(height: 12),
              Container(
                key: const Key('blog-comment-reply-banner'),
                padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 6),
                decoration: BoxDecoration(
                  color: Theme.of(context).colorScheme.surfaceContainerHighest,
                  borderRadius: BorderRadius.circular(8),
                ),
                child: Row(
                  children: [
                    const Expanded(child: Text(_copyCommentReplyingTo)),
                    TextButton(
                      onPressed: () => setState(() => _replyToId = null),
                      child: const Text(_copyCancel),
                    ),
                  ],
                ),
              ),
            ],
            const SizedBox(height: 12),
            Text(
              _copyCommentEditorLabel,
              key: const Key('blog-comment-label'),
              style: Theme.of(context)
                  .textTheme
                  .labelSmall
                  ?.copyWith(letterSpacing: 2),
            ),
            const SizedBox(height: 8),
            TextField(
              key: const Key('blog-comment-body'),
              controller: _commentBody,
              maxLines: 6,
              minLines: 3,
              onChanged: (_) {
                if (_commentError != null) setState(() => _commentError = null);
              },
              decoration: const InputDecoration(border: OutlineInputBorder()),
            ),
            const SizedBox(height: 8),
            Text(
              _copyCommentHint,
              key: const Key('blog-comment-hint'),
              style: Theme.of(context).textTheme.bodySmall,
            ),
            if (_commentError != null) ...[
              const SizedBox(height: 8),
              Text(
                _commentError!,
                key: const Key('blog-comment-error'),
                style: Theme.of(context)
                    .textTheme
                    .bodyMedium
                    ?.copyWith(color: Theme.of(context).colorScheme.error),
              ),
            ],
            if (_commentSuccess) ...[
              const SizedBox(height: 8),
              Text(
                _copyCommentSuccess,
                key: const Key('blog-comment-success'),
                style: Theme.of(context).textTheme.bodyMedium,
              ),
            ],
            const SizedBox(height: 12),
            FilledButton(
              key: const Key('blog-comment-submit'),
              onPressed: _submitting ? null : _submitComment,
              child: Text(_submitting ? _copyCommentSubmitting : _copyCommentSubmit),
            ),
          ],
        ],
      ),
    );
  }

  bool _commentsVisible(String availability) => availability == 'AVAILABLE' || availability == 'READ_ONLY';

  @override
  Widget build(BuildContext context) {
    if (_loading && _detail == null) return const Center(child: CircularProgressIndicator());
    if (_error != null && _detail == null) return _BlogError(onRetry: _load, onBack: widget.onBack);
    final detail = _detail;
    if (detail == null) return Center(child: Column(mainAxisSize: MainAxisSize.min,
      children: [const Text('Article not found'), TextButton(onPressed: widget.onBack, child: const Text('Back to blog'))]));
    final visible = _commentsVisible(detail.commentsAvailability);
    final disabled = detail.commentsAvailability == 'DISABLED';
    final degraded = detail.commentsAvailability == 'UNAVAILABLE' || detail.commentsAvailability == 'TIMEOUT';
    return ListView(padding: const EdgeInsets.all(16), children: [
      TextButton(onPressed: widget.onBack, child: const Text('Back to blog')),
      Text(detail.post.title, style: Theme.of(context).textTheme.headlineMedium),
      if (detail.post.categoryName != null) Text(detail.post.categoryName!),
      const SizedBox(height: 16), SelectableText(detail.content), const SizedBox(height: 24),
      if (!disabled) ...[
        Text(visible ? 'Comments (${detail.commentTotal})' : 'Comments', style: Theme.of(context).textTheme.titleLarge),
        if (detail.commentsAvailability == 'READ_ONLY') const Text('Comments are read-only.'),
        if (detail.commentsAvailability == 'UNAVAILABLE') const Text('Comments are temporarily unavailable.'),
        if (detail.commentsAvailability == 'TIMEOUT') const Text('Comments timed out. Try again.'),
        if (_commentsReplyable(detail.commentsAvailability)) ...[
          const SizedBox(height: 12),
          _commentComposer(context),
        ],
        if (visible) for (final comment in _comments) Card(child: ListTile(
          title: Text(comment.content),
          trailing: _commentsReplyable(detail.commentsAvailability)
              ? TextButton(
                  key: Key('blog-comment-reply-${comment.id}'),
                  onPressed: () => _startReply(comment.id),
                  child: const Text(_copyCommentReply),
                )
              : null,
        )),
        if (_commentsLoading) const Center(child: CircularProgressIndicator()),
        if (_commentsError != null) Column(children: [Text(_commentsError!),
          TextButton(onPressed: () => _load(commentsPage: _failedCommentsPage ?? _page), child: const Text('Retry comments'))]),
        if (degraded && !_commentsLoading && _commentsError == null)
          TextButton(onPressed: () => _load(commentsPage: _page), child: const Text('Retry comments')),
        if (visible && !_commentsLoading && _commentsError == null && !_commentsExhausted &&
            _page < _maxCommentsPage && _page * _commentsPerPage < detail.commentTotal)
          TextButton(onPressed: () => _load(commentsPage: _page + 1), child: const Text('More comments')),
      ],
    ]);
  }
}

class _BlogError extends StatelessWidget {
  const _BlogError({required this.onRetry, this.onBack});
  final VoidCallback onRetry;
  final VoidCallback? onBack;
  @override
  Widget build(BuildContext context) => Center(child: Column(mainAxisSize: MainAxisSize.min,
    children: [const Text('Blog is unavailable'), TextButton(onPressed: onRetry, child: const Text('Retry')),
      if (onBack != null) TextButton(onPressed: onBack, child: const Text('Back to blog'))]));
}
