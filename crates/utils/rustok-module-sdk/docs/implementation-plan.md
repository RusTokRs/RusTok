# Implementation Plan for `rustok-module-sdk`

## Scope

Own the canonical external WIT package and generated Rust guest bindings used
by author templates and the isolated module build pipeline. The SDK does not
own marketplace, build orchestration, runtime policy, capability authorization,
or host infrastructure.

## Current State

- [x] Package the single canonical `module-runtime` WIT world.
- [x] Generate guest imports, `Guest`, and the public export macro with
  Bytecode Alliance `wit-bindgen`.
- [x] Generate Wasmtime host bindings from the same canonical WIT file.
- [x] Keep the independently versioned project renderer in
  `rustok-module-template` while this crate remains the sole guest binding
  owner.
- [x] Compile the exact rendered fixture with the pinned native Rust component
  target and toolchain in isolated prepublication CI.
- [x] Prove the resulting component satisfies the canonical worker root
  interface without ambient imports in prepublication CI.
- [x] Execute the exact generated guest in the real Wasmtime authoring sandbox.
- [x] Verify actual extracted WIT against the canonical SDK signatures for both
  rendered authoring fixtures in prepublication CI.
- [x] Verify the script-free guest registry dependency closure and immutable
  cold cache seed through the unchanged production worker policy in CI.
- [x] Qualify the exact unpublished SDK Cargo package and compile both guest
  fixtures from its verified unpacked archive.
- [x] Publish SDK/template identity into the canonical module init/build CLI
  flow. `rustok module init` invokes the template renderer, returns exact SDK
  and template versions in its owner-local outcome, and produces the pinned
  source manifest consumed by the isolated build request.

- [x] Support ordinary Rust string equality in the capability-only WASI
  guest. The mounted module lifecycle fixture reproduced a missing
  compiler-emitted `memcmp` symbol with pinned Rust 1.100.1; the SDK's
  exact local C ABI implementation on `425ecaf9` closes that linker gap
  without adding libc, a host capability, or WASI imports. The verified
  unpublished archive from that revision
  (`611a7181d5d8d3353dddb9b2b8e6a5624ec0212abe69ec4a87c726110f833d5c`)
  compiled both platform-built and independent external-prebuilt components;
  their strict WIT/OCI verification and actual Wasmtime activation smoke
  executed the string comparison and returned the exact expected receipt.
  Five SDK host/author/doctests, strict WASI target Clippy and the SDK
  remediation gate passed. See the
  [module control plane mounted evidence](../../../../docs/modules/module-control-plane-consolidation-plan.md).
  Crates.io publication remains a separate gate.

## Exact prepublication component fixture

The [Rendered WASI Component Evidence workflow](../../../../.github/workflows/rendered-wasi-component.yml)
renders the actual standalone template through its owner, checks the exact
guest host-contract test and compiles the unchanged rendered sources with
Rust 1.100.1 and `wasm32-wasip2`. The current SDK release `0.1.0` was not
present in the crates.io index when preparing this fixture. CI therefore
uses an explicit command-line Cargo patch for this checkout's SDK only,
verifies the resolved identity, and generates a fixture lockfile. The
rendered Cargo.toml is not edited. The worker's existing binary validator
compares the real component's top-level import/export surface with the
canonical SDK WIT contract; the retained evidence binds source-file digests,
fixture lockfile, source revision and component digest.

