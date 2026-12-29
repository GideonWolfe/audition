//! Bounded-memory peak envelopes, decoded silently on a background worker.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use gst::prelude::*;

const MAX_PEAKS: usize = 4096;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Peak {
    pub min: f32,
    pub max: f32,
}

impl Peak {
    fn merge(self, other: Self) -> Self {
        Self {
            min: self.min.min(other.min),
            max: self.max.max(other.max),
        }
    }
}

#[derive(Debug)]
pub struct Waveform {
    pub peaks: Vec<Peak>,
    pub frames_per_peak: u64,
    pub frames: u64,
    pub sample_rate: u32,
}

impl Waveform {
    pub fn duration(&self) -> f64 {
        self.frames as f64 / f64::from(self.sample_rate)
    }

    /// Preserve transients when several stored peaks share a display column.
    pub fn peak_at(&self, column: usize, width: usize) -> Peak {
        if width == 0 || self.peaks.is_empty() {
            return Peak::default();
        }
        let start_frame = column as u64 * self.frames / width as u64;
        let end_frame = (column as u64 + 1) * self.frames / width as u64;
        let start = (start_frame / self.frames_per_peak) as usize;
        let end = end_frame.div_ceil(self.frames_per_peak) as usize;
        let start = start.min(self.peaks.len() - 1);
        self.peaks[start..end.max(start + 1).min(self.peaks.len())]
            .iter()
            .copied()
            .fold(Peak::default(), Peak::merge)
    }
}

struct Envelope {
    peaks: Vec<Peak>,
    frames_per_peak: u64,
    frames: u64,
    pending_frames: u64,
    pending: Peak,
}

impl Envelope {
    fn new() -> Self {
        Self {
            peaks: Vec::with_capacity(MAX_PEAKS),
            frames_per_peak: 1,
            frames: 0,
            pending_frames: 0,
            pending: Peak::default(),
        }
    }

    fn push(&mut self, frame: Peak) {
        self.pending = self.pending.merge(frame);
        self.frames += 1;
        self.pending_frames += 1;
        if self.pending_frames == self.frames_per_peak {
            self.peaks.push(self.pending);
            self.pending = Peak::default();
            self.pending_frames = 0;
            if self.peaks.len() == MAX_PEAKS {
                for index in 0..MAX_PEAKS / 2 {
                    self.peaks[index] = self.peaks[index * 2].merge(self.peaks[index * 2 + 1]);
                }
                self.peaks.truncate(MAX_PEAKS / 2);
                self.frames_per_peak *= 2;
            }
        }
    }

    fn finish(mut self, sample_rate: u32) -> Waveform {
        if self.pending_frames > 0 {
            self.peaks.push(self.pending);
        }
        Waveform {
            peaks: self.peaks,
            frames_per_peak: self.frames_per_peak,
            frames: self.frames,
            sample_rate,
        }
    }
}

struct DecodePipeline(gst::Element);

impl Drop for DecodePipeline {
    fn drop(&mut self) {
        let _ = self.0.set_state(gst::State::Null);
    }
}

/// Decode all channels into a combined min/max envelope, without audio output.
/// Cancellation is checked between buffers and during bounded sink waits.
pub fn decode(path: &Path, cancelled: &AtomicBool) -> Result<Waveform, String> {
    let mut envelope = Envelope::new();
    let (_, sample_rate) = decode_frames(path, cancelled, |bytes, _, channels| {
        for frame in bytes.chunks_exact(channels * 4) {
            let mut peak = Peak::default();
            for sample in frame.chunks_exact(4) {
                let value = f32::from_le_bytes(sample.try_into().unwrap());
                if value.is_finite() {
                    let value = value.clamp(-1.0, 1.0);
                    peak = peak.merge(Peak {
                        min: value,
                        max: value,
                    });
                }
            }
            envelope.push(peak);
        }
        Ok(())
    })?;
    Ok(envelope.finish(sample_rate))
}

/// Shared streaming decoder for visualizers. Buffers are validated F32LE frames;
/// callers consume them immediately rather than retaining the decoded audio.
pub(crate) fn decode_frames(
    path: &Path,
    cancelled: &AtomicBool,
    mut consume: impl FnMut(&[u8], u32, usize) -> Result<(), String>,
) -> Result<(u64, u32), String> {
    decode_frames_until(path, cancelled, |bytes, rate, channels| {
        consume(bytes, rate, channels)?;
        Ok(true)
    })
}

