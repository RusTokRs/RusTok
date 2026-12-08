# @rustok/events-admin

Next.js admin UI package for platform event stream monitoring, outbox inspection, and profile management.

The selector offers **Outbox** and **Iggy**. Saving Iggy requires an initialized
PostgreSQL event journal and a ready bundled or external connection in the
Iggy Connector panel. A transition takes effect after a controlled restart.

## Responsibilities

- Exposes the event infrastructure dashboard and delivery profile configuration workspace for `apps/next-admin`.
- Communicates directly with the RusToK GraphQL API via typed queries (`eventsStatus`, `eventDeliveryConfiguration`) and mutations (`updateEventDeliveryConfiguration`).
- Shows the admitted delivery route independently of the desired profile. SQL Outbox queue counters appear only with an active SQL relay.
- Provides diagnostic metrics for pending outbox events, dead-letter queue (DLQ) backlog, and available stream transports.
- Enforces the connector and journal prerequisites before saving the `iggy` profile.
- Registers navigation items under Infrastructure with admin role access guards.
