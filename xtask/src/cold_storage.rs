//! Offline archive drill. No user config, credentials or network endpoints.
use crate::{Result, run};
use std::{fs, path::Path, process::Command, time::Duration};

fn execute(cmd: &mut Command) -> Result<String> {
    let out = run::capture(cmd, Duration::from_secs(60))?;
    if !out.ok() {
        return Err(format!(
            "archive drill failed: {} {}",
            out.stderr, out.stdout
        ));
    }
    Ok(out.stdout)
}

pub fn drill(binary: &Path, rclone: &Path) -> Result<()> {
    let err = |e: std::io::Error| e.to_string();
    let tmp = tempfile::tempdir().map_err(err)?;
    let dir = tmp.path().canonicalize().map_err(err)?;
    let mp = binary.canonicalize().map_err(err)?;
    let rc = rclone.canonicalize().map_err(err)?;
    let command = |program: &Path| {
        let mut c = Command::new(program);
        c.current_dir(&dir).env_clear().env("HOME", &dir);
        if let Some(root) = std::env::var_os("SystemRoot") {
            c.env("SystemRoot", root);
        }
        c
    };
    let cli = |action: &str| {
        let mut c = command(&mp);
        c.args([action, "--json"]);
        c
    };
    let config = dir.join("vault.toml");
    execute(
        cli("setup")
            .arg("--config")
            .arg(&config)
            .arg("--root")
            .arg(dir.join("vault"))
            .args(["--budget", "1GB", "--reserve", "1MB", "--yes"]),
    )?;
    let src = dir.join("fixture");
    fs::create_dir(&src).map_err(err)?;
    fs::write(src.join("weights.bin"), b"offline model fixture").map_err(err)?;
    let imported = execute(
        cli("import")
            .arg("--config")
            .arg(&config)
            .arg("--path")
            .arg(&src)
            .args([
                "--repo",
                "example/fixture",
                "--revision",
                "0123456789abcdef0123456789abcdef01234567",
                "--volume",
                "primary",
            ]),
    )?;
    let info: serde_json::Value = serde_json::from_str(&imported).map_err(|e| e.to_string())?;
    let plan = info["plan_id"].as_str().ok_or("import omitted plan_id")?;
    let bag = dir.join("bag");
    execute(
        cli("export-bagit")
            .arg("--config")
            .arg(&config)
            .args(["--plan", plan, "--output"])
            .arg(&bag),
    )?;
    let verify = |p: &Path| execute(cli("verify-bagit").arg("--bag").arg(p));
    verify(&bag)?;

    let config = dir.join("drill.conf");
    let local = |args: &[&str]| {
        let mut c = command(&rc);
        c.arg("--config")
            .arg(&config)
            .args(["--retries", "1", "--low-level-retries", "1"])
            .args(args);
        c
    };
    // Throwaway passwords for public fixture bytes only.
    let key = execute(&mut local(&["obscure", "fixture-password"]))?;
    let salt = execute(&mut local(&["obscure", "fixture-salt"]))?;
    let mut settings = String::new();
    for name in ["cipher", "returned"] {
        settings.push_str(&format!("[{name}]\ntype = crypt\nremote = ./{name}\nfilename_encryption = standard\ndirectory_name_encryption = true\npassword = {}\npassword2 = {}\n",key.trim(),salt.trim()));
    }
    fs::write(&config, settings).map_err(err)?;
    let copy = |from: &str, to: &str| local(&["copy", "--immutable", from, to]);
    execute(&mut copy("bag", "cipher:"))?;
    execute(&mut local(&["check", "--download", "bag", "cipher:"]))?;
    execute(&mut copy("cipher", "returned"))?;
    execute(&mut copy("returned:", "restored"))?;
    let restored = dir.join("restored");
    verify(&restored)?;
    for tag in ["tagmanifest-sha256.txt", "tagmanifest-sha512.txt"] {
        if fs::read(bag.join(tag)).map_err(err)? != fs::read(restored.join(tag)).map_err(err)? {
            return Err("restored bag differs from the original".into());
        }
    }
    let mut damaged = false;
    for entry in fs::read_dir(dir.join("returned")).map_err(err)? {
        let path = entry.map_err(err)?.path();
        if path.is_file() {
            let mut bytes = fs::read(&path).map_err(err)?;
            if !bytes.starts_with(b"RCLONE\0\0") || path.extension().is_some() {
                return Err("expected encrypted tags and filenames".into());
            }
            if !damaged {
                *bytes.last_mut().ok_or("empty ciphertext")? ^= 1;
                fs::write(&path, bytes).map_err(err)?;
                damaged = true;
            }
        }
    }
    let result = run::capture(&mut copy("returned:", "broken"), Duration::from_secs(60))?;
    if !damaged || result.ok() || verify(&dir.join("broken")).is_ok() {
        return Err("corrupt archive was not rejected".into());
    }
    verify(&bag)?;
    println!("Encrypted BagIt round trip passed. Corruption rejected and original verified.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    #[test]
    fn s3_retains_private_storage_without_granting_access() {
        let stack: Value =
            serde_json::from_str(include_str!("../../examples/archive/aws.json")).unwrap();
        let resources = stack["Resources"].as_object().unwrap();
        assert_eq!(resources.len(), 2);
        for resource in resources.values() {
            assert_eq!(resource["DeletionPolicy"], "Retain");
            assert_eq!(resource["UpdateReplacePolicy"], "Retain");
        }
        let bucket = &resources["ArchiveBucket"]["Properties"];
        assert_eq!(
            bucket["OwnershipControls"]["Rules"][0]["ObjectOwnership"],
            "BucketOwnerEnforced"
        );
        assert_eq!(
            bucket["PublicAccessBlockConfiguration"],
            json!({
                "BlockPublicAcls":true,"IgnorePublicAcls":true,
                "BlockPublicPolicy":true,"RestrictPublicBuckets":true
            })
        );
        assert_eq!(
            bucket["BucketEncryption"]["ServerSideEncryptionConfiguration"][0]["ServerSideEncryptionByDefault"]
                ["SSEAlgorithm"],
            "AES256"
        );
        assert!(bucket.get("LifecycleConfiguration").is_none());
        let rules = resources["ArchiveBucketPolicy"]["Properties"]["PolicyDocument"]["Statement"]
            .as_array()
            .unwrap();
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0]["Effect"], "Deny");
        assert_eq!(rules[0]["Principal"], "*");
        assert_eq!(rules[0]["Action"], "s3:*");
        assert_eq!(
            rules[0]["Condition"]["Bool"]["aws:SecureTransport"],
            "false"
        );
        assert_eq!(
            rules[0]["Resource"],
            json!([
                {"Fn::GetAtt":["ArchiveBucket","Arn"]},{"Fn::Sub":"${ArchiveBucket.Arn}/*"}
            ])
        );
    }

    #[test]
    fn azure_uses_private_blob_access_without_keys_or_role_grants() {
        let stack: Value =
            serde_json::from_str(include_str!("../../examples/archive/azure.json")).unwrap();
        let resources = stack["resources"].as_array().unwrap();
        assert_eq!(resources.len(), 2);
        assert_eq!(resources[0]["type"], "Microsoft.Storage/storageAccounts");
        assert_eq!(resources[0]["kind"], "StorageV2");
        assert_eq!(resources[0]["sku"]["name"], "Standard_LRS");
        let account = &resources[0]["properties"];
        for key in [
            "allowBlobPublicAccess",
            "allowSharedKeyAccess",
            "allowCrossTenantReplication",
        ] {
            assert_eq!(account[key], false);
        }
        assert_eq!(account["supportsHttpsTrafficOnly"], true);
        assert_eq!(account["minimumTlsVersion"], "TLS1_2");
        assert_eq!(
            resources[1]["type"],
            "Microsoft.Storage/storageAccounts/blobServices/containers"
        );
        assert_eq!(resources[1]["properties"]["publicAccess"], "None");
        assert!(stack.get("outputs").is_none());
    }
}
