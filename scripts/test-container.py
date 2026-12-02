"""Exercise the optional image with tiny offline fixtures and durable bind mounts."""

import argparse
import hashlib
import json
import os
import re
import subprocess
import tempfile
from pathlib import Path


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--image", required=True)
    args = parser.parse_args()
    if os.name != "posix":
        parser.error("run this fixture on Linux with a local Docker engine")
    with tempfile.TemporaryDirectory(prefix="modelprepper-container-") as directory:
        root = Path(directory)
        paths = {}
        for name in ["state", "primary", "backup", "incoming", "recovery"]:
            paths[name] = root / name
            paths[name].mkdir()
        payload = b"synthetic intake\n"
        (paths["incoming"] / "weights.txt").write_bytes(payload)

        def run(*command, recovery=False, success=True):
            # A recovery container cannot see the original catalog or primary.
            names = ["recovery", "backup"] if recovery else list(paths)[:4]
            mounts = []
            for name in names:
                mode = ",readonly" if name == "incoming" else ""
                destination = "state" if name == "recovery" else name
                mounts += [
                    "--mount",
                    f"type=bind,src={paths[name]},dst=/{destination}{mode}",
                ]
            result = subprocess.run(
                [
                    "docker",
                    "run",
                    "--rm",
                    "--pull=never",
                    "--network=none",
                    "--read-only",
                    "--cap-drop=ALL",
                    "--security-opt=no-new-privileges",
                    "--pids-limit=64",
                    "--user",
                    f"{os.getuid()}:{os.getgid()}",
                    *mounts,
                    args.image,
                    *command,
                ],
                capture_output=True,
                text=True,
                timeout=120,
            )
            if success:
                if result.returncode:
                    raise AssertionError(f"{command}: {result.stderr}")
                return json.loads(result.stdout)
            if result.returncode == 0:
                raise AssertionError(f"unexpected success: {command}")
            return json.loads(result.stdout or result.stderr)

        config = "/state/config.toml"
        run(
            "config",
            "init",
            "--output",
            config,
            "--catalog",
            "/state/catalog",
            "--volume",
            "/primary",
        )
        file = paths["state"] / "config.toml"
        text = re.sub(
            r"min_free_bytes = \d+", "min_free_bytes = 1048576", file.read_text()
        )
        file.write_text(text + '\n[[volumes]]\nlabel = "backup"\npath = "/backup"\n')
        run("init", "--config", config)
        status = run("status", "--config", config)
        assert all(volume["state"] == "mounted" for volume in status["volumes"])
        revision = "0" * 39 + "1"
        imported = run(
            "import",
            "--config",
            config,
            "--path",
            "/incoming",
            "--repo",
            "local/fixture",
            "--revision",
            revision,
            "--volume",
            "primary",
        )
        assert imported["provenance"] == "local-baseline"
        plan = imported["plan_id"]
        run("replica", "--config", config, "--plan", plan, "--volume", "backup")
        snapshot = run(
            "catalog-backup", "--config", config, "--output", "/state/snapshot.sqlite3"
        )
        assert (
            snapshot["sha256"]
            == hashlib.sha256(
                (paths["state"] / "snapshot.sqlite3").read_bytes()
            ).hexdigest()
        )

        # Fresh catalog, only the independently marked backup path is visible.
        run(
            "config",
            "init",
            "--output",
            config,
            "--catalog",
            "/state/catalog",
            "--volume",
            "/backup",
            recovery=True,
        )
        recovery_file = paths["recovery"] / "config.toml"
        recovery_file.write_text(
            recovery_file.read_text().replace('"primary"', '"backup"')
        )
        run("rebuild", "--config", config, recovery=True)
        verified = run(
            "verify-sealed", "--config", config, "--plan", plan, recovery=True
        )
        assert verified["matched"] is True
        assert (
            paths["backup"] / "preserved/local/fixture" / revision / "weights.txt"
        ).read_bytes() == payload
        assert (paths["incoming"] / "weights.txt").read_bytes() == payload
        # A different mounted marker must not be adopted by a restarted process.
        marker = paths["backup"] / ".modelprepper-volume.json"
        original = marker.read_bytes()
        identity = json.loads(original)
        identity["volume_id"] = "00000000-0000-4000-8000-000000000001"
        marker.write_text(json.dumps(identity))
        refused = run(
            "verify-sealed",
            "--config",
            config,
            "--plan",
            plan,
            recovery=True,
            success=False,
        )
        assert refused["ok"] is False
        assert refused["volume_state"] == "identity_mismatch"
        marker.write_bytes(original)
    print(
        "Offline container intake, restart, replica-only recovery and marker refusal passed."
    )


if __name__ == "__main__":
    main()
