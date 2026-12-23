"""Launch the packaged program with a private profile and verify its Rust host."""
import json
import subprocess
import sys
import tempfile
import urllib.request
from pathlib import Path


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
    check(Path(sys.argv[1]))
