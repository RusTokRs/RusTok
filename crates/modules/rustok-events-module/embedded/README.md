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
