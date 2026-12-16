/// Comments-owned storefront authoring UI for the RusTok Flutter clients.
///
/// Mirrors `@rustok/comments-frontend`: the composer owns the draft, the
/// plain-text admission, the busy/result copy and the submission identity. A
/// consuming owner (Blog first) supplies an exact owner-bound async submit
/// callback and renders its own thread list; the composer never accepts a
/// target type, a tenant identity, a GraphQL client or a locale fallback.
library rustok_comments_mobile;

export 'src/composer.dart';
export 'src/submission_identity.dart';
