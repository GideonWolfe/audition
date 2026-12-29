//! Streaming, bounded-memory short-time Fourier analysis of local audio.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use rustfft::num_complex::Complex;
use rustfft::{Fft, FftPlanner};

use crate::waveform::decode_frames;

pub const BANDS: usize = 256;
const FFT_SIZE: usize = 2048;
const HOP: usize = FFT_SIZE / 4;
const MAX_COLUMNS: usize = 1024;
pub const FLOOR_DB: f32 = -90.0;

#[derive(Debug)]
pub struct Spectrogram {
    /// Time-major columns; each column stores low-to-high logarithmic bands.
    /// 0 is -90 dBFS or below, 255 is 0 dBFS or above.
    pub columns: Vec<[u8; BANDS]>,
    pub frames_per_column: u64,
    pub frames: u64,
    pub sample_rate: u32,
}

impl Spectrogram {
    pub fn duration(&self) -> f64 {
        self.frames as f64 / f64::from(self.sample_rate)
    }

    pub fn min_frequency(&self) -> f64 {
        20.0_f64.min(self.max_frequency() / 2.0)
    }

    pub fn max_frequency(&self) -> f64 {
        f64::from(self.sample_rate) / 2.0
    }

    pub fn frequency_at(&self, fraction: f64) -> f64 {
        self.min_frequency()
            * (self.max_frequency() / self.min_frequency()).powf(fraction.clamp(0.0, 1.0))
    }
}

/// A fixed perceptual heat map: near-black, purple, red, orange, pale yellow.
pub fn color(level: u8) -> [u8; 3] {
    const STOPS: [[f32; 3]; 5] = [
        [9.0, 7.0, 23.0],
        [67.0, 26.0, 104.0],
        [161.0, 43.0, 88.0],
        [238.0, 116.0, 48.0],
        [255.0, 244.0, 175.0],
    ];
    let position = f32::from(level) / 255.0 * 4.0;
    let index = (position as usize).min(3);
    let fraction = position - index as f32;
    std::array::from_fn(|channel| {
        (STOPS[index][channel] * (1.0 - fraction) + STOPS[index + 1][channel] * fraction).round()
            as u8
    })
}

struct Columns {
    values: Vec<[u8; BANDS]>,
    windows_per_column: u64,
    pending_windows: u64,
    pending: [u8; BANDS],
}

impl Columns {
    fn new() -> Self {
        Self {
            values: Vec::with_capacity(MAX_COLUMNS),
            windows_per_column: 1,
            pending_windows: 0,
            pending: [0; BANDS],
        }
    }

    fn push(&mut self, values: [u8; BANDS]) {
        for (pending, value) in self.pending.iter_mut().zip(values) {
            *pending = (*pending).max(value);
        }
        self.pending_windows += 1;
        if self.pending_windows == self.windows_per_column {
            self.values.push(self.pending);
            self.pending = [0; BANDS];
            self.pending_windows = 0;
            if self.values.len() == MAX_COLUMNS {
                for index in 0..MAX_COLUMNS / 2 {
                    self.values[index] = std::array::from_fn(|band| {
                        self.values[index * 2][band].max(self.values[index * 2 + 1][band])
                    });
                }
                self.values.truncate(MAX_COLUMNS / 2);
                self.windows_per_column *= 2;
            }
        }
    }
}

struct Analysis {
    fft: Arc<dyn Fft<f32>>,
    scratch: Vec<Complex<f32>>,
    buffer: Vec<Complex<f32>>,
    window: Vec<f32>,
    normalization: f32,
    channels: Vec<Vec<f32>>,
    ranges: Vec<std::ops::Range<usize>>,
    filled: usize,
    start_frame: u64,
    columns: Columns,
}

impl Analysis {
    fn new(rate: u32, channels: usize) -> Self {
        let fft = FftPlanner::new().plan_fft_forward(FFT_SIZE);
        let window: Vec<_> = (0..FFT_SIZE)
            .map(|index| 0.5 - 0.5 * (std::f32::consts::TAU * index as f32 / FFT_SIZE as f32).cos())
            .collect();
        let max = f64::from(rate) / 2.0;
        let min = 20.0_f64.min(max / 2.0);
        let edge = |band: usize| min * (max / min).powf(band as f64 / BANDS as f64);
        let bin = |frequency: f64| frequency * FFT_SIZE as f64 / f64::from(rate);
        let ranges = (0..BANDS)
            .map(|band| {
                let start = (bin(edge(band)).floor() as usize).clamp(1, FFT_SIZE / 2);
                let end = (bin(edge(band + 1)).ceil() as usize).clamp(start + 1, FFT_SIZE / 2 + 1);
                start..end
            })
            .collect();
        Self {
            scratch: vec![Complex::default(); fft.get_inplace_scratch_len()],
            fft,
            buffer: vec![Complex::default(); FFT_SIZE],
            normalization: 2.0 / window.iter().sum::<f32>(),
            window,
            channels: vec![vec![0.0; FFT_SIZE]; channels],
            ranges,
            // Center the first window on time zero, retaining short clips and
            // aligning every later column with its actual playback timestamp.
            filled: FFT_SIZE / 2,
            start_frame: 0,
            columns: Columns::new(),
        }
    }

