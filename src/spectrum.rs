//! Playback-clock spectrum frames and peak-hold state, independent of GTK.

use std::collections::VecDeque;

pub const BANDS: usize = 128;
pub const FLOOR_DB: f32 = -90.0;

#[derive(Clone, Debug)]
pub struct SpectrumFrame {
    pub end_time: f64,
    pub sample_rate: u32,
    pub levels: [f32; BANDS],
}

impl SpectrumFrame {
    /// Convert GStreamer's per-channel, linear-frequency dB bins to logarithmic
    /// display bands. Take channel maxima, never sum opposite-phase signals.
    pub(crate) fn from_message(structure: &gst::StructureRef, sample_rate: u32) -> Option<Self> {
        if structure.name() != "spectrum" || sample_rate == 0 {
            return None;
        }
        let end = structure
            .get::<gst::ClockTime>("endtime")
            .ok()
            .or_else(|| {
                let start = structure.get::<gst::ClockTime>("stream-time").ok()?;
                let duration = structure.get::<gst::ClockTime>("duration").ok()?;
                start.checked_add(duration)
            })?;
        let channels = structure.get::<gst::Array>("magnitude").ok()?;
        let mut linear = Vec::<f32>::new();
        for channel in channels.as_slice() {
            let bins = channel.get::<gst::Array>().ok()?;
            if bins.as_slice().is_empty() {
                return None;
            }
            if linear.is_empty() {
                linear.resize(bins.as_slice().len(), FLOOR_DB);
            }
            if linear.len() != bins.as_slice().len() {
                return None;
            }
            for (maximum, value) in linear.iter_mut().zip(bins.as_slice()) {
                let value = value.get::<f32>().ok()?;
                if value.is_finite() {
                    *maximum = (*maximum).max(value.clamp(FLOOR_DB, 0.0));
                }
            }
        }
        if linear.is_empty() {
            return None;
        }
        let max = f64::from(sample_rate) / 2.0;
        let levels = std::array::from_fn(|band| {
            let start = (frequency_at(sample_rate, band as f64 / BANDS as f64) / max
                * linear.len() as f64) as usize;
            let end = (frequency_at(sample_rate, (band + 1) as f64 / BANDS as f64) / max
                * linear.len() as f64)
                .ceil() as usize;
            let start = start.min(linear.len() - 1);
            linear[start..end.max(start + 1).min(linear.len())]
                .iter()
                .copied()
                .fold(FLOOR_DB, f32::max)
        });
        Some(Self {
            end_time: end.nseconds() as f64 / 1e9,
            sample_rate,
            levels,
        })
    }
}

pub fn frequency_at(sample_rate: u32, fraction: f64) -> f64 {
    let max = f64::from(sample_rate.max(1)) / 2.0;
    let min = 20.0_f64.min(max / 2.0);
    min * (max / min).powf(fraction.clamp(0.0, 1.0))
}

#[derive(Default)]
pub(crate) struct SpectrumQueue(VecDeque<SpectrumFrame>);

impl SpectrumQueue {
    pub fn push(&mut self, frame: SpectrumFrame) {
        // Bound queued decoded-ahead data, even if the UI stops servicing it.
        if self.0.len() == 128 {
            self.0.pop_front();
        }
        self.0.push_back(frame);
    }

    pub fn take_due(&mut self, position: f64) -> Vec<SpectrumFrame> {
        let mut due = Vec::new();
        while self
            .0
            .front()
            .is_some_and(|frame| frame.end_time <= position)
        {
            due.push(self.0.pop_front().unwrap());
        }
        due
    }
}

pub struct LiveSpectrum {
    pub current: [f32; BANDS],
    pub held: [f32; BANDS],
    pub sample_rate: u32,
    pub active: bool,
    hold: bool,
}

impl Default for LiveSpectrum {
    fn default() -> Self {
        Self {
            current: [FLOOR_DB; BANDS],
            held: [FLOOR_DB; BANDS],
            sample_rate: 0,
            active: false,
            hold: false,
        }
    }
}

impl LiveSpectrum {
    pub fn begin(&mut self) {
        self.current.fill(FLOOR_DB);
        self.reset_peaks();
        self.sample_rate = 0;
        self.active = true;
    }

    pub fn update(&mut self, frame: &SpectrumFrame) {
        if !self.active {
            return;
        }
        if self.sample_rate != frame.sample_rate {
            self.reset_peaks();
            self.sample_rate = frame.sample_rate;
        }
        self.current = frame.levels.map(|value| {
            if value.is_finite() {
                value.clamp(FLOOR_DB, 0.0)
            } else {
                FLOOR_DB
            }
        });
        if self.hold {
            for (held, current) in self.held.iter_mut().zip(self.current) {
                *held = (*held).max(current);
            }
        }
    }

