//! Only a build-time trust root may authorise an update. All untrusted
//! bytes are checked before parsing, and only the checked bytes are unpacked.
use base64::{Engine, engine::general_purpose::STANDARD};
use minisign_verify::{PublicKey, Signature};

pub type Error = Box<dyn std::error::Error + Send + Sync>;
pub const LIMIT: u64 = 256 << 20;
fn decode(value: &str) -> Result<String, Error> {
    Ok(String::from_utf8(STANDARD.decode(value.trim())?)?)
}

pub fn verify(data: &[u8], encoded: &str) -> Result<(), Error> {
    if data.len() as u64 > LIMIT || encoded.len() > 8192 {
        return Err("Update too large".into());
    }
    let key = option_env!("LABELKIT_NATIVE_UPDATE_PUBLIC_KEY").ok_or("No pinned update key")?;
    let key = PublicKey::decode(&decode(key)?)?;
    let signature = Signature::decode(&decode(encoded)?)?;
    let mut verifier = key.verify_stream(&signature)?;
    verifier.update(data);
    verifier.finalize()?;
    Ok(())
}

#[cfg(any(windows, target_os = "linux"))]
pub mod portable;

#[cfg(all(unix, any(target_os = "macos", test)))]
mod install {
    use super::*;
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    use semver::Version;
    use std::{fs, os::unix::fs::PermissionsExt, path::PathBuf};
    use std::{io::Read, path::Path};

    const EXE: &str = "Contents/MacOS/labelkit-native";
    fn extract(bytes: &[u8], app: &Path) -> Result<(), Error> {
        let gz = flate2::read::GzDecoder::new(bytes);
        let mut archive = tar::Archive::new(gz.take(2 * LIMIT));
        let mut size = 0;
        for entry in archive.entries()? {
            let mut entry = entry?;
            let path = entry.path()?;
            let rel = path.strip_prefix("LabelKit.app")?;
            if entry.header().entry_type().is_dir() {
                continue;
            }
            if !entry.header().entry_type().is_file()
                || !matches!(
                    rel.to_str(),
                    Some(
                        EXE | "Contents/Info.plist"
                            | "Contents/Resources/icon.icns"
                            | "Contents/_CodeSignature/CodeResources"
                    )
                )
            {
                return Err("Unexpected bundle entry".into());
            }
            let dest = app.join(rel);
            size += entry.size().min(2 * LIMIT + 1);
            if size > 2 * LIMIT {
                return Err("Bundle too large".into());
            }
            fs::create_dir_all(dest.parent().unwrap())?;
            let mut file = fs::File::create_new(&dest)?;
            if std::io::copy(&mut entry, &mut file)? != entry.size() {
                return Err("Truncated entry".into());
            }
            file.sync_all()?;
        }
        fs::set_permissions(app.join(EXE), fs::Permissions::from_mode(0o755))?;
        Ok(())
    }

    fn version(app: &Path) -> Result<Version, Error> {
        let info = plist::Value::from_file(app.join("Contents/Info.plist"))?;
        let dict = info.as_dictionary().ok_or("Invalid bundle")?;
        let field = |key: &str| {
            dict.get(key)
                .and_then(|v| v.as_string())
                .ok_or("Missing bundle field")
        };
        if field("CFBundleIdentifier")? != "co.labelkit.desktop"
            || field("CFBundleExecutable")? != "labelkit-native"
        {
            return Err("Wrong application".into());
        }
        let v = Version::parse(field("CFBundleShortVersionString")?)?;
        if !v.pre.is_empty() || !v.build.is_empty() {
            return Err("Expected stable release".into());
        }
        Ok(v)
    }

    // Bind recovery to the exact pair of sibling directories exchanged. An
    // interrupted reverse exchange must not swap the failed version back in.
    fn identity(path: &Path) -> Result<String, Error> {
        use std::os::unix::fs::MetadataExt;
        let meta = path.symlink_metadata()?;
        if !meta.is_dir() {
            return Err("Expected bundle directory".into());
        }
        Ok(format!("{}-{}", meta.dev(), meta.ino()))
    }

