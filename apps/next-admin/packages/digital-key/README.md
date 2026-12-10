# Digital Keys workspace

The Next.js workspace lists individual inventory units by pool or SKU and
receives stock from manual input or CSV, XLSX and XML files. The authenticated
admin gateway forwards inventory and import requests to the Digital Keys
owner. The inventory and Accounting section are separate components. When
Accounting and Flex are enabled for the tenant, opening the Accounting
section loads posted movements and shared fields through the owners' GraphQL
contracts. The Leptos package uses the same owner APIs.
