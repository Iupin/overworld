//! The edit description (the single source of truth shared with the interface): its JSON
//! shape, validation and normalisation, time mapping between source and timeline, zoom
//! interpolation and "unchanged" detection. The rules are those of
//! `docs/superpowers/specs/2026-12-14-clip-editor-design.md`; the interface implements the
//! same maths and both are checked against `testdata/edit-vectors.json`.

use serde::{Deserialize, Serialize};

/// The only version of the edit description.
pub const VERSION: u32 = 1;
/// Shortest kept range, in source seconds.
pub const MIN_SEGMENT_S: f64 = 0.1;
pub const MIN_SPEED: f64 = 0.25;
pub const MAX_SPEED: f64 = 4.0;
pub const MIN_SCALE: f64 = 1.0;
pub const MAX_SCALE: f64 = 4.0;
pub const MIN_GAIN_DB: f64 = -60.0;
pub const MAX_GAIN_DB: f64 = 12.0;
/// Upper bounds that keep the export's filter graph reasonable.
pub const MAX_SEGMENTS: usize = 1000;
pub const MAX_KEYFRAMES: usize = 1000;
/// How far a segment may reach past the clip's end (or before 0) and still be clamped to
/// it: the interface's rounding, and the 10 ms precision of the probed duration. Further
/// out, the project does not fit the clip (e.g. a draft of a clip that was replaced).
pub const END_TOLERANCE_S: f64 = 0.05;
/// Overlap between neighbouring segments that is floating-point noise, not an error.
const OVERLAP_EPS: f64 = 1e-6;

