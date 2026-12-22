#!/usr/bin/python3 -I
"""Build a committed Pi Desktop tree or request one Release Manager operation."""

import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import stat
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parent
TARGET = ROOT / "target"
CLIENT = "/opt/release-manager/bin/release-manager"
APP = "pi-desktop"
HOST = "aso"


def git(*args):
    return subprocess.check_output(["git", *args], text=True).strip()


def revision():
    rev = git("rev-parse", "HEAD")
    if git("status", "--porcelain", "--untracked-files=no"):
        sys.exit("Commit tracked changes before packaging Pi Desktop")
    return rev


def validate(tree):
    binary = tree / APP
    if tree.is_symlink() or not tree.is_dir() or list(tree.iterdir()) != [binary]:
        sys.exit(f"Expected a release tree containing only {binary}")
    info = binary.lstat()
    if info.st_mode != stat.S_IFREG | 0o755 or not info.st_size:
        sys.exit(f"Expected a nonempty regular file with mode 0755: {binary}")


def build(tree, rev):
    if os.path.lexists(tree):
        sys.exit(f"Refusing to replace {tree}")
    tree.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=tree.parent) as tmp:
        source = Path(tmp) / "source"
        source.mkdir()
        archive = Path(tmp) / "source.tar"
        subprocess.run(["git", "archive", "-o", archive, rev], check=True)
        # -m: with the commit's file times, Cargo takes a later local build for this source.
        subprocess.run(["tar", "-xmf", archive, "-C", source], check=True)
        subprocess.run(
            ["cargo", "build", "--release", "--locked"],
            cwd=source,
            env=dict(os.environ, CARGO_TARGET_DIR=str(TARGET)),
            check=True,
        )
        pending = Path(tmp) / "tree"
        pending.mkdir()
        subprocess.run(
            ["install", "-m", "0755", TARGET / "release" / APP, pending / APP],
            check=True,
        )
        validate(pending)
        if revision() != rev:
            sys.exit("HEAD changed during build")
        pending.rename(tree)
    drop_old_output(tree.parent)
    print(tree, flush=True)


def drop_old_output(trees):
    """Keep this release tree and the one before it, and nothing Cargo cannot use again."""
    # Each build compiles in a new source path, so Cargo never reuses the app's own output.
    shutil.rmtree(TARGET / "release" / "build" / APP)
    newest = sorted(trees.glob(f"{APP}-*"), key=lambda t: t.stat().st_mtime, reverse=True)
    for old in newest[2:]:
        shutil.rmtree(old)


def client(*args, expected=None):
    env = dict(
        os.environ,
        RM_URL="https://releases.localdomain:9443",
        SSL_CERT_FILE="/etc/release-manager/nas-ca.pem",
    )
    if expected:
        env["RM_EXPECT_DIGEST"] = expected
    return subprocess.run([CLIENT, "client", *args], env=env, capture_output=True)


def job(action, digest=None):
    args = [f"action=app.{action}", f"hostId={HOST}", f"appId={APP}"]
    if digest:
        args.append(f"releaseDigest={digest}")
    result = client("run", *args)
    sys.stdout.buffer.write(result.stdout)
    sys.stdout.flush()
    sys.stderr.buffer.write(result.stderr)
    failure = f"app.{action} failed; check controller history before any further action"
    if result.returncode or not result.stdout.strip():
        sys.exit(failure)
    try:
        record = json.loads(result.stdout)
        if record["state"] != "succeeded" or record["output"]["ok"] is not True:
            sys.exit(failure)
        return record["output"].get("output")
    except (ValueError, KeyError, TypeError):
        sys.exit(failure)


def stage(tree, rev):
    validate(tree)
    metadata = [tree, rev, "1", git("log", "-1", "--format=%s", rev)]
    manifest = client("manifest", *metadata)
    manifest.check_returncode()
    digest = "sha256:" + hashlib.sha256(manifest.stdout).hexdigest()
    print(f"digest {digest}", flush=True)
    published = client("publish", HOST, APP, *metadata, expected=digest)
    published.check_returncode()
    actual = published.stdout.decode().strip()
    print(f"published {actual}", flush=True)
    if actual != digest:
        sys.exit("Published digest differs from manifest")
    job("stage", digest)


def switch(action, digest):
    print(f"{action} {digest}", flush=True)
    job(action, digest)
    status = job("status")
    if not (
        isinstance(status, dict)
        and status.get("requested")
        == status.get("installed")
        == status.get("running")
        == digest
        and status.get("health") == "healthy"
        and "diagnostic" in status
        and status["diagnostic"] is None
    ):
        sys.exit(f"Status did not confirm a healthy release {digest}")


def main(args):
    os.chdir(ROOT)
    os.environ.pop("RM_EXPECT_DIGEST", None)
    match args:
        case ["build" | "stage" as action]:
            rev = revision()
            tree = TARGET / "rm" / f"{APP}-{rev}"
            if action == "build":
                build(tree, rev)
            else:
                stage(tree, rev)
        case ["status"]:
            job("status")
        case ["activate" | "rollback" as action, digest] if re.fullmatch(
            r"sha256:[a-f0-9]{64}", digest
        ):
            switch(action, digest)
        case _:
            sys.exit(
                "Usage: ./deploy.sh build|stage|status or ./deploy.sh activate|rollback sha256:DIGEST"
            )


if __name__ == "__main__":
    try:
        main(sys.argv[1:])
    except subprocess.CalledProcessError as error:
        if error.stderr:
            sys.stderr.buffer.write(error.stderr)
        sys.exit(error.returncode)
    except OSError as error:
        sys.exit(str(error))
