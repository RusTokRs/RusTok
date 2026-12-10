# Digital Keys workspace

This Leptos package lists individual inventory units and receives stock from
manual input or CSV, XLSX and XML files through the Digital Keys operator API.
The optional Accounting section uses the host's tenant module availability.
Opening it loads posted Accounting documents and their Flex annotations
through the owners' GraphQL contracts. The [operator guide](../docs/README.md)
describes the workflow and permissions. The [FFA contract](../../../../docs/UI/module-package-architecture.md)
governs host registration.
