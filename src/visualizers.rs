use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::live_spectrum::SpectrumPane;
use audition::spectrogram::{self, BANDS, Spectrogram};
use audition::waveform::{self, Waveform};
use gtk::prelude::*;
use gtk::{gdk, gio, glib};

/// The shared visualizer host. Add future types as named pages in `pages`.
pub struct VisualizerPane {
    pub widget: gtk::Box,
    pub area: gtk::DrawingArea,
    pub spectrogram_area: gtk::DrawingArea,
    pub pages: gtk::Stack,
    pub live: Rc<SpectrumPane>,
    filename: gtk::Label,
    duration: gtk::Label,
    message: gtk::Label,
    state: RefCell<Option<Waveform>>,
    spectrum: RefCell<Option<SpectrogramImage>>,
    spectrum_message: gtk::Label,
    spectrum_duration: gtk::Label,
    spectrum_max: gtk::Label,
    spectrum_min: gtk::Label,
    spectrum_mid: gtk::Label,
    spectrum_cancelled: RefCell<Option<Arc<AtomicBool>>>,
    spectrum_requested: Cell<bool>,
    path: RefCell<Option<PathBuf>>,
    cancelled: RefCell<Option<Arc<AtomicBool>>>,
    serial: Cell<u64>,
    position: Cell<Option<f64>>,
    closed: Cell<bool>,
}