This is **prepublication** evidence, not a published SDK lock, actual
`module init` success through crates.io, complete isolated worker build
admission or deployment. Local WIT extraction and Wasmtime execution evidence
is recorded separately below.
[Run 51891598797](https://github.com/RusTokRs/RusTok/actions/runs/51891598797)
on `d1155b6` passed the real ten-file renderer, exact generated host
contract test, source guards and native WASI P2 build, preserving the
rendered files. The actual binary passed parser validation but the worker
root-interface comparison failed with `Mismatch`. The exact emitted root
names will be retained before admission in the next run to identify the
difference; the admitted WIT surface remains unchanged. Public registry
publication, canonical CLI lockfile, worker validation and execution remain
open.

## Capability-only guest runtime

[Run 51893633393](https://github.com/RusTokRs/RusTok/actions/runs/51893633393)
on `d06111a` reproduced the worker refusal: the binary exposed the one
intended broker import and fourteen additional WASI imports for environment,
exit, console/terminal, monotonic clock and IO (all WASI 0.2.12), plus
the expected `run` export. The compiler's native WASI P2 target is retained;
no imports are admitted to accommodate the standard library.

The SDK now selects synchronous `wit-bindgen` without `std` or async and
offers an explicit `guest_runtime!()` macro for the WASI P2 `no_std` guest.
The target-only, checksummed `dlmalloc 0.2.14` allocator uses Wasm linear
memory growth, not host allocation services. Rust 1.100.1 provides
`cabi_realloc` in its WASI standard library, so the SDK provides that
canonical ABI function over the same guest allocator, checking layouts and
trapping on invalid layouts or allocation failure. The template opts in;
native host tests remain unchanged.
[Run 51895545777](https://github.com/RusTokRs/RusTok/actions/runs/51895545777)
on `8ed257d62c38ec6d180f92172653bee1a94e1135` passed all three exact
tests and root-surface validation: actual component imports only
`rustok:module/host@1.0.0`, exports only `run`, has 10,154 bytes and
SHA-256 `9227412e7f8d73be69bebdf4bc35ebcd18656ae6d055e3d501c47cddb7b2d290`.
[Run 51897848496](https://github.com/RusTokRs/RusTok/actions/runs/51897848496)
on `4adee57` revalidated that same component and passed real Wasmtime
execution: two exact scenario successes, one larger synthetic UTF-8
round trip, and exact `CAPABILITY_DENIED` and
`CAPABILITY_CONSTRAINT_DENIED` refusals. Each success made one broker
call, consuming 2,023 / 2,023 / 4,545 fuel units and 1,179,648 bytes of
linear memory. The Alloy generator now uses the same guest runtime; its
separate compile and execution matrix [run 51899332056](https://github.com/RusTokRs/RusTok/actions/runs/51899332056)
on `56bb72c` passed all eight Alloy and four template exact invocations.
Alloy's 13,133-byte binary, SHA-256
`e942487430c338e99bd734c3b2b8dbaf0ae099c1a22d40b65667610444c65043`,
also imports only the broker and exports only `run`. It passed the
same three successful requests and both denial controls.
Production worker admission remains open. The previous SDK lock included
the pinned `wit-bindgen` build-script-bearing registry graph, and `dlmalloc`
locked the non-Wasm Unix dependency `libc`, which also has a build script.
The worker checks every lock archive, not just selected target packages.
A focused CI diagnostic checked each actual fixture lock's fetched,
checksum-verified registry archive with the worker's existing parser and
required refusal by the complete cache-staging gate with the unchanged
policy. [Run 51902013907](https://github.com/RusTokRs/RusTok/actions/runs/51902013907)
on `58608be` passed both diagnostic jobs: each checked 38 registry
archives, 6,141,646 compressed bytes, lock digest
`sha256:835c216471eff76354843afd70c00699c43a0aa3abceb162b970b9daff8c8fc8`.
Twelve exact build-script denials and the complete cache-stage refusal
are recorded in the [worker evidence](../../../workers/rustok-module-build-worker/docs/README.md#verified-cold-cargo-cache-current-worker-contract).
The checkout SDK is not a published registry archive, and no policy
exception is introduced. A separate diagnostic uses the real pinned
`wasm-tools component wit` on the exact compiled guest, records the
decoded root identity and the unchanged worker WIT comparator outcome.
[Run 51903936673](https://github.com/RusTokRs/RusTok/actions/runs/51903936673)
on `8dbb62c` showed that the previous explicit-dash invocation exited
unsuccessfully on both real components. The checksum-verified release's
input decoder treats the dash as a filename despite its CLI help; the
worker now omits the positional input, still sending digest-verified bytes
over stdin, without relaxing extraction failure classification.
[Run 51905888829](https://github.com/RusTokRs/RusTok/actions/runs/51905888829)
on `fe27bdf` successfully extracted WIT from both actual binaries; the former
comparator rejected the derived root label with `wit_contract_mismatch`.
The concrete-component decoder's verified source assigns an
unversioned `root:component/root` label because the original source world
label is not encoded in a concrete binary. The worker now binds the request
to the exact SDK identity and compares the entire decoded shape, including
the versioned broker, each function and its ordered parameters/result,
against this canonical WIT. It recognizes only that decoder label or the
exact canonical identity, rejects arbitrary substitutions, and requires
the real fixture comparator to pass.
[Run 51907985233](https://github.com/RusTokRs/RusTok/actions/runs/51907985233)
on `f7d4a160d865e22670788b83e5bcb0e343398d92` passed 12 template and 16
Alloy exact test invocations plus scoped formatting. Both unchanged components
produced 290 bytes of WIT with SHA-256
`354f1cd66902875f2bfcd2af0ce38df9a8d621c2dc236da24ad9990b7e71f3a6`,
against canonical WIT SHA-256
`ccbf131a80302368355a92525463a1d6ed5f98b4a04bb7bf7192a3bcd3b89438`.
Each decoded `root:component/root` with only import
`rustok:module/host@1.0.0` and export `run`; the production signature comparator
accepted both. All four identity, signature and root-drift tests passed in
each job, and the pinned stdin and nonzero-exit tests, real Wasmtime successes
and capability refusals repeated successfully. The 38-archive diagnostics
again proved 12 build-script denials and complete cache-stage refusal for each
fixture. That evidence describes the former SDK dependency graph.

## Script-free guest dependency closure

The SDK now generates its guest Rust before release, using the checksum-pinned
Bytecode Alliance `wit-bindgen-cli 0.63.0` and pinned Rustfmt. The emitted
`src/module_runtime.rs` is a deterministic projection of the sole WIT source,
not a second hand-maintained ABI. CI independently regenerates and compares
the exact bytes. The SDK supplies only the required link/constructor hooks;
the guest compiler no longer depends on `wit-bindgen` or its macro/build
graph. The WASI P2-only allocator changes from `dlmalloc` (which locks Unix
`libc`) to `talc 5.1.1`'s upstream single-threaded dynamic Wasm allocator,
without a new native dependency or ambient host import. The public SDK
contract, version and WIT are unchanged.

A dependency-only Cargo 1.100.1 preflight using the checkout SDK generated
a four-archive registry closure: `talc 5.1.1`, `allocator-api2 0.4.0`,
`lock_api 0.4.14`, and `scopeguard 1.2.0`. All four exact archives match
their registry checksums and lack enabled build scripts or native link
declarations. This local preflight is metadata/source inspection, not worker admission.
[Run 51942456814](https://github.com/RusTokRs/RusTok/actions/runs/51942456814)
on `298648d653d4878d0595f27ac2ec57d699aa0d41` independently regenerated
identical Rust bytes and passed all 30 exact invocations (13 Template,
17 Alloy) and scoped formatting. Each realized fixture lock contained the
four exact registry archives, 184,439 compressed bytes, down from 6,141,646;
zero denials, actual cache-stage success and immutable cold seed verification.
The common lock digest is
`sha256:f08338e93f22e101e9fa0596d17c1caacf814da74f2649327b02c09f4eaef7d3`,
the verified snapshot/seed digest is
`sha256:37c380589e20465239455b2bbb1b5685bb1c7e325d67eb0b3980a190da9c54e3`.
Exact archive checksums and negative policy controls are retained in the
[worker evidence](../../../workers/rustok-module-build-worker/docs/README.md#verified-cold-cargo-cache-current-worker-contract).
The new Template component is 4,714 bytes (formerly 10,154), SHA-256
`51b6e1af09d57187cfd49db5a82bbde9ea3a0f2e31ec943378f2c013b41dbabd`;
Alloy is 7,611 bytes (formerly 13,133), SHA-256
`f4736be2308fa7fd170d4696863516fb7401f8832ef9ca5686f0686734f73223`.
Both retained the identical 290-byte extracted WIT SHA-256
`354f1cd66902875f2bfcd2af0ce38df9a8d621c2dc236da24ad9990b7e71f3a6`,
accepted canonical signatures, one broker import, one `run` export and zero
ambient WASI imports. The two exact successes and larger 4,096-repeat UTF-8
round trip each made one broker call, with both grant/topic refusal controls.
The larger scenario digest is
`sha256:6bdcb512de78851fa3b5c0e248fae10f7371ed12ea540a20b9864e3f9721c0f6`.
Template consumed 2,154 / 2,154 / 43,283 fuel with peak linear-memory bytes
1,179,648 / 1,179,648 / 1,245,184. Alloy consumed 2,827 / 2,827 / 86,018
fuel and 1,179,648 / 1,179,648 / 1,310,720 bytes. These are the exact
fixture scenarios, not general performance or full worker admission.
Publication and the complete registry-backed lock/build remain open.

## Exact release candidate package

The former prepublication fixture applied an explicit checkout SDK patch.
The package gate now creates a real Cargo `.crate` from a clean exact
revision, compares every shipped file with its canonical source, checks
the normalized manifest and exact four-archive package lock and verifies the
repository LICENSE is packaged byte-for-byte alongside its existing SPDX
identifier. It compiles the native author API test from the package and
uses the exact same verified archive extraction for both rendered guest
fixtures, rather than the workspace. The worker independently checks the
local archive with its existing bounded parser and compares the complete
registry archive closure and seed as before. No fake SDK registry entry
is introduced; the fixture's path override still records a local dependency.
The prepublication CI retains the candidate `.crate`, digest, clean source
revision, package inventory and runtime proof. The qualified artifact is
specific to that revision, not any subsequent documentation commit.
[Run 51947404738](https://github.com/RusTokRs/RusTok/actions/runs/51947404738)
on `43d3e7089811147d360ceb0331522b0a77362c6f` passed all 34 exact
invocations (15 Template, 19 Alloy), pinned generation, and scoped formatting.
Both clean packages independently produced `rustok-module-sdk-0.1.0.crate`,
16 regular files, 18,815 compressed bytes, 57,217 expanded file bytes, SHA-256
`d87a30804d92031dc305bed30713f26fd98d6355f4285c227305bbc0b97515cc`.
The package lock SHA-256 is
`3ac5b65e62fff3c0c7d2fe0a75ab2f6d5849ad1d30e25db26b39c7696039bd21`;
the canonical license SHA-256 is
`62170a354e7a9146e0e8166169733c9557c6984d1a2eca015366845d3ef6e48a`.
Both exact native author API tests, unchanged source inventory checks and
strict archive-parser inspections passed; the latter consumed 70,656
expanded archive bytes including tar framing. Each fixture retained the
four-archive registry lock and immutable seed digests recorded above.
The exact component hashes, sizes, 290-byte WIT digest, success/refusal
outcomes, fuel and linear memory values matched the preceding run. The
compiled SDK source was the verified package extraction, not the checkout.
The actual candidate and full file/checksum evidence are retained in the
[Template artifact](https://github.com/RusTokRs/RusTok/actions/runs/51947404738/artifacts/17911414291)
and [Alloy artifact](https://github.com/RusTokRs/RusTok/actions/runs/51947404738/artifacts/17911418196)
(7-day CI retention). A later package or source revision must be independently
qualified before release. This does not establish SDK registry availability,
published lockfile or full isolated worker admission.
The renderer remains independently versioned in the CLI and depends on
workspace owners; this is SDK package qualification, not publication of
the renderer or its owner dependencies.

## Registry-backed verification

The actual 0.1.0 candidate has not been published; a read-only request to the
official crates.io sparse index returned 404 on 2026-12-26. The existing
rendered component workflow now offers an opt-in registry-only mode with
the qualified source revision and archive SHA-256 as explicit inputs.
It refuses missing, yanked, ambiguous or substituted registry identities
and checks the actual archive against that revision. The publisher is a
separate authorized operation; the workflow has read-only repository
permissions and contains no publication command.

The standalone fixture is initialized through the real module command
provider, with pinned Cargo and its returned lock digest consumed unchanged.
The Alloy fixture resolves its own lock with Cargo. Both require the SDK
from crates.io, not a local override; full exact five-archive closure (SDK
plus its four dependencies), source bytes, strict cache stage/seed and actual
WIT/Wasmtime must pass. The prepublication matrix retains local evidence
and tests registry identity denial controls and command compilation.
[Run 51949970457](https://github.com/RusTokRs/RusTok/actions/runs/51949970457)
on `beb66bbc35ee96a85b35745a41bcb29c9abf2d67` passed 35 exact Rust
invocations (16 Template, 19 Alloy), four exact Python index controls (two
per job), pinned generation, scoped formatting and the owner CLI dry-run.
Both exact local archives produced 20,245 bytes and identical SHA-256
`9717cd3248075058d54b14bbf9c07d7aba4b4105c4ac6a9df5c889b4933dd0c0`;
archive parser, four registry archives and verified seed, WIT, component
hashes and Wasmtime outcomes matched the preceding prepublication evidence.
This archive is from the later exact revision, not the previous candidate
on `43d3e70`. Registry-positive execution remains blocked by the unpublished
SDK, not claimed from local archives. Publication is deferred to the
coordinated first platform release; qualify its exact candidate again. See the [registry-mode command](./README.md#verify-an-already-published-sdk).

The SDK and template package manifests declare their own unchanged
`0.1.0` release identities in accordance with the
[accepted worker decision](../../../../DECISIONS/2026-07-16-module-build-worker-transport.md#consequences).
Workspace version inheritance had drifted from the independent provenance
contract; the source guard now rejects that inheritance for either package
without hardcoding the next release's number. No version bump or publication
is performed.

## Completion Condition

The SDK slice is complete when the canonical CLI can initialize a buildable
component from the current template, the isolated worker validates its produced
WIT surface, and no repository-owned caller maintains a duplicate ABI model.
