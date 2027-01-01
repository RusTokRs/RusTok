# rustok-events-embedded

Events-owned native publisher selection for standalone services and owner
transactions sharing the Events database. This is a support package, not an
installable module or worker. All wire contracts stay in `rustok-events` and
publisher/writer interfaces in Core. The same canonical database resolver
selects the bound Iggy journal or the admitted Outbox; an unavailable or
uncompiled profile fails closed. No second SQL connection is opened inside an
owner transaction. Feature selection explicitly opts into Outbox and/or Iggy.

The Events runtime re-exports these same functions and retains deployment
profile approval, installed-module checks, workers and connector settings.
Product and Modules consume only this native publisher support, not the
Events module runtime. No public wire protocol or deployment profile changes.

## Native consumer and offline evidence

The `iggy-consumer` feature exposes the same sealed delivery and poison types,
retry policy, cursor admission/close checks, and the selected portable
neutral receipt protocol used by Events host consumers. All connector receipt, inspection, reconciliation and owner guard dependencies use defining public ports; the native connector is a dev-only explicit fixture dependency. The `profile-read` feature exposes persisted profile
reads. The read-only offline observer and owner settlement traits become
available when both features are selected. The Events owner wraps this same
observer for global journal transition, release and retirement authority;
participants cannot mutate the deployment profile through the native observer.
Host worker compilation flags are forwarded only by the Events runtime, not
by a consumer selecting a native capability.