impl VisualizerPane {
    pub fn new() -> Rc<Self> {
        let widget = gtk::Box::new(gtk::Orientation::Vertical, 8);
        widget.set_margin_top(12);
        widget.set_margin_bottom(12);
        widget.set_margin_start(16);
        widget.set_margin_end(16);
        let header = gtk::Box::new(gtk::Orientation::Horizontal, 16);
        let title = gtk::Label::new(Some("Visualizers"));
        title.add_css_class("heading");
        header.append(&title);
        let pages = gtk::Stack::builder().hexpand(true).vexpand(true).build();
        let switcher = gtk::StackSwitcher::builder().stack(&pages).build();
        switcher.set_tooltip_text(Some("Visualization type"));
        header.append(&switcher);
        let filename = gtk::Label::builder()
            .label("No sample selected")
            .xalign(1.0)
            .ellipsize(gtk::pango::EllipsizeMode::Middle)
            .hexpand(true)
            .build();
        filename.add_css_class("dim-label");
        header.append(&filename);
        widget.append(&header);

        let waveform_page = gtk::Box::new(gtk::Orientation::Vertical, 4);
        let area = gtk::DrawingArea::builder()
            .content_height(110)
            .hexpand(true)
            .vexpand(true)
            .build();
        area.set_tooltip_text(Some(
            "Combined channel waveform · full sample · original amplitude",
        ));
        let message = gtk::Label::builder()
            .label("Select a sample to view its waveform")
            .wrap(true)
            .justify(gtk::Justification::Center)
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .margin_start(16)
            .margin_end(16)
            .build();
        message.add_css_class("dim-label");
        let overlay = gtk::Overlay::builder().child(&area).vexpand(true).build();
        overlay.add_overlay(&message);
        waveform_page.append(&overlay);
        let axis = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let start = gtk::Label::new(Some("0:00.000"));
        start.add_css_class("dim-label");
        axis.append(&start);
        let duration = gtk::Label::builder().xalign(1.0).hexpand(true).build();
        duration.add_css_class("dim-label");
        axis.append(&duration);
        waveform_page.append(&axis);
        pages.add_titled(&waveform_page, Some("waveform"), "Waveform");
        let spectrum_page = gtk::Box::new(gtk::Orientation::Vertical, 4);
        let plot = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let frequencies = gtk::Box::new(gtk::Orientation::Vertical, 0);
        frequencies.set_width_request(50);
        let spectrum_max = gtk::Label::new(Some("Hz"));
        let spectrum_mid = gtk::Label::builder().vexpand(true).build();
        let spectrum_min = gtk::Label::new(None);
        for label in [&spectrum_max, &spectrum_mid, &spectrum_min] {
            label.set_xalign(1.0);
            label.add_css_class("dim-label");
            frequencies.append(label);
        }
        plot.append(&frequencies);
        let spectrogram_area = gtk::DrawingArea::builder()
            .content_height(110)
            .hexpand(true)
            .vexpand(true)
            .build();
        spectrogram_area.set_tooltip_text(Some(
            "Full sample · logarithmic frequency · Hann-windowed FFT · −90 to 0 dBFS",
        ));
        let spectrum_message = gtk::Label::builder()
            .label("Select a sample to view its spectrogram")
            .wrap(true)
            .justify(gtk::Justification::Center)
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .margin_start(16)
            .margin_end(16)
            .build();
        let spectrum_overlay = gtk::Overlay::builder()
            .child(&spectrogram_area)
            .vexpand(true)
            .hexpand(true)
            .build();
        spectrum_overlay.add_overlay(&spectrum_message);
        plot.append(&spectrum_overlay);
        spectrum_page.append(&plot);
        let spectrum_axis = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        spectrum_axis.set_margin_start(58);
        let spectrum_start = gtk::Label::new(Some("0:00.000"));
        spectrum_start.add_css_class("dim-label");
        spectrum_axis.append(&spectrum_start);
        let legend = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        legend.set_hexpand(true);
        legend.set_halign(gtk::Align::Center);
        let floor = gtk::Label::new(Some("−90 dBFS"));
        floor.add_css_class("dim-label");
        legend.append(&floor);
        let gradient = gtk::DrawingArea::builder()
            .content_width(100)
            .content_height(12)
            .valign(gtk::Align::Center)
            .build();
        gradient.set_draw_func(|_, context, width, height| {
            for column in 0..width {
                let [red, green, blue] =
                    spectrogram::color((column * 255 / (width - 1).max(1)) as u8);
                context.set_source_rgb(
                    f64::from(red) / 255.0,
                    f64::from(green) / 255.0,
                    f64::from(blue) / 255.0,
                );
                context.rectangle(f64::from(column), 0.0, 1.0, f64::from(height));
                let _ = context.fill();
            }
        });
        legend.append(&gradient);
        let ceiling = gtk::Label::new(Some("0 dBFS"));
        ceiling.add_css_class("dim-label");
        legend.append(&ceiling);
        spectrum_axis.append(&legend);
        let spectrum_duration = gtk::Label::new(None);
        spectrum_duration.add_css_class("dim-label");
        spectrum_axis.append(&spectrum_duration);
        spectrum_page.append(&spectrum_axis);
        pages.add_titled(&spectrum_page, Some("spectrogram"), "Spectrogram");
        let live = SpectrumPane::new();
        pages.add_titled(&live.widget, Some("spectrum"), "Spectrum");
        widget.append(&pages);

        let pane = Rc::new(Self {
            widget,
            area,
            spectrogram_area,
            pages,
            live,
            filename,
            duration,
            message,
            state: RefCell::new(None),
            spectrum: RefCell::new(None),
            spectrum_message,
            spectrum_duration,
            spectrum_max,
            spectrum_min,
            spectrum_mid,
            spectrum_cancelled: RefCell::new(None),
            spectrum_requested: Cell::new(false),
            path: RefCell::new(None),
            cancelled: RefCell::new(None),
            serial: Cell::new(0),
            position: Cell::new(None),
            closed: Cell::new(false),
        });
        let weak = Rc::downgrade(&pane);
        pane.pages.connect_visible_child_name_notify(move |_| {
            if let Some(pane) = weak.upgrade() {
                pane.load_spectrogram();
                pane.queue_draw();
            }
        });
        pane
    }

