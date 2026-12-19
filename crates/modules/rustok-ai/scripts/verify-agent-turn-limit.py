#!/usr/bin/env python3
"""Opt-in Verus pilot on the existing AI agent turn-limit function.

The temporary verifier input is extracted from the owner source every run;
there is no alternative production implementation or Verus Cargo dependency.
This deliberately narrow extractor fails closed if the declaration shape changes.
"""

import argparse
import re
import subprocess
import tempfile
from pathlib import Path

SOURCE = Path(__file__).resolve().parents[1] / "src" / "agent_safety.rs"
VERUS_VERSION = "0.2026.12.06.d8ac11a"
RUST_VERSION = "1.100.1"

CONST_PATTERN = r"^pub\(crate\) const MAX_AGENT_TURNS: usize = [0-9_]+;$"
FN_PATTERN = (
    r"^pub\(crate\) fn effective_agent_turns\(requested: usize\) -> usize \{\n"
    r"[^{}\n]+\n\}$"
)
SIGNATURE = "pub(crate) fn effective_agent_turns(requested: usize) -> usize"

SPECIFICATION = """#[verus_spec(result =>
    ensures
        1 <= result <= MAX_AGENT_TURNS,
        requested == 0 ==> result == 1,
        1 <= requested <= MAX_AGENT_TURNS ==> result == requested,
        requested > MAX_AGENT_TURNS ==> result == MAX_AGENT_TURNS,
)]"""

RUST_TESTS = """
#[test]
fn respects_agent_turn_limit_at_boundaries() {
    assert_eq!(MAX_AGENT_TURNS, 4);
    assert_eq!(effective_agent_turns(0), 1);
    assert_eq!(effective_agent_turns(1), 1);
    assert_eq!(effective_agent_turns(2), 2);
    assert_eq!(effective_agent_turns(3), 3);
    assert_eq!(effective_agent_turns(4), 4);
    assert_eq!(effective_agent_turns(5), 4);
    assert_eq!(effective_agent_turns(usize::MAX), 4);
}
"""


def exactly_one(pattern: str, source: str, label: str) -> str:
    matches = re.findall(pattern, source, re.MULTILINE)
    if len(matches) != 1:
        raise SystemExit(f"Expected one {label}; review the pilot after source changes.")
    return matches[0]


def command(args: list[str], cwd: Path) -> subprocess.CompletedProcess[str]:
    result = subprocess.run(
        args, cwd=cwd, text=True, stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT, timeout=60, check=False,
    )
    print(result.stdout, end="")
    return result


def require_success(result: subprocess.CompletedProcess[str], label: str) -> None:
    if result.returncode != 0:
        raise SystemExit(f"{label} failed (exit {result.returncode}).")


def verifier_input(constant: str, function: str) -> str:
    # Verus models a pub(crate) const as open but not publicly visible.
    # Only its visibility is removed in the proof crate; the value is unchanged.
    proof_constant = constant.removeprefix("pub(crate) ")
    return (
        "use vstd::prelude::*;\n\n"
        f"verus! {{ {proof_constant} }}\n\n"
        f"{SPECIFICATION}\n{function}\n\nfn main() {{}}\n"
    )


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--verus", default="verus", help="Path to the pinned Verus binary")
    parser.add_argument("--rustc", default="rustc", help="Path to Rust 1.100.1 rustc")
    args = parser.parse_args()
    # Resolve explicit paths before entering the temporary working directory.
    verus = str(Path(args.verus).resolve()) if "/" in args.verus or "\\" in args.verus else args.verus
    rustc = str(Path(args.rustc).resolve()) if "/" in args.rustc or "\\" in args.rustc else args.rustc

    source = SOURCE.read_text(encoding="utf-8")
    constant = exactly_one(CONST_PATTERN, source, "MAX_AGENT_TURNS declaration")
    function = exactly_one(FN_PATTERN, source, "effective_agent_turns declaration")

    with tempfile.TemporaryDirectory(prefix="rustok-verus-") as directory:
        work = Path(directory)
        version = command([verus, "--version"], work)
        require_success(version, "Verus version check")
        if f"Version: {VERUS_VERSION}\n" not in version.stdout:
            raise SystemExit(f"Expected Verus {VERUS_VERSION}.")
        version = command([rustc, "--version"], work)
        require_success(version, "Rust version check")
        if not version.stdout.startswith(f"rustc {RUST_VERSION} "):
            raise SystemExit(f"Expected Rust {RUST_VERSION}.")

        print("Positive control: prove the current owner function", flush=True)
        (work / "positive.rs").write_text(verifier_input(constant, function), encoding="utf-8")
        proof = command([verus, "--no-cheating", "positive.rs"], work)
        require_success(proof, "Formal verification")
        if not re.search(r"verification results:: [1-9][0-9]* verified, 0 errors", proof.stdout):
            raise SystemExit("No successful proof summary was reported.")

        print("Ordinary Rust: compile and test the same extracted function", flush=True)
        (work / "runtime.rs").write_text(f"{constant}\n{function}\n{RUST_TESTS}", encoding="utf-8")
        binary = work / "runtime_tests"
        require_success(command([rustc, "--edition=2024", "--test", "runtime.rs", "-o", str(binary)], work), "Rust test compilation")
        require_success(command([str(binary)], work), "Rust boundary test")

        # Negative controls use the same specification and the same production
        # constant. They must reach and fail a postcondition, not merely fail
        # to parse or resolve a dependency.
        for name, expression in [("uncapped", "requested.max(1)"), ("overrestricted", "1")]:
            print(f"Negative control: {name}", flush=True)
            mutant = f"{SIGNATURE} {{\n    {expression}\n}}"
            filename = f"{name}.rs"
            (work / filename).write_text(verifier_input(constant, mutant), encoding="utf-8")
            failure = command([verus, "--no-cheating", filename], work)
            if failure.returncode == 0 or "postcondition not satisfied" not in failure.stdout:
                raise SystemExit(f"{name}: expected an actual failed postcondition.")

    print("PASS: current owner function verified; both invalid variants rejected.")


if __name__ == "__main__":
    main()
