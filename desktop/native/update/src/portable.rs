//! Side-by-side updates for read-only installations and locked Windows DLLs.
//! Keep signed archives at rest. Extract a new, private copy on every launch.
use super::{Error, LIMIT, verify};
use semver::Version;
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};
use tempfile::{NamedTempFile, TempDir};

#[cfg(windows)]
pub const HOST: &str = "LabelKit.exe";
#[cfg(windows)]
const FILES: &[&str] = &[
    HOST,
    "LabelKit.dll",
    "LabelKit.runtimeconfig.json",
    "LabelKit.deps.json",
    "labelkit_native.dll",
    "manifest",
];
#[cfg(target_os = "linux")]
pub const HOST: &str = "labelkit-native";
#[cfg(target_os = "linux")]
const FILES: &[&str] = &[HOST, "liblabelkit_native.so", "manifest"];

pub fn directory() -> Result<PathBuf, Error> {
    let dir = dirs::data_local_dir()
        .ok_or("Missing data directory")?
        .join("co.labelkit.desktop.updates")
        .join(std::env::consts::ARCH);
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.recursive(true).create(&dir)?;
    if !dir.symlink_metadata()?.is_dir() {
        return Err("Invalid update directory".into());
    }
    Ok(dir)
}

fn lock(dir: &Path) -> Result<fs::File, Error> {
    let file = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join("install.lock"))?;
    file.try_lock()?;
    Ok(file)
}

fn extract(dir: &Path, bytes: &[u8]) -> Result<(Version, TempDir), Error> {
    let tmp = tempfile::tempdir_in(dir)?;
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(bytes).take(2 * LIMIT));
    let mut remaining = 2 * LIMIT;
    for member in tar.entries()? {
        let mut member = member?;
        let name = member.path_bytes();
        let file = FILES
            .iter()
            .find(|f| f.as_bytes() == name.as_ref())
            .ok_or("Unknown update file")?;
        if !member.header().entry_type().is_file()
            || member.size() > remaining
            || (*file == "manifest" && member.size() > 128)
        {
            return Err("Invalid update entry".into());
        }
        remaining -= member.size();
        let mut output = fs::File::create_new(tmp.path().join(file))?;
        if std::io::copy(&mut member, &mut output)? != member.size() {
            return Err("Incomplete update".into());
        }
    }
    if FILES.iter().any(|f| !tmp.path().join(f).is_file()) {
        return Err("Missing application files".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(tmp.path().join(HOST), fs::Permissions::from_mode(0o700))?;
    }
    let identity = fs::read_to_string(tmp.path().join("manifest"))?;
    let prefix = format!(
        "co.labelkit.desktop {} {} ",
        std::env::consts::OS,
        std::env::consts::ARCH
    );
    let version = Version::parse(
        identity
            .trim_end()
            .strip_prefix(&prefix)
            .ok_or("Wrong application or platform")?,
    )?;
    if !version.build.is_empty() || !version.pre.is_empty() {
        return Err("Expected stable version".into());
    }
    Ok((version, tmp))
}

fn read_package(dir: &Path, file: &str) -> Result<(Version, TempDir), Error> {
    let path = dir.join(file);
    if !path.symlink_metadata()?.is_file() {
        return Err("Invalid update file".into());
    }
    let mut data = Vec::new();
    fs::File::open(path)?
        .take(LIMIT + 8194)
        .read_to_end(&mut data)?;
    let split = data
        .iter()
        .take(8193)
        .position(|b| *b == b'\n')
        .ok_or("Missing signature")?;
    let bytes = &data[split + 1..];
    verify(bytes, std::str::from_utf8(&data[..split])?)?;
    extract(dir, bytes)
}

fn write_package(dir: &Path, name: &str, data: &[u8], signature: &str) -> Result<(), Error> {
    let mut next = NamedTempFile::new_in(dir)?;
    writeln!(next, "{}", signature.trim())?;
    next.write_all(data)?;
    next.as_file().sync_all()?;
    next.persist(dir.join(name))?;
    #[cfg(unix)]
    fs::File::open(dir)?.sync_all()?;
    Ok(())
}

pub fn stage(dir: &Path, bytes: &[u8], signature: &str) -> Result<(), Error> {
    verify(bytes, signature)?;
    let _lock = lock(dir)?;
    let (version, _) = extract(dir, bytes)?;
    let mut floor = Version::parse(env!("CARGO_PKG_VERSION"))?;
    for name in ["active", "pending"] {
        if dir.join(name).try_exists()? {
            floor = floor.max(read_package(dir, name)?.0);
        }
    }
    if version <= floor {
        return Err("Update is not newer".into());
    }
    write_package(dir, "pending", bytes, signature)
}

