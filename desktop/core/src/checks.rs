//! Local checks for masters and artwork, run on the user's machine before anything is sent.
//! Nothing here leaves the computer: files are read in place and only measured.

use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;

use image::ImageDecoder;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Sample rates the stores take for lossless masters.
pub const SAMPLE_RATES: [u32; 6] = [44_100, 48_000, 88_200, 96_000, 176_400, 192_000];
/// Smallest square artwork the stores take, in pixels per side.
pub const MIN_ARTWORK_PX: u32 = 3000;
/// Largest cover file accepted, in bytes.
pub const MAX_ARTWORK_BYTES: u64 = 50_000_000;
/// Largest cover side decoded, in pixels: a 10 000 × 10 000 RGBA image is 400 MB.
pub const MAX_ARTWORK_PX: u32 = 10_000;
/// Silence longer than this at either end is flagged.
pub const MAX_EDGE_SILENCE_MS: i64 = 2000;
/// Anything quieter than this counts as silence (-60 dBFS).
const SILENCE_THRESHOLD: f32 = 0.001;
/// Frames fed to the loudness meter at a time, so long masters are never held in memory whole.
const CHUNK_FRAMES: usize = 65_536;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Error,
    Warning,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckFinding {
    pub level: Level,
    pub code: String,
    pub message: String,
}

/// What a check measured, and what it found wrong.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CheckReport {
    pub findings: Vec<CheckFinding>,
    pub format: Option<String>,
    pub sample_rate: Option<u32>,
    pub bit_depth: Option<u16>,
    pub channels: Option<u16>,
    pub duration_ms: Option<i64>,
    pub integrated_lufs: Option<f64>,
    pub true_peak_dbtp: Option<f64>,
    pub clipped_samples: Option<u64>,
    pub leading_silence_ms: Option<i64>,
    pub trailing_silence_ms: Option<i64>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub color: Option<String>,
}

impl CheckReport {
    pub fn passes(&self) -> bool {
        !self.findings.iter().any(|f| f.level == Level::Error)
    }

    fn error(&mut self, code: &str, message: impl Into<String>) {
        self.findings.push(CheckFinding {
            level: Level::Error,
            code: code.into(),
            message: message.into(),
        });
    }

    fn warn(&mut self, code: &str, message: impl Into<String>) {
        self.findings.push(CheckFinding {
            level: Level::Warning,
            code: code.into(),
            message: message.into(),
        });
    }
}

/// SHA-256 of a file and its size in bytes, read in pieces.
pub fn hash_file(path: &Path) -> std::io::Result<(String, i64)> {
    let mut file = BufReader::new(File::open(path)?);
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    let mut total: i64 = 0;
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        total += n as i64;
    }
    let digest = hasher.finalize();
    Ok((digest.iter().map(|b| format!("{b:02x}")).collect(), total))
}

