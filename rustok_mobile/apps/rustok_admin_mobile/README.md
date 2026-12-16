# RusTok Admin Mobile

Flutter host for business/operator mobile surfaces. It does not provide module toggles, migrations, engine recovery or other system DevOps controls; those remain on desktop/agent surfaces per ADR `2026-11-12-mobile-admin-business-operator-boundary.md`.

## Responsibilities

- Own routing, authenticated bootstrap, secure tenant-scoped sessions and shared GraphQL transport.
- Provide sign-in and sign-out; validate the authenticated user and current tenant before mounting operator features. Sign-in uses a public client; an explicit unauthenticated bootstrap discards only the matching local session and returns to sign-in. HTTP 401 on the authenticated probe forces one revisioned refresh and retries the read with the recovered bearer; a second rejection clears only that effective session. Mixed/unknown probe errors stay retryable without clearing the session. The host schedules refresh at access-token expiry. Confirmed logout retries only local cleanup if storage fails; an unconfirmed refresh offers explicit reauthentication rather than retrying a pinned claim.
- Mount business order list/detail from `rustok_order_mobile` at `/orders` and `/orders/:id`, and the operator notification inbox/group from `rustok_notifications_mobile` at `/notifications`, `/notifications/:groupKey` and the generated `/modules/notifications` registry paths. Home tiles resolve through the single `operatorModulePaths` map; generated registry links exist for supported business modules only. Notification open routes are host-validated: only `/orders/...` and `/notifications/...` resolve, every other owner route fails closed with an explicit message.
- Consume server GraphQL operations from `apps/server`; no Flutter-only API or package-local transport conventions.

## Entry points

- `lib/main.dart` — app and router provider bootstrap.
- `lib/app_shell/auth_bootstrap.dart` — secure session, refresh and GraphQL providers; current user/tenant probe; order and notification repository wiring.
- `lib/app_shell/app_shell_page.dart` — authenticated shell and sign-out.
- `lib/routes/app_router.dart` — business order and notification route registration, operator module path map and module filtering.
- `lib/registry/mobile_manifest.g.dart` — generated admin registry (not all entries are mounted on mobile).

## Runtime defines

- `RUSTOK_SERVER_BASE_URL` — backend base URL; defaults to `http://localhost:8080` for local use.
- `RUSTOK_TENANT_SLUG` — tenant slug; defaults to `default`.
- `RUSTOK_LOCALE` — effective locale; defaults to `en`.

## Documentation

- [Platform docs](../../../docs/index.md)
- [UI contracts](../../../docs/UI/README.md)
- [Flutter plan](../../../docs/research/flutter.md)