/// A bounded analysis can return false to stop decoding before end-of-stream.
pub(crate) fn decode_frames_until(
    path: &Path,
    cancelled: &AtomicBool,
    mut consume: impl FnMut(&[u8], u32, usize) -> Result<bool, String>,
) -> Result<(u64, u32), String> {
    if cancelled.load(Ordering::Relaxed) {
        return Err("Visualization loading cancelled.".into());
    }
    let path = path.canonicalize().map_err(|error| error.to_string())?;
    if !path.is_file() {
        return Err("The selected sample is not a file.".into());
    }
    gst::init().map_err(|error| error.to_string())?;
    let uri = gst::glib::filename_to_uri(&path, None).map_err(|error| error.to_string())?;
    let sink = gst_app::AppSink::builder()
        .caps(
            &gst::Caps::builder("audio/x-raw")
                .field("format", "F32LE")
                .field("layout", "interleaved")
                .build(),
        )
        .sync(false)
        .max_buffers(8)
        .wait_on_eos(false)
        .build();
    let pipeline = DecodePipeline(
        gst::ElementFactory::make("playbin")
            .property("uri", uri.as_str())
            .property("audio-sink", &sink)
            .build()
            .map_err(|error| format!("Audio decoder unavailable: {error}"))?,
    );
    pipeline.0.set_property_from_str("flags", "audio");
    let bus = pipeline
        .0
        .bus()
        .ok_or("Audio decoder has no message bus.")?;
    pipeline
        .0
        .set_state(gst::State::Playing)
        .map_err(|error| format!("Could not start the decoder: {error}"))?;
    let deadline = Instant::now() + Duration::from_secs(120);
    let mut frames = 0;
    let mut sample_rate = None;
    let mut channel_count = None;
    loop {
        if cancelled.load(Ordering::Relaxed) {
            return Err("Visualization loading cancelled.".into());
        }
        if Instant::now() >= deadline {
            return Err("Visualization decoding timed out.".into());
        }
        if let Some(message) = bus.pop_filtered(&[gst::MessageType::Error]) {
            if let gst::MessageView::Error(error) = message.view() {
                return Err(error.error().to_string());
            }
        }
        if let Some(sample) = sink.try_pull_sample(gst::ClockTime::from_mseconds(100)) {
            let caps = sample.caps().ok_or("Decoded audio has no format.")?;
            let format = caps.structure(0).ok_or("Decoded audio has no format.")?;
            let rate = format
                .get::<i32>("rate")
                .map_err(|error| error.to_string())?;
            let channels = format
                .get::<i32>("channels")
                .map_err(|error| error.to_string())?;
            if rate <= 0 || channels <= 0 {
                return Err("Decoded audio has an invalid sample rate or channel count.".into());
            }
            if sample_rate.is_some_and(|previous| previous != rate as u32) {
                return Err("The sample rate changed during decoding.".into());
            }
            if channel_count.is_some_and(|previous| previous != channels) {
                return Err("The channel count changed during decoding.".into());
            }
            sample_rate = Some(rate as u32);
            channel_count = Some(channels);
            let buffer = sample.buffer().ok_or("Decoded audio has no buffer.")?;
            let map = buffer.map_readable().map_err(|error| error.to_string())?;
            let frame_size = channels as usize * 4;
            if map.len() % frame_size != 0 {
                return Err("Decoded audio contains an incomplete frame.".into());
            }
            let keep_decoding = consume(map.as_slice(), rate as u32, channels as usize)?;
            frames += (map.len() / frame_size) as u64;
            if !keep_decoding {
                return Ok((frames, rate as u32));
            }
        } else if sink.is_eos() {
            // Report errors even if they arrive along with sink shutdown.
            if let Some(message) = bus.pop_filtered(&[gst::MessageType::Error]) {
                if let gst::MessageView::Error(error) = message.view() {
                    return Err(error.error().to_string());
                }
            }
            if frames == 0 {
                return Err("The sample contains no decodable audio.".into());
            }
            return Ok((frames, sample_rate.unwrap()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compaction_preserves_peaks_and_partial_tail_with_bounded_storage() {
        let mut envelope = Envelope::new();
        for index in 0..1_000_003 {
            envelope.push(Peak {
                min: if index == 7 { -0.9 } else { 0.0 },
                max: if index == 999_999 { 0.8 } else { 0.0 },
            });
        }
        let waveform = envelope.finish(48_000);
        assert!(waveform.peaks.len() <= MAX_PEAKS);
        assert_eq!(waveform.frames, 1_000_003);
        assert_eq!(waveform.peaks[0].min, -0.9);
        assert_eq!(waveform.peaks.last().unwrap().max, 0.8);
        assert_eq!(
            waveform.peak_at(0, 1),
            Peak {
                min: -0.9,
                max: 0.8
            }
        );
        assert_eq!(waveform.peak_at(99, 100).max, 0.8);
    }

    #[test]
    fn decodes_stereo_without_cancelling_opposite_phase_channels() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("café #stereo%.wav");
        let mut writer = hound::WavWriter::create(
            &path,
            hound::WavSpec {
                channels: 2,
                sample_rate: 8_000,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            },
        )
        .unwrap();
        for _ in 0..803 {
            writer.write_sample(16_384i16).unwrap();
            writer.write_sample(-16_384i16).unwrap();
        }
        writer.finalize().unwrap();
        let waveform = decode(&path, &AtomicBool::new(false)).unwrap();
        assert_eq!(waveform.sample_rate, 8_000);
        assert_eq!(waveform.frames, 803);
        assert_eq!(waveform.duration(), 803.0 / 8_000.0);
        for peak in &waveform.peaks {
            assert!((peak.max - 0.5).abs() < 0.001);
            assert!((peak.min + 0.5).abs() < 0.001);
        }
        assert_eq!(waveform.peak_at(0, 0), Peak::default());
        assert_eq!(
            waveform.peak_at(10_000, 10_001),
            *waveform.peaks.last().unwrap()
        );
    }

    #[test]
    fn decodes_compressed_audio_with_the_playback_plugins() {
        gst::init().unwrap();
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("compressed #sample.flac");
        let encoder = gst::parse::launch(
            "audiotestsrc num-buffers=8 samplesperbuffer=1000 wave=sine freq=80 \
             ! audio/x-raw,rate=8000,channels=1 ! flacenc ! filesink name=output",
        )
        .unwrap()
        .downcast::<gst::Pipeline>()
        .unwrap();
        let _cleanup = DecodePipeline(encoder.clone().upcast());
        encoder
            .by_name("output")
            .unwrap()
            .set_property("location", path.to_str().unwrap());
        encoder.set_state(gst::State::Playing).unwrap();
        let message = encoder
            .bus()
            .unwrap()
            .timed_pop_filtered(
                gst::ClockTime::from_seconds(10),
                &[gst::MessageType::Eos, gst::MessageType::Error],
            )
            .expect("FLAC encoding should finish");
        assert!(
            matches!(message.view(), gst::MessageView::Eos(_)),
            "{message:?}"
        );
        encoder.set_state(gst::State::Null).unwrap();
        let waveform = decode(&path, &AtomicBool::new(false)).unwrap();
        assert_eq!(waveform.frames, 8_000);
        assert_eq!(waveform.duration(), 1.0);
        let peak = waveform.peak_at(0, 1);
        assert!(peak.max > 0.7);
        assert!(peak.min < -0.7);
        let spectrum = crate::spectrogram::decode(&path, &AtomicBool::new(false)).unwrap();
        assert_eq!(spectrum.frames, 8_000);
        assert_eq!(spectrum.duration(), 1.0);
        assert!(spectrum.columns[3].iter().any(|level| *level > 230));
    }

    #[test]
    fn bounded_consumers_stop_before_end_of_stream() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("long.wav");
        let mut writer = hound::WavWriter::create(
            &path,
            hound::WavSpec {
                channels: 1,
                sample_rate: 8_000,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            },
        )
        .unwrap();
        for _ in 0..80_000 {
            writer.write_sample(0i16).unwrap();
        }
        writer.finalize().unwrap();
        let mut consumed = 0;
        let (frames, rate) =
            decode_frames_until(&path, &AtomicBool::new(false), |bytes, _, channels| {
                consumed += bytes.len() / (channels * 4);
                Ok(false)
            })
            .unwrap();
        assert_eq!(frames as usize, consumed);
        assert!(frames > 0 && frames < 80_000);
        assert_eq!(rate, 8_000);
    }

    #[test]
    fn rejects_invalid_missing_empty_and_cancelled_audio() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("broken.wav");
        std::fs::write(&path, b"not audio").unwrap();
        assert!(decode(&path, &AtomicBool::new(false)).is_err());
        assert!(
            decode(
                &directory.path().join("missing.wav"),
                &AtomicBool::new(false)
            )
            .is_err()
        );
        assert!(decode(directory.path(), &AtomicBool::new(false)).is_err());
        assert!(
            decode(&path, &AtomicBool::new(true))
                .unwrap_err()
                .contains("cancelled")
        );
        let writer = hound::WavWriter::create(
            &path,
            hound::WavSpec {
                channels: 1,
                sample_rate: 8_000,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            },
        )
        .unwrap();
        writer.finalize().unwrap();
        assert!(decode(&path, &AtomicBool::new(false)).is_err());
    }
}
