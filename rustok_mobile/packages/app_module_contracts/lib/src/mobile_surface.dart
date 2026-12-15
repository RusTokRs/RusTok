/// A module-owned render function mounted by a host; the contract stays
/// framework-neutral so it can also be checked without Flutter.
class MobileSurface<T> {
  const MobileSurface({required this.build});

  final T Function(MobileSurfaceRoute route) build;
}

class MobileSurfaceRoute {
  const MobileSurfaceRoute({
    this.pathParameters = const <String, String>{},
    this.queryParameters = const <String, String>{},
  });

  final Map<String, String> pathParameters;
  final Map<String, String> queryParameters;
}

/// Hosts provide the known package registrations; the generated manifest is
/// discovery/metadata, never a grant to execute code or a UI implementation.
class MobileSurfaceRegistry<T> {
  const MobileSurfaceRegistry(this.surfaces);

  final Map<String, MobileSurface<T>> surfaces;

  MobileSurface<T>? resolve(String moduleKey) => surfaces[moduleKey];
}
