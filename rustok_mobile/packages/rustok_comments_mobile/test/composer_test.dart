import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:rustok_comments_mobile/rustok_comments_mobile.dart';

void main() {
  Future<void> mount(
    WidgetTester tester, {
    required bool authenticated,
    required Future<void> Function(CommentSubmission submission) onSubmit,
    String? replyTo,
    VoidCallback? onCancelReply,
  }) async {
    await tester.pumpWidget(MaterialApp(
      home: Scaffold(
        body: CommentComposer(
          authenticated: authenticated,
          scopeKey: 'post:root',
          replyTo: replyTo,
          onCancelReply: onCancelReply,
          onSubmit: onSubmit,
        ),
      ),
    ));
    await tester.pumpAndSettle();
  }

  testWidgets('a guest sees the sign-in notice instead of the form', (tester) async {
    final submissions = <CommentSubmission>[];
    await mount(tester, authenticated: false, onSubmit: (submission) async {
      submissions.add(submission);
    });

    expect(find.byKey(const Key('comment-composer')), findsOneWidget);
    expect(find.text(commentComposerSignInRequired), findsOneWidget);
    expect(find.byKey(const Key('comment-body')), findsNothing);
    expect(find.byKey(const Key('comment-submit')), findsNothing);
    expect(submissions, isEmpty);
  });

  testWidgets('an empty body is gated before the owner command runs', (tester) async {
    final submissions = <CommentSubmission>[];
    await mount(tester, authenticated: true, onSubmit: (submission) async {
      submissions.add(submission);
    });

    await tester.tap(find.byKey(const Key('comment-submit')));
    await tester.pump();

    expect(find.text(commentComposerEmptyError), findsOneWidget);
    expect(submissions, isEmpty);
  });

  testWidgets('a successful submit confirms, clears the draft and reuses identity on retry', (tester) async {
    final submissions = <CommentSubmission>[];
    var fail = true;
    await mount(tester, authenticated: true, onSubmit: (submission) async {
      submissions.add(submission);
      if (fail) throw StateError('network');
    });

    await tester.enterText(find.byKey(const Key('comment-body')), 'First line\nsecond line');
    await tester.tap(find.byKey(const Key('comment-submit')));
    await tester.pumpAndSettle();

    expect(find.text(commentComposerSubmitError), findsOneWidget);
    expect(submissions, hasLength(1));
    expect(submissions.single.plainText, 'First line\nsecond line');
    expect(submissions.single.commandId, isNotEmpty);

    // The same draft retried after a failure keeps its submission identity.
    fail = false;
    await tester.tap(find.byKey(const Key('comment-submit')));
    await tester.pumpAndSettle();

    expect(submissions, hasLength(2));
    expect(submissions[1].commandId, submissions[0].commandId);
    expect(find.text(commentComposerSuccess), findsOneWidget);
    expect(find.text(commentComposerSubmitError), findsNothing);
    expect(
      tester.widget<TextField>(find.byKey(const Key('comment-body'))).controller!.text,
      isEmpty,
    );
  });

  testWidgets('a reply target renders the banner and cancels through the owner callback', (tester) async {
    var cancelled = false;
    await mount(
      tester,
      authenticated: true,
      replyTo: 'comment-1',
      onCancelReply: () => cancelled = true,
      onSubmit: (_) async {},
    );

    expect(find.byKey(const Key('comment-reply-banner')), findsOneWidget);
    expect(find.text(commentComposerReplyingTo), findsOneWidget);
    await tester.tap(find.text(commentComposerCancel));
    expect(cancelled, isTrue);

    // A changed scope drops the previous visible result state.
    await mount(tester, authenticated: true, onSubmit: (_) async {});
    expect(find.byKey(const Key('comment-reply-banner')), findsNothing);
  });
}
