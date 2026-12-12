"""Test the CLI against NeoGo in memory, optionally with a pinned NeoNS deployment."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import urllib.request


ROOT = Path(__file__).resolve().parents[1]
NEO_GO = "github.com/nspcc-dev/neo-go@v0.123.0"
NNS_HASH = "0x50ac1c37690cc2cfc594472833cf57505d5f46de"
NNS_DIGEST = "4b3caa052c2a89bed0655560de295e1fdb0ebb7c39c637e1677a7a3eb7a99943"


def nns_fixture(args: argparse.Namespace) -> bytes:
    """Pin the executable and manifest. Never deploy to the source RPC node."""
    if args.nns_state:
        response = json.loads(args.nns_state.read_bytes())
    else:
        query = {"jsonrpc": "2.0", "id": 1, "method": "getcontractstate", "params": [NNS_HASH]}
        request = urllib.request.Request(args.nns_rpc, data=json.dumps(query).encode(),
                                         headers={"Content-Type": "application/json"})
        with urllib.request.urlopen(request, timeout=30) as result:
            response = json.load(result)
    if not isinstance(response, dict) or "error" in response:
        raise SystemExit("Expected a successful NeoNS getcontractstate response")
    state = response.get("result", response)
    data = json.dumps(state, sort_keys=True, separators=(",", ":")).encode()
    if hashlib.sha256(data).hexdigest() != NNS_DIGEST:
        raise SystemExit("Expected the pinned NeoNS contract state (update 0) from MainNet")
    return data


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    binary = "neo-cli.exe" if os.name == "nt" else "neo-cli"
    parser.add_argument("--cli", type=Path, default=ROOT / "target" / "debug" / binary)
    source = parser.add_mutually_exclusive_group()
    source.add_argument("--nns-rpc", help="Read the pinned NeoNS deployment from this MainNet URL")
    source.add_argument("--nns-state", type=Path, help="Use a saved getcontractstate reply for NeoNS")
    args = parser.parse_args()
    cli = args.cli.resolve()
    if not cli.is_file():
        parser.error(f"Build neo-cli first or supply --cli. No binary at {cli}")

    # Go disallows overlays inside its module cache. Run in a disposable copy
    # so the upstream package's own test helpers and fixtures remain available.
    with tempfile.TemporaryDirectory(prefix="neo-rust-interop-") as temp:
        # Windows locks running executables. Keep all test invocations on
        # one build and let Cargo replace the original during the suite.
        if os.name == "nt":
            cli = shutil.copyfile(cli, Path(temp) / cli.name)
        env = dict(os.environ, GOWORK="off", SDK_TEST_CLI=str(cli))
        tests = "NativeStream|NFT|Arguments|ContractHashes|Governance|Policy|Notary"
        if args.nns_state or args.nns_rpc:
            fixture = Path(temp) / "nns.json"
            fixture.write_bytes(nns_fixture(args))
            env["SDK_TEST_NNS"] = str(fixture)
            tests += "|NeoNS"
        module = subprocess.check_output(
            ["go", "mod", "download", "-json", NEO_GO], env=env, cwd=temp
        )
        node = Path(temp) / "neo-go"
        shutil.copytree(json.loads(module)["Dir"], node, copy_function=shutil.copyfile)
        shutil.copyfile(
            ROOT / "scripts" / "tests" / "neo_go_stream_test.go",
            node / "pkg" / "services" / "rpcsrv" / "rust_native_test.go",
        )
        subprocess.run(
            [
                "go", "test", "-mod=readonly", "-count=1", "-v",
                "-run", f"^TestRustSdk({tests})$", "./pkg/services/rpcsrv",
            ],
            cwd=node,
            env=env,
            check=True,
        )


if __name__ == "__main__":
    main()