    pub fn select(self: &Rc<Self>, path: Option<PathBuf>) {
        if self.closed.get() || *self.path.borrow() == path {
            return;
        }
        self.cancel();
        let serial = self.serial.get().wrapping_add(1);
        self.serial.set(serial);
        self.path.replace(path.clone());
        self.state.replace(None);
        self.spectrum.replace(None);
        self.spectrum_requested.set(false);
        self.spectrum_duration.set_text("");
        self.spectrum_max.set_text("Hz");
        self.spectrum_mid.set_text("");
        self.spectrum_min.set_text("");
        self.spectrum_message
            .set_text("Select a sample to view its spectrogram");
        self.spectrum_message.set_tooltip_text(None);
        self.spectrum_message.set_visible(true);
        self.position.set(None);
        self.duration.set_text("");
        self.message.set_visible(true);
        self.queue_draw();
        let Some(path) = path else {
            self.filename.set_text("No sample selected");
            self.filename.set_tooltip_text(None);
            self.message
                .set_text("Select a sample to view its waveform");
            self.message.set_tooltip_text(None);
            return;
        };
        self.filename.set_text(
            &path
                .file_name()
                .unwrap_or(path.as_os_str())
                .to_string_lossy(),
        );
        self.filename
            .set_tooltip_text(Some(&path.to_string_lossy()));
        self.message.set_text("Loading waveform…");
        self.message.set_tooltip_text(None);
        let cancelled = Arc::new(AtomicBool::new(false));
        self.cancelled.replace(Some(Arc::clone(&cancelled)));
        let task = gio::spawn_blocking(move || waveform::decode(&path, &cancelled));
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let result = task.await;
            if let Some(pane) = weak.upgrade() {
                pane.complete(
                    serial,
                    result.unwrap_or_else(|_| Err("The waveform worker failed.".into())),
                );
            }
        });
        self.load_spectrogram();
    }

    fn load_spectrogram(self: &Rc<Self>) {
        if self.closed.get()
            || self.pages.visible_child_name().as_deref() != Some("spectrogram")
            || self.spectrum_requested.get()
        {
            return;
        }
        let Some(path) = self.path.borrow().clone() else {
            return;
        };
        self.spectrum_requested.set(true);
        self.spectrum_message.set_text("Loading spectrogram…");
        let serial = self.serial.get();
        let cancelled = Arc::new(AtomicBool::new(false));
        self.spectrum_cancelled
            .replace(Some(Arc::clone(&cancelled)));
        let task = gio::spawn_blocking(move || spectrogram::decode(&path, &cancelled));
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let result = task.await;
            if let Some(pane) = weak.upgrade() {
                pane.complete_spectrogram(
                    serial,
                    result.unwrap_or_else(|_| Err("The spectrogram worker failed.".into())),
                );
            }
        });
    }

    fn complete_spectrogram(&self, serial: u64, result: Result<Spectrogram, String>) {
        if self.closed.get() || self.serial.get() != serial {
            return;
        }
        self.spectrum_cancelled.borrow_mut().take();
        match result.and_then(SpectrogramImage::new) {
            Ok(image) => {
                self.spectrum_duration
                    .set_text(&format_time(image.data.duration()));
                self.spectrum_max
                    .set_text(&format_frequency(image.data.max_frequency()));
                self.spectrum_mid
                    .set_text(&format_frequency(image.data.frequency_at(0.5)));
                self.spectrum_min
                    .set_text(&format_frequency(image.data.min_frequency()));
                self.spectrum.replace(Some(image));
                self.spectrum_message.set_visible(false);
            }
            Err(error) => {
                self.spectrum_message.set_text("Spectrogram unavailable");
                self.spectrum_message.set_tooltip_text(Some(&error));
            }
        }
        self.spectrogram_area.queue_draw();
    }

    pub fn queue_draw(&self) {
        self.area.queue_draw();
        self.spectrogram_area.queue_draw();
        self.live.area.queue_draw();
    }

    pub fn refresh(self: &Rc<Self>) {
        let path = self.path.borrow().clone();
        if path.is_some() {
            self.path.replace(None);
            self.select(path);
        }
    }

    fn complete(&self, serial: u64, result: Result<Waveform, String>) {
        if self.closed.get() || self.serial.get() != serial {
            return;
        }
        self.cancelled.borrow_mut().take();
        match result {
            Ok(waveform) => {
                self.duration.set_text(&format_time(waveform.duration()));
                self.state.replace(Some(waveform));
                self.message.set_visible(false);
            }
            Err(error) => {
                self.message.set_text("Waveform unavailable");
                self.message.set_tooltip_text(Some(&error));
            }
        }
        self.area.queue_draw();
    }

    pub fn set_position(&self, path: &Path, position: Option<f64>) {
        let position = if self.path.borrow().as_deref() == Some(path) {
            position
        } else {
            None
        };
        if self.position.replace(position) != position {
            self.queue_draw();
        }
    }

    pub fn clear_position(&self) {
        self.position.set(None);
        self.queue_draw();
    }

    pub fn draw_spectrogram(&self, context: &gtk::cairo::Context, width: i32, height: i32) {
        if width <= 0 || height <= 0 {
            return;
        }
        let width = f64::from(width);
        let height = f64::from(height);
        context.set_source_rgb(9.0 / 255.0, 7.0 / 255.0, 23.0 / 255.0);
        context.rectangle(0.0, 0.0, width, height);
        let _ = context.fill();
        let spectrum = self.spectrum.borrow();
        let Some(image) = spectrum.as_ref() else {
            return;
        };
        if context.save().is_err() {
            return;
        }
        context.rectangle(0.0, 0.0, width, height);
        context.clip();
        // Crop the last partial bucket rather than stretching its time extent.
        context.scale(
            width * image.data.frames_per_column as f64 / image.data.frames as f64,
            height / BANDS as f64,
        );
        if context.set_source_surface(&image.surface, 0.0, 0.0).is_ok() {
            context.source().set_filter(gtk::cairo::Filter::Nearest);
            let _ = context.paint();
        }
        let _ = context.restore();
        context.set_source_rgba(1.0, 1.0, 1.0, 0.12);
        context.set_line_width(1.0);
        for fraction in [0.25, 0.5, 0.75] {
            context.move_to(width * fraction, 0.0);
            context.line_to(width * fraction, height);
            context.move_to(0.0, height * fraction);
            context.line_to(width, height * fraction);
        }
        let _ = context.stroke();
        if let Some(position) = self.position.get() {
            let x = (position / image.data.duration()).clamp(0.0, 1.0) * (width - 1.0);
            context.set_source_rgba(1.0, 1.0, 1.0, 0.95);
            context.set_line_width(1.5);
            context.move_to(x, 0.0);
            context.line_to(x, height);
            let _ = context.stroke();
        }
    }

    pub fn draw(&self, context: &gtk::cairo::Context, width: i32, height: i32, accent: &gdk::RGBA) {
        if width <= 0
            || height <= 0
            || self.pages.visible_child_name().as_deref() != Some("waveform")
        {
            return;
        }
        let width = width as f64;
        let height = height as f64;
        let center = height / 2.0;
        let foreground = self.area.color();
        context.set_source_rgba(
            foreground.red().into(),
            foreground.green().into(),
            foreground.blue().into(),
            0.04,
        );
        context.rectangle(0.0, 0.0, width, height);
        let _ = context.fill();
        context.set_source_rgba(
            foreground.red().into(),
            foreground.green().into(),
            foreground.blue().into(),
            0.15,
        );
        context.set_line_width(1.0);
        for fraction in [0.25, 0.5, 0.75] {
            context.move_to(width * fraction, 0.0);
            context.line_to(width * fraction, height);
        }
        context.move_to(0.0, center);
        context.line_to(width, center);
        let _ = context.stroke();
        let state = self.state.borrow();
        let Some(waveform) = state.as_ref() else {
            return;
        };
        context.set_source_rgba(
            accent.red().into(),
            accent.green().into(),
            accent.blue().into(),
            f64::from(accent.alpha()) * 0.85,
        );
        let amplitude = (center - 6.0).max(1.0);
        for column in 0..width as usize {
            let peak = waveform.peak_at(column, width as usize);
            let top = center - f64::from(peak.max) * amplitude;
            let bottom = center - f64::from(peak.min) * amplitude;
            context.rectangle(
                column as f64,
                top.min(center - 0.5),
                1.0,
                (bottom - top).max(1.0),
            );
        }
        let _ = context.fill();
        if let Some(position) = self.position.get() {
            let x = (position / waveform.duration()).clamp(0.0, 1.0) * (width - 1.0);
            context.set_source_rgba(
                foreground.red().into(),
                foreground.green().into(),
                foreground.blue().into(),
                0.95,
            );
            context.set_line_width(1.5);
            context.move_to(x, 0.0);
            context.line_to(x, height);
            let _ = context.stroke();
        }
    }

    fn cancel(&self) {
        if let Some(cancelled) = self.cancelled.borrow_mut().take() {
            cancelled.store(true, Ordering::Relaxed);
        }
        if let Some(cancelled) = self.spectrum_cancelled.borrow_mut().take() {
            cancelled.store(true, Ordering::Relaxed);
        }
    }

    pub fn close(&self) {
        self.closed.set(true);
        self.cancel();
    }
}

