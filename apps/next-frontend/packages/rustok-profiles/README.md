# @rustok/profiles-frontend

Storefront user profile package for the `rustok-profiles` module (`crates/modules/rustok-profiles`) in the Next.js storefront (`apps/next-frontend`).

## Responsibilities

- Renders public storefront user profiles (`/profiles/[handle]`) with profile avatar, banner, bio, interests/tags, and visibility.
- Manages user follow / unfollow state with optimistic concurrency control (`expectedRevision`) and idempotency keys.
- Automatic recovery on concurrency revision conflict.
- Provides fallback profile initials calculation (`getProfileInitials`) supporting multi-word names, Cyrillic, and handle fallback.
- Disables follow controls for unauthenticated viewers and viewer's own profile (`isSelf`).

## Architecture & Integration

- Fluid Frontend Architecture (FFA) client components (`ProfilesView`, `ProfilePanel`, `ProfileAvatar`, `ProfileBanner`).
- Typed GraphQL documents: `PROFILE_QUERY`, `FOLLOW_STATE_QUERY`, `FOLLOW_MUTATION`, `UNFOLLOW_MUTATION`.

## Verification

Run scoped tests:
```bash
npm --prefix apps/next-frontend run test:profiles
```

Run host type check:
```bash
npm run typecheck:next-frontend
```


## Preferred profile language

Next mounts `ProfileLocaleForm` in the account page for an authenticated
account with a Profiles record. A server action reads the current bearer on
every submit, checks the current tenant and owner with `meProfile`, and sends
`updateMyProfileLocale` through the canonical storefront GraphQL executor.
The bearer never becomes a form prop. Blank input clears the preference; the
owner-returned canonical value is displayed only after confirmation. The
setting does not replace the interface locale or add avatar editing.

The account page also mounts the avatar picker for a provisioned Profile.
It lists only the viewer's newest 50 ready Media uploads and saves or removes
the avatar via the same server-held bearer and owner recheck. The write omits
the banner field and never accepts a URL or file bytes. A separate server
action uploads PNG, JPEG or WebP up to 512 KiB through Media for users with
create permission; the uploaded image is selected but not applied.
