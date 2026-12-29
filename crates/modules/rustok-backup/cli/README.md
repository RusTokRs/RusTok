# Backup connected CLI

The native provider registers the `backup` namespace in every stock
distribution. Supply the trusted installation's exact GraphQL URL and an
independently provisioned host Read or Manage credential through the
`RUSTOK_BACKUP_HOST_TOKEN` environment variable (never CLI arguments).
Examples, after setting the credential securely in the process environment:

```bash
rustok-cli backup overview --endpoint https://rustok.example/api/graphql --limit 25
rustok-cli backup restore-review --endpoint https://rustok.example/api/graphql --archive-sha256 <sha256>
rustok-cli backup recovery-status --endpoint https://rustok.example/api/graphql --operation-id <uuid>
rustok-cli backup manual-settings --endpoint https://rustok.example/api/graphql
rustok-cli backup create --endpoint https://rustok.example/api/graphql --request-id <uuid> --vault-id <uuid>
rustok-cli backup status --endpoint https://rustok.example/api/graphql --request-id <uuid>
rustok-cli backup cancel --endpoint https://rustok.example/api/graphql --request-id <uuid>
rustok-cli backup schedule-settings --endpoint https://rustok.example/api/graphql
rustok-cli backup schedule-set --endpoint https://rustok.example/api/graphql --request-id <uuid> --vault-id <uuid> --expected-revision <decimal> --enabled false --first-due-epoch <utc-seconds> --interval-hours 24
```

Pass `--after <next_after>` for the next bounded catalog page. Management
commands require host Manage; ordinary tenant sessions and host Read cannot
admit manual requests, observe/cancel them or edit schedule configuration.

Select an exact archive SHA-256 from the catalog and run `restore-review`
with host Read or Manage. The JSON reports a sorted union of source and
current native registered modules, source/target always-on flags and observed
registry versions. A null source or target presence indicates an additional
or missing owner; equal versions and complete membership do not certify
migration compatibility. A historical archive without a verified passport
requires exact re-registration. The command is read-only, cannot accept
a force flag, target module list, path or tenant selector, and never executes
restore or authorizes cutover. Actual migration/recovery admission remains
independent.

Use `recovery-status` with the exact UUID of an existing recovery operation
to view its immutable Reviewed, Migrated and Verified checkpoints with their
UTC timestamps and evidence hashes. Host Read or Manage is required. This
does not run a restore, inspect the target's live health, or disclose
database identity and actor; it cannot authorize cutover.
[Roundtrip 52552774902](https://github.com/RusTokRs/RusTok/actions/runs/52552774902) on `4497c3c` passed the actual stock CLI status lookup against the real owner schema and independent PostgreSQL, including exact native parity, bad/missing ID and credential refusal, and substituted/authority-bearing response refusal.

Before creating a request, get the configured vault from `manual-settings`,
choose a new nonzero UUID and retain it. The exact same command with that
UUID is the retry; do not generate another UUID after an uncertain reply.
The JSON result is the current owner receipt, not a completed archive.
`status` reads the exact request and shows pending/claimed/published/
abandoned/cancelled/expired state, including archive SHA-256 only after
publication. The five-minute deadline is for worker claim, not capture
completion. `cancel` only cancels an unclaimed intent; it never stops
a worker. Status and cancellation remain available even if deployment
disables new admission.

For schedule changes read `schedule-settings` first and supply the observed
revision (zero for initialization), enrolled vault, UTC epoch seconds and
reviewed interval (1 to 168 hours). Exact replay returns its historical
receipt; read the current configuration separately. Neither command grants
capture or restore authority. No automatic mutation or transport retry.

HTTPS is required except for a numeric loopback HTTP endpoint used for local
administration. Redirects and environment proxies are disabled; responses
have a byte budget and bounded timeout (10 seconds reads, 35 seconds writes).
On an uncertain write, observe its exact identity and retry only the same
request. Commands print the owner DTO as JSON and never print the credential,
raw server errors or connection details. Neither the application nor the
independent control DSN is opened by this client. No tenant selector, actor,
worker, source or filesystem argument is accepted. The server's normal
host/domain routing must resolve the endpoint; it never supplies Backup
authority. Archive operations remain available separately when the host is
unavailable.

Verification: the targeted stock CLI fixture exercises real owner GraphQL
against independent PostgreSQL, invalid local DB/config, denied credentials
and redirects, explicit request and schedule revisions, a committed reply
lost in transit and exact replay, cancellation and exact published status.
[Roundtrip 52155270763](https://github.com/RusTokRs/RusTok/actions/runs/52155270763)
on `52082f7` passed all 38 exact targeted invocations, including the actual
stock management subprocess and independent published-worker lookup.
[Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52155270763/artifacts/17993814995).


The existing targeted stock CLI read fixture also exercises the new
`restore-review` command through the actual owner schema and PostgreSQL
passport, checking exact native parity, missing/extra owners, wrong
credentials, missing archive/passport, invalid digest before credentials,
redirect refusal and malformed successful responses. [Roundtrip 52228747667](https://github.com/RusTokRs/RusTok/actions/runs/52228747667) on `8e506f9` passed all 38 exact targeted invocations and scoped formatting, including stock CLI native parity, distinct missing archive/passport errors, redirect and malformed-response refusal without output. [Core 52228747895](https://github.com/RusTokRs/RusTok/actions/runs/52228747895) passed both jobs. [Redacted evidence](https://github.com/RusTokRs/RusTok/actions/runs/52228747667/artifacts/18024480135).