struct SpectrogramImage {
    data: Spectrogram,
    surface: gtk::cairo::ImageSurface,
}

impl SpectrogramImage {
    fn new(data: Spectrogram) -> Result<Self, String> {
        let mut surface = gtk::cairo::ImageSurface::create(
            gtk::cairo::Format::Rgb24,
            data.columns.len() as i32,
            BANDS as i32,
        )
        .map_err(|error| error.to_string())?;
        let stride = surface.stride() as usize;
        {
            let mut pixels = surface.data().map_err(|error| error.to_string())?;
            for (column, levels) in data.columns.iter().enumerate() {
                for (band, level) in levels.iter().enumerate() {
                    let [red, green, blue] = spectrogram::color(*level);
                    let pixel = (u32::from(red) << 16) | (u32::from(green) << 8) | u32::from(blue);
                    let offset = (BANDS - 1 - band) * stride + column * 4;
                    pixels[offset..offset + 4].copy_from_slice(&pixel.to_ne_bytes());
                }
            }
        }
        surface.mark_dirty();
        Ok(Self { data, surface })
    }
}

fn format_frequency(hz: f64) -> String {
    if hz >= 1_000.0 {
        format!("{:.1} kHz", hz / 1_000.0)
    } else {
        format!("{hz:.0} Hz")
    }
}

