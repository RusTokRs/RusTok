import 'dart:convert';

import 'package:flutter/material.dart';

import 'submission_identity.dart';

/// Copy owned by the Comments storefront surface (the `Comments.composer`
/// catalog on web). Kept as constants so the module does not depend on a host
/// locale fallback chain.
const commentComposerTitle = 'Join the discussion';
const commentComposerEditorLabel = 'Comment';
const commentComposerHint = 'Write a useful, respectful comment.';
const commentComposerSubmit = 'Submit comment';
const commentComposerSubmitting = 'Submitting...';
const commentComposerSuccess = 'Your comment was submitted for moderation.';
const commentComposerSignInRequired = 'Sign in to publish a comment.';
const commentComposerEmptyError = 'Enter a comment before publishing.';
const commentComposerSubmitError = 'The comment could not be submitted.';
const commentComposerReplyingTo = 'Replying to comment';
const commentComposerReply = 'Reply';
const commentComposerCancel = 'Cancel';

/// One admitted comment write.
///
/// The composer owns the plain-text admission and the submission identity; the
/// consuming owner turns this value into its own target-bound command.
class CommentSubmission {
  const CommentSubmission({
    required this.scopeKey,
    required this.plainText,
    required this.document,
    required this.commandId,
  });

  /// Owner-scoped target identity (for example `<post-id>:<parent-or-root>`).
  final String scopeKey;

  /// The submitted draft exactly as typed.
  final String plainText;

  /// The admitted `from_plain_text` document sent to the owner command.
  final Map<String, Object?> document;

  /// Stable submission identity reused while the same draft is unresolved.
  final String commandId;
}

/// Comments-owned storefront composer.
///
/// The widget renders the sign-in notice for a guest instead of the form, gates
/// the empty body and a full submission journal before any I/O, and reports the
/// owner-facing result copy. It never performs the request itself.
class CommentComposer extends StatefulWidget {
  const CommentComposer({
    super.key,
    required this.authenticated,
    required this.scopeKey,
    required this.onSubmit,
    this.replyTo,
    this.onCancelReply,
  });

  /// Host-provided session state for the storefront surface.
  final bool authenticated;

  /// Owner-scoped target identity; changes reset the visible result state.
  final String scopeKey;

  /// Target-bound command implemented by the consuming owner.
  final Future<void> Function(CommentSubmission submission) onSubmit;

  /// Comment id currently being answered, or `null` for a top-level comment.
  final String? replyTo;

  /// Clears the reply target from the consuming surface.
  final VoidCallback? onCancelReply;

  @override
  State<CommentComposer> createState() => _CommentComposerState();
}

class _CommentComposerState extends State<CommentComposer> {
  final _body = TextEditingController();
  final _journal = CommentSubmissionJournal();
  bool _submitting = false;
  bool _success = false;
  String? _error;

  @override
  void didUpdateWidget(CommentComposer oldWidget) {
    super.didUpdateWidget(oldWidget);
    // A new reply target invalidates the pending error, but the owner-facing
    // success confirmation survives the reply target being cleared after a
    // successful submit.
    if (oldWidget.scopeKey != widget.scopeKey) {
      _error = null;
    }
  }

  @override
  void dispose() {
    _body.dispose();
    super.dispose();
  }

  /// Submit order from the Next composer: session gate, empty body,
  /// submission journal, then the owner command — each gate before any I/O.
  Future<void> _submit() async {
    if (_submitting) return;
    if (!widget.authenticated) {
      setState(() {
        _error = commentComposerSignInRequired;
        _success = false;
      });
      return;
    }
    final plainText = _body.text;
    final document = plainTextCommentDocument(plainText);
    if (!commentDocumentHasContent(document)) {
      setState(() {
        _error = commentComposerEmptyError;
        _success = false;
      });
      return;
    }
    final commandId = _journal.commandIdFor(
      widget.scopeKey,
      jsonEncode(document),
      newCommentCommandId,
    );
    if (commandId == null) {
      setState(() {
        _error = commentComposerSubmitError;
        _success = false;
      });
      return;
    }
    setState(() {
      _submitting = true;
      _error = null;
      _success = false;
    });
    try {
      await widget.onSubmit(CommentSubmission(
        scopeKey: widget.scopeKey,
        plainText: plainText,
        document: document,
        commandId: commandId,
      ));
      if (!mounted) return;
      _journal.acknowledge(commandId);
      setState(() {
        _submitting = false;
        _success = true;
        _body.clear();
      });
    } catch (_) {
      if (!mounted) return;
      setState(() {
        _submitting = false;
        _error = commentComposerSubmitError;
        _success = false;
      });
    }
  }

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    return Container(
      key: const Key('comment-composer'),
      padding: const EdgeInsets.all(16),
      decoration: BoxDecoration(
        border: Border.all(color: theme.dividerColor),
        borderRadius: BorderRadius.circular(16),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Text(commentComposerTitle, style: theme.textTheme.titleMedium),
          if (!widget.authenticated) ...[
            const SizedBox(height: 12),
            Text(
              commentComposerSignInRequired,
              key: const Key('comment-signin'),
              style: theme.textTheme.bodyMedium,
            ),
          ] else ...[
            if (widget.replyTo != null) ...[
              const SizedBox(height: 12),
              Container(
                key: const Key('comment-reply-banner'),
                padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 6),
                decoration: BoxDecoration(
                  color: theme.colorScheme.surfaceContainerHighest,
                  borderRadius: BorderRadius.circular(8),
                ),
                child: Row(
                  children: [
                    const Expanded(child: Text(commentComposerReplyingTo)),
                    if (widget.onCancelReply != null)
                      TextButton(
                        onPressed: widget.onCancelReply,
                        child: const Text(commentComposerCancel),
                      ),
                  ],
                ),
              ),
            ],
            const SizedBox(height: 12),
            Text(
              commentComposerEditorLabel,
              key: const Key('comment-label'),
              style: theme.textTheme.labelSmall?.copyWith(letterSpacing: 2),
            ),
            const SizedBox(height: 8),
            TextField(
              key: const Key('comment-body'),
              controller: _body,
              maxLines: 6,
              minLines: 3,
              onChanged: (_) {
                if (_error != null || _success) {
                  setState(() {
                    _error = null;
                    _success = false;
                  });
                }
              },
              decoration: const InputDecoration(border: OutlineInputBorder()),
            ),
            const SizedBox(height: 8),
            Text(
              commentComposerHint,
              key: const Key('comment-hint'),
              style: theme.textTheme.bodySmall,
            ),
            if (_error != null) ...[
              const SizedBox(height: 8),
              Text(
                _error!,
                key: const Key('comment-error'),
                style: theme.textTheme.bodyMedium?.copyWith(color: theme.colorScheme.error),
              ),
            ],
            if (_success) ...[
              const SizedBox(height: 8),
              Text(
                commentComposerSuccess,
                key: const Key('comment-success'),
                style: theme.textTheme.bodyMedium,
              ),
            ],
            const SizedBox(height: 12),
            FilledButton(
              key: const Key('comment-submit'),
              onPressed: _submitting ? null : _submit,
              child: Text(_submitting ? commentComposerSubmitting : commentComposerSubmit),
            ),
          ],
        ],
      ),
    );
  }
}
