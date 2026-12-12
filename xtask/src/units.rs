//! Verify the systemd service and timer syntax without installing either.

use std::fs;
use std::path::Path;
use std::process::Command;

use crate::{Result, io};

pub fn main(binary: &Path) -> Result<()> {
    let binary = fs::canonicalize(binary).map_err(io(binary.display()))?;
    let units = tempfile::Builder::new()
        .prefix("modelprepper-units-")
        .tempdir()
        .map_err(io("temporary folder"))?;
    let mut paths = Vec::new();
    for name in ["modelprepper-vault.service", "modelprepper-vault.timer"] {
        let source = crate::root().join("deploy").join("systemd").join(name);
        let text = fs::read_to_string(&source).map_err(io(source.display()))?;
        // Verify against an existing executable; never install into /usr/local.
        let text = text.replace("/usr/local/bin/modelprepper", &binary.to_string_lossy());
        let path = units.path().join(name);
        fs::write(&path, text).map_err(io(path.display()))?;
        paths.push(path);
    }
    let mount = units.path().join("srv-model\\x2ddata.mount");
    fs::write(
        &mount,
        "[Mount]\nWhat=/dev/disk/by-uuid/REPLACE_WITH_DATA_UUID\nWhere=/srv/model-data\nType=ext4\n",
    )
    .map_err(io(mount.display()))?;
    paths.push(mount);
    crate::run::check(
        Command::new("systemd-analyze")
            .args(["verify", "--man=no"])
            .args(&paths),
    )?;
    println!("Service/timer syntax verified; no unit was installed or started.");
    Ok(())
}
