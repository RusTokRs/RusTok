import 'dart:async';

import 'package:rustok_auth_mobile/rustok_auth_mobile.dart';

class MemoryStorefrontStorage implements SecureSessionStorage {
  final values = <String, String>{};
  final reads = <String>[];
  final writes = <String>[];
  bool failRead = false;
  bool failWrite = false;
  bool failDelete = false;
  final gates = <String, Completer<void>>{};

  @override
  Future<String?> read(String key) async {
    reads.add(key);
    final gate = gates[key];
    if (gate != null) await gate.future;
    if (failRead) throw StateError('read failed');
    return values[key];
  }

  @override
  Future<void> write(String key, String value) async {
    if (failWrite) throw StateError('write failed');
    writes.add(key);
    values[key] = value;
  }

  @override
  Future<void> delete(String key) async {
    if (failDelete) throw StateError('delete failed');
    values.remove(key);
  }
}
