//! What the editor needs to know about a clip file, read from `ffmpeg -i` (the app bundles
//! no ffprobe): duration, picture size, frame rate, and which audio streams are its source
//! tracks.

use std::path::Path;
use std::time::Duration;

use crate::error::{AppError, Result};
use crate::recorder::child;
use crate::recorder::command::{audio_titles, probe_titles_args};
use crate::types::ClipTrack;

/// How long one `ffmpeg -i` may take.
const PROBE_TIMEOUT: Duration = Duration::from_secs(20);

/// A frame rate as a fraction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fps {
    pub num: u32,
    pub den: u32,
}

impl Fps {
    pub fn as_f64(self) -> f64 {
        f64::from(self.num) / f64::from(self.den)
    }

    /// `60` or `30000/1001`, as ffmpeg options take it.
    pub fn arg(self) -> String {
        if self.den == 1 {
            self.num.to_string()
        } else {
            format!("{}/{}", self.num, self.den)
        }
    }

    /// Whole frames per second, at least 1 (the encoder's GOP and bitrate tables).
    pub fn rounded(self) -> u32 {
        (self.as_f64().round() as u32).max(1)
    }

    /// The rate ffmpeg prints as `29.97 fps`: whole numbers stay whole, the NTSC rates
    /// become `N*1000/1001`, anything else is kept to a thousandth.
    pub fn from_decimal(x: f64) -> Option<Fps> {
        if !(x.is_finite() && x > 0.0 && x < 1000.0) {
            return None;
        }
        let whole = x.round();
        if (x - whole).abs() < 0.005 {
            return Some(Fps { num: whole as u32, den: 1 });
        }
        let ntsc = (x * 1.001).round();
        if (x - ntsc * 1000.0 / 1001.0).abs() < 0.005 {
            return Some(Fps { num: ntsc as u32 * 1000, den: 1001 });
        }
        Some(Fps { num: (x * 1000.0).round() as u32, den: 1000 })
    }
}

/// What `ffmpeg -i` tells about a file.
#[derive(Debug, Clone, PartialEq)]
pub struct Probed {
    pub duration_s: f64,
    /// `None` for a file without a video stream.
    pub video: Option<(u32, u32, Fps)>,
    /// `handler_name` of every audio stream, in order (`""` for none).
    pub audio_titles: Vec<String>,
}

/// One source audio track of a clip: its 1-based index (as `ClipTrack::index`), the audio
/// stream it is (`0:a:<stream>`), and its label.
#[derive(Debug, Clone, PartialEq)]
pub struct SourceTrack {
    pub index: u32,
    pub stream: usize,
    pub label: String,
}

/// Everything the editor uses about a clip file.
#[derive(Debug, Clone, PartialEq)]
pub struct MediaFacts {
    pub duration_s: f64,
    pub width: u32,
    pub height: u32,
    pub fps: Fps,
    pub tracks: Vec<SourceTrack>,
}

/// Runs `ffmpeg -i <clip>` and parses it.
pub fn probe(ffmpeg: &Path, clip: &Path) -> Result<Probed> {
    let out = child::run(ffmpeg, &probe_titles_args(clip), None, PROBE_TIMEOUT)?;
    parse(&out.stderr).ok_or_else(|| {
        AppError::Ffmpeg(format!(
            "cannot read {}: {}",
            clip.display(),
            crate::applog::last_lines(&out.stderr, 3)
        ))
    })
}

/// [`Probed`] from `ffmpeg -i` stderr; `None` without a readable duration.
pub fn parse(stderr: &str) -> Option<Probed> {
    let duration_s = crate::app::parse_duration_ms(stderr)? as f64 / 1000.0;
    let video = stderr.lines().find_map(|line| {
        let (_, rest) = line.trim().strip_prefix("Stream #")?.split_once(": Video: ")?;
        video_facts(rest)
    });
    Some(Probed {
        duration_s,
        video,
        audio_titles: audio_titles(stderr),
    })
}

