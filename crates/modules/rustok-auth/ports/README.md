# Auth owner ports

The embedded-reference feature supplies narrowly scoped, transaction-aware
Auth application reference fences and a read-only localized application
directory. It does not link the Auth runtime or expose tokens, secrets,
credential models or authorization logic. Consumers supply the already
admitted platform namespace and retain their transaction. PostgreSQL locks
are ordered and non-waiting; SQLite callers reserve the writer themselves.
The directory uses one joined statement so app membership and its localized
name cannot combine different database snapshots.

The client-ID compatibility lookup returns only the internal ID of one active,
unrevoked application in the admitted namespace. Ambiguous stored identities
fail rather than choosing an arbitrary application. It is not authentication.
