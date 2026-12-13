# Digital Keys workspace

This Leptos package lists individual inventory units and receives stock from
manual input or CSV, XLSX and XML files through the Digital Keys operator API.
The owner supplies effective workspace capabilities on entry, window focus and
refresh. Invoice review and confirmation use its REST API. The route language
selects menu labels, dates and localized text for Accounting documents.
Opening it loads posted Accounting documents through the owner GraphQL
contract. With Flex enabled, operators can edit document annotations. Stock
posting uses the Digital Keys operator API. The [operator guide](../docs/README.md)
describes the workflow and permissions. The [FFA contract](../../../../docs/UI/module-package-architecture.md)
governs host registration.
