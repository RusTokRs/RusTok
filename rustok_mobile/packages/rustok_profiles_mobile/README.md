# rustok_profiles_mobile

Flutter module package for the `rustok-profiles` storefront domain: public
profile lookup by handle and the follow/unfollow relation.

## Contract

- `profileByHandle` — public profile; `null` means the profile is not visible
  on this tenant (absent, hidden or privacy-restricted; the server does not
  reveal which). The package never infers hidden profiles from errors.
- `me { id }` — resolves the viewer for self-profile detection; an explicitly
  unauthenticated response maps to a guest (`null`), every other failure keeps
  the profile visible and marks the follow controls unavailable.
- `followState` / `followUser` / `unfollowUser` — optimistic concurrency with
  `expectedRevision` (positive i64 string) and one fresh idempotency key per
  press (`follow-<userId>-<micros>`). Follow failures run the storefront web
  recovery: refresh the relation, then report
  `The follow state changed elsewhere. We refreshed it; try again.`
- Wire visibility: `PUBLIC | AUTHENTICATED | FOLLOWERS_ONLY | PRIVATE` —
  anything else fails closed as a malformed response.

## Screens

- `ProfilesScreen` — handle search (the host owns navigation).
- `ProfileScreen(handle, onBack, onSignIn?)` — profile detail with avatar
  initials fallback, visibility, interests and the follow lifecycle
  (`This is your profile.` / `Sign in to follow this profile.` /
  `Follow controls are temporarily unavailable.`).

## Tests

`flutter test` — repository parsing/validation/wire documents and widget tests
for both screens (guest, self, follow recovery, load failures).

The host must override `profilesRepositoryProvider` before building either
screen.
