"""Build all generated Rust clients against this checkout and exercise them locally."""

import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

ROOT = Path(__file__).resolve().parents[2]
TEMPLATES = ["basic-dapp", "nep17-token", "nft", "defi", "oracle"]
ADDRESS = "NM7Aky765FG8NhhwtxjXRx7jEL1cnw7PBP"
EXE = ".exe" if os.name == "nt" else ""


class LocalNode(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        method = request["method"]
        if method == "getblockcount":
            result = 4322
        elif method == "getnep17balances":
            result = {"address": ADDRESS, "balance": []}
        elif method == "invokefunction":
            name = request["params"][1]
            values = {
                "symbol": ("ByteString", "R0FT"),
                "decimals": ("Integer", "8"),
                "balanceOf": ("Integer", "12340000000"),
                "totalSupply": ("Integer", "100000000000000000001"),
            }
            kind, value = values[name]
            result = {
                "state": "HALT",
                "script": "EQ==",
                "gasconsumed": "1",
                "stack": [{"type": kind, "value": value}],
            }
            if name == "totalSupply" and self.server.fail_supply:
                result.update(state="FAULT", exception="simulated failure")
        else:
            self.send_error(400, "Unexpected RPC method")
            return
        payload = json.dumps({"jsonrpc": "2.0", "id": request["id"], "result": result}).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)


def build_projects(folder, target):
    cli = target / "debug" / ("neo-cli" + EXE)
    for name in TEMPLATES:
        subprocess.run(
            [cli, "generate", "--dir", folder, "--template", name, name],
            check=True, cwd=ROOT, stdout=subprocess.DEVNULL,
        )
    # Leave each generated manifest intact. Only the temporary workspace
    # redirects the published dependency to the checkout under test.
    manifest = folder / "Cargo.toml"
    manifest.write_text(
        '[workspace]\nresolver = "2"\n'
        f"members = {json.dumps(TEMPLATES)}\n"
        '[patch.crates-io]\nneo3 = { path = "../.." }\n'
        '[profile.test]\nopt-level = 0\ndebug = 0\n',
        encoding="utf-8",
    )
    shutil.copyfile(ROOT / "Cargo.lock", folder / "Cargo.lock")
    for command in ["test", "build"]:
        subprocess.run(
            ["cargo", command, "--profile", "test", "--offline", "--quiet", "--workspace",
             "--manifest-path", manifest, "--target-dir", target],
            check=True, cwd=ROOT,
        )


def exercise_clients(folder, target, node):
    url = f"http://127.0.0.1:{node.server_port}"
    env = dict(os.environ, NEO_RPC_URL=url, NEP11_CONTRACT_HASH="0x" + "42" * 20,
               NO_PROXY="127.0.0.1", no_proxy="127.0.0.1")
    env.pop("NEP17_CONTRACT_HASH", None)
    (folder / "basic-dapp/config.toml").write_text(
        f'rpc_url = "{url}"\naddress = "{ADDRESS}"\n', encoding="utf-8"
    )
    for name, args, expected, fault in [
        ("basic-dapp", [], ["Block height 4321", "GAS 123.40000000"], False),
        ("nep17-token", ["info"], ["Total supply 1000000000000.00000001"], False),
        ("nep17-token", ["balance", ADDRESS], ["Balance 123.40000000"], False),
        ("nep17-token", ["info"], ["simulated failure"], True),
        ("nft", [], ["4321"], False),
        ("defi", [], ["4321"], False),
        ("oracle", [], ["4321"], False),
    ]:
        node.fail_supply = fault
        proc = subprocess.run(
            [target / "debug" / (name + EXE), *args], env=env, cwd=folder / name,
            timeout=30, capture_output=True, encoding="utf-8", errors="replace",
        )
        output = proc.stderr if fault else proc.stdout
        if (proc.returncode != 0) != fault or not all(item in output for item in expected):
            raise AssertionError(f"{name} {args} exited {proc.returncode}\n{proc.stdout}\n{proc.stderr}")
        print(f"{name} {args} passed (fault={fault})")


def main():
    target = ROOT / "target"
    with tempfile.TemporaryDirectory(dir=target) as temp:
        folder = Path(temp)
        build_projects(folder, target)
        with ThreadingHTTPServer(("127.0.0.1", 0), LocalNode) as node:
            thread = threading.Thread(target=node.serve_forever, daemon=True)
            thread.start()
            try:
                exercise_clients(folder, target, node)
            finally:
                node.shutdown()
                thread.join()


if __name__ == "__main__":
    main()