/// Size and rate from the text after `Video: `, e.g. `h264 (High) (avc1 / 0x31637661),
/// yuv420p(tv, bt709, progressive), 1920x1080 [SAR 1:1 DAR 16:9], 19800 kb/s, 60 fps, 60
/// tbr, 15360 tbn (default)`. The rate is `fps`, else `tbr`.
fn video_facts(desc: &str) -> Option<(u32, u32, Fps)> {
    // Commas inside parentheses (the colour description) do not separate fields, but no
    // field we read is inside one, so a plain split is enough.
    let fields: Vec<&str> = desc.split(", ").map(str::trim).collect();
    let size = fields.iter().find_map(|f| {
        let first = f.split_whitespace().next()?;
        let (w, h) = first.split_once('x')?;
        Some((w.parse::<u32>().ok()?, h.parse::<u32>().ok()?))
    })?;
    let rate = |unit: &str| {
        fields.iter().find_map(|f| {
            let number = f.strip_suffix(unit)?.trim();
            Fps::from_decimal(number.parse().ok()?)
        })
    };
    let fps = rate(" fps").or_else(|| rate(" tbr"))?;
    Some((size.0, size.1, fps))
}

/// The clip's source tracks. An Overworld clip has its mix first (titled `Mix`, or one
/// stream more than the library's tracks): the sources are the streams after it. Any other
/// file: every audio stream is a source. Labels come from the library's tracks, else the
/// stream's title, else `Track <n>`.
pub fn source_tracks(titles: &[String], library: &[ClipTrack]) -> Vec<SourceTrack> {
    let overworld = titles.len() > 1
        && (titles[0] == "Mix" || (!library.is_empty() && titles.len() == library.len() + 1));
    let offset = usize::from(overworld);
    titles
        .iter()
        .enumerate()
        .skip(offset)
        .map(|(stream, title)| {
            let index = (stream - offset + 1) as u32;
            let label = library
                .iter()
                .find(|t| t.index == index)
                .map(|t| t.label.clone())
                .filter(|l| !l.is_empty())
                .or_else(|| (!title.is_empty()).then(|| title.clone()))
                .unwrap_or_else(|| format!("Track {index}"));
            SourceTrack { index, stream, label }
        })
        .collect()
}

