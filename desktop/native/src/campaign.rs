//! Offline campaign preparation. No network request or post approval happens here.
use super::*;

pub(super) fn proposals(detail: ReleaseDetail, voice: &str, link: &str) -> CmdResult<Value> {
    let release = detail.release;
    let artist = release.display_artist_name.as_deref().unwrap_or_default();
    let date = release
        .release_date
        .as_deref()
        .and_then(labelkit_core::db::valid_date);
    let Some(date) = date.filter(|_| !artist.trim().is_empty() && !release.title.trim().is_empty())
    else {
        return Err("Set the artist, title and release date in the catalogue first.".into());
    };
    let mut tags = Vec::new();
    for tag in [
        detail.label.name.as_str(),
        artist,
        release.genre.as_deref().unwrap_or_default(),
    ] {
        let clean: String = tag
            .chars()
            .filter(|c| c.is_alphanumeric() || *c == '_')
            .collect();
        if !clean.is_empty() && !tags.contains(&clean) {
            tags.push(clean);
        }
    }
    let hashtags = tags
        .iter()
        .map(|t| format!("#{t}"))
        .collect::<Vec<_>>()
        .join(" ");
    let intro = if voice.trim().is_empty() {
        &detail.label.name
    } else {
        voice.trim()
    };
    let name = format!("{artist} — {}", release.title);
    let mut rows = Vec::new();
    for (stage, offset, line) in [
        (
            "Pre-save teaser",
            -7,
            format!("Pre-save {name} · {}", european(date)),
        ),
        ("Release day", 0, format!("{name} is out today.")),
        (
            "One week later",
            7,
            format!("One week with {name}. Listen again."),
        ),
    ] {
        let day = date
            .checked_add(time::Duration::days(offset))
            .ok_or("Date outside campaign range.")?;
        let mut caption = format!("{intro}\n{line}");
        if offset < 0 && !link.trim().is_empty() {
            caption.push('\n');
            caption.push_str(link.trim());
        }
        rows.push(serde_json::json!({"stage":stage,"date":european(day),"time":"18:00","caption":caption,"hashtags":hashtags}));
    }
    Ok(Value::Array(rows))
}

pub(super) fn european(date: time::Date) -> String {
    format!(
        "{:02}-{:02}-{:04}",
        date.day(),
        u8::from(date.month()),
        date.year()
    )
}

use crate::promote::{campaign_asset, campaign_upload};
use sha2::{Digest, Sha256};
use std::io::Read;

fn checksum(data: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut hex = String::with_capacity(64);
    for byte in Sha256::digest(data) {
        write!(hex, "{byte:02x}").expect("write to string");
    }
    hex
}

async fn checked(db: &AppState, id: &str, asset: &Asset) -> CmdResult<Vec<u8>> {
    let bytes = campaign_asset(db, id.into(), asset.id.clone()).await?;
    if checksum(&bytes) != asset.sha256 {
        return Err("File changed. Attach it again.".into());
    }
    Ok(bytes)
}

fn highlight(peaks: &[f64], duration: f64, length: u32) -> CmdResult<f64> {
    if !(15..=30).contains(&length)
        || !duration.is_finite()
        || duration < length as f64
        || peaks.is_empty()
    {
        return Err("Choose 15–30 seconds within the master.".into());
    }
    let count = ((peaks.len() as f64 * length as f64 / duration).round() as usize).max(1);
    let (mut sum, mut best, mut first) = (0.0, 0.0, 0);
    for (i, p) in peaks.iter().enumerate() {
        if !(0.0..=1.0).contains(p) {
            return Err("Invalid waveform peak.".into());
        }
        sum += p * p;
        if i >= count {
            sum -= peaks[i - count].powi(2);
        }
        if i + 1 >= count && sum > best {
            best = sum;
            first = i + 1 - count;
        }
    }
    if best == 0.0 {
        return Err("No audio found in this waveform.".into());
    }
    Ok((duration - length as f64).min(first as f64 * duration / peaks.len() as f64))
}

#[derive(serde::Deserialize)]
struct Waveform {
    points: usize,
    peaks: Vec<f64>,
    duration_seconds: f64,
    sample_rate: u32,
    channels: u16,
}