/// An edit of one clip. All times are seconds in the SOURCE clip.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EditProject {
    pub version: u32,
    pub clip_id: i64,
    /// Kept ranges of the source in playback order: ascending, never overlapping.
    pub segments: Vec<EditSegment>,
    /// Zoom keyframes in source time, ascending by `t`. Empty = no zoom.
    pub zoom: Vec<ZoomKeyframe>,
    /// One entry per source audio track, by the clip's 1-based track index.
    pub audio: Vec<AudioTrackEdit>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EditSegment {
    pub id: String,
    pub start: f64,
    pub end: f64,
    /// 0.25..=4.
    pub speed: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ZoomKeyframe {
    pub id: String,
    pub t: f64,
    /// 1..=4.
    pub scale: f64,
    /// Centre of the view in the frame, 0..=1, clamped so the view stays inside the frame.
    pub cx: f64,
    pub cy: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioTrackEdit {
    pub index: u32,
    pub included: bool,
    /// -60..=12.
    pub gain_db: f64,
}

/// What a project is validated against.
#[derive(Debug, Clone, PartialEq)]
pub struct ClipFacts {
    pub clip_id: i64,
    pub duration_s: f64,
    /// The clip's source track indices (1-based).
    pub tracks: Vec<u32>,
}

/// The view at one moment: scale and centre (already clamped for the scale).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ZoomView {
    pub scale: f64,
    pub cx: f64,
    pub cy: f64,
}

/// No zoom.
pub const NO_ZOOM: ZoomView = ZoomView {
    scale: 1.0,
    cx: 0.5,
    cy: 0.5,
};

/// Checks the shape of a project without knowing the clip: version, at least one segment,
/// finite numbers, sizes within bounds. Enough for a draft; [`validate`] does the rest.
pub fn check_shape(p: &EditProject) -> Result<(), String> {
    if p.version != VERSION {
        return Err(format!("unsupported edit version {}", p.version));
    }
    if p.segments.is_empty() {
        return Err("the edit keeps nothing: at least one segment is needed".into());
    }
    if p.segments.len() > MAX_SEGMENTS {
        return Err(format!("too many segments (at most {MAX_SEGMENTS})"));
    }
    if p.zoom.len() > MAX_KEYFRAMES {
        return Err(format!("too many zoom keyframes (at most {MAX_KEYFRAMES})"));
    }
    let numbers = p
        .segments
        .iter()
        .flat_map(|s| [s.start, s.end, s.speed])
        .chain(p.zoom.iter().flat_map(|k| [k.t, k.scale, k.cx, k.cy]))
        .chain(p.audio.iter().map(|a| a.gain_db));
    if numbers.into_iter().any(|x| !x.is_finite()) {
        return Err("the edit contains a number that is not finite".into());
    }
    Ok(())
}

/// Validates `p` against the clip and returns it normalised:
/// - segments clamped to `0..=duration` (within [`END_TOLERANCE_S`]), at least
///   [`MIN_SEGMENT_S`] long, ascending and not overlapping; speed clamped to 0.25..=4;
/// - keyframes sorted by time (stable), `t` clamped to the clip, scale to 1..=4, the centre to
///   0..=1 and then to what the scale allows;
/// - audio: one entry per clip track in index order (missing tracks are added, included at
///   0 dB), gain clamped to -60..=12; unknown or repeated indices are errors.
pub fn validate(p: &EditProject, facts: &ClipFacts) -> Result<EditProject, String> {
    check_shape(p)?;
    if p.clip_id != facts.clip_id {
        return Err(format!(
            "the edit belongs to clip {}, not clip {}",
            p.clip_id, facts.clip_id
        ));
    }
    let duration = facts.duration_s;
    let mut segments = Vec::with_capacity(p.segments.len());
    for s in &p.segments {
        if s.start < -END_TOLERANCE_S || s.end > duration + END_TOLERANCE_S {
            return Err(format!(
                "segment {:.3}..{:.3} s lies outside the clip (0..{duration:.3} s)",
                s.start, s.end
            ));
        }
        let (start, end) = (s.start.max(0.0), s.end.min(duration));
        if end - start < MIN_SEGMENT_S - 1e-9 {
            return Err(format!(
                "segment {start:.3}..{end:.3} s is shorter than {MIN_SEGMENT_S} s"
            ));
        }
        segments.push(EditSegment {
            id: s.id.clone(),
            start,
            end,
            speed: s.speed.clamp(MIN_SPEED, MAX_SPEED),
        });
    }
    for i in 1..segments.len() {
        let (prev_end, start) = (segments[i - 1].end, segments[i].start);
        if start < prev_end - OVERLAP_EPS {
            return Err(format!(
                "segments must be ascending and must not overlap (one ends at {prev_end:.3} s, \
                 the next starts at {start:.3} s)"
            ));
        }
        if start < prev_end {
            segments[i].start = prev_end;
        }
    }

    let mut zoom: Vec<ZoomKeyframe> = p
        .zoom
        .iter()
        .map(|k| {
            let scale = k.scale.clamp(MIN_SCALE, MAX_SCALE);
            ZoomKeyframe {
                id: k.id.clone(),
                t: k.t.clamp(0.0, duration.max(0.0)),
                scale,
                cx: clamp_centre(k.cx, scale),
                cy: clamp_centre(k.cy, scale),
            }
        })
        .collect();
    zoom.sort_by(|a, b| a.t.total_cmp(&b.t));

    let mut audio: Vec<AudioTrackEdit> = Vec::with_capacity(facts.tracks.len());
    for a in &p.audio {
        if !facts.tracks.contains(&a.index) {
            return Err(format!("the clip has no audio track {}", a.index));
        }
        if audio.iter().any(|b| b.index == a.index) {
            return Err(format!("audio track {} is listed twice", a.index));
        }
        audio.push(AudioTrackEdit {
            index: a.index,
            included: a.included,
            gain_db: a.gain_db.clamp(MIN_GAIN_DB, MAX_GAIN_DB),
        });
    }
    for &index in &facts.tracks {
        if !audio.iter().any(|a| a.index == index) {
            audio.push(AudioTrackEdit {
                index,
                included: true,
                gain_db: 0.0,
            });
        }
    }
    audio.sort_by_key(|a| a.index);

    Ok(EditProject {
        version: VERSION,
        clip_id: p.clip_id,
        segments,
        zoom,
        audio,
    })
}

/// `c` in 0..=1, then within the half view `0.5 / scale` of the frame's edges.
pub fn clamp_centre(c: f64, scale: f64) -> f64 {
    let half = 0.5 / scale.max(MIN_SCALE);
    c.clamp(0.0, 1.0).clamp(half, 1.0 - half)
}

/// Length of the result: the sum of (end - start) / speed.
pub fn total_length(segments: &[EditSegment]) -> f64 {
    segments.iter().map(segment_length).sum()
}

/// Timeline length of one segment.
pub fn segment_length(s: &EditSegment) -> f64 {
    (s.end - s.start) / s.speed
}

/// Timeline time of source time `s`. A source time at a cut, in a removed range or before
/// the first segment maps to the start of the next kept segment; after the last segment,
/// to the total length.
pub fn source_to_timeline(segments: &[EditSegment], s: f64) -> f64 {
    let mut acc = 0.0;
    for seg in segments {
        if s < seg.start {
            return acc;
        }
        if s < seg.end {
            return acc + (s - seg.start) / seg.speed;
        }
        acc += segment_length(seg);
    }
    acc
}

/// Source time of timeline time `t`. A timeline time at a boundary between two segments
/// belongs to the later segment's start; before 0 it is the first segment's start, at or
/// after the total length the last segment's end.
pub fn timeline_to_source(segments: &[EditSegment], t: f64) -> f64 {
    let (Some(first), Some(last)) = (segments.first(), segments.last()) else {
        return 0.0;
    };
    if t <= 0.0 {
        return first.start;
    }
    let mut acc = 0.0;
    for seg in segments {
        let len = segment_length(seg);
        if t < acc + len {
            return seg.start + (t - acc) * seg.speed;
        }
        acc += len;
    }
    last.end
}

/// The view at source time `t`: the first keyframe before it, the last after it, linear
/// interpolation of scale, cx and cy in between (at a keyframe's own time, that keyframe;
/// of two at the same time, the later one), the centre clamped for the scale. No keyframes:
/// [`NO_ZOOM`]. `keyframes` must be sorted by `t`.
pub fn zoom_at(keyframes: &[ZoomKeyframe], t: f64) -> ZoomView {
    let (Some(first), Some(last)) = (keyframes.first(), keyframes.last()) else {
        return NO_ZOOM;
    };
    let view = |k: &ZoomKeyframe| (k.scale, k.cx, k.cy);
    let (scale, cx, cy) = if t < first.t {
        view(first)
    } else if t >= last.t {
        view(last)
    } else {
        // Some pair a.t <= t < b.t exists because first.t <= t < last.t.
        let i = keyframes
            .windows(2)
            .position(|w| w[0].t <= t && t < w[1].t)
            .unwrap_or(0);
        let (a, b) = (&keyframes[i], &keyframes[i + 1]);
        let f = (t - a.t) / (b.t - a.t);
        let lerp = |x: f64, y: f64| x + (y - x) * f;
        (lerp(a.scale, b.scale), lerp(a.cx, b.cx), lerp(a.cy, b.cy))
    };
    let scale = scale.clamp(MIN_SCALE, MAX_SCALE);
    ZoomView {
        scale,
        cx: clamp_centre(cx, scale),
        cy: clamp_centre(cy, scale),
    }
}

/// Tolerance of a "whole clip" segment's start and end for [`is_unchanged`] (s).
pub const UNCHANGED_END_S: f64 = 1e-3;
/// Tolerance of speed 1, gain 0 dB and scale 1 for [`is_unchanged`].
pub const UNCHANGED_EPS: f64 = 1e-9;

/// Whether any keyframe zooms in (scale above 1). Without one the zoom has no visible
/// effect, wherever the keyframes' centres are.
pub fn has_zoom(keyframes: &[ZoomKeyframe]) -> bool {
    keyframes.iter().any(|k| k.scale > MIN_SCALE + UNCHANGED_EPS)
}

/// Whether a (validated) project changes nothing; Export is refused for it. The rule both
/// sides share (vectors' `unchanged` section): exactly one segment, its start within
/// [`UNCHANGED_END_S`] of 0 and its end within that of the clip's end, speed 1; no keyframe
/// zooms in (scale-1 keyframes do not count); every track included at 0 dB.
pub fn is_unchanged(p: &EditProject, facts: &ClipFacts) -> bool {
    let full = match p.segments.as_slice() {
        [s] => {
            s.start.abs() <= UNCHANGED_END_S
                && (s.end - facts.duration_s).abs() <= UNCHANGED_END_S
                && (s.speed - 1.0).abs() <= UNCHANGED_EPS
        }
        _ => false,
    };
    full && !has_zoom(&p.zoom)
        && p.audio.iter().all(|a| a.included && a.gain_db.abs() <= UNCHANGED_EPS)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn seg(start: f64, end: f64, speed: f64) -> EditSegment {
        EditSegment {
            id: format!("s{start}"),
            start,
            end,
            speed,
        }
    }

    pub(crate) fn key(t: f64, scale: f64, cx: f64, cy: f64) -> ZoomKeyframe {
        ZoomKeyframe {
            id: format!("k{t}"),
            t,
            scale,
            cx,
            cy,
        }
    }

    pub(crate) fn track(index: u32, included: bool, gain_db: f64) -> AudioTrackEdit {
        AudioTrackEdit {
            index,
            included,
            gain_db,
        }
    }

    pub(crate) fn project(segments: Vec<EditSegment>) -> EditProject {
        EditProject {
            version: 1,
            clip_id: 7,
            segments,
            zoom: vec![],
            audio: vec![track(1, true, 0.0), track(2, true, 0.0)],
        }
    }

    fn facts() -> ClipFacts {
        ClipFacts {
            clip_id: 7,
            duration_s: 30.0,
            tracks: vec![1, 2],
        }
    }

    #[test]
    fn json_is_camel_case_as_the_contract_says() {
        let mut p = project(vec![seg(0.0, 2.5, 0.5)]);
        p.zoom = vec![key(1.0, 2.0, 0.25, 0.75)];
        p.audio = vec![track(1, false, -6.0)];
        let value = serde_json::to_value(&p).unwrap();
        assert_eq!(
            value,
            serde_json::json!({
                "version": 1,
                "clipId": 7,
                "segments": [{ "id": "s0", "start": 0.0, "end": 2.5, "speed": 0.5 }],
                "zoom": [{ "id": "k1", "t": 1.0, "scale": 2.0, "cx": 0.25, "cy": 0.75 }],
                "audio": [{ "index": 1, "included": false, "gainDb": -6.0 }],
            })
        );
        let back: EditProject = serde_json::from_value(value).unwrap();
        assert_eq!(back, p);
    }

    #[test]
    fn a_valid_project_passes_unchanged() {
        let p = project(vec![seg(0.0, 10.0, 1.0), seg(12.0, 30.0, 2.0)]);
        assert_eq!(validate(&p, &facts()).unwrap(), p);
    }

    #[test]
    fn segments_within_tolerance_are_clamped_and_beyond_rejected() {
        let p = project(vec![seg(-0.01, 10.0, 1.0), seg(20.0, 30.04, 1.0)]);
        let v = validate(&p, &facts()).unwrap();
        assert_eq!((v.segments[0].start, v.segments[1].end), (0.0, 30.0));
        let outside = project(vec![seg(0.0, 31.0, 1.0)]);
        assert!(validate(&outside, &facts()).unwrap_err().contains("outside"));
        let before = project(vec![seg(-1.0, 3.0, 1.0)]);
        assert!(validate(&before, &facts()).is_err());
    }

    #[test]
    fn segments_must_be_long_enough_ascending_and_apart() {
        assert!(validate(&project(vec![seg(1.0, 1.05, 1.0)]), &facts())
            .unwrap_err()
            .contains("shorter"));
        assert!(validate(&project(vec![seg(1.0, 1.1, 1.0)]), &facts()).is_ok());
        assert!(validate(&project(vec![seg(5.0, 8.0, 1.0), seg(7.0, 9.0, 1.0)]), &facts())
            .unwrap_err()
            .contains("overlap"));
        assert!(validate(&project(vec![seg(5.0, 8.0, 1.0), seg(1.0, 2.0, 1.0)]), &facts()).is_err());
        // Touching is fine; float noise is snapped.
        let v = validate(
            &project(vec![seg(5.0, 8.0, 1.0), seg(8.0 - 1e-9, 9.0, 1.0)]),
            &facts(),
        )
        .unwrap();
        assert_eq!(v.segments[1].start, 8.0);
        assert!(validate(&project(vec![]), &facts()).unwrap_err().contains("at least one"));
    }

    #[test]
    fn speeds_scales_centres_and_gains_are_clamped() {
        let mut p = project(vec![seg(0.0, 5.0, 0.1), seg(6.0, 9.0, 9.0)]);
        p.zoom = vec![key(40.0, 8.0, 0.0, 1.2), key(-1.0, 0.5, 0.9, 0.1)];
        p.audio = vec![track(2, true, 30.0), track(1, true, -100.0)];
        let v = validate(&p, &facts()).unwrap();
        assert_eq!((v.segments[0].speed, v.segments[1].speed), (0.25, 4.0));
        // Sorted by time; t, scale and centre clamped (at 4x the centre stays in 1/8..7/8).
        assert_eq!(v.zoom[0], key(0.0, 1.0, 0.5, 0.5).with_id("k-1"));
        assert_eq!(v.zoom[1], key(30.0, 4.0, 0.125, 0.875).with_id("k40"));
        assert_eq!(v.audio, vec![track(1, true, -60.0), track(2, true, 12.0)]);
    }

    impl ZoomKeyframe {
        fn with_id(mut self, id: &str) -> Self {
            self.id = id.into();
            self
        }
    }

    #[test]
    fn audio_entries_are_completed_and_unknown_tracks_rejected() {
        let mut p = project(vec![seg(0.0, 5.0, 1.0)]);
        p.audio = vec![track(2, false, -3.0)];
        let v = validate(&p, &facts()).unwrap();
        assert_eq!(v.audio, vec![track(1, true, 0.0), track(2, false, -3.0)]);
        p.audio = vec![track(3, true, 0.0)];
        assert!(validate(&p, &facts()).unwrap_err().contains("no audio track 3"));
        p.audio = vec![track(1, true, 0.0), track(1, false, 0.0)];
        assert!(validate(&p, &facts()).unwrap_err().contains("twice"));
        let no_audio = ClipFacts {
            tracks: vec![],
            ..facts()
        };
        p.audio = vec![];
        assert_eq!(validate(&p, &no_audio).unwrap().audio, vec![]);
    }

    #[test]
    fn wrong_version_clip_or_non_finite_numbers_are_rejected() {
        let mut p = project(vec![seg(0.0, 5.0, 1.0)]);
        p.version = 2;
        assert!(validate(&p, &facts()).unwrap_err().contains("version"));
        let mut p = project(vec![seg(0.0, 5.0, 1.0)]);
        p.clip_id = 8;
        assert!(validate(&p, &facts()).unwrap_err().contains("clip 8"));
        let p = project(vec![seg(0.0, f64::NAN, 1.0)]);
        assert!(check_shape(&p).is_err());
        let mut p = project(vec![seg(0.0, 5.0, 1.0)]);
        p.zoom = vec![key(1.0, f64::INFINITY, 0.5, 0.5)];
        assert!(check_shape(&p).is_err());
    }

    #[test]
    fn total_length_and_mapping_follow_speed() {
        let s = vec![seg(0.0, 2.0, 1.0), seg(3.0, 5.0, 2.0), seg(6.0, 7.0, 0.5)];
        assert_eq!(total_length(&s), 2.0 + 1.0 + 2.0);
        assert_eq!(source_to_timeline(&s, 1.0), 1.0);
        assert_eq!(source_to_timeline(&s, 4.0), 2.5);
        assert_eq!(source_to_timeline(&s, 6.5), 4.0);
        assert_eq!(timeline_to_source(&s, 2.5), 4.0);
        assert_eq!(timeline_to_source(&s, 4.0), 6.5);
        // At a cut, the later segment's start; in a gap, the next start.
        assert_eq!(timeline_to_source(&s, 2.0), 3.0);
        assert_eq!(source_to_timeline(&s, 2.5), 2.0);
        // Ends.
        assert_eq!(timeline_to_source(&s, -1.0), 0.0);
        assert_eq!(timeline_to_source(&s, 5.0), 7.0);
        assert_eq!(source_to_timeline(&s, 9.0), 5.0);
    }

    #[test]
    fn zoom_interpolates_in_source_time_and_holds_outside() {
        let k = vec![key(2.0, 1.0, 0.5, 0.5), key(4.0, 3.0, 0.8, 0.2)];
        assert_eq!(zoom_at(&[], 1.0), NO_ZOOM);
        assert_eq!(zoom_at(&k, 0.0), ZoomView { scale: 1.0, cx: 0.5, cy: 0.5 });
        let mid = zoom_at(&k, 3.0);
        assert_eq!(mid.scale, 2.0);
        assert!((mid.cx - 0.65).abs() < 1e-12 && (mid.cy - 0.35).abs() < 1e-12);
        let after = zoom_at(&k, 9.0);
        assert_eq!(after.scale, 3.0);
        assert!((after.cx - 0.8).abs() < 1e-12);
        // Two keyframes at one time: the later one applies from that time.
        let jump = vec![key(1.0, 1.0, 0.5, 0.5), key(1.0, 2.0, 0.5, 0.5)];
        assert_eq!(zoom_at(&jump, 1.0).scale, 2.0);
        assert_eq!(zoom_at(&jump, 0.5).scale, 1.0);
    }

    /// The shared vectors (also consumed by the interface's tests) hold for this code.
    #[test]
    fn shared_vectors_hold() {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Mapping {
            segments: Vec<EditSegment>,
            source_t: f64,
            timeline_t: f64,
        }
        #[derive(Deserialize)]
        struct Zoom {
            keyframes: Vec<ZoomKeyframe>,
            t: f64,
            scale: f64,
            cx: f64,
            cy: f64,
        }
        #[derive(Deserialize)]
        struct Length {
            segments: Vec<EditSegment>,
            total: f64,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Unchanged {
            name: String,
            segments: Vec<EditSegment>,
            zoom: Vec<ZoomKeyframe>,
            audio: Vec<AudioTrackEdit>,
            duration_s: f64,
            unchanged: bool,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Vectors {
            unchanged: Vec<Unchanged>,
            mapping: Vec<Mapping>,
            source_to_timeline: Vec<Mapping>,
            timeline_to_source: Vec<Mapping>,
            zoom: Vec<Zoom>,
            length: Vec<Length>,
        }
        let v: Vectors =
            serde_json::from_str(include_str!("testdata/edit-vectors.json")).unwrap();
        assert!(v.mapping.len() >= 8 && v.zoom.len() >= 8 && v.length.len() >= 8);
        assert!(v.unchanged.len() >= 8);
        for u in &v.unchanged {
            let facts = ClipFacts {
                clip_id: 7,
                duration_s: u.duration_s,
                tracks: u.audio.iter().map(|a| a.index).collect(),
            };
            let p = EditProject {
                version: VERSION,
                clip_id: 7,
                segments: u.segments.clone(),
                zoom: u.zoom.clone(),
                audio: u.audio.clone(),
            };
            let p = validate(&p, &facts).unwrap_or_else(|e| panic!("unchanged '{}': {e}", u.name));
            assert_eq!(is_unchanged(&p, &facts), u.unchanged, "unchanged '{}'", u.name);
        }
        let close = |a: f64, b: f64| (a - b).abs() < 1e-9;
        for (i, m) in v.mapping.iter().enumerate() {
            let t = source_to_timeline(&m.segments, m.source_t);
            let s = timeline_to_source(&m.segments, m.timeline_t);
            assert!(close(t, m.timeline_t), "mapping {i}: timeline {t}");
            assert!(close(s, m.source_t), "mapping {i}: source {s}");
        }
        for (i, m) in v.source_to_timeline.iter().enumerate() {
            let t = source_to_timeline(&m.segments, m.source_t);
            assert!(close(t, m.timeline_t), "sourceToTimeline {i}: {t}");
        }
        for (i, m) in v.timeline_to_source.iter().enumerate() {
            let s = timeline_to_source(&m.segments, m.timeline_t);
            assert!(close(s, m.source_t), "timelineToSource {i}: {s}");
        }
        for (i, z) in v.zoom.iter().enumerate() {
            let got = zoom_at(&z.keyframes, z.t);
            assert!(
                close(got.scale, z.scale) && close(got.cx, z.cx) && close(got.cy, z.cy),
                "zoom {i}: {got:?}"
            );
        }
        for (i, l) in v.length.iter().enumerate() {
            let total = total_length(&l.segments);
            assert!(close(total, l.total), "length {i}: {total}");
        }
    }

    #[test]
    fn unchanged_only_for_the_untouched_project() {
        let base = project(vec![seg(0.0, 30.0, 1.0)]);
        assert!(is_unchanged(&base, &facts()));
        let mut p = base.clone();
        p.segments[0].speed = 2.0;
        assert!(!is_unchanged(&p, &facts()));
        let mut p = base.clone();
        p.segments[0].end = 29.0;
        assert!(!is_unchanged(&p, &facts()));
        let mut p = base.clone();
        p.zoom = vec![key(1.0, 1.0, 0.2, 0.2)];
        assert!(is_unchanged(&p, &facts()), "a scale-1 keyframe changes nothing");
        p.zoom = vec![key(1.0, 1.5, 0.5, 0.5)];
        assert!(!is_unchanged(&p, &facts()));
        let mut p = base.clone();
        p.audio[1].gain_db = -1.0;
        assert!(!is_unchanged(&p, &facts()));
        let mut p = base;
        p.audio[0].included = false;
        assert!(!is_unchanged(&p, &facts()));
    }
}