    pub fn set_hold(&mut self, hold: bool) {
        if self.hold == hold {
            return;
        }
        self.hold = hold;
        self.held = if hold {
            self.current
        } else {
            [FLOOR_DB; BANDS]
        };
    }

    pub fn holding(&self) -> bool {
        self.hold
    }

    pub fn reset_peaks(&mut self) {
        self.held.fill(FLOOR_DB);
    }

    pub fn stop(&mut self) {
        self.active = false;
        self.current.fill(FLOOR_DB);
        if !self.hold {
            self.reset_peaks();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(time: f64, db: f32) -> SpectrumFrame {
        SpectrumFrame {
            end_time: time,
            sample_rate: 8_000,
            levels: [db; BANDS],
        }
    }

    #[test]
    fn peaks_hold_until_reset_disable_or_new_playback() {
        let mut spectrum = LiveSpectrum::default();
        spectrum.begin();
        spectrum.update(&frame(0.1, -20.0));
        spectrum.set_hold(true);
        spectrum.update(&frame(0.2, -50.0));
        assert_eq!(spectrum.current[0], -50.0);
        assert_eq!(spectrum.held[0], -20.0);
        spectrum.stop();
        assert_eq!(spectrum.current[0], FLOOR_DB);
        assert_eq!(spectrum.held[0], -20.0);
        spectrum.update(&frame(0.3, 0.0));
        assert_eq!(spectrum.held[0], -20.0);
        spectrum.reset_peaks();
        assert_eq!(spectrum.held[0], FLOOR_DB);
        spectrum.begin();
        spectrum.update(&frame(0.1, -10.0));
        spectrum.begin();
        assert!(spectrum.holding());
        assert_eq!(spectrum.held[0], FLOOR_DB);
        spectrum.update(&frame(0.1, -10.0));
        spectrum.set_hold(false);
        assert_eq!(spectrum.held[0], FLOOR_DB);
        spectrum.stop();
        assert_eq!(spectrum.current[0], FLOOR_DB);
    }

    #[test]
    fn queue_does_not_display_future_audio_and_preserves_due_peaks() {
        let mut queue = SpectrumQueue::default();
        queue.push(frame(0.1, -10.0));
        queue.push(frame(0.2, -50.0));
        assert!(queue.take_due(0.09).is_empty());
        let due = queue.take_due(0.15);
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].levels[0], -10.0);
        assert_eq!(queue.take_due(0.2)[0].levels[0], -50.0);
        for index in 0..200 {
            queue.push(frame(index as f64, FLOOR_DB));
        }
        assert_eq!(queue.0.len(), 128);
    }

    #[test]
    fn sanitizes_levels_and_resets_peaks_when_frequency_scale_changes() {
        let mut spectrum = LiveSpectrum::default();
        spectrum.set_hold(true);
        spectrum.begin();
        spectrum.update(&frame(0.1, -10.0));
        let mut changed = frame(0.2, f32::NAN);
        changed.sample_rate = 48_000;
        spectrum.update(&changed);
        assert_eq!(spectrum.held[0], FLOOR_DB);
        assert_eq!(spectrum.current[0], FLOOR_DB);
        assert_eq!(frequency_at(48_000, 0.0), 20.0);
        assert!((frequency_at(48_000, 1.0) - 24_000.0).abs() < 0.01);
    }

    #[test]
    fn parses_channel_maxima_fallback_timing_and_rejects_malformed_messages() {
        gst::init().unwrap();
        let mut first = vec![FLOOR_DB; 1024];
        first[256] = -40.0;
        let mut second = first.clone();
        second[256] = -10.0;
        second[0] = f32::NAN;
        let message = gst::Structure::builder("spectrum")
            .field("stream-time", gst::ClockTime::from_mseconds(100))
            .field("duration", gst::ClockTime::from_mseconds(33))
            .field(
                "magnitude",
                gst::Array::new([gst::Array::new(first), gst::Array::new(second)]),
            )
            .build();
        let frame = SpectrumFrame::from_message(&message, 8_000).unwrap();
        assert!((frame.end_time - 0.133).abs() < 1e-9);
        assert!(frame.levels.iter().all(|level| level.is_finite()));
        let (band, level) = frame
            .levels
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .unwrap();
        assert_eq!(*level, -10.0);
        assert!(
            (frequency_at(8_000, (band as f64 + 0.5) / BANDS as f64) / 1_000.0 - 1.0).abs() < 0.08
        );
        assert!(SpectrumFrame::from_message(&message, 0).is_none());
        let missing = gst::Structure::builder("spectrum").build();
        assert!(SpectrumFrame::from_message(&missing, 8_000).is_none());
        let bad = gst::Structure::builder("spectrum")
            .field("endtime", gst::ClockTime::from_mseconds(33))
            .field("magnitude", gst::Array::new([gst::Array::new([0.0f64])]))
            .build();
        assert!(SpectrumFrame::from_message(&bad, 8_000).is_none());
    }
}
