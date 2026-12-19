use labelkit_verify::{Error, LIMIT};
use reqwest::{Client, Url};
use std::time::Duration;

async fn download(client: &Client, url: Url, max: u64) -> Result<Vec<u8>, Error> {
    let mut response = client.get(url).send().await?.error_for_status()?;
    if response.status() != reqwest::StatusCode::OK {
        return Err("Expected complete response".into());
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if (bytes.len() + chunk.len()) as u64 > max {
            return Err("Response exceeds update limit".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

// Each OS and architecture has a separate channel. No auth, feed-specified hosts or redirects.
pub(super) async fn check(lock_path: std::path::PathBuf) -> Result<(), Error> {
    #[cfg(target_os = "macos")]
    let team = option_env!("LABELKIT_NATIVE_TEAM").ok_or("Missing Team ID")?;
    let base = Url::parse(option_env!("LABELKIT_NATIVE_CHANNEL").ok_or("No native channel")?)?;
    if base.scheme() != "https"
        || !base.path().ends_with('/')
        || base.query().is_some()
        || base.fragment().is_some()
        || !base.username().is_empty()
        || base.password().is_some()
    {
        return Err("Invalid native channel".into());
    }
    #[cfg(target_os = "macos")]
    let active = installation()?;
    let client = Client::builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(180))
        .build()?;
    #[cfg(target_os = "macos")]
    let (platform, file) = ("darwin", "LabelKit.app.tar.gz");
    #[cfg(not(target_os = "macos"))]
    let (platform, file) = (std::env::consts::OS, "LabelKit.tar.gz");
    let url = base.join(&format!("{platform}-{}/", std::env::consts::ARCH))?;
    let signature =
        String::from_utf8(download(&client, url.join(&format!("{file}.sig"))?, 8192).await?)?;
    let archive = download(&client, url.join(file)?, LIMIT).await?;
    tokio::task::spawn_blocking(move || {
        let lock = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&lock_path)?;
        lock.try_lock()?;
        #[cfg(not(target_os = "macos"))]
        return labelkit_verify::portable::stage(
            &labelkit_verify::portable::directory()?,
            &archive,
            &signature,
        );
        #[cfg(target_os = "macos")]
        labelkit_verify::apply(
            &active,
            &lock_path.with_file_name("update.pending"),
            &archive,
            &signature,
            team,
        )
    })
    .await??;
    Ok(())
}

#[cfg(target_os = "macos")]
fn installation() -> Result<std::path::PathBuf, Error> {
    let exe = std::env::current_exe()?.canonicalize()?;
    let active = exe.ancestors().nth(3).ok_or("Missing bundle")?.to_owned();
    if exe != active.join("Contents/MacOS/labelkit-native") {
        return Err("Unexpected executable".into());
    }

    if active.file_name() != Some("LabelKit.app".as_ref()) {
        return Err("Unexpected bundle name".into());
    }
    Ok(active)
}

#[cfg(target_os = "macos")]
pub(super) fn restore(profile: &std::path::Path) -> Result<(), Error> {
    let journal = profile.join("update.pending");
    if !journal.try_exists()? {
        return Ok(());
    }
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(profile.join("update.lock"))?;
    lock.try_lock()?;
    let team = option_env!("LABELKIT_NATIVE_TEAM").ok_or("Missing Team ID")?;
    if labelkit_verify::restore(&installation()?, &journal, team)? {
        return Err("Interrupted update rolled back. Quit and reopen LabelKit.".into());
    }
    Ok(())
}