    fn recover(
        active: &Path,
        journal: &Path,
        validate: impl Fn(&Path) -> Result<(), Error>,
    ) -> Result<bool, Error> {
        if !journal.try_exists()? {
            return Ok(false);
        }
        let record = fs::read_to_string(journal)?;
        let fields = record.lines().collect::<Vec<_>>();
        let [stage, old, new] = fields.as_slice() else {
            return Err("Invalid recovery record".into());
        };
        if !stage.starts_with(".labelkit-") || stage.contains('/') || old == new {
            return Err("Invalid recovery pair".into());
        }
        let dir = active.parent().ok_or("Missing installation")?.join(stage);
        if dir.is_symlink() {
            return Err("Unexpected recovery link".into());
        }
        let saved = dir.join("LabelKit.app");
        let current = identity(active)?;
        let other = identity(&saved)?;
        let swapped = current == *new && other == *old;
        if swapped {
            validate(&saved)?;
            if version(&saved)? >= version(active)? {
                return Err("Recovery version mismatch".into());
            }
            renameat_with(CWD, &saved, CWD, active, RenameFlags::EXCHANGE)?;
        } else if current != *old || other != *new {
            return Err("Installation changed during recovery. Both copies retained.".into());
        }
        fs::remove_file(journal)?;
        Ok(swapped)
    }

    fn replace(
        active: &Path,
        journal: &Path,
        data: &[u8],
        signature: &str,
        validate: impl Fn(&Path) -> Result<(), Error>,
        healthy: impl FnOnce(&Path) -> Result<(), Error>,
    ) -> Result<PathBuf, Error> {
        verify(data, signature)?;
        let parent = active.parent().ok_or("No bundle directory")?;
        if active.is_symlink() || active.file_name() != Some("LabelKit.app".as_ref()) {
            return Err("Unexpected install location".into());
        }
        let stage = tempfile::Builder::new()
            .prefix(".labelkit-")
            .tempdir_in(parent)?;
        let candidate = stage.path().join("LabelKit.app");
        extract(data, &candidate)?;
        validate(&candidate)?;
        if version(&candidate)? <= version(active)? {
            return Err("Update is not newer".into());
        }
        let record = format!(
            "{}\n{}\n{}\n",
            stage.path().file_name().unwrap().to_string_lossy(),
            identity(active)?,
            identity(&candidate)?
        );
        let mut pending =
            tempfile::NamedTempFile::new_in(journal.parent().ok_or("Missing recovery directory")?)?;
        std::io::Write::write_all(&mut pending, record.as_bytes())?;
        pending.as_file().sync_all()?;
        // Never allow TempDir teardown to discard either bundle after the swap.
        let _retained = stage.keep();
        pending.persist_noclobber(journal)?;
        renameat_with(CWD, &candidate, CWD, active, RenameFlags::EXCHANGE)?;
        if let Err(failure) = healthy(active) {
            recover(active, journal, validate)?;
            return Err(failure);
        }
        fs::remove_file(journal)?;
        Ok(candidate)
    }

    #[cfg(target_os = "macos")]
    pub fn apply(
        active: &Path,
        journal: &Path,
        data: &[u8],
        signature: &str,
        team: &str,
    ) -> Result<PathBuf, Error> {
        validate(active, team)?;
        replace(
            active,
            journal,
            data,
            signature,
            |p| validate(p, team),
            |p| {
                validate(p, team)?;
                smoke(p)
            },
        )
    }

    #[cfg(target_os = "macos")]
    pub fn restore(active: &Path, journal: &Path, team: &str) -> Result<bool, Error> {
        recover(active, journal, |p| validate(p, team))
    }

    #[cfg(target_os = "macos")]
    fn validate(path: &Path, team: &str) -> Result<(), Error> {
        use std::process::Command;
        if team.len() != 10
            || !team
                .bytes()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
        {
            return Err("Invalid Team ID".into());
        }

        let requirement = format!(
            r#"=anchor apple generic and identifier "co.labelkit.desktop" and certificate leaf[subject.OU] = "{team}""#
        );
        if !Command::new("/usr/bin/codesign")
            .args(["--verify", "--deep", "--strict", "-R", &requirement])
            .arg(path)
            .status()?
            .success()
            || !Command::new("/usr/sbin/spctl")
                .args(["--assess", "--type", "execute"])
                .arg(path)
                .status()?
                .success()
        {
            return Err("Update failed macOS trust checks".into());
        }
        Ok(())
    }