    fn consume(&mut self, bytes: &[u8], cancelled: &AtomicBool) -> Result<(), String> {
        for frame in bytes.chunks_exact(self.channels.len() * 4) {
            for (channel, sample) in self.channels.iter_mut().zip(frame.chunks_exact(4)) {
                let value = f32::from_le_bytes(sample.try_into().unwrap());
                channel[self.filled] = if value.is_finite() {
                    value.clamp(-1.0, 1.0)
                } else {
                    0.0
                };
            }
            self.filled += 1;
            if self.filled == FFT_SIZE {
                self.transform(cancelled)?;
            }
        }
        Ok(())
    }

    fn transform(&mut self, cancelled: &AtomicBool) -> Result<(), String> {
        let mut levels = [0; BANDS];
        for channel in &self.channels {
            if cancelled.load(Ordering::Relaxed) {
                return Err("Spectrogram loading cancelled.".into());
            }
            for (index, sample) in self.buffer.iter_mut().enumerate() {
                *sample = Complex::new(channel[index] * self.window[index], 0.0);
            }
            self.fft
                .process_with_scratch(&mut self.buffer, &mut self.scratch);
            for (level, range) in levels.iter_mut().zip(&self.ranges) {
                let magnitude = self.buffer[range.clone()]
                    .iter()
                    .map(|value| value.norm())
                    .fold(0.0_f32, f32::max)
                    * self.normalization;
                let db = 20.0 * magnitude.max(1e-10).log10();
                let value = (((db - FLOOR_DB) / -FLOOR_DB).clamp(0.0, 1.0) * 255.0).round() as u8;
                // Analyze channels independently, never sum opposite phases.
                *level = (*level).max(value);
            }
        }
        self.columns.push(levels);
        for channel in &mut self.channels {
            channel.copy_within(HOP..FFT_SIZE, 0);
            channel[FFT_SIZE - HOP..].fill(0.0);
        }
        self.filled = FFT_SIZE - HOP;
        self.start_frame += HOP as u64;
        Ok(())
    }

    fn finish(
        mut self,
        frames: u64,
        sample_rate: u32,
        cancelled: &AtomicBool,
    ) -> Result<Spectrogram, String> {
        // Zero-pad the final windows, including audio shorter than one FFT.
        while self.start_frame < frames {
            self.transform(cancelled)?;
        }
        if self.columns.pending_windows > 0 {
            self.columns.values.push(self.columns.pending);
        }
        Ok(Spectrogram {
            columns: self.columns.values,
            frames_per_column: HOP as u64 * self.columns.windows_per_column,
            frames,
            sample_rate,
        })
    }
}