impl Drop for VisualizerPane {
    fn drop(&mut self) {
        self.cancel();
    }
}

fn format_time(seconds: f64) -> String {
    let millis = (seconds * 1000.0).round() as u64;
    format!(
        "{}:{:02}.{:03}",
        millis / 60_000,
        millis / 1000 % 60,
        millis % 1000
    )
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn wait_until(
        pane: &Rc<VisualizerPane>,
        condition: impl Fn(&VisualizerPane) -> bool + 'static,
    ) {
        if condition(pane) {
            return;
        }
        let main_loop = glib::MainLoop::new(None, false);
        let completed = Rc::new(Cell::new(false));
        let completed_flag = Rc::clone(&completed);
        let completed_loop = main_loop.clone();
        let pane = Rc::clone(pane);
        let check = glib::timeout_add_local(std::time::Duration::from_millis(10), move || {
            if condition(&pane) {
                completed_flag.set(true);
                completed_loop.quit();
                glib::ControlFlow::Break
            } else {
                glib::ControlFlow::Continue
            }
        });
        let deadline_loop = main_loop.clone();
        let deadline =
            glib::timeout_add_local_once(std::time::Duration::from_secs(10), move || {
                deadline_loop.quit()
            });
        main_loop.run();
        if completed.get() {
            deadline.remove();
        } else {
            check.remove();
        }
        assert!(completed.get(), "the waveform operation should finish");
    }

    pub fn assert_ready(pane: &Rc<VisualizerPane>, path: &Path, seconds: f64) {
        wait_until(pane, |pane| pane.cancelled.borrow().is_none());
        assert_eq!(pane.path.borrow().as_deref(), Some(path));
        assert_eq!(
            pane.filename.text().as_str(),
            path.file_name().unwrap().to_string_lossy().as_ref()
        );
        assert!(
            !pane.message.get_visible(),
            "{}: {:?}",
            pane.message.text(),
            pane.message.tooltip_text()
        );
        assert_eq!(pane.duration.text(), format_time(seconds));
        assert!((pane.state.borrow().as_ref().unwrap().duration() - seconds).abs() < 0.001);
        assert!(
            pane.position.get().is_none(),
            "selection must not imply playback"
        );
    }

    pub fn assert_playhead_moves(pane: &Rc<VisualizerPane>) {
        wait_until(pane, |pane| {
            pane.position.get().is_some_and(|position| position > 0.01)
        });
        if let Some(image) = pane.spectrum.borrow().as_ref() {
            let mut surface =
                gtk::cairo::ImageSurface::create(gtk::cairo::Format::Rgb24, 300, 128).unwrap();
            let context = gtk::cairo::Context::new(&surface).unwrap();
            pane.draw_spectrogram(&context, 300, 128);
            drop(context);
            let stride = surface.stride() as usize;
            let x = (pane.position.get().unwrap() / image.data.duration() * 299.0) as usize;
            let pixels = surface.data().unwrap();
            assert!(
                (x.saturating_sub(1)..=(x + 1).min(299)).any(|column| {
                    let offset = 10 * stride + column * 4;
                    let pixel = u32::from_ne_bytes(pixels[offset..offset + 4].try_into().unwrap());
                    ((pixel >> 16) & 255) > 170 && ((pixel >> 8) & 255) > 170 && (pixel & 255) > 170
                }),
                "the spectrogram must render the moving playhead"
            );
        }
    }

    pub fn assert_no_playhead(pane: &VisualizerPane) {
        assert!(pane.position.get().is_none());
    }

    pub fn assert_empty(pane: &VisualizerPane) {
        assert!(pane.path.borrow().is_none());
        assert!(pane.state.borrow().is_none());
        assert_eq!(pane.filename.text(), "No sample selected");
        assert!(pane.message.get_visible());
        assert!(pane.duration.text().is_empty());
        assert!(pane.position.get().is_none());
        assert!(pane.spectrum.borrow().is_none());
        assert!(pane.spectrum_message.get_visible());
        assert_eq!(
            pane.spectrum_message.text(),
            "Select a sample to view its spectrogram"
        );
        assert!(pane.spectrum_duration.text().is_empty());
        assert!(pane.spectrum_cancelled.borrow().is_none());
    }

    pub fn assert_failure(pane: &Rc<VisualizerPane>) {
        wait_until(pane, |pane| pane.cancelled.borrow().is_none());
        assert!(pane.state.borrow().is_none());
        assert!(pane.message.get_visible());
        assert_eq!(pane.message.text(), "Waveform unavailable");
        assert!(!pane.message.tooltip_text().unwrap().is_empty());
        wait_until(pane, |pane| pane.spectrum_cancelled.borrow().is_none());
        assert!(pane.spectrum.borrow().is_none());
        assert_eq!(pane.spectrum_message.text(), "Spectrogram unavailable");
        assert!(pane.spectrum_message.get_visible());
        assert!(!pane.spectrum_message.tooltip_text().unwrap().is_empty());
    }

    pub fn assert_cancelled_on_clear_and_close(
        pane: &Rc<VisualizerPane>,
        path: &Path,
        close: impl FnOnce(),
    ) {
        pane.pages.set_visible_child_name("spectrogram");
        pane.select(Some(path.to_owned()));
        let serial = pane.serial.get();
        let cancelled = pane.cancelled.borrow().as_ref().unwrap().clone();
        let spectrum_cancelled = pane.spectrum_cancelled.borrow().as_ref().unwrap().clone();
        pane.select(None);
        assert!(cancelled.load(Ordering::Relaxed));
        assert!(spectrum_cancelled.load(Ordering::Relaxed));
        pane.complete(
            serial,
            Err("stale error must not replace empty state".into()),
        );
        pane.complete_spectrogram(
            serial,
            Ok(Spectrogram {
                columns: vec![[255; BANDS]],
                frames_per_column: 512,
                frames: 512,
                sample_rate: 8_000,
            }),
        );
        assert_empty(pane);
        pane.select(Some(path.to_owned()));
        let serial = pane.serial.get();
        let cancelled = pane.cancelled.borrow().as_ref().unwrap().clone();
        let spectrum_cancelled = pane.spectrum_cancelled.borrow().as_ref().unwrap().clone();
        close();
        assert!(pane.closed.get());
        assert!(cancelled.load(Ordering::Relaxed));
        assert!(spectrum_cancelled.load(Ordering::Relaxed));
        pane.complete(
            serial,
            Err("completion after closing must be ignored".into()),
        );
        pane.complete_spectrogram(
            serial,
            Err("spectrum completion after closing must be ignored".into()),
        );
        assert_eq!(pane.message.text(), "Loading waveform…");
        assert_eq!(pane.spectrum_message.text(), "Loading spectrogram…");
    }

    pub fn assert_spectrogram_lazy(pane: &VisualizerPane) {
        assert!(!pane.spectrum_requested.get());
        assert!(pane.spectrum.borrow().is_none());
        assert!(pane.spectrum_cancelled.borrow().is_none());
    }

    pub fn assert_spectrogram_ready(pane: &Rc<VisualizerPane>, seconds: f64, silent: bool) {
        wait_until(pane, |pane| pane.spectrum_cancelled.borrow().is_none());
        assert!(pane.spectrum_requested.get());
        assert!(
            !pane.spectrum_message.get_visible(),
            "{:?}",
            pane.spectrum_message.tooltip_text()
        );
        assert_eq!(pane.spectrum_duration.text(), format_time(seconds));
        assert_eq!(pane.spectrum_max.text(), "4.0 kHz");
        assert_eq!(pane.spectrum_min.text(), "20 Hz");
        let spectrum = pane.spectrum.borrow();
        let spectrum = spectrum.as_ref().unwrap();
        assert!((spectrum.data.duration() - seconds).abs() < 0.001);
        if silent {
            assert!(
                spectrum
                    .data
                    .columns
                    .iter()
                    .flatten()
                    .all(|level| *level == 0)
            );
        } else {
            assert!(
                spectrum
                    .data
                    .columns
                    .iter()
                    .flatten()
                    .any(|level| *level > 180)
            );
        }
        let mut surface =
            gtk::cairo::ImageSurface::create(gtk::cairo::Format::Rgb24, 300, 128).unwrap();
        let context = gtk::cairo::Context::new(&surface).unwrap();
        pane.draw_spectrogram(&context, 300, 128);
        drop(context);
        let pixels = surface.data().unwrap();
        let bright = pixels.chunks_exact(4).any(|bytes| {
            let pixel = u32::from_ne_bytes(bytes.try_into().unwrap());
            ((pixel >> 16) & 255) > 130
        });
        assert_eq!(
            bright, !silent,
            "rendered heat map must distinguish a tone from silence"
        );
    }

    pub fn assert_tab_switch_keeps_cached_data(pane: &Rc<VisualizerPane>) {
        let waveform_frames = pane.state.borrow().as_ref().unwrap().frames;
        let spectrum_frames = pane.spectrum.borrow().as_ref().unwrap().data.frames;
        let serial = pane.serial.get();
        pane.pages.set_visible_child_name("waveform");
        pane.pages.set_visible_child_name("spectrogram");
        assert_eq!(pane.serial.get(), serial);
        assert_eq!(
            pane.state.borrow().as_ref().unwrap().frames,
            waveform_frames
        );
        assert_eq!(
            pane.spectrum.borrow().as_ref().unwrap().data.frames,
            spectrum_frames
        );
        assert!(pane.spectrum_cancelled.borrow().is_none());
    }

    pub fn assert_drawing_uses_accent(pane: &VisualizerPane) {
        let mut surface =
            gtk::cairo::ImageSurface::create(gtk::cairo::Format::ARgb32, 200, 100).unwrap();
        let context = gtk::cairo::Context::new(&surface).unwrap();
        pane.draw(&context, 200, 100, &gdk::RGBA::parse("#3366ff").unwrap());
        drop(context);
        let stride = surface.stride() as usize;
        let data = surface.data().unwrap();
        let offset = 40 * stride + 10 * 4;
        let pixel = u32::from_ne_bytes(data[offset..offset + 4].try_into().unwrap());
        let red = (pixel >> 16) & 0xff;
        let blue = pixel & 0xff;
        assert!(
            blue > red + 40,
            "waveform pixels must use the requested accent"
        );
    }

    #[test]
    fn time_labels_round_and_carry_minutes() {
        assert_eq!(format_time(0.100375), "0:00.100");
        assert_eq!(format_time(59.9999), "1:00.000");
        assert_eq!(format_time(123.456), "2:03.456");
    }

    #[test]
    fn frequency_labels_use_hz_and_khz() {
        assert_eq!(format_frequency(20.0), "20 Hz");
        assert_eq!(format_frequency(283.0), "283 Hz");
        assert_eq!(format_frequency(22_050.0), "22.1 kHz");
    }

    #[test]
    fn spectrogram_image_places_low_frequencies_at_the_bottom() {
        let mut levels = [0; BANDS];
        levels[0] = 255;
        let mut image = SpectrogramImage::new(Spectrogram {
            columns: vec![levels],
            frames_per_column: 512,
            frames: 512,
            sample_rate: 8_000,
        })
        .unwrap();
        let stride = image.surface.stride() as usize;
        let pixels = image.surface.data().unwrap();
        let top = u32::from_ne_bytes(pixels[..4].try_into().unwrap());
        let bottom = u32::from_ne_bytes(
            pixels[(BANDS - 1) * stride..(BANDS - 1) * stride + 4]
                .try_into()
                .unwrap(),
        );
        assert_eq!(top & 0xffffff, 0x090717);
        assert_eq!(bottom & 0xffffff, 0xfff4af);
    }
}