/// Measure a WAV master: format, loudness, true peak, clipping and silence at the ends.
pub fn check_master(path: &Path) -> CheckReport {
    let mut report = CheckReport::default();
    let reader = match hound::WavReader::open(path) {
        Ok(r) => r,
        Err(_) => {
            report.error(
                "master.format",
                "The master must be a WAV file (PCM or 32-bit float).",
            );
            return report;
        }
    };
    let spec = reader.spec();
    let frames = i64::from(reader.duration());
    report.format = Some("WAV".into());
    report.sample_rate = Some(spec.sample_rate);
    report.bit_depth = Some(spec.bits_per_sample);
    report.channels = Some(spec.channels);
    report.duration_ms = Some(frames * 1000 / i64::from(spec.sample_rate.max(1)));

    if !SAMPLE_RATES.contains(&spec.sample_rate) {
        report.error(
            "master.sample-rate",
            format!(
                "Sample rate is {} Hz; stores take 44.1, 48, 88.2, 96, 176.4 or 192 kHz.",
                spec.sample_rate
            ),
        );
    }
    match (spec.sample_format, spec.bits_per_sample) {
        (hound::SampleFormat::Int, 16 | 24) => {}
        (hound::SampleFormat::Float, 32) => report.warn(
            "master.bit-depth",
            "32-bit float master: stores take 16 or 24-bit PCM, so it will be converted.",
        ),
        (_, bits) => report.error(
            "master.bit-depth",
            format!("{bits}-bit audio: stores take 16 or 24-bit PCM."),
        ),
    }
    if spec.channels != 2 {
        report.error(
            "master.channels",
            format!(
                "The master has {} channel(s); stores take stereo.",
                spec.channels
            ),
        );
    }
    if frames == 0 {
        report.error("master.empty", "The master has no audio.");
        return report;
    }

    let channels = usize::from(spec.channels.max(1));
    let mut meter = match ebur128::EbuR128::new(
        u32::from(spec.channels),
        spec.sample_rate,
        ebur128::Mode::I | ebur128::Mode::TRUE_PEAK,
    ) {
        Ok(m) => m,
        Err(_) => {
            report.error("master.read", "The master could not be measured.");
            return report;
        }
    };
    let mut chunk: Vec<f32> = Vec::with_capacity(CHUNK_FRAMES * channels);
    let mut frame: i64 = 0;
    let mut first_sound: Option<i64> = None;
    let mut last_sound: Option<i64> = None;
    let mut clipped: u64 = 0;
    let mut in_frame = 0usize;
    let mut frame_loud = false;

    let mut push = |s: f32,
                    chunk: &mut Vec<f32>,
                    meter: &mut ebur128::EbuR128|
     -> Result<(), ebur128::Error> {
        if s.abs() >= 0.999_969 {
            clipped += 1;
        }
        if s.abs() > SILENCE_THRESHOLD {
            frame_loud = true;
        }
        chunk.push(s);
        in_frame += 1;
        if in_frame == channels {
            if frame_loud {
                first_sound.get_or_insert(frame);
                last_sound = Some(frame);
            }
            frame += 1;
            in_frame = 0;
            frame_loud = false;
            if chunk.len() >= CHUNK_FRAMES * channels {
                meter.add_frames_f32(chunk)?;
                chunk.clear();
            }
        }
        Ok(())
    };

    let mut reader = reader;
    let read_ok = match spec.sample_format {
        hound::SampleFormat::Float => reader
            .samples::<f32>()
            .try_for_each(|s| match s {
                Ok(v) => push(v, &mut chunk, &mut meter).map_err(|_| ()),
                Err(_) => Err(()),
            })
            .is_ok(),
        hound::SampleFormat::Int => {
            let scale = 2f32.powi(i32::from(spec.bits_per_sample) - 1);
            reader
                .samples::<i32>()
                .try_for_each(|s| match s {
                    Ok(v) => push(v as f32 / scale, &mut chunk, &mut meter).map_err(|_| ()),
                    Err(_) => Err(()),
                })
                .is_ok()
        }
    };
    if !read_ok || (!chunk.is_empty() && meter.add_frames_f32(&chunk).is_err()) {
        report.error(
            "master.read",
            "The master is damaged or cut short and could not be read to the end.",
        );
        return report;
    }

    let rate = i64::from(spec.sample_rate);
    let Some(first) = first_sound else {
        report.error("master.silent", "The master is silent from start to end.");
        report.clipped_samples = Some(0);
        return report;
    };
    let last = last_sound.unwrap_or(first);
    let leading = first * 1000 / rate;
    let trailing = (frame - 1 - last) * 1000 / rate;
    report.leading_silence_ms = Some(leading);
    report.trailing_silence_ms = Some(trailing);
    report.clipped_samples = Some(clipped);
    if let Ok(lufs) = meter.loudness_global()
        && lufs.is_finite()
    {
        report.integrated_lufs = Some((lufs * 10.0).round() / 10.0);
    }
    let peak = (0..u32::from(spec.channels))
        .filter_map(|c| meter.true_peak(c).ok())
        .fold(0.0f64, f64::max);
    if peak > 0.0 {
        report.true_peak_dbtp = Some((20.0 * peak.log10() * 10.0).round() / 10.0);
    }

    if leading > MAX_EDGE_SILENCE_MS {
        report.warn(
            "master.leading-silence",
            format!(
                "{:.1} s of silence before the audio starts.",
                leading as f64 / 1000.0
            ),
        );
    }
    if trailing > MAX_EDGE_SILENCE_MS {
        report.warn(
            "master.trailing-silence",
            format!(
                "{:.1} s of silence after the audio ends.",
                trailing as f64 / 1000.0
            ),
        );
    }
    if clipped > 0 {
        report.warn(
            "master.clipping",
            format!("{clipped} sample(s) at full scale: the master may clip."),
        );
    }
    if report.true_peak_dbtp.is_some_and(|p| p > -0.1) {
        report.warn(
            "master.true-peak",
            "True peak is above -0.1 dBTP: lossy store encodes may distort.",
        );
    }
    report
}

