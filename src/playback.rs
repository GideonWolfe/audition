use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use crate::spectrum::{SpectrumFrame, SpectrumQueue};
use gst::prelude::*;
use gst::{MessageView, glib};

#[derive(Debug, PartialEq, Eq)]
pub enum PlaybackEvent {
    Finished,
    Failed(String),
}

/// One asynchronous audition. Dropping it stops audio and removes its bus watch.
pub struct Playback {
    pipeline: gst::Element,
    _watch: gst::bus::BusWatchGuard,
    spectrum: Rc<RefCell<SpectrumQueue>>,
    spectrum_error: Option<String>,
}

impl Playback {
    /// Call on the owning GLib main context. `None` uses the system audio output;
    /// an explicit sink allows decoding tests without a speaker or sound server.
    pub fn start(
        path: &Path,
        audio_sink: Option<&gst::Element>,
        mut on_event: impl FnMut(PlaybackEvent) + 'static,
    ) -> Result<Self, String> {
        let path = path.canonicalize().map_err(|error| error.to_string())?;
        if !path.is_file() {
            return Err("The selected sample is not a file.".into());
        }
        gst::init().map_err(|error| format!("Could not initialize audio: {error}"))?;
        let uri = glib::filename_to_uri(&path, None).map_err(|error| error.to_string())?;
        let pipeline = gst::ElementFactory::make("playbin")
            .build()
            .map_err(|error| format!("GStreamer's playback plugin is unavailable: {error}"))?;
        pipeline.set_property("uri", uri.as_str());
        // Never create a video window for files in the sample library.
        pipeline.set_property_from_str("flags", "audio");
        if let Some(sink) = audio_sink {
            pipeline.set_property("audio-sink", sink);
        }
        let filter = gst::ElementFactory::make("spectrum")
            .property("bands", 1024u32)
            .property("threshold", -90i32)
            .property("interval", 33_000_000u64)
            .property("multi-channel", true)
            .property("message-phase", false)
            .property("post-messages", true)
            .build();
        let spectrum_error = match filter {
            Ok(filter) => {
                pipeline.set_property("audio-filter", &filter);
                None
            }
            Err(error) => Some(format!(
                "GStreamer's spectrum plugin is unavailable: {error}"
            )),
        };
        let spectrum = Rc::new(RefCell::new(SpectrumQueue::default()));
        let spectrum_messages = Rc::clone(&spectrum);
        let bus = pipeline.bus().ok_or("Audio playback has no message bus.")?;
        let mut completed = false;
        let watch = bus
            .add_watch_local(move |_, message| {
                if !completed {
                    let event = match message.view() {
                        MessageView::Element(element) => {
                            if let Some(structure) = element.structure() {
                                if structure.name() == "spectrum" {
                                    let rate = message
                                        .src()
                                        .and_then(|source| source.downcast_ref::<gst::Element>())
                                        .and_then(|source| source.static_pad("src"))
                                        .and_then(|pad| pad.current_caps())
                                        .and_then(|caps| {
                                            caps.structure(0)
                                                .and_then(|format| format.get::<i32>("rate").ok())
                                        });
                                    if let Some(rate) = rate.filter(|rate| *rate > 0) {
                                        if let Some(frame) =
                                            SpectrumFrame::from_message(structure, rate as u32)
                                        {
                                            spectrum_messages.borrow_mut().push(frame);
                                        }
                                    }
                                }
                            }
                            None
                        }
                        MessageView::Eos(_) => Some(PlaybackEvent::Finished),
                        MessageView::Error(error) => {
                            Some(PlaybackEvent::Failed(error.error().to_string()))
                        }
                        _ => None,
                    };
                    if let Some(event) = event {
                        completed = true;
                        on_event(event);
                    }
                }
                // The owning Playback removes the watch, even if its callback
                // chooses to drop it immediately after a terminal event.
                glib::ControlFlow::Continue
            })
            .map_err(|error| format!("Could not monitor audio playback: {error}"))?;
        let playback = Self {
            pipeline,
            _watch: watch,
            spectrum,
            spectrum_error,
        };
        playback
            .pipeline
            .set_state(gst::State::Playing)
            .map_err(|error| format!("Could not start audio playback: {error}"))?;
        Ok(playback)
    }

    /// Current stream time, queried without blocking the UI thread.
    pub fn position(&self) -> Option<f64> {
        self.pipeline
            .query_position::<gst::ClockTime>()
            .map(|time| time.nseconds() as f64 / 1_000_000_000.0)
    }

    pub fn take_spectrum(&self, position: f64) -> Vec<SpectrumFrame> {
        self.spectrum.borrow_mut().take_due(position)
    }

    pub fn spectrum_error(&self) -> Option<&str> {
        self.spectrum_error.as_deref()
    }
}

impl Drop for Playback {
    fn drop(&mut self) {
        let _ = self.pipeline.set_state(gst::State::Null);
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::fs;
    use std::rc::Rc;
    use std::time::Duration;

    use super::*;

    fn write_wav(path: &Path) {
        let mut writer = hound::WavWriter::create(
            path,
            hound::WavSpec {
                channels: 1,
                sample_rate: 8_000,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            },
        )
        .unwrap();
        for _ in 0..800 {
            writer.write_sample(0i16).unwrap();
        }
        writer.finalize().unwrap();
    }

    fn decode(path: &Path) -> PlaybackEvent {
        let context = glib::MainContext::new();
        context
            .with_thread_default(|| {
                gst::init().unwrap();
                let sink = gst::ElementFactory::make("fakesink")
                    .property("sync", true)
                    .build()
                    .unwrap();
                let main_loop = glib::MainLoop::new(Some(&context), false);
                let result = Rc::new(RefCell::new(None));
                let completed_result = Rc::clone(&result);
                let completed_loop = main_loop.clone();
                let playback = Playback::start(path, Some(&sink), move |event| {
                    completed_result.replace(Some(event));
                    completed_loop.quit();
                })
                .expect("a readable file should start decoding");
                let deadline_loop = main_loop.clone();
                let deadline = glib::timeout_source_new(
                    Duration::from_secs(5),
                    Some("audio-test-deadline"),
                    glib::Priority::DEFAULT,
                    move || {
                        deadline_loop.quit();
                        glib::ControlFlow::Break
                    },
                );
                deadline.attach(Some(&context));
                main_loop.run();
                deadline.destroy();
                drop(playback);
                result.borrow_mut().take().expect("decoding should finish")
            })
            .unwrap()
    }

    #[test]
    fn decodes_wav_and_reports_end_of_stream() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("kick with spaces.wav");
        write_wav(&path);
        assert_eq!(decode(&path), PlaybackEvent::Finished);
    }

