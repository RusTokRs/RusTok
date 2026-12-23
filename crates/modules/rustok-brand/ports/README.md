# Brand public contracts

The transaction-bound Brand reference read admits active Brand identities in
the caller's tenant. The host supplies the native owner implementation with
the same borrowed transaction as the Product write. This base package has no
database, Brand runtime, or Product runtime dependencies.

A partial result means one or more requested references were not admitted.
Consumers must check exact tenant and set equality before storing links.
The provider retains the admission fence until the caller commits or rolls
back. No remote transaction adapter is currently advertised.