/// Check cover artwork: JPEG or PNG, RGB, square and at least 3000 px per side.
pub fn check_artwork(path: &Path) -> CheckReport {
    let mut report = CheckReport::default();
    // Store covers are a few MB; refuse huge files before any decoder reads them whole.
    match std::fs::metadata(path) {
        Ok(m) if m.len() > MAX_ARTWORK_BYTES => {
            report.error(
                "artwork.file-size",
                format!(
                    "The artwork file is {:.0} MB; covers must be under {} MB.",
                    m.len() as f64 / 1e6,
                    MAX_ARTWORK_BYTES / 1_000_000
                ),
            );
            return report;
        }
        Ok(_) => {}
        Err(_) => {
            report.error("artwork.read", "The artwork file could not be opened.");
            return report;
        }
    }
    let reader = match image::ImageReader::open(path).and_then(|r| r.with_guessed_format()) {
        Ok(mut r) => {
            // Covers are decoded in full below; this bounds the memory a hostile file can claim.
            let mut limits = image::Limits::default();
            limits.max_alloc = Some(512 * 1024 * 1024);
            r.limits(limits);
            r
        }
        Err(_) => {
            report.error("artwork.read", "The artwork file could not be opened.");
            return report;
        }
    };
    let format = reader.format();
    report.format = format.map(|f| format!("{f:?}").to_uppercase());
    if !matches!(
        format,
        Some(image::ImageFormat::Jpeg | image::ImageFormat::Png)
    ) {
        report.error("artwork.format", "Artwork must be a JPEG or PNG file.");
        return report;
    }
    let decoder = match reader.into_decoder() {
        Ok(d) => d,
        Err(_) => {
            report.error(
                "artwork.read",
                "The artwork is damaged and could not be read.",
            );
            return report;
        }
    };
    let (width, height) = decoder.dimensions();
    let color = decoder.color_type();
    if width.max(height) > MAX_ARTWORK_PX {
        report.error(
            "artwork.size",
            format!("Artwork is {width} × {height} px; covers must be at most {MAX_ARTWORK_PX} px per side."),
        );
        return report;
    }
    // Headers alone can look fine on a truncated file: decode every pixel before trusting it.
    if image::DynamicImage::from_decoder(decoder).is_err() {
        report.error(
            "artwork.read",
            "The artwork is damaged and could not be read.",
        );
        return report;
    }
    report.width = Some(width);
    report.height = Some(height);
    report.color = Some(format!("{color:?}"));
    if width != height {
        report.error(
            "artwork.square",
            format!("Artwork is {width} × {height} px; it must be square."),
        );
    }
    if width.min(height) < MIN_ARTWORK_PX {
        report.error(
            "artwork.size",
            format!("Artwork is {width} × {height} px; stores need at least {MIN_ARTWORK_PX} × {MIN_ARTWORK_PX} px."),
        );
    }
    if !matches!(
        color,
        image::ColorType::Rgb8
            | image::ColorType::Rgba8
            | image::ColorType::Rgb16
            | image::ColorType::Rgba16
    ) {
        report.error("artwork.color", "Artwork must be in RGB colour.");
    } else if color.has_alpha() {
        report.warn(
            "artwork.alpha",
            "Artwork has transparency; stores show it on their own background.",
        );
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wav(path: &Path, rate: u32, bits: u16, channels: u16, frames: u32, f: impl Fn(u32) -> f32) {
        let spec = hound::WavSpec {
            channels,
            sample_rate: rate,
            bits_per_sample: bits,
            sample_format: hound::SampleFormat::Int,
        };
        let mut w = hound::WavWriter::create(path, spec).unwrap();
        let scale = (2f32.powi(i32::from(bits) - 1)) - 1.0;
        for i in 0..frames {
            for _ in 0..channels {
                w.write_sample((f(i) * scale) as i32).unwrap();
            }
        }
        w.finalize().unwrap();
    }

    #[test]
    fn a_clean_master_passes_and_is_measured() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("m.wav");
        let rate = 44_100;
        wav(&p, rate, 24, 2, rate * 3, |i| {
            0.5 * (2.0 * std::f32::consts::PI * 440.0 * i as f32 / rate as f32).sin()
        });
        let r = check_master(&p);
        assert!(r.passes(), "{:?}", r.findings);
        assert!(r.findings.is_empty(), "{:?}", r.findings);
        assert_eq!(r.duration_ms, Some(3000));
        assert_eq!(r.bit_depth, Some(24));
        let lufs = r.integrated_lufs.unwrap();
        assert!((-10.0..-5.0).contains(&lufs), "{lufs}");
        let tp = r.true_peak_dbtp.unwrap();
        assert!((-7.0..-5.0).contains(&tp), "{tp}");
        assert_eq!(r.leading_silence_ms, Some(0));
    }

    #[test]
    fn wrong_format_silence_and_clipping_are_reported() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("m.wav");
        let rate = 22_050;
        wav(&p, rate, 16, 1, rate * 7, |i| {
            if (rate * 3..rate * 4).contains(&i) {
                1.0
            } else {
                0.0
            }
        });
        let r = check_master(&p);
        let codes: Vec<_> = r.findings.iter().map(|f| f.code.as_str()).collect();
        for code in [
            "master.sample-rate",
            "master.channels",
            "master.leading-silence",
            "master.trailing-silence",
            "master.clipping",
        ] {
            assert!(codes.contains(&code), "{code} missing from {codes:?}");
        }
        assert!(!r.passes());

        let silent = dir.path().join("s.wav");
        wav(&silent, 44_100, 16, 2, 44_100, |_| 0.0);
        assert!(
            check_master(&silent)
                .findings
                .iter()
                .any(|f| f.code == "master.silent")
        );

        let junk = dir.path().join("j.wav");
        std::fs::write(&junk, b"not audio").unwrap();
        assert_eq!(check_master(&junk).findings[0].code, "master.format");
    }

    fn crc32(data: &[u8]) -> u32 {
        let mut crc = 0xffff_ffffu32;
        for b in data {
            crc ^= u32::from(*b);
            for _ in 0..8 {
                crc = if crc & 1 == 1 {
                    (crc >> 1) ^ 0xedb8_8320
                } else {
                    crc >> 1
                };
            }
        }
        !crc
    }

    #[test]
    fn artwork_rules() {
        let dir = tempfile::tempdir().unwrap();
        let good = dir.path().join("a.png");
        image::RgbImage::new(3000, 3000).save(&good).unwrap();
        let r = check_artwork(&good);
        assert!(r.passes() && r.findings.is_empty(), "{:?}", r.findings);
        assert_eq!((r.width, r.height), (Some(3000), Some(3000)));

        let small = dir.path().join("b.jpg");
        image::RgbImage::new(1400, 1200).save(&small).unwrap();
        let codes: Vec<_> = check_artwork(&small)
            .findings
            .into_iter()
            .map(|f| f.code)
            .collect();
        assert!(codes.contains(&"artwork.square".into()) && codes.contains(&"artwork.size".into()));

        let grey = dir.path().join("c.png");
        image::GrayImage::new(3000, 3000).save(&grey).unwrap();
        assert!(
            check_artwork(&grey)
                .findings
                .iter()
                .any(|f| f.code == "artwork.color")
        );

        // A valid header over cut-off pixel data is damaged, not clean.
        let cut = dir.path().join("d.png");
        let full = std::fs::read(&good).unwrap();
        std::fs::write(&cut, &full[..full.len() / 2]).unwrap();
        assert!(
            check_artwork(&cut)
                .findings
                .iter()
                .any(|f| f.code == "artwork.read")
        );

        let big = dir.path().join("e.png");
        let mut ihdr = b"IHDR".to_vec();
        ihdr.extend_from_slice(&60_000u32.to_be_bytes());
        ihdr.extend_from_slice(&60_000u32.to_be_bytes());
        ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        png.extend_from_slice(&13u32.to_be_bytes());
        png.extend_from_slice(&ihdr);
        png.extend_from_slice(&crc32(&ihdr).to_be_bytes());
        std::fs::write(&big, &png).unwrap();
        // Refused without decoding: the declared 60 000 px square would need about 10 GB.
        let r = check_artwork(&big);
        assert!(!r.passes() && r.width.is_none(), "{r:?}");

        let (hash, bytes) = hash_file(&good).unwrap();
        assert_eq!(hash.len(), 64);
        assert!(bytes > 0);
    }
}