    #[test]
    fn decodes_unicode_and_reserved_characters_in_filenames() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("café #100%.WAV");
        write_wav(&path);
        assert_eq!(decode(&path), PlaybackEvent::Finished);
    }

    #[test]
    fn invalid_audio_reports_a_failure_instead_of_a_completion() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("broken.wav");
        fs::write(&path, b"this is not audio").unwrap();
        assert!(matches!(decode(&path), PlaybackEvent::Failed(_)));
    }

    #[test]
    fn rejects_missing_files_and_directories() {
        let directory = tempfile::tempdir().unwrap();
        assert!(Playback::start(&directory.path().join("missing.wav"), None, |_| {}).is_err());
        assert!(Playback::start(directory.path(), None, |_| {}).is_err());
    }

    #[test]
    fn live_spectrum_tracks_playback_time_and_opposite_phase_tones() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("live stereo.wav");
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
        for frame in 0..8_000 {
            let frequency = if frame < 4_000 { 500.0 } else { 2_000.0 };
            let sample = ((std::f64::consts::TAU * frequency * f64::from(frame) / 8_000.0).sin()
                * 16_000.0) as i16;
            writer.write_sample(sample).unwrap();
            writer.write_sample(-sample).unwrap();
        }
        writer.finalize().unwrap();
        let context = glib::MainContext::new();
        context
            .with_thread_default(|| {
                gst::init().unwrap();
                let sink = gst::ElementFactory::make("fakesink")
                    .property("sync", true)
                    .build()
                    .unwrap();
                let main_loop = glib::MainLoop::new(Some(&context), false);
                let completed_loop = main_loop.clone();
                let result = Rc::new(RefCell::new(None));
                let completed_result = Rc::clone(&result);
                let playback = Playback::start(&path, Some(&sink), move |event| {
                    completed_result.replace(Some(event));
                    completed_loop.quit();
                })
                .unwrap();
                assert!(playback.spectrum_error().is_none());
                let frames = Rc::new(RefCell::new(Vec::new()));
                // This main context is private: collect bus messages at EOS, then
                // verify their stream times and spectral content without a GTK UI.
                let deadline_loop = main_loop.clone();
                let deadline = glib::timeout_source_new(
                    Duration::from_secs(5),
                    None,
                    glib::Priority::DEFAULT,
                    move || {
                        deadline_loop.quit();
                        glib::ControlFlow::Break
                    },
                );
                deadline.attach(Some(&context));
                main_loop.run();
                deadline.destroy();
                assert_eq!(result.borrow_mut().take(), Some(PlaybackEvent::Finished));
                assert!(
                    playback.take_spectrum(0.0).is_empty(),
                    "future audio must not appear before playback"
                );
                frames.borrow_mut().extend(playback.take_spectrum(0.45));
                assert!(
                    frames.borrow().len() >= 8,
                    "real spectrum messages should be captured"
                );
                assert!(frames.borrow().iter().all(|frame| frame.end_time <= 0.45));
                let frames = frames.borrow();
                let early = frames.iter().find(|frame| frame.end_time > 0.25).unwrap();
                assert_eq!(early.sample_rate, 8_000);
                let strongest = |frame: &SpectrumFrame| {
                    let (band, level) = frame
                        .levels
                        .iter()
                        .enumerate()
                        .max_by(|a, b| a.1.total_cmp(b.1))
                        .unwrap();
                    assert!(
                        *level > -25.0,
                        "anti-phase channels must retain their tone: {level}"
                    );
                    crate::spectrum::frequency_at(
                        frame.sample_rate,
                        (band as f64 + 0.5) / crate::spectrum::BANDS as f64,
                    )
                };
                assert!((strongest(early) / 500.0 - 1.0).abs() < 0.08);
                let late = playback.take_spectrum(1.0);
                let late = late.iter().find(|frame| frame.end_time > 0.85).unwrap();
                assert!((strongest(late) / 2_000.0 - 1.0).abs() < 0.08);
            })
            .unwrap();
    }

    #[test]
    fn dropping_playback_stops_and_detaches_notifications() {
        let context = glib::MainContext::new();
        context
            .with_thread_default(|| {
                gst::init().unwrap();
                let directory = tempfile::tempdir().unwrap();
                let path = directory.path().join("kick.wav");
                write_wav(&path);
                let sink = gst::ElementFactory::make("fakesink")
                    .property("sync", true)
                    .build()
                    .unwrap();
                let playback = Playback::start(&path, Some(&sink), |_| {
                    panic!("stopped playback must not send a terminal notification")
                })
                .unwrap();
                let pipeline = playback.pipeline.clone();
                drop(playback);
                assert_eq!(pipeline.current_state(), gst::State::Null);
                while context.pending() {
                    context.iteration(false);
                }
            })
            .unwrap();
    }
}
