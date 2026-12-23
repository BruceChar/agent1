"""Launch the packaged program with a private profile and verify its Rust host."""
import json
import subprocess
import sys
import tempfile
import urllib.request
from pathlib import Path


def check_app_server(binary: Path):
    """Exercise the packaged stdio entry without real credentials or a model."""
    with tempfile.TemporaryDirectory() as home:
        executable = Path(home, "codex.exe" if sys.platform == "win32" else "codex")
        fixture = Path(__file__).resolve().parents[1] / "fixtures" / "codex.rs"
        subprocess.run(["rustc", "--edition=2024", fixture, "-o", executable],
                       check=True, timeout=60)
        hello = {"clientInfo": {"name": "probe", "version": "1"},
                 "capabilities": {"experimentalApi": False}}
        messages = [
            {"id": 1, "method": "initialize", "params": hello},
            {"method": "initialized", "params": {}},
            {"id": 2, "method": "model/list", "params": {}},
            {"id": 3, "method": "config/read", "params": {}},
            {"id": 4, "method": "modelProvider/list", "params": {}},
            {"id": 5, "method": "account/read", "params": {"refreshToken": False}},
        ]
        data = "".join(json.dumps(m, separators=(",", ":")) + "\n" for m in messages)
        process = subprocess.run(
            [binary.resolve(), "--app-server", "--codex", executable, home],
            input=data, capture_output=True, encoding="utf-8", timeout=15,
        )
        if process.returncode:
            raise RuntimeError(f"Stdio mode failed ({process.returncode}): {process.stderr[:240]}")
        responses = [json.loads(line) for line in process.stdout.splitlines()]
        if [r["id"] for r in responses] != [1, 2, 3, 4, 5] or not all("result" in r for r in responses):
            raise RuntimeError("Expected only app-server responses on stdout")
        print("Packaged Codex App Server stdio handshake and catalog passed.")


def check(binary: Path):
    with tempfile.TemporaryDirectory() as home:
        project = Path(home, "项目")
        project.mkdir()
        with subprocess.Popen(
            [str(binary.resolve()), "--web", "--data-dir", home, str(project)],
            stdout=subprocess.PIPE, encoding="utf-8",
        ) as app:
            try:
                line = app.stdout.readline().strip()
                if not line.startswith("Agent One  http://127.0.0.1:"):
                    raise RuntimeError("Agent One did not start")
                url, token = line.split()[-1].split("#")
                request = urllib.request.Request(
                    url + "api/state", headers={"x-agent-one": token}
                )
                with urllib.request.urlopen(request, timeout=10) as response:
                    state = json.load(response)
                if state["projects"][0]["name"] != project.name:
                    raise RuntimeError("Could not reopen the test project")
                if state["adapters"][0]["id"] != "codex":
                    raise RuntimeError("Missing default Codex adapter")
                print("Packaged runtime opened the project and registered Codex.")
            finally:
                if app.poll() is None:
                    app.terminate()
                    app.wait(timeout=15)


if __name__ == "__main__":
    check_app_server(Path(sys.argv[1]))
    check(Path(sys.argv[1]))
