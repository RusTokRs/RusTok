import 'package:flutter_test/flutter_test.dart';
import 'package:rustok_comments_mobile/rustok_comments_mobile.dart';

void main() {
  test('plainTextCommentDocument follows the from_plain_text port', () {
    expect(
      plainTextCommentDocument('First line\nsecond line\n\nSecond block'),
      <String, Object?>{
        'type': 'doc',
        'content': <Map<String, Object?>>[
          <String, Object?>{
            'type': 'paragraph',
            'content': <Map<String, Object?>>[
              <String, Object?>{'type': 'text', 'text': 'First line second line'},
            ],
          },
          <String, Object?>{
            'type': 'paragraph',
            'content': <Map<String, Object?>>[
              <String, Object?>{'type': 'text', 'text': 'Second block'},
            ],
          },
        ],
      },
    );
    expect(commentDocumentHasContent(plainTextCommentDocument('  \n \n')), isFalse);
    expect(commentDocumentHasContent(plainTextCommentDocument('text')), isTrue);
  });

  test('newCommentCommandId is a version-4 UUID', () {
    final id = newCommentCommandId();
    expect(
      id,
      matches(RegExp(
        r'^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$',
      )),
    );
    expect(newCommentCommandId(), isNot(id));
  });

  test('the submission journal reuses ids until acknowledged', () {
    final journal = CommentSubmissionJournal();
    final allocated = <String>[];
    String allocate() {
      final id = 'command-${allocated.length}';
      allocated.add(id);
      return id;
    }

    final first = journal.commandIdFor('post:root', 'fingerprint-a', allocate);
    final repeated = journal.commandIdFor('post:root', 'fingerprint-a', allocate);
    expect(first, repeated);
    expect(allocated, hasLength(1));
    // A different payload or scope allocates a fresh identity.
    expect(journal.commandIdFor('post:root', 'fingerprint-b', allocate), isNot(first));
    expect(journal.commandIdFor('post:comment-1', 'fingerprint-a', allocate), isNot(first));

    journal.acknowledge(first!);
    expect(journal.commandIdFor('post:root', 'fingerprint-a', allocate), isNot(first));
    expect(allocated, hasLength(4));
  });

  test('a full journal refuses a new submission after 32 entries', () {
    final journal = CommentSubmissionJournal();
    var counter = 0;
    for (var i = 0; i < 32; i++) {
      expect(journal.commandIdFor('scope', 'fingerprint-$i', () => 'id-${counter++}'), isNotNull);
    }
    expect(journal.commandIdFor('scope', 'overflow', () => 'id-overflow'), isNull);
  });
}
