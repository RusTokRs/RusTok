# rustok-ai-media-connector

The Optional native connector saves AI-generated image bytes and localized
metadata through the embedded Media owner. AI and Media do not depend on
this crate or on each other.

The connector contributes only an AI image sink factory. It has no database
tables, migrations, UI, HTTP surface, or standalone process. Its package
contract declares both owners; the reviewed composition derives its build
membership from their selection.

Before asking its image provider to generate anything, AI requires an admitted
sink. The connector checks the tenant's effective AI, Media and connector
decisions and the caller's Media create/update permissions, and checks them
again before saving. The shipped profiles default the connector on, not Media:
enabling Media makes the connector available if AI is present, and disabling
Media makes it unavailable without altering its tenant override. An explicit
connector opt-out survives an owner off/on cycle. This does not start inference.
Media
validates bytes and owns the asset, storage object, localization and journal;
the connector does not write owner tables.

## Known Limitations / Pending Implementation

- This capability uses embedded Media only. It has no remote transport and
  does not consume deployment providers for other Media capabilities.
- Tenant-module checks do not hold a lock across inference. If availability
  changes during an accepted provider call, save can fail. The connector does
  not retry inference or delete previously saved images.
- Source composition is not live activation. The existing additive native
  installer gate still does not admit newly added AI or Media owners. Rollout
  and in-flight generation during module retirement are not verified here.

See [the owner contract](./CRATE_API.md) and [implementation plan](./docs/implementation-plan.md).
