import 'dart:convert';
import 'dart:math';

/// Ports the owner's `RichTextDocument::from_plain_text`: one paragraph per
/// blank-line separated block, lines trimmed and joined with a single space,
/// empty blocks dropped. The result stays inside the `comment` profile the
/// consuming owner's write command enforces.
Map<String, Object?> plainTextCommentDocument(String text) {
  final paragraphs = <Map<String, Object?>>[];
  for (final block in text.split('\n\n')) {
    final lines = <String>[];
    for (final line in block.split('\n')) {
      final trimmed = line.trim();
      if (trimmed.isNotEmpty) lines.add(trimmed);
    }
    if (lines.isEmpty) continue;
    paragraphs.add(<String, Object?>{
      'type': 'paragraph',
      'content': <Map<String, Object?>>[
        <String, Object?>{'type': 'text', 'text': lines.join(' ')},
      ],
    });
  }
  return <String, Object?>{'type': 'doc', 'content': paragraphs};
}

/// Whether [document] carries at least one admitted block.
bool commentDocumentHasContent(Map<String, Object?> document) {
  final content = document['content'];
  return content is List<Object?> && content.isNotEmpty;
}

/// RFC 4122 version-4 UUID built from `Random.secure()` — the Dart stand-in
/// for the Next composer's `crypto.randomUUID()` command id.
String newCommentCommandId() {
  final random = Random.secure();
  final bytes = List<int>.generate(16, (_) => random.nextInt(256));
  bytes[6] = (bytes[6] & 0x0f) | 0x40;
  bytes[8] = (bytes[8] & 0x3f) | 0x80;
  final hex = bytes.map((byte) => byte.toRadixString(16).padLeft(2, '0')).join();
  return '${hex.substring(0, 8)}-${hex.substring(8, 12)}-${hex.substring(12, 16)}'
      '-${hex.substring(16, 20)}-${hex.substring(20)}';
}

/// Ports the Next `CommentSubmissionJournal`: the same (scope, payload)
/// reuses its command id until acknowledged, so a repeated tap with the same
/// content never creates a second comment; the journal holds at most 32
/// entries and a full journal fails the submission instead of evicting an
/// uncertain write.
class CommentSubmissionJournal {
  final Map<String, String> _entries = <String, String>{};

  String? commandIdFor(
    String scope,
    String payloadFingerprint,
    String Function() allocate,
  ) {
    final key = jsonEncode(<Object?>[scope, payloadFingerprint]);
    final existing = _entries[key];
    if (existing != null) return existing;
    if (_entries.length >= 32) return null;
    final commandId = allocate();
    _entries[key] = commandId;
    return commandId;
  }

  void acknowledge(String commandId) {
    _entries.removeWhere((_, id) => id == commandId);
  }
}
