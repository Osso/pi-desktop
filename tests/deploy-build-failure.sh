#!/usr/bin/python3 -I
"""Exercise deploy.sh in a disposable repository with fake Cargo and RM."""

import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
APP = "pi-desktop"
MANIFEST = b'{"fixture":true}\n'
DIGEST = "sha256:" + hashlib.sha256(MANIFEST).hexdigest()
SUBJECT = "Desktop release fixture"


def record(action):
    with open(os.environ["EFFECTS"], "a") as log:
        print(action, file=log)
    if action == os.environ["FAIL"]:
        sys.exit(f"{action} error")


def cargo(args):
    record("cargo")
    assert args == ["build", "--release", "--locked"]
    assert Path("input").read_text() == "committed"
    assert "RM_EXPECT_DIGEST" not in os.environ
    assert os.environ["CARGO_INCREMENTAL"] == "1"
    target = Path(os.environ["CARGO_TARGET_DIR"])
    assert Path.cwd() == target / "rm" / "source"
    committed = subprocess.check_output(
        ["git", "ls-tree", "-r", "--name-only", "HEAD"], cwd=target.parent, text=True
    ).splitlines()
    exported = [str(p.relative_to(Path.cwd())) for p in Path.cwd().rglob("*") if p.is_file()]
    assert sorted(exported) == sorted(committed), exported
    if os.environ["FAIL"] == "advance":
        subprocess.run(
            ["git", "commit", "--allow-empty", "-qm", "new"],
            cwd=target.parent,
            check=True,
        )
    release = target / "release"
    release.mkdir(exist_ok=True)
    (release / APP).write_text("fresh binary")


def rm(args):
    prefix, command, *params = args
    assert prefix == "client"
    assert os.environ["RM_URL"] == "https://releases.localdomain:9443"
    assert os.environ["SSL_CERT_FILE"] == "/etc/release-manager/nas-ca.pem"
    expected = DIGEST if command == "publish" else None
    assert os.getenv("RM_EXPECT_DIGEST") == expected
    fail = os.environ["FAIL"]
    if command == "run":
        action = params[0].removeprefix("action=app.")
        record(action)
        required = [f"action=app.{action}", "hostId=aso", "appId=pi-desktop"]
        if action != "status":
            required.append(f"releaseDigest={DIGEST}")
        assert params == required
        emit_job(action, fail)
        return
    record(command)
    rev = os.environ["REV"]
    metadata = [str(Path.cwd() / "target" / "rm" / f"{APP}-{rev}"), rev, "1", SUBJECT]
    if command == "manifest":
        assert params == metadata
        sys.stdout.buffer.write(MANIFEST)
    else:
        assert command == "publish" and params == ["aso", APP, *metadata]
        print("sha256:unexpected" if fail == "mismatch" else DIGEST)


def emit_job(action, fail):
    if fail == "poll":
        sys.exit(f"Error: poll job {action}-1: disconnected")
    if fail == "empty":
        return
    if fail == "malformed":
        print("not JSON")
        return
    payload = dict(
        requested=DIGEST,
        installed=DIGEST,
        running=DIGEST,
        health="healthy",
        diagnostic=None,
    )
    if fail in payload:
        payload[fail] = "wrong"
    state = "failed" if fail in ("state", "nonzero") else "succeeded"
    output = {"ok": 1 if fail == "not-bool" else True}
    if fail != "no-payload":
        output["output"] = payload
    print(json.dumps({"id": action + "-1", "state": state, "output": output}))
    if fail == "nonzero":
        sys.exit("terminal job failed")


