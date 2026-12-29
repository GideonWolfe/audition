use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use audition::spectrum::{self, BANDS, FLOOR_DB, LiveSpectrum, SpectrumFrame};
use gtk::gdk;
use gtk::prelude::*;

pub struct SpectrumPane {
    pub widget: gtk::Box,
    pub area: gtk::DrawingArea,
    hold: gtk::CheckButton,
    reset: gtk::Button,
    status: gtk::Label,
    message: gtk::Label,
    state: RefCell<LiveSpectrum>,
    path: RefCell<Option<PathBuf>>,
    error: RefCell<Option<String>>,
}

impl SpectrumPane {
    pub fn new() -> Rc<Self> {
        let widget = gtk::Box::new(gtk::Orientation::Vertical, 4);
        let area = gtk::DrawingArea::builder()
            .content_height(110)
            .hexpand(true)
            .vexpand(true)
            .build();
        area.set_tooltip_text(Some("Live playback · logarithmic frequency · −90 to 0 dBFS · line: current levels · gold: held peaks"));
        let message = gtk::Label::builder()
            .label("Play a sample to see its live spectrum")
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .wrap(true)
            .build();
        message.add_css_class("dim-label");
        let overlay = gtk::Overlay::builder().child(&area).vexpand(true).build();
        overlay.add_overlay(&message);
        widget.append(&overlay);
        let controls = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        let hold = gtk::CheckButton::with_label("Hold peaks");
        hold.set_tooltip_text(Some(
            "Keep the highest level in each frequency band until reset or the next clip",
        ));
        let reset = gtk::Button::with_label("Reset peaks");
        reset.add_css_class("flat");
        reset.set_sensitive(false);
        let status = gtk::Label::builder()
            .label("Stopped")
            .xalign(1.0)
            .hexpand(true)
            .ellipsize(gtk::pango::EllipsizeMode::Middle)
            .build();
        status.add_css_class("dim-label");
        controls.append(&hold);
        controls.append(&reset);
        controls.append(&status);
        widget.append(&controls);
        let pane = Rc::new(Self {
            widget,
            area,
            hold,
            reset,
            status,
            message,
            state: RefCell::new(LiveSpectrum::default()),
            path: RefCell::new(None),
            error: RefCell::new(None),
        });
        let weak = Rc::downgrade(&pane);
        pane.hold.connect_toggled(move |toggle| {
            if let Some(pane) = weak.upgrade() {
                pane.state.borrow_mut().set_hold(toggle.is_active());
                pane.reset.set_sensitive(toggle.is_active());
                pane.update_message();
                pane.area.queue_draw();
            }
        });
        let weak = Rc::downgrade(&pane);
        pane.reset.connect_clicked(move |_| {
            if let Some(pane) = weak.upgrade() {
                pane.state.borrow_mut().reset_peaks();
                pane.update_message();
                pane.area.queue_draw();
            }
        });
        pane
    }

    pub fn begin(&self, path: &Path, error: Option<&str>) {
        self.path.replace(Some(path.to_owned()));
        self.error.replace(error.map(str::to_owned));
        self.state.borrow_mut().begin();
        self.status.set_text(&format!(
            "Playing: {}",
            path.file_name()
                .unwrap_or(path.as_os_str())
                .to_string_lossy()
        ));
        self.status.set_tooltip_text(Some(&path.to_string_lossy()));
        self.message.set_tooltip_text(None);
        self.update_message();
        if let Some(error) = error {
            self.state.borrow_mut().stop();
            self.message.set_text("Live spectrum unavailable");
            self.message.set_tooltip_text(Some(error));
            self.message.set_visible(true);
        }
        self.area.queue_draw();
    }

    pub fn update(&self, frame: &SpectrumFrame) {
        self.state.borrow_mut().update(frame);
        self.update_message();
        self.area.queue_draw();
    }

    pub fn stop(&self) {
        self.state.borrow_mut().stop();
        self.status.set_text("Stopped");
        self.update_message();
        self.area.queue_draw();
    }

    fn update_message(&self) {
        if let Some(error) = self.error.borrow().as_ref() {
            self.message.set_text("Live spectrum unavailable");
            self.message.set_tooltip_text(Some(error));
            self.message.set_visible(true);
            return;
        }
        let state = self.state.borrow();
        if !state.active {
            if state.held.iter().any(|level| *level > FLOOR_DB) {
                let path = self.path.borrow();
                let name = path
                    .as_deref()
                    .and_then(Path::file_name)
                    .map(|name| name.to_string_lossy())
                    .unwrap_or_default();
                self.status.set_text(&format!("Held peaks: {name}"));
            } else {
                self.status.set_text("Stopped");
            }
        }
        self.message.set_text(if state.active {
            "Waiting for audio…"
        } else {
            "Play a sample to see its live spectrum"
        });
        self.message.set_visible(if state.active {
            state.sample_rate == 0
        } else {
            !state.held.iter().any(|level| *level > FLOOR_DB)
        });
    }