fn analyse(wav: &[u8], waveform: &str, length: u32) -> CmdResult<f64> {
    let mut reader = hound::WavReader::new(std::io::Cursor::new(wav)).map_err(err)?;
    let spec = reader.spec();
    if spec.channels == 0 || spec.sample_rate == 0 {
        return Err("Invalid WAV format.".into());
    }
    let duration = reader.duration() as f64 / spec.sample_rate as f64;
    let peaks = if waveform.is_empty() {
        let stride = spec.sample_rate.div_ceil(10) as usize * spec.channels as usize;
        let mut peaks = Vec::<f64>::new();
        let mut add = |i: usize, x: f64| {
            if i.is_multiple_of(stride) {
                peaks.push(0.0);
            }
            let index = i / stride;
            peaks[index] = peaks[index].max(x.abs().min(1.0));
        };
        match spec.sample_format {
            hound::SampleFormat::Float => {
                for (i, v) in reader.samples::<f32>().enumerate() {
                    add(i, v.map_err(err)? as f64);
                }
            }
            hound::SampleFormat::Int => {
                let scale = 2f64.powi(spec.bits_per_sample as i32 - 1);
                for (i, v) in reader.samples::<i32>().enumerate() {
                    add(i, v.map_err(err)? as f64 / scale);
                }
            }
        }
        peaks
    } else {
        let mut data = Vec::new();
        std::fs::File::open(waveform)
            .map_err(err)?
            .take(2_000_001)
            .read_to_end(&mut data)
            .map_err(err)?;
        if data.len() > 2_000_000 {
            return Err("Choose a waveform under 2 MB.".into());
        }
        let w: Waveform = serde_json::from_slice(&data).map_err(err)?;
        if w.points != w.peaks.len()
            || (w.duration_seconds - duration).abs() > 0.1
            || w.channels != spec.channels
            || w.sample_rate != spec.sample_rate
        {
            return Err("Choose the AudioKit waveform for this master.".into());
        }
        w.peaks
    };
    highlight(&peaks, duration, length)
}

fn poster(art: &image::RgbImage, lines: [&str; 3], portrait: bool) -> CmdResult<image::RgbImage> {
    use image::{Rgb, RgbImage, imageops};
    let (w, h, size, top) = if portrait {
        (720, 1280, 648, 171)
    } else {
        (1080, 1080, 760, 38)
    };
    let mut canvas = RgbImage::from_pixel(w, h, Rgb([17, 17, 20]));
    let cover = imageops::resize(art, size, size, imageops::FilterType::Lanczos3);
    imageops::replace(&mut canvas, &cover, ((w - size) / 2).into(), top);
    let font = fontdue::Font::from_bytes(
        include_bytes!("../../core/assets/fonts/SpaceGrotesk-Bold.ttf").as_slice(),
        Default::default(),
    )
    .map_err(err)?;
    for (n, line) in lines.into_iter().enumerate() {
        let px = [64., 46., 36.][n] * w as f32 / 1080.;
        let width = |px| {
            line.chars()
                .map(|ch| font.metrics(ch, px).advance_width)
                .sum::<f32>()
        };
        let px = px * (w as f32 * 0.89 / width(px).max(1.)).min(1.);
        let mut x = (w as f32 - width(px)) / 2.;
        let y = if portrait {
            902 + 48 * n as i32
        } else {
            884 + 70 * n as i32
        };
        let ink = if n == 2 {
            [255, 193, 112]
        } else {
            [255, 255, 255]
        };
        for ch in line.chars() {
            let (m, raster) = font.rasterize(ch, px);
            for (i, &alpha) in raster.iter().enumerate() {
                let gx = x as i32 + m.xmin + (i % m.width) as i32;
                let gy = y - m.ymin - m.height as i32 + (i / m.width) as i32;
                if let Some(pixel) = canvas.get_pixel_mut_checked(gx as u32, gy as u32) {
                    for k in 0..3 {
                        pixel[k] = ((pixel[k] as u32 * (255 - alpha as u32)
                            + ink[k] * alpha as u32)
                            / 255) as u8;
                    }
                }
            }
            x += m.advance_width;
        }
    }
    Ok(canvas)
}

