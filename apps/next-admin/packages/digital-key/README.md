# Digital Keys workspace

The Next.js workspace lists individual inventory units by pool or SKU and
receives stock from manual input or CSV, XLSX and XML files. The authenticated
admin gateway forwards inventory, import, sample download and stock posting
requests to the Digital Keys owner. With Accounting enabled, the journal reads posted movements
through the Accounting GraphQL contract. Flex adds optional document
annotations. The Leptos package uses the same owner APIs.