    #[cfg(target_os = "macos")]
    fn smoke(app: &Path) -> Result<(), Error> {
        use std::{
            process::{Command, Stdio},
            time::{Duration, Instant},
        };
        let log = tempfile::NamedTempFile::new()?;
        let mut child = Command::new(app.join(EXE))
            .env("LABELKIT_NATIVE_SMOKE", "1")
            .stderr(Stdio::from(log.reopen()?))
            .spawn()?;
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(30) {
            if child.try_wait()?.is_some() {
                return Err("Update exited on launch".into());
            }
            if fs::read_to_string(log.path())
                .is_ok_and(|s| s.contains("LabelKit native catalogue ready"))
            {
                child.kill()?;
                child.wait()?;
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        let _ = child.kill();
        child.wait()?;
        Err("Update did not launch".into())
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        #[cfg(target_os = "macos")]
        #[test]
        #[ignore = "package-test.sh supplies the signed ad hoc bundle"]
        fn launch_updated_bundle() -> Result<(), Error> {
            let root = tempfile::tempdir()?;
            let active = root.path().join("LabelKit.app");
            let bytes = fs::read(std::env::var("TEST_MAC_ARCHIVE")?)?;
            let signature = fs::read_to_string(std::env::var("TEST_MAC_SIG")?)?;
            extract(&bytes, &active)?;
            let info = active.join("Contents/Info.plist");
            let mut plist = plist::Value::from_file(&info)?;
            plist
                .as_dictionary_mut()
                .unwrap()
                .insert("CFBundleShortVersionString".into(), "0.0.1".into());
            plist.to_file_xml(info)?;
            assert!(
                std::process::Command::new("/usr/bin/codesign")
                    .args(["--force", "--sign", "-", "--timestamp=none"])
                    .arg(&active)
                    .status()?
                    .success()
            );
            let check = |p: &Path| -> Result<(), Error> {
                if !std::process::Command::new("/usr/bin/codesign")
                    .args(["--verify", "--strict"])
                    .arg(p)
                    .status()?
                    .success()
                {
                    return Err("Bad ad hoc bundle".into());
                }
                Ok(())
            };
            let old = replace(
                &active,
                &root.path().join("pending"),
                &bytes,
                &signature,
                check,
                smoke,
            )?;
            check(&old)?;
            check(&active)?;
            smoke(&old)?;
            Ok(())
        }

        #[test]
        #[ignore = "verify-test.sh provides a freshly signed archive"]
        fn atomic_install_and_rollback() -> Result<(), Error> {
            let temp = tempfile::tempdir()?;
            let active = temp.path().join("LabelKit.app");
            let bytes = fs::read(std::env::var("TEST_ARCHIVE")?)?;
            let sig = fs::read_to_string(std::env::var("TEST_SIGNATURE")?)?;
            extract(&bytes, &active)?;
            let plist = active.join("Contents/Info.plist");
            fs::write(
                &plist,
                fs::read_to_string(&plist)?.replace("1.2.3", "1.2.2"),
            )?;
            fs::write(active.join(EXE), b"previous")?;
            let journal = temp.path().join("pending");
            let mut modified = bytes.clone();
            modified[0] ^= 1;
            assert!(replace(&active, &journal, &modified, &sig, |_| Ok(()), |_| Ok(())).is_err());
            assert!(
                replace(
                    &active,
                    &journal,
                    &bytes,
                    &sig,
                    |_| Err("invalid codesign".into()),
                    |_| Ok(())
                )
                .is_err()
            );
            let failure = replace(
                &active,
                &journal,
                &bytes,
                &sig,
                |_| Ok(()),
                |app| {
                    assert_eq!(fs::read(app.join(EXE))?, b"replacement");
                    Err("launch failed".into())
                },
            )
            .unwrap_err();
            assert_eq!(failure.to_string(), "launch failed");
            assert_eq!(fs::read(active.join(EXE))?, b"previous");
            // Simulate process loss after exchange but before the health verdict.
            let interrupted = std::panic::catch_unwind(|| {
                let _ = replace(
                    &active,
                    &journal,
                    &bytes,
                    &sig,
                    |_| Ok(()),
                    |_| panic!("interrupted"),
                );
            });
            assert!(interrupted.is_err());
            assert_eq!(fs::read(active.join(EXE))?, b"replacement");
            let receipt = fs::read(&journal)?;
            assert!(recover(&active, &journal, |_| Err("untrusted backup".into())).is_err());
            assert!(journal.exists());
            assert!(recover(&active, &journal, |_| Ok(()))?);
            assert_eq!(fs::read(active.join(EXE))?, b"previous");
            // A crash after rollback, or before the initial exchange, leaves the original active.
            fs::write(&journal, receipt)?;
            assert!(!recover(&active, &journal, |_| Ok(()))?);
            assert_eq!(fs::read(active.join(EXE))?, b"previous");
            assert!(!journal.exists());
            let backup = replace(&active, &journal, &bytes, &sig, |_| Ok(()), |_| Ok(()))?;
            assert_eq!(fs::read(backup.join(EXE))?, b"previous");
            assert_eq!(fs::read(active.join(EXE))?, b"replacement");
            assert!(replace(&active, &journal, &bytes, &sig, |_| Ok(()), |_| Ok(())).is_err());
            Ok(())
        }
    }
}
#[cfg(target_os = "macos")]
pub use install::{apply, restore};