fn encode(dir: &Path, start: f64, length: u32) -> CmdResult<()> {
    let fade = length as f64 - 0.45;
    #[cfg(windows)]
    let ffmpeg = Path::new("C:/Program Files/FFmpeg/bin/ffmpeg.exe");
    #[cfg(unix)]
    let ffmpeg = [
        "/opt/homebrew/bin/ffmpeg",
        "/usr/local/bin/ffmpeg",
        "/usr/bin/ffmpeg",
    ]
    .into_iter()
    .map(Path::new)
    .find(|p| p.is_file())
    .ok_or("Install FFmpeg to render campaign video.")?;
    let status = std::process::Command::new(ffmpeg)
        .current_dir(dir)
        .args([
            "-nostdin",
            "-v",
            "error",
            "-n",
            "-loop",
            "1",
            "-framerate",
            "24",
            "-i",
            "portrait.png",
            "-ss",
            &start.to_string(),
            "-f",
            "wav",
            "-i",
            "master.wav",
            "-t",
            &length.to_string(),
            "-map",
            "0:v:0",
            "-map",
            "1:a:0",
            "-map_metadata",
            "-1",
            "-c:v",
            "libx264",
            "-preset",
            "veryfast",
            "-pix_fmt",
            "yuv420p",
            "-b:v",
            "4M",
            "-af",
            &format!("afade=t=in:st=0:d=0.15,afade=t=out:st={fade}:d=0.45"),
            "-c:a",
            "aac",
            "-ar",
            "48000",
            "-movflags",
            "+faststart",
            "clip.mp4",
        ])
        .status()
        .map_err(err)?;
    if !status.success() {
        return Err("FFmpeg could not encode this campaign.".into());
    }
    let probe = std::process::Command::new(ffmpeg.with_file_name(if cfg!(windows) {
        "ffprobe.exe"
    } else {
        "ffprobe"
    }))
    .current_dir(dir)
    .args([
        "-v",
        "error",
        "-show_entries",
        "stream=codec_type,width,height,duration",
        "-of",
        "json",
        "clip.mp4",
    ])
    .output()
    .map_err(err)?;
    let result: Value = serde_json::from_slice(&probe.stdout).map_err(err)?;
    let streams = result["streams"].as_array().ok_or("Unreadable video.")?;
    let expected = |v: &Value| {
        v["duration"]
            .as_str()
            .and_then(|d| d.parse::<f64>().ok())
            .is_some_and(|d| (d - length as f64).abs() <= 0.5)
    };
    if !probe.status.success()
        || !streams
            .iter()
            .any(|v| v["codec_type"] == "audio" && expected(v))
        || !streams
            .iter()
            .any(|v| v["width"] == 720 && v["height"] == 1280 && expected(v))
    {
        return Err("Video dimensions or duration failed validation.".into());
    }
    Ok(())
}

pub(super) async fn render(
    db: &AppState,
    id: String,
    master: String,
    waveform: String,
    length: u32,
    voice: String,
    link: String,
) -> CmdResult<Value> {
    let detail = release_detail(db, id.clone()).await?;
    let mut plan = proposals(detail.clone(), &voice, &link)?;
    let artwork = detail
        .assets
        .iter()
        .find(|a| a.kind == "artwork")
        .ok_or("Attach artwork first.")?;
    let audio = detail
        .assets
        .iter()
        .find(|a| a.kind == "master" && a.id == master)
        .ok_or("Choose a master on this release.")?;
    let wav = checked(db, &id, audio).await?;
    let start = analyse(&wav, &waveform, length)?;
    let art = image::load_from_memory(&checked(db, &id, artwork).await?)
        .map_err(err)?
        .to_rgb8();
    let release = detail.release;
    let lines = [
        release.title.as_str(),
        release.display_artist_name.as_deref().unwrap_or_default(),
        plan[1]["date"].as_str().unwrap_or_default(),
    ];
    let dir = tempfile::tempdir().map_err(err)?;
    let path = dir.path();
    std::fs::write(path.join("master.wav"), wav).map_err(err)?;
    poster(&art, lines, false)?
        .save(path.join("still.jpg"))
        .map_err(err)?;
    poster(&art, lines, true)?
        .save(path.join("portrait.png"))
        .map_err(err)?;
    encode(path, start, length)?;
    let key = uuid::Uuid::now_v7().to_string();
    let output = db.path.with_file_name(&key);
    super::profile::private_dir(&output)?;
    let mut hashes = serde_json::Map::new();
    for file in ["still.jpg", "clip.mp4"] {
        let data = std::fs::read(path.join(file)).map_err(err)?;
        hashes.insert(file.into(), Value::String(checksum(&data)));
        std::fs::write(output.join(file), data).map_err(err)?;
    }
    Ok(
        serde_json::json!({"campaign":key,"release":id,"upc":release.upc,"label":detail.label.name,"files":hashes,"preview":output,"start_seconds":start,"proposals":plan.take()}),
    )
}

