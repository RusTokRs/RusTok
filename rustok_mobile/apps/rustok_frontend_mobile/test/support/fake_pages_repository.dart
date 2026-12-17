import 'package:rustok_pages_mobile/rustok_pages_mobile.dart';

/// Deterministic pages repository for router tests: the home read reports
/// absence (the built-in home stays) and page reads never hit the network.
class _AbsentPagesRepository implements PagesRepository {
  const _AbsentPagesRepository();

  @override
  Future<PublishedPage?> page(String slug) async => null;

  @override
  Future<PublishedHomePage?> home() async => null;

  @override
  Future<PublishedLanding?> sectionHome(String section) async => null;
}

const absentPagesRepository = _AbsentPagesRepository();
