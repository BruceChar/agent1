"""Run on a disposable CI host. Never reuse a developer's desktop or CLI account."""
from pathlib import Path
import json
import os
import subprocess
import sys
import tempfile


def check(root):
    mac = sys.platform == "darwin"
    native = root / ("Agent One.app/Contents/MacOS/agent-one" if mac else "agent-one.exe")
    cli = root / ("Orca.app/Contents/Resources/bin/orca" if mac else "Orca/resources/bin/orca.exe")
    temp = Path(tempfile.mkdtemp(prefix="trial-", dir=os.environ["RUNNER_TEMP"])).resolve()
    data = temp / "data"
    profile = data / "full-workbench"
    folder = temp / "工作 区"
    folder.mkdir()
    allowed = {"PATH", "PATHEXT", "SYSTEMROOT", "COMSPEC", "WINDIR", "LANG", "HOME", "USERPROFILE",
               "LOCALAPPDATA", "APPDATA", "TMP", "TEMP", "TMPDIR", "PROGRAMFILES", "SYSTEMDRIVE",
               "USER", "USERNAME", "RUNNER_TRACKING_ID", "PROGRAMDATA", "ALLUSERSPROFILE"}
    env = {k: v for k, v in os.environ.items() if k.upper() in allowed}
    env.update(ORCA_BACKGROUND_LAUNCH="1", ORCA_USER_DATA_PATH=str(profile),
               CODEX_HOME=str(temp / "codex"), ORCA_CLI_INSTALL_PATH=str(profile / "bin/orca"))

    def invoke(*args):
        output = subprocess.check_output([cli, *args, "--json"], env=env, cwd=temp, timeout=45)
        result = json.loads(output)
        if result.get("ok") is not True:
            raise RuntimeError(f"Failed check: {args}")
        return result["result"]

    if not mac or sys.argv[2] == "metal":
        subprocess.run([native, "--smoke-test", "--data-dir", data, folder], check=True,
                       cwd=temp, env=env, timeout=60)
    # Descendants inherit the runner tracking ID so the isolated daemon is reaped at job end.
    for _ in range(2):
        subprocess.run([native, "--full", "--data-dir", data, folder], check=True,
                       cwd=temp, env=env, timeout=90, stdout=subprocess.DEVNULL)
        if not profile.is_dir() or not invoke("status")["app"]["running"]:
            raise RuntimeError("Isolated full desktop did not start")
        matches = [repo for repo in invoke("repo", "list")["repos"]
                   if repo["kind"] == "folder" and Path(repo["path"]).resolve() == folder]
        if len(matches) != 1:
            raise RuntimeError("Missing or duplicated project")
    for command, key in [("worktree", "worktrees"), ("terminal", "terminals"),
                         ("automations", "automations"), ("bot", "bots"),
                         ("plugin", "plugins"), ("mcp", "servers")]:
        if key not in invoke(command, "list"):
            raise RuntimeError(f"Missing {command} result")
    if "tabs" not in invoke("tab", "list", "--worktree", "all"):
        raise RuntimeError("Missing browser list")
    print("Verified full desktop, scoped CLI, project replay and local capability discovery.")


if __name__ == "__main__":
    if os.environ.get("GITHUB_ACTIONS") != "true" or os.environ.get("PREVIEW_RUNNER") != "github-hosted":
        sys.exit("Only run on an ephemeral GitHub-hosted runner.")
    check(Path(sys.argv[1]).resolve())