/// [`MediaFacts`] of a probed clip; an error for a file without video.
pub fn media_facts(probed: &Probed, library: &[ClipTrack]) -> Result<MediaFacts> {
    let (width, height, fps) = probed
        .video
        .ok_or_else(|| AppError::InvalidInput("the clip has no video to edit".into()))?;
    Ok(MediaFacts {
        duration_s: probed.duration_s,
        width,
        height,
        fps,
        tracks: source_tracks(&probed.audio_titles, library),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const RECORDED: &str = "Input #0, mov,mp4,m4a,3gp,3g2,mj2, from 'clip one.mp4':\r
  Metadata:\r
    major_brand     : isom\r
  Duration: 00:00:10.02, start: 0.000000, bitrate: 21619 kb/s\r
  Stream #0:0[0x1](und): Video: h264 (Constrained Baseline) (avc1 / 0x31637661), yuv420p(progressive), 1920x1080, 21106 kb/s, SAR 1:1 DAR 16:9, 60 fps, 60 tbr, 15360 tbn (default)\r
    Metadata:\r
      handler_name    : VideoHandler\r
  Stream #0:1[0x2](und): Audio: aac (LC) (mp4a / 0x6134706D), 48000 Hz, stereo, fltp, 186 kb/s (default)\r
    Metadata:\r
      handler_name    : Mix\r
  Stream #0:2[0x3](und): Audio: aac (LC) (mp4a / 0x6134706D), 48000 Hz, stereo, fltp, 156 kb/s\r
    Metadata:\r
      handler_name    : Game\r
  Stream #0:3[0x4](und): Audio: aac (LC) (mp4a / 0x6134706D), 48000 Hz, stereo, fltp, 151 kb/s\r
    Metadata:\r
      handler_name    : Microphone\r
At least one output file must be specified\r
";

    fn titles(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn parses_a_recorded_clip() {
        let p = parse(RECORDED).unwrap();
        assert_eq!(p.duration_s, 10.02);
        assert_eq!(p.video, Some((1920, 1080, Fps { num: 60, den: 1 })));
        assert_eq!(p.audio_titles, titles(&["Mix", "Game", "Microphone"]));
    }

    #[test]
    fn parses_the_bracketed_size_and_ntsc_rates() {
        let line = "  Duration: 00:01:00.00, start: 0.000000, bitrate: 1 kb/s\n  Stream #0:0[0x1](und): Video: h264 (High) (avc1 / 0x31637661), yuv420p(tv, bt709, progressive), 1279x719 [SAR 1:1 DAR 16:9], 900 kb/s, 29.97 fps, 29.97 tbr, 30k tbn (default)\n";
        let p = parse(line).unwrap();
        assert_eq!(p.video, Some((1279, 719, Fps { num: 30000, den: 1001 })));
        assert!(p.audio_titles.is_empty());
        let tbr_only = line.replace("29.97 fps, ", "").replace("29.97 tbr", "25 tbr");
        assert_eq!(parse(&tbr_only).unwrap().video.unwrap().2, Fps { num: 25, den: 1 });
        assert_eq!(parse("no duration here"), None);
    }

    #[test]
    fn fps_conversions() {
        assert_eq!(Fps::from_decimal(59.94), Some(Fps { num: 60000, den: 1001 }));
        assert_eq!(Fps::from_decimal(144.0), Some(Fps { num: 144, den: 1 }));
        assert_eq!(Fps::from_decimal(12.5), Some(Fps { num: 12500, den: 1000 }));
        assert_eq!(Fps::from_decimal(0.0), None);
        assert_eq!(Fps { num: 30000, den: 1001 }.arg(), "30000/1001");
        assert_eq!(Fps { num: 60, den: 1 }.arg(), "60");
        assert_eq!(Fps { num: 30000, den: 1001 }.rounded(), 30);
    }

    fn lib_track(index: u32, label: &str) -> ClipTrack {
        ClipTrack { index, label: label.into(), in_mix: true }
    }

    #[test]
    fn an_overworld_clip_has_its_sources_after_the_mix() {
        let t = source_tracks(&titles(&["Mix", "Game", "Microphone"]), &[]);
        assert_eq!(
            t,
            vec![
                SourceTrack { index: 1, stream: 1, label: "Game".into() },
                SourceTrack { index: 2, stream: 2, label: "Microphone".into() },
            ]
        );
        // Library labels win; an untitled stream gets a number.
        let t = source_tracks(
            &titles(&["", "", ""]),
            &[lib_track(1, "Game"), lib_track(2, "Voice chat")],
        );
        assert_eq!(t[0].label, "Game");
        assert_eq!((t[1].stream, t[1].label.as_str()), (2, "Voice chat"));
    }

    #[test]
    fn any_other_file_has_every_stream_as_a_source() {
        let t = source_tracks(&titles(&["SoundHandler"]), &[]);
        assert_eq!(t, vec![SourceTrack { index: 1, stream: 0, label: "SoundHandler".into() }]);
        let t = source_tracks(&titles(&["", "Commentary"]), &[]);
        assert_eq!(t[0].label, "Track 1");
        assert_eq!((t[1].index, t[1].stream), (2, 1));
        assert!(source_tracks(&[], &[]).is_empty());
        // A lone stream is a source even when titled Mix (Overworld never writes a mix alone).
        assert_eq!(source_tracks(&titles(&["Mix"]), &[])[0].stream, 0);
    }

    #[test]
    fn a_file_without_video_is_not_editable() {
        let audio_only = Probed { duration_s: 3.0, video: None, audio_titles: vec![] };
        assert!(matches!(media_facts(&audio_only, &[]), Err(AppError::InvalidInput(_))));
    }
}
