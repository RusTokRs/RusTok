# Verification transport

The protobuf service is intentionally a narrow transport boundary. Its request
and response bodies serialize the versioned Rust-owned trust contracts, while
gRPC supplies method identity, deadlines, cancellation, and status codes.

The crate must not contain admission policy, CAS access, database access, or
verification credentials. Those belong respectively to `rustok-modules` and
`rustok-verification-worker`.

Production callers use `GrpcTrustVerifier::connect_with_tls` with a mounted
client identity, trust root, and expected worker domain. A TLS connection or
certificate failure reaches the owner as a verifier error and rejects admission.
The owner client caps connection (including mTLS negotiation) at 10 seconds,
readiness at 5 seconds, and Verify at 120 seconds. Both RPCs advertise a gRPC
deadline and enforce a local elapsed-time cap, even through a supplied channel.
Clone the shared HTTP/2 client for each call instead of holding a client mutex;
`WorkerAdmission` still owns process-wide concurrency, and readiness is
independent. A timeout returns a transport failure to the owner rather than
admitting the artifact. Cancellation does not establish remote quiescence.
The server's configured request timeout may be shorter. Explicit request
rejection uses `FAILED_PRECONDITION` (malformed framing uses
`INVALID_ARGUMENT`) and maps to `InvalidRequest`. Infrastructure failure,
deadline, admission pressure and other transport errors map to
`Unavailable`. Both sides use category-safe diagnostics rather than
forwarding internal error text. Deploy worker and client together; older
worker versions collapsed all failures into `FAILED_PRECONDITION`.
The serialized decision carries independent signature, provenance, SBOM,
license-policy, and vulnerability-policy outcomes. Missing outcome fields are
not defaulted by the transport and therefore fail decoding rather than weakening
owner admission.


## Isolated artifact pull transport

`ArtifactPullService` is mounted only by the separate registry pull worker,
not the Cosign verifier. It admits exact mTLS leaf fingerprint/repository
pairs and digest-pinned references before registry I/O. The frame header
carries the exact reference, bounded descriptor, media type and length;
payload frames are nonempty and at most 64 KiB. The terminal frame and
successful EOF are mandatory. Local elapsed deadline and gRPC deadline are
bounded at 360 seconds, and the global permit covers pulling and streaming.
The owner client stages in a private local temporary file, verifies the
reference, descriptor, payload size and digest and rejects any malformed or
incomplete stream. It never takes a worker-supplied file path or credential.
The application retains its independent verifier and owner admission checks;
neither a successful pull nor the terminal frame authorizes CAS publication
or serving. See the [pull worker](../../rustok-registry-validation-worker/README.md#isolated-initial-admission-pull-worker).
