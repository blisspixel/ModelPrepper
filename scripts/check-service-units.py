"""Validate service syntax without installing units or starting a service."""

import argparse
import shutil
import subprocess
import tempfile
from pathlib import Path


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    args = parser.parse_args()
    binary = args.binary.resolve(strict=True)
    root = Path(__file__).resolve().parent.parent
    with tempfile.TemporaryDirectory(prefix="modelprepper-units-") as directory:
        units = Path(directory)
        for name in ["modelprepper-vault.service", "modelprepper-vault.timer"]:
            text = (root / "deploy" / "systemd" / name).read_text()
            # Verify with an existing executable; do not install into /usr/local.
            text = text.replace("/usr/local/bin/modelprepper", str(binary))
            (units / name).write_text(text)
        (units / "srv-model\\x2ddata.mount").write_text(
            "[Mount]\nWhat=/dev/disk/by-uuid/REPLACE_WITH_DATA_UUID\n"
            "Where=/srv/model-data\nType=ext4\n"
        )
        subprocess.run(
            [
                shutil.which("systemd-analyze") or "systemd-analyze",
                "verify",
                "--man=no",
                str(units / "modelprepper-vault.service"),
                str(units / "modelprepper-vault.timer"),
                str(units / "srv-model\\x2ddata.mount"),
            ],
            check=True,
        )
    print("Service/timer syntax verified; no unit was installed or started.")


if __name__ == "__main__":
    main()
