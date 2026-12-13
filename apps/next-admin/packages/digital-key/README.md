# Digital Keys workspace

The Next.js workspace lists individual inventory units by pool or SKU and
receives stock from manual input or CSV, XLSX and XML files. The authenticated
admin gateway forwards workspace permissions, inventory, import, sample download,
invoice review, confirmed approval or rejection and stock posting
requests to the Digital Keys owner. With Accounting enabled, the journal reads posted movements
through the Accounting GraphQL contract. Flex adds optional document
annotations, including per-language text. On window focus and refresh,
the workspace rechecks module and role changes. The Leptos package uses
the same owner APIs. See the [operator guide](../../../../crates/modules/rustok-digital-key/docs/README.md).