pub(super) async fn save(db: &AppState, render: &Value, fields: &[String]) -> CmdResult<Value> {
    let label = promote::promote_labels()
        .await?
        .into_iter()
        .find(|l| l.org_id == fields[0] && render["label"] == l.name)
        .ok_or("Choose this release’s label.")?;
    let account = promote::promote_state(label.org_id.clone())
        .await?
        .accounts
        .into_iter()
        .find(|a| a.id == fields[1] && a.connected)
        .ok_or("Choose a connected account.")?;
    let (file, kind) = match (account.platform.as_str(), fields[2].as_str()) {
        ("instagram", "image") => ("still.jpg", "image"),
        ("instagram", "video") => ("clip.mp4", "reel"),
        ("tiktok", "video") => ("clip.mp4", "video"),
        _ => return Err("Choose image or video for Instagram, or video for TikTok.".into()),
    };
    if fields[3].trim().is_empty() || fields[3].chars().count() > 2200 {
        return Err("Enter a caption up to 2,200 characters.".into());
    }
    time::OffsetDateTime::parse(&fields[4], &time::format_description::well_known::Rfc3339)
        .map_err(err)?;
    let key = uuid::Uuid::parse_str(&string(render, "campaign")).map_err(err)?;
    let mut bytes = Vec::new();
    std::fs::File::open(db.path.with_file_name(key.to_string()).join(file))
        .map_err(err)?
        .take(512 * 1024 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(err)?;
    if render["files"][file] != checksum(&bytes) {
        return Err("Rendered media changed. Render again.".into());
    }
    let media_path = campaign_upload(&label.org_id, &bytes).await?;
    let id = promote::promote_save(promote::PostDraft {
        id: None,
        org_id: label.org_id,
        account_id: account.id,
        kind: kind.into(),
        caption: fields[3].clone(),
        media_path,
        scheduled_at: fields[4].clone(),
        release_ref: Some(string(render, "upc")),
    })
    .await?;
    Ok(Value::String(id))
}

#[test]
fn sustained_peak_and_invalid_audio() {
    let mut peaks = vec![0.0; 30];
    peaks[0] = 1.;
    peaks[15..].fill(0.8);
    assert_eq!(highlight(&peaks, 30., 15).unwrap(), 15.);
    assert!(highlight(&[0.0], 30., 15).is_err());
    assert!(highlight(&[f64::NAN], 30., 15).is_err());
    assert!(highlight(&peaks, 30., 14).is_err());
}

#[test]
fn waveform_must_match_the_master() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("waveform.json");
    let mut wav = std::io::Cursor::new(Vec::new());
    let mut writer = hound::WavWriter::new(
        &mut wav,
        hound::WavSpec {
            channels: 1,
            sample_rate: 8000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )
    .unwrap();
    for _ in 0..20 * 8000 {
        writer.write_sample(0i16).unwrap();
    }
    writer.finalize().unwrap();
    let valid = serde_json::json!({"points":2,"peaks":[0,1],"duration_seconds":20,
        "sample_rate":8000,"channels":1});
    let check = |v: &Value| {
        std::fs::write(&path, v.to_string()).unwrap();
        analyse(wav.get_ref(), path.to_str().unwrap(), 15)
    };
    assert!(check(&valid).is_ok());
    for (field, value) in [
        ("points", Value::from(3)),
        ("peaks", serde_json::json!([-1, 0])),
        ("duration_seconds", Value::from(21)),
        ("channels", Value::from(2)),
        ("sample_rate", Value::from(44100)),
    ] {
        let mut bad = valid.clone();
        bad[field] = value;
        assert!(check(&bad).is_err(), "{field}");
    }
}

#[test]
#[ignore = "requires FFmpeg with libx264 and ffprobe"]
fn render_local_media_without_a_catalogue_or_network() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    let mut wav = hound::WavWriter::create(
        path.join("master.wav"),
        hound::WavSpec {
            channels: 1,
            sample_rate: 48000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )
    .unwrap();
    for i in 0..15 * 48000 {
        wav.write_sample(((i as f32 * 0.05).sin() * 10000.) as i16)
            .unwrap();
    }
    wav.finalize().unwrap();
    let start = analyse(&std::fs::read(path.join("master.wav")).unwrap(), "", 15).unwrap();
    let art = image::RgbImage::new(32, 32);
    let lines = ["LabelKit", "Media check", ""];
    let still = poster(&art, lines, false).unwrap();
    assert_eq!(still.dimensions(), (1080, 1080));
    still.save(path.join("still.jpg")).unwrap();
    poster(&art, lines, true)
        .unwrap()
        .save(path.join("portrait.png"))
        .unwrap();
    encode(path, start, 15).unwrap();
}

/// Only open a file from this render. Never pass an editable path to a system opener.
pub(super) fn preview(render: &Value, name: &str) -> CmdResult<()> {
    if !matches!(name, "still.jpg" | "clip.mp4") {
        return Err("Unknown preview format.".into());
    }
    let path = Path::new(
        render["preview"]
            .as_str()
            .ok_or("Render a campaign first.")?,
    )
    .join(name);
    if !path.is_absolute() || !path.symlink_metadata().map_err(err)?.is_file() {
        return Err("Preview unavailable.".into());
    }
    crate::open_external(path.as_os_str())
}