pub fn decode(path: &Path, cancelled: &AtomicBool) -> Result<Spectrogram, String> {
    let mut analysis = None;
    let (frames, rate) = decode_frames(path, cancelled, |bytes, rate, channels| {
        // Bound the STFT working set even for unusual multichannel files.
        if channels > 64 {
            return Err("Spectrograms support up to 64 audio channels.".into());
        }
        analysis
            .get_or_insert_with(|| Analysis::new(rate, channels))
            .consume(bytes, cancelled)
    })?;
    analysis
        .ok_or("The sample contains no decodable audio.")?
        .finish(frames, rate, cancelled)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn analyze(samples: &[[f32; 2]], rate: u32) -> Spectrogram {
        let bytes: Vec<_> = samples
            .iter()
            .flatten()
            .flat_map(|value| value.to_le_bytes())
            .collect();
        let mut analysis = Analysis::new(rate, 2);
        analysis.consume(&bytes, &AtomicBool::new(false)).unwrap();
        analysis
            .finish(samples.len() as u64, rate, &AtomicBool::new(false))
            .unwrap()
    }

    fn strongest_band(column: &[u8; BANDS]) -> usize {
        column
            .iter()
            .enumerate()
            .max_by_key(|(_, level)| *level)
            .unwrap()
            .0
    }

    #[test]
    fn locates_tones_and_preserves_opposite_phase_stereo() {
        let samples: Vec<_> = (0..16_000)
            .map(|frame| {
                let frequency = if frame < 8_000 { 500.0 } else { 2_000.0 };
                let value =
                    (std::f32::consts::TAU * frequency * frame as f32 / 8_000.0).sin() * 0.5;
                [value, -value]
            })
            .collect();
        let spectrum = analyze(&samples, 8_000);
        assert_eq!(spectrum.duration(), 2.0);
        for (column, expected) in [(2, 500.0), (20, 2_000.0)] {
            let band = strongest_band(&spectrum.columns[column]);
            let frequency = spectrum.frequency_at((band as f64 + 0.5) / BANDS as f64);
            assert!(
                (frequency / expected - 1.0).abs() < 0.06,
                "{frequency} != {expected}"
            );
            let level = spectrum.columns[column][band];
            assert!(
                (i32::from(level) - 238).abs() <= 2,
                "half-scale tone should be -6 dBFS: {level}"
            );
        }
    }

    #[test]
    fn silence_short_audio_and_tail_are_finite_and_cover_full_time() {
        let silence = analyze(&[[0.0; 2]; 33], 48_000);
        assert_eq!(silence.columns.len(), 1);
        assert!(silence.columns[0].iter().all(|level| *level == 0));
        assert_eq!(silence.frames, 33);
        let short = analyze(&[[0.5, -0.5]; 33], 48_000);
        assert!(short.columns[0].iter().any(|level| *level > 0));
        let nonfinite = analyze(&[[f32::NAN, f32::INFINITY]; 33], 48_000);
        assert!(nonfinite.columns[0].iter().all(|level| *level == 0));
        let mut samples = vec![[0.0; 2]; 4_113];
        samples[4_112] = [0.8, -0.8];
        let spectrum = analyze(&samples, 8_000);
        assert_eq!(spectrum.columns.len(), samples.len().div_ceil(HOP));
        assert!(
            spectrum
                .columns
                .last()
                .unwrap()
                .iter()
                .any(|level| *level > 0)
        );
        assert_eq!(spectrum.max_frequency(), 4_000.0);
        assert_eq!(spectrum.frequency_at(0.0), 20.0);
        assert!((spectrum.frequency_at(1.0) - 4_000.0).abs() < 1e-8);
    }

    #[test]
    fn compaction_is_bounded_and_preserves_transients_and_tail() {
        let mut columns = Columns::new();
        for index in 0..10_003 {
            let mut values = [0; BANDS];
            if index == 7 {
                values[2] = 200;
            }
            if index == 10_002 {
                values[9] = 255;
            }
            columns.push(values);
        }
        assert!(columns.values.len() < MAX_COLUMNS);
        assert_eq!(columns.values[0][2], 200);
        assert_eq!(columns.pending[9], 255);
        assert_eq!(
            columns.values.len() as u64 * columns.windows_per_column + columns.pending_windows,
            10_003
        );
    }

    #[test]
    fn decodes_real_audio_and_reports_errors_and_cancellation() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("café #spectrum%.wav");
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
        for frame in 0..8_000 {
            writer
                .write_sample(
                    ((std::f32::consts::TAU * 1_000.0 * frame as f32 / 8_000.0).sin() * 16_000.0)
                        as i16,
                )
                .unwrap();
        }
        writer.finalize().unwrap();
        let spectrum = decode(&path, &AtomicBool::new(false)).unwrap();
        assert_eq!(spectrum.frames, 8_000);
        // Interior windows contain the whole tone; the time-zero window is
        // half zero-padding and consequently has a lower measured amplitude.
        assert!(spectrum.columns[3].iter().any(|level| *level > 230));
        assert!(
            decode(&path, &AtomicBool::new(true))
                .unwrap_err()
                .contains("cancelled")
        );
        let mut analysis = Analysis::new(8_000, 1);
        assert!(
            analysis
                .consume(&vec![0; FFT_SIZE * 4], &AtomicBool::new(true))
                .is_err()
        );
        std::fs::write(&path, b"not audio").unwrap();
        assert!(decode(&path, &AtomicBool::new(false)).is_err());
        assert!(decode(directory.path(), &AtomicBool::new(false)).is_err());
        assert!(
            decode(
                &directory.path().join("missing.wav"),
                &AtomicBool::new(false)
            )
            .is_err()
        );
    }

    #[test]
    fn heatmap_has_dark_floor_and_bright_ceiling() {
        assert_eq!(color(0), [9, 7, 23]);
        assert_eq!(color(255), [255, 244, 175]);
    }
}