    pub fn draw(&self, context: &gtk::cairo::Context, width: i32, height: i32, accent: &gdk::RGBA) {
        if width <= 64 || height <= 40 {
            return;
        }
        let state = self.state.borrow();
        let left = 46.0;
        let top = 8.0;
        let plot_width = f64::from(width) - left - 8.0;
        let plot_height = f64::from(height) - top - 22.0;
        let foreground = self.area.color();
        let y = |db: f32| top + f64::from(db.clamp(FLOOR_DB, 0.0) / FLOOR_DB) * plot_height;
        let x = |band: usize| left + (band as f64 + 0.5) / BANDS as f64 * plot_width;
        context.set_source_rgba(
            foreground.red().into(),
            foreground.green().into(),
            foreground.blue().into(),
            0.04,
        );
        context.rectangle(left, top, plot_width, plot_height);
        let _ = context.fill();
        context.set_font_size(10.0);
        for db in [0.0, -30.0, -60.0, -90.0] {
            context.set_source_rgba(
                foreground.red().into(),
                foreground.green().into(),
                foreground.blue().into(),
                0.5,
            );
            context.move_to(0.0, y(db) + 3.0);
            let _ = context.show_text(&format!("{db:.0} dB"));
            context.set_source_rgba(
                foreground.red().into(),
                foreground.green().into(),
                foreground.blue().into(),
                0.12,
            );
            context.move_to(left, y(db));
            context.line_to(left + plot_width, y(db));
            let _ = context.stroke();
        }
        let rate = if state.sample_rate == 0 {
            44_100
        } else {
            state.sample_rate
        };
        for fraction in [0.0, 0.25, 0.5, 0.75, 1.0] {
            let hz = spectrum::frequency_at(rate, fraction);
            let text = if hz >= 1_000.0 {
                format!("{:.1}k", hz / 1_000.0)
            } else {
                format!("{hz:.0}")
            };
            let text_width = context
                .text_extents(&text)
                .map_or(0.0, |extents| extents.width());
            let label_x = (left + fraction * plot_width - text_width / 2.0)
                .clamp(left, (left + plot_width - text_width).max(left));
            context.set_source_rgba(
                foreground.red().into(),
                foreground.green().into(),
                foreground.blue().into(),
                0.5,
            );
            context.move_to(label_x, f64::from(height) - 4.0);
            let _ = context.show_text(&text);
            context.set_source_rgba(
                foreground.red().into(),
                foreground.green().into(),
                foreground.blue().into(),
                0.12,
            );
            context.move_to(left + fraction * plot_width, top);
            context.line_to(left + fraction * plot_width, top + plot_height);
            let _ = context.stroke();
        }
        context.move_to(x(0), y(FLOOR_DB));
        for (band, db) in state.current.iter().enumerate() {
            context.line_to(x(band), y(*db));
        }
        context.line_to(x(BANDS - 1), y(FLOOR_DB));
        context.close_path();
        context.set_source_rgba(
            accent.red().into(),
            accent.green().into(),
            accent.blue().into(),
            f64::from(accent.alpha()) * 0.2,
        );
        let _ = context.fill();
        context.set_source_rgba(
            accent.red().into(),
            accent.green().into(),
            accent.blue().into(),
            f64::from(accent.alpha()),
        );
        context.set_line_width(1.8);
        for (band, db) in state.current.iter().enumerate() {
            if band == 0 {
                context.move_to(x(band), y(*db));
            } else {
                context.line_to(x(band), y(*db));
            }
        }
        let _ = context.stroke();
        if state.holding() {
            context.set_source_rgb(0.9, 0.65, 0.04);
            context.set_line_width(1.5);
            for (band, db) in state.held.iter().enumerate() {
                if band == 0 {
                    context.move_to(x(band), y(*db));
                } else {
                    context.line_to(x(band), y(*db));
                }
            }
            let _ = context.stroke();
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use gtk::glib;
    use std::cell::Cell;

    pub fn set_hold(pane: &SpectrumPane, hold: bool) {
        pane.hold.set_active(hold);
        assert_eq!(pane.state.borrow().holding(), hold);
        assert_eq!(pane.reset.is_sensitive(), hold);
    }

    pub fn assert_idle(pane: &SpectrumPane) {
        let state = pane.state.borrow();
        assert!(!state.active);
        assert!(state.current.iter().all(|level| *level == FLOOR_DB));
    }

    pub fn assert_clear_peaks(pane: &SpectrumPane) {
        assert!(
            pane.state
                .borrow()
                .held
                .iter()
                .all(|level| *level == FLOOR_DB)
        );
    }

    pub fn assert_held_tone(pane: &SpectrumPane, hz: f64) {
        let state = pane.state.borrow();
        assert!(
            state.held.iter().enumerate().any(|(band, level)| {
                let frequency =
                    spectrum::frequency_at(state.sample_rate, (band as f64 + 0.5) / BANDS as f64);
                (frequency / hz - 1.0).abs() < 0.08 && *level > -40.0
            }),
            "held trace should retain a {hz} Hz tone; max {:?}",
            state.held.iter().copied().max_by(f32::total_cmp)
        );
    }

    pub fn reset(pane: &SpectrumPane) {
        pane.reset.emit_clicked();
        assert_clear_peaks(pane);
    }

    pub fn assert_unavailable_feedback(path: &Path) {
        let pane = SpectrumPane::new();
        pane.begin(path, Some("Missing spectrum plugin"));
        set_hold(&pane, true);
        pane.reset.emit_clicked();
        assert_eq!(pane.message.text(), "Live spectrum unavailable");
        assert_eq!(
            pane.message.tooltip_text().as_deref(),
            Some("Missing spectrum plugin")
        );
        assert!(pane.message.get_visible());
        pane.stop();
        assert_idle(&pane);
        pane.begin(path, None);
        assert_eq!(pane.message.text(), "Waiting for audio…");
        assert!(pane.message.tooltip_text().is_none());
        pane.stop();
    }

    pub fn wait_for_tone(pane: &Rc<SpectrumPane>, hz: f64) {
        let matches = move |pane: &SpectrumPane| {
            let state = pane.state.borrow();
            let (band, level) = state
                .current
                .iter()
                .enumerate()
                .max_by(|a, b| a.1.total_cmp(b.1))
                .unwrap();
            let frequency =
                spectrum::frequency_at(state.sample_rate, (band as f64 + 0.5) / BANDS as f64);
            *level > -40.0 && (frequency / hz - 1.0).abs() < 0.08
        };
        if matches(pane) {
            return;
        }
        let main_loop = glib::MainLoop::new(None, false);
        let completed = Rc::new(Cell::new(false));
        let flag = Rc::clone(&completed);
        let completed_loop = main_loop.clone();
        let controller = Rc::clone(pane);
        let check = glib::timeout_add_local(std::time::Duration::from_millis(10), move || {
            if matches(&controller) {
                flag.set(true);
                completed_loop.quit();
                glib::ControlFlow::Break
            } else {
                glib::ControlFlow::Continue
            }
        });
        let deadline_loop = main_loop.clone();
        let deadline = glib::timeout_add_local_once(std::time::Duration::from_secs(5), move || {
            deadline_loop.quit()
        });
        main_loop.run();
        if completed.get() {
            deadline.remove();
        } else {
            check.remove();
        }
        assert!(completed.get(), "live analyzer should show a {hz} Hz tone");
        assert!(!pane.message.get_visible());
    }

    pub fn assert_draws_current_and_held(pane: &SpectrumPane) {
        let mut surface =
            gtk::cairo::ImageSurface::create(gtk::cairo::Format::ARgb32, 600, 180).unwrap();
        let context = gtk::cairo::Context::new(&surface).unwrap();
        pane.draw(&context, 600, 180, &gdk::RGBA::parse("#3366ff").unwrap());
        drop(context);
        let stride = surface.stride() as usize;
        let pixels = surface.data().unwrap();
        let mut blue = false;
        let mut gold = false;
        for row in 10..140 {
            for column in 50..585 {
                let offset = row * stride + column * 4;
                let pixel = u32::from_ne_bytes(pixels[offset..offset + 4].try_into().unwrap());
                let red = (pixel >> 16) & 255;
                let green = (pixel >> 8) & 255;
                let b = pixel & 255;
                blue |= b > red + 30;
                gold |= red > 100 && green > 70 && red > b + 40;
            }
        }
        assert!(blue, "current spectrum must use the configured accent");
        assert!(gold, "held peaks must render a separate gold trace");
    }
}
