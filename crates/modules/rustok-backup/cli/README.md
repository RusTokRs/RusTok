# Backup connected CLI

The native provider registers `rustok-cli backup overview` in every stock
distribution. Supply the trusted installation's exact GraphQL URL and an
independently provisioned host Read or Manage credential through the
`RUSTOK_BACKUP_HOST_TOKEN` environment variable (never CLI arguments).
Example, after setting the credential securely in the process environment:

    rustok-cli backup overview --endpoint https://rustok.example/api/graphql --limit 25

Pass `--after <next_after>` for the next bounded page. HTTPS is required
except for a numeric loopback HTTP endpoint used for local administration.
Redirects and environment proxies are disabled; the response has a byte
budget and total timeout. The command prints the owner DTO as JSON and never
prints the credential, raw server errors, or connection details. Neither the
application nor the independent control DSN is opened by this client. No
tenant selector or mutation is accepted. The server's normal host/domain
routing must resolve the endpoint; it never supplies Backup authority.
Archive operations remain available separately when the host is unavailable.
