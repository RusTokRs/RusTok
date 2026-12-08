# Email Admin (Leptos)

This package owns the Email delivery settings screen and copy. The Email
manifest registers its menu at `/modules/email`; the host does not maintain
a separate menu item. Next.js uses the sibling Email package.

The native adapter admits the authenticated actor and tenant, then calls the
Platform Settings owner through the Email settings port. GraphQL uses the
same owner's settings category. Both return redacted settings and use the
owner's revision check when saving. The form keeps unrelated settings and
uses the returned snapshot after a successful write.