class Deploy(unittest.TestCase):
    def setUp(self):
        target = ROOT / "target"
        target.mkdir(exist_ok=True)
        tmp = tempfile.TemporaryDirectory(dir=target)
        self.addCleanup(tmp.cleanup)
        self.repo = Path(tmp.name) / "fixture project"
        self.repo.mkdir()
        self.effects = Path(tmp.name) / "effects"
        for command in ("cargo", "release-manager"):
            (Path(tmp.name) / command).symlink_to(Path(__file__).resolve())
        self.env = dict(
            os.environ,
            PATH=tmp.name + os.pathsep + os.environ["PATH"],
            EFFECTS=str(self.effects),
            RM_EXPECT_DIGEST="stale",
            CARGO_TARGET_DIR=tmp.name,
            GIT_CONFIG_NOSYSTEM="1",
            GIT_CONFIG_GLOBAL="/dev/null",
            GIT_AUTHOR_NAME="Fixture",
            GIT_AUTHOR_EMAIL="fixture@example.invalid",
            GIT_COMMITTER_NAME="Fixture",
            GIT_COMMITTER_EMAIL="fixture@example.invalid",
        )
        script = self.repo / "deploy.sh"
        script.write_text(
            (ROOT / "deploy.sh")
            .read_text()
            .replace(
                "/opt/release-manager/bin/release-manager",
                tmp.name + "/release-manager",
            )
        )
        script.chmod(0o755)
        self.input = self.repo / "input"
        self.input.write_text("committed")
        self.git("init", "-q", "-b", "master")
        self.git("add", "input", "deploy.sh")
        self.git("commit", "-qm", SUBJECT)
        self.env["REV"] = self.git("rev-parse", "HEAD")
        self.tree = self.repo / "target" / "rm" / f"{APP}-{self.env['REV']}"
        (self.repo / "PLAN.md").touch()
        (self.repo / ".code-index.db").touch()

    def git(self, *args):
        return subprocess.check_output(
            ["git", *args], cwd=self.repo, env=self.env, text=True
        ).strip()

    def deploy(self, *args, calls="", fail="", reject=False):
        self.effects.write_text("")
        result = subprocess.run(
            ["./deploy.sh", *args],
            cwd=self.repo,
            env=dict(self.env, FAIL=fail),
            capture_output=True,
            text=True,
        )
        self.assertEqual(result.returncode != 0, reject, result)
        self.assertEqual(self.effects.read_text().splitlines(), calls.split(), result)
        return result

    def test_build(self):
        self.deploy("build", calls="cargo")
        binary = self.tree / APP
        self.assertEqual(list(self.tree.iterdir()), [binary])
        self.assertEqual(binary.read_text(), "fresh binary")
        self.assertEqual(binary.stat().st_mode & 0o7777, 0o755)
        self.deploy("build", reject=True)

    def test_build_drops_files_removed_from_the_commit(self):
        (self.repo / "old").mkdir()
        (self.repo / "old" / "module").touch()
        self.git("add", "old")
        self.git("commit", "-qm", "add")
        self.deploy("build", calls="cargo")
        self.git("rm", "-q", "old/module")
        self.git("commit", "-qm", "remove")
        self.deploy("build", calls="cargo")

    def test_build_failure_and_changed_head(self):
        self.input.write_text("modified")
        self.deploy("build", reject=True)
        self.git("add", "input")
        self.deploy("build", reject=True)
        self.git("restore", "--staged", "--worktree", "input")
        for fail in ("cargo", "advance"):
            result = self.deploy("build", calls="cargo", fail=fail, reject=True)
            self.assertIn(
                "HEAD changed" if fail == "advance" else "cargo error", result.stderr
            )
            self.assertFalse(self.tree.exists())

    def test_stage(self):
        self.deploy("stage", reject=True)
        self.deploy("build", calls="cargo")
        calls = "manifest publish stage"
        result = self.deploy("stage", calls=calls)
        self.assertTrue(
            result.stdout.startswith(f"digest {DIGEST}\npublished {DIGEST}\n")
        )
        self.assertIn('"id": "stage-1"', result.stdout)
        self.deploy("stage", calls="manifest", fail="manifest", reject=True)
        for fail in ("publish", "mismatch"):
            self.deploy("stage", calls="manifest publish", fail=fail, reject=True)
        (self.tree / "extra").touch()
        self.deploy("stage", reject=True)
        (self.tree / "extra").unlink()
        (self.tree / APP).chmod(0o644)
        self.deploy("stage", reject=True)

    def test_job_failures(self):
        for fail in ("poll", "empty", "malformed", "state", "not-bool", "nonzero"):
            result = self.deploy(
                "activate", DIGEST, calls="activate", fail=fail, reject=True
            )
            self.assertIn(
                "app.activate failed; check controller history before any further action",
                result.stderr,
            )
            if fail == "poll":
                self.assertIn("Error: poll job activate-1: disconnected", result.stderr)
            if fail == "nonzero":
                self.assertIn('{"id": "activate-1", "state": "failed"', result.stdout)
                self.assertIn("terminal job failed", result.stderr)

    def test_status_after_switch(self):
        for action in ("activate", "rollback"):
            result = self.deploy(action, DIGEST, calls=f"{action} status")
            self.assertIn(f'"id": "{action}-1"', result.stdout)
            self.assertIn('"id": "status-1"', result.stdout)
            for field in ("requested", "installed", "running", "health", "diagnostic"):
                self.deploy(
                    action, DIGEST, calls=f"{action} status", fail=field, reject=True
                )
        self.deploy("status", calls="status", fail="health")
        self.deploy("status", calls="status", fail="no-payload")
        self.deploy(
            "activate", DIGEST, calls="activate status", fail="no-payload", reject=True
        )

    def test_cli_and_launcher(self):
        for args in (
            [],
            ["--stage-only"],
            ["activate", "sha256:bad"],
            ["rollback"],
            ["stage", DIGEST],
        ):
            self.deploy(*args, reject=True)
        launcher = (ROOT / "assets/pi-desktop.desktop").read_text()
        self.assertIn(
            "Exec=/home/osso/.local/libexec/pi-desktop/pi-desktop",
            launcher.splitlines(),
        )


if __name__ == "__main__":
    match Path(sys.argv[0]).name:
        case "cargo":
            cargo(sys.argv[1:])
        case "release-manager":
            rm(sys.argv[1:])
        case _:
            unittest.main()