fn smoke(dir: &Path, version: &Version) -> Result<(), Error> {
    let log = NamedTempFile::new_in(dir)?;
    let mut child = Command::new(dir.join(HOST))
        .env("LABELKIT_NATIVE_SMOKE", "1")
        .stderr(Stdio::from(log.reopen()?))
        .spawn()?;
    let deadline = Instant::now() + Duration::from_secs(30);
    let success = (|| -> Result<bool, Error> {
        while Instant::now() < deadline && child.try_wait()?.is_none() {
            let mut output = String::new();
            fs::File::open(log.path())?
                .take(65536)
                .read_to_string(&mut output)?;
            if output
                .lines()
                .any(|line| line == format!("LabelKit native catalogue ready {version}"))
            {
                return Ok(true);
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        Ok(false)
    })();
    let _ = child.kill();
    child.wait()?;
    if !success? {
        return Err("New application failed startup".into());
    }
    Ok(())
}

// The old slot is left intact until a fresh process has opened its in-memory
// catalogue. A crash before atomic publication simply retries the pending slot.
fn select(
    dir: &Path,
    health: impl FnOnce(&Path, &Version) -> Result<(), Error>,
) -> Result<Option<TempDir>, Error> {
    let _lock = lock(dir)?;
    let base = Version::parse(env!("CARGO_PKG_VERSION"))?;
    let active = if dir.join("active").try_exists()? {
        Some(read_package(dir, "active")?)
    } else {
        None
    };
    let pending = dir.join("pending");
    if pending.try_exists()? {
        let attempt = (|| -> Result<TempDir, Error> {
            let (version, tmp) = read_package(dir, "pending")?;
            if version <= base || active.as_ref().is_some_and(|(v, _)| v >= &version) {
                return Err("Refusing rollback".into());
            }
            health(tmp.path(), &version)?;
            fs::rename(&pending, dir.join("active"))?;
            Ok(tmp)
        })();
        match attempt {
            Ok(app) => return Ok(Some(app)),
            Err(error) => {
                eprintln!("Update rejected: {error}");
                fs::rename(pending, dir.join("rejected"))?;
            }
        }
    }
    Ok(active.filter(|(v, _)| v > &base).map(|(_, app)| app))
}

pub fn launch() -> Result<(), Error> {
    let active = if !cfg!(debug_assertions)
        && option_env!("LABELKIT_NATIVE_PRODUCTION") == Some("1")
        && option_env!("LABELKIT_NATIVE_UPDATE_PUBLIC_KEY").is_some()
        && option_env!("LABELKIT_NATIVE_CHANNEL").is_some()
    {
        select(&directory()?, smoke)?
    } else {
        None
    };
    let exe = std::env::current_exe()?;
    let folder = active
        .as_ref()
        .map(TempDir::path)
        .unwrap_or(exe.parent().ok_or("Missing package")?);
    let status = Command::new(folder.join(HOST))
        .args(std::env::args_os().skip(1))
        .status()?;
    if !status.success() {
        return Err("Desktop host failed".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{Engine, engine::general_purpose::STANDARD};

    // Signed inert text files, never run as executables. The private key was discarded.
    fn fixture(os: &str, version: &str) -> (Vec<u8>, String) {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join(format!("tests/portable/{os}-{version}.txt"));
        let data = fs::read_to_string(path).unwrap();
        let mut lines = data.lines();
        let signature = lines.next().unwrap().to_string();
        (STANDARD.decode(lines.next().unwrap()).unwrap(), signature)
    }

    #[test]
    #[ignore = "requires disposable public key and packaged host"]
    fn portable_upgrade_and_rollback() -> Result<(), Error> {
        let root = tempfile::tempdir()?;
        let dir = root.path();
        let os = std::env::consts::OS;
        let (one, s1) = fixture(os, "1.0.0");
        let (two, s2) = fixture(os, "2.0.0");
        let (other, s3) = fixture(if os == "linux" { "windows" } else { "linux" }, "1.0.0");
        assert!(stage(dir, &other, &s3).is_err());
        assert!(stage(dir, &two, &s1).is_err());
        stage(dir, &one, &s1)?;
        assert!(stage(dir, &one, &s1).is_err());
        select(dir, |_, _| Ok(()))?.unwrap();
        let original = fs::read(dir.join("active"))?;
        stage(dir, &two, &s2)?;
        assert!(std::panic::catch_unwind(|| select(dir, |_, _| panic!("interrupted"))).is_err());
        assert_eq!(fs::read(dir.join("active"))?, original);
        let rollback = select(dir, |_, _| Err("startup failed".into()))?.unwrap();
        assert_eq!(
            fs::read_to_string(rollback.path().join(HOST))?,
            "Inert test fixture 1.0.0"
        );
        assert_eq!(fs::read(dir.join("active"))?, original);
        stage(dir, &two, &s2)?;
        fs::OpenOptions::new()
            .append(true)
            .open(dir.join("pending"))?
            .write_all(b"tamper")?;
        assert!(select(dir, |_, _| panic!("tampered code ran"))?.is_some());
        assert_eq!(fs::read(dir.join("active"))?, original);
        stage(dir, &two, &s2)?;
        select(dir, |_, _| Ok(()))?.unwrap();
        assert!(stage(dir, &one, &s1).is_err());
        assert_eq!(read_package(dir, "active")?.0, Version::new(2, 0, 0));
        fs::write(dir.join("active"), b"tamper")?;
        assert!(select(dir, |_, _| Ok(())).is_err());
        // Separately exercise the actual host's readiness handshake from an extracted package.
        let bytes = fs::read(std::env::var_os("TEST_PORTABLE_PACKAGE").unwrap())?;
        let (version, app) = extract(dir, &bytes)?;
        smoke(app.path(), &version)
    }
}
