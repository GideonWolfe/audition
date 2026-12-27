use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use audition::catalog::{self, Catalog};
use audition::config::SourceConfig;
use audition::playback::{Playback, PlaybackEvent};
use gtk::prelude::*;
use gtk::{Application, ApplicationWindow, Box, Button, Label, Orientation, gdk, gio, glib};

use crate::views::{FolderTree, SampleTable};

struct ActivePlayback {
    id: u64,
    path: PathBuf,
    advance: bool,
    _handle: Playback,
}

struct Browser {
    window: glib::WeakRef<ApplicationWindow>,
    config_path: PathBuf,
    config: RefCell<SourceConfig>,
    config_loaded: Cell<bool>,
    scanning: Cell<bool>,
    playback: RefCell<Option<ActivePlayback>>,
    playback_serial: Cell<u64>,
    audio_sink: RefCell<Option<gst::Element>>,
    space_down: Cell<bool>,
    playback_keys: gtk::EventControllerKey,
    selected_folder: Rc<RefCell<Option<PathBuf>>>,
    tree: FolderTree,
    table: SampleTable,
    add_button: Button,
    remove_button: Button,
    refresh_button: Button,
    stack: gtk::Stack,
    scope: Label,
    empty_hint: Label,
    status: Label,
    notice: Label,
    spinner: gtk::Spinner,
    playback_status: Label,
}

pub fn build_window(app: &Application) -> ApplicationWindow {
    let config_path = glib::user_config_dir().join("audition/sources.json");
    build_window_at(app, config_path).0
}

fn build_window_at(app: &Application, config_path: PathBuf) -> (ApplicationWindow, Rc<Browser>) {
    let title = Label::new(Some("Audition"));
    title.add_css_class("title");
    let header = gtk::HeaderBar::builder().title_widget(&title).build();
    let add_button = Button::with_label("Add folder…");
    add_button.set_tooltip_text(Some("Add a sample folder and scan its subfolders"));
    header.pack_start(&add_button);
    let refresh_button = Button::from_icon_name("view-refresh-symbolic");
    refresh_button.set_tooltip_text(Some("Rescan sample folders"));
    header.pack_end(&refresh_button);

    let selected_folder = Rc::new(RefCell::new(None));
    let tree = FolderTree::new();
    let table = SampleTable::new(Rc::clone(&selected_folder));
    let playback_keys = gtk::EventControllerKey::new();
    // Run before GTK's built-in Space binding can alter row selection.
    playback_keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    table.view.add_controller(playback_keys.clone());
    table.view.set_tooltip_text(Some(
        "Space: play and advance · Shift+Space: play and stay · Esc: stop",
    ));

    let sidebar = Box::new(Orientation::Vertical, 8);
    sidebar.set_width_request(200);
    let sidebar_header = Box::new(Orientation::Horizontal, 8);
    set_margins(&sidebar_header, 12);
    let sidebar_title = Label::builder()
        .label("Sample folders")
        .xalign(0.0)
        .hexpand(true)
        .build();
    sidebar_title.add_css_class("heading");
    let remove_button = Button::from_icon_name("list-remove-symbolic");
    remove_button.add_css_class("flat");
    remove_button.set_tooltip_text(Some(
        "Remove selected source from the library (keep its files)",
    ));
    sidebar_header.append(&sidebar_title);
    sidebar_header.append(&remove_button);
    sidebar.append(&sidebar_header);
    sidebar.append(
        &gtk::ScrolledWindow::builder()
            .child(&tree.view)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .build(),
    );

    let content = Box::new(Orientation::Vertical, 0);
    let scope = Label::builder()
        .label("All samples")
        .xalign(0.0)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .build();
    scope.add_css_class("heading");
    set_margins(&scope, 16);
    content.append(&scope);
    let notice = Label::builder()
        .wrap(true)
        .xalign(0.0)
        .visible(false)
        .build();
    notice.add_css_class("warning");
    set_margins(&notice, 12);
    content.append(&notice);

    let empty = Box::new(Orientation::Vertical, 12);
    empty.set_halign(gtk::Align::Center);
    empty.set_valign(gtk::Align::Center);
    set_margins(&empty, 32);
    let empty_title = Label::new(Some("No samples yet"));
    empty_title.add_css_class("title-1");
    let empty_hint = Label::builder()
        .wrap(true)
        .justify(gtk::Justification::Center)
        .build();
    empty_hint.add_css_class("dim-label");
    empty.append(&empty_title);
    empty.append(&empty_hint);
    let stack = gtk::Stack::builder().hexpand(true).vexpand(true).build();
    stack.add_named(
        &gtk::ScrolledWindow::builder().child(&table.view).build(),
        Some("samples"),
    );
    stack.add_named(&empty, Some("empty"));
    content.append(&stack);

    let footer = Box::new(Orientation::Horizontal, 8);
    set_margins(&footer, 12);
    let spinner = gtk::Spinner::new();
    let status = Label::builder().xalign(0.0).build();
    status.add_css_class("dim-label");
    footer.append(&spinner);
    footer.append(&status);
    let playback_status = Label::builder()
        .xalign(1.0)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .hexpand(true)
        .visible(false)
        .build();
    footer.append(&playback_status);
    content.append(&footer);
    let keyboard_hint = Label::new(Some(
        "Space: play & advance · Shift+Space: play & stay · Esc: stop",
    ));
    keyboard_hint.add_css_class("dim-label");
    keyboard_hint.set_margin_bottom(12);
    content.append(&keyboard_hint);

    let panes = gtk::Paned::builder()
        .orientation(Orientation::Horizontal)
        .start_child(&sidebar)
        .end_child(&content)
        .position(260)
        .shrink_start_child(false)
        .resize_start_child(false)
        .build();
    let window = ApplicationWindow::builder()
        .application(app)
        .title("Audition")
        .default_width(1080)
        .default_height(700)
        .child(&panes)
        .build();
    window.set_titlebar(Some(&header));

    let browser = Rc::new(Browser {
        window: window.downgrade(),
        config_path,
        config: RefCell::new(SourceConfig::default()),
        config_loaded: Cell::new(false),
        scanning: Cell::new(false),
        playback: RefCell::new(None),
        playback_serial: Cell::new(0),
        audio_sink: RefCell::new(None),
        space_down: Cell::new(false),
        playback_keys,
        selected_folder,
        tree,
        table,
        add_button,
        remove_button,
        refresh_button,
        stack,
        scope,
        empty_hint,
        status,
        notice,
        spinner,
        playback_status,
    });
    let weak = Rc::downgrade(&browser);
    browser
        .playback_keys
        .connect_key_pressed(move |_, key, _, modifiers| {
            weak.upgrade()
                .map_or(glib::Propagation::Proceed, |browser| {
                    browser.handle_playback_key(key, modifiers)
                })
        });
    let weak = Rc::downgrade(&browser);
    browser
        .playback_keys
        .connect_key_released(move |_, key, _, _| {
            if key == gdk::Key::space {
                if let Some(browser) = weak.upgrade() {
                    browser.space_down.set(false);
                }
            }
        });
    let weak = Rc::downgrade(&browser);
    browser.table.focus.connect_leave(move |_| {
        if let Some(browser) = weak.upgrade() {
            browser.space_down.set(false);
        }
    });
    let weak = Rc::downgrade(&browser);
    browser
        .table
        .selection
        .connect_selected_item_notify(move |_| {
            if let Some(browser) = weak.upgrade() {
                let selected = browser.table.selected_path();
                if let Some(active) = browser.playback.borrow_mut().as_mut() {
                    if selected.as_ref() != Some(&active.path) {
                        // Explicit navigation must win over deferred auto-advance.
                        active.advance = false;
                    }
                }
            }
        });
    let weak = Rc::downgrade(&browser);
    browser.add_button.connect_clicked(move |_| {
        if let Some(browser) = weak.upgrade() {
            browser.choose_folder();
        }
    });
    let weak = Rc::downgrade(&browser);
    browser.refresh_button.connect_clicked(move |_| {
        if let Some(browser) = weak.upgrade() {
            browser.reload();
        }
    });
    let weak = Rc::downgrade(&browser);
    browser.remove_button.connect_clicked(move |_| {
        if let Some(browser) = weak.upgrade() {
            browser.remove_source();
        }
    });
    let weak = Rc::downgrade(&browser);
    browser
        .tree
        .selection
        .connect_selected_item_notify(move |_| {
            if let Some(browser) = weak.upgrade() {
                let folder = browser.tree.selected_path();
                if *browser.selected_folder.borrow() != folder {
                    if let Some(active) = browser.playback.borrow_mut().as_mut() {
                        active.advance = false;
                    }
                }
                browser.selected_folder.replace(folder);
                browser.table.refilter();
                browser.update_status();
            }
        });
    let weak = Rc::downgrade(&browser);
    browser
        .table
        .filtered
        .connect_items_changed(move |_, _, _, _| {
            if let Some(browser) = weak.upgrade() {
                browser.update_status();
            }
        });
    // The window owns the controller; callbacks and background tasks hold weak refs.
    let controller = Rc::clone(&browser);
    window.connect_close_request(move |_| {
        controller.stop_playback();
        controller.window.set(None);
        glib::Propagation::Proceed
    });
    browser.reload();
    (window, browser)
}

fn set_margins(widget: &impl IsA<gtk::Widget>, margin: i32) {
    widget.set_margin_top(margin);
    widget.set_margin_bottom(margin);
    widget.set_margin_start(margin);
    widget.set_margin_end(margin);
}

fn select_sample_folder(
    parent: &ApplicationWindow,
    schemas: Option<&gio::SettingsSchemaSource>,
    cancellable: Option<&gio::Cancellable>,
    callback: impl FnOnce(Result<gio::File, glib::Error>) + 'static,
) -> Result<(), &'static str> {
    // GTK constructs its fallback chooser even when a portal may be available.
    // Missing schemas cause a fatal GLib error, not a recoverable dialog error.
    if schemas
        .and_then(|source| source.lookup("org.gtk.gtk4.Settings.FileChooser", true))
        .is_none()
    {
        return Err(
            "GTK 4's file-picker settings are unavailable. Start Audition in a fresh \
             development shell, or install the GTK 4 runtime schemas.",
        );
    }
    let dialog = gtk::FileDialog::builder()
        .title("Add sample folder")
        .accept_label("Add folder")
        .modal(true)
        .build();
    dialog.select_folder(Some(parent), cancellable, callback);
    Ok(())
}

impl Browser {
    fn handle_playback_key(
        self: &Rc<Self>,
        key: gdk::Key,
        modifiers: gdk::ModifierType,
    ) -> glib::Propagation {
        if modifiers.intersects(
            gdk::ModifierType::CONTROL_MASK
                | gdk::ModifierType::ALT_MASK
                | gdk::ModifierType::SUPER_MASK
                | gdk::ModifierType::META_MASK
                | gdk::ModifierType::HYPER_MASK,
        ) {
            return glib::Propagation::Proceed;
        }
        if key == gdk::Key::space {
            if !self.space_down.replace(true) {
                self.play_selected(!modifiers.contains(gdk::ModifierType::SHIFT_MASK));
            }
            glib::Propagation::Stop
        } else if key == gdk::Key::Escape && self.playback.borrow().is_some() {
            self.stop_playback();
            glib::Propagation::Stop
        } else {
            glib::Propagation::Proceed
        }
    }

    fn play_selected(self: &Rc<Self>, advance: bool) {
        let Some(mut path) = self.table.selected_path() else {
            return;
        };
        let skip_current = advance
            && self
                .playback
                .borrow()
                .as_ref()
                .is_some_and(|active| active.path == path);
        self.stop_playback();
        if skip_current {
            if !self.table.select_next() {
                // At the end of the visible list, stop rather than wrap or replay.
                return;
            }
            let Some(next) = self.table.selected_path() else {
                return;
            };
            path = next;
        }
        let id = self.playback_serial.get().wrapping_add(1);
        self.playback_serial.set(id);
        let weak = Rc::downgrade(self);
        let audio_sink = self.audio_sink.borrow().clone();
        match Playback::start(&path, audio_sink.as_ref(), move |event| {
            if let Some(browser) = weak.upgrade() {
                browser.finish_playback(id, event);
            }
        }) {
            Ok(handle) => {
                self.playback_status.set_text(&format!(
                    "Playing: {}",
                    path.file_name()
                        .unwrap_or(path.as_os_str())
                        .to_string_lossy()
                ));
                self.playback_status
                    .set_tooltip_text(Some(&path.to_string_lossy()));
                self.playback_status.set_visible(true);
                self.playback.replace(Some(ActivePlayback {
                    id,
                    path,
                    advance,
                    _handle: handle,
                }));
            }
            Err(error) => self.show_notice(&format!("Could not play the sample: {error}")),
        }
    }

    fn finish_playback(&self, id: u64, event: PlaybackEvent) {
        let active = {
            let mut playback = self.playback.borrow_mut();
            if playback.as_ref().is_none_or(|active| active.id != id) {
                return;
            }
            playback.take().unwrap()
        };
        let ActivePlayback {
            path,
            advance,
            _handle,
            ..
        } = active;
        drop(_handle);
        self.playback_status.set_visible(false);
        match event {
            PlaybackEvent::Finished => {
                if advance && self.table.selected_path().as_ref() == Some(&path) {
                    self.table.select_next();
                }
            }
            PlaybackEvent::Failed(error) => {
                self.show_notice(&format!("Could not play the sample: {error}"))
            }
        }
    }

    fn stop_playback(&self) {
        let playback = self.playback.borrow_mut().take();
        drop(playback);
        self.playback_status.set_visible(false);
    }

    fn reload(self: &Rc<Self>) {
        if self.scanning.get() {
            return;
        }
        match SourceConfig::load(&self.config_path) {
            Ok(config) => {
                self.config.replace(config);
                self.config_loaded.set(true);
                self.scan();
            }
            Err(error) => {
                self.config_loaded.set(false);
                self.show_notice(&format!("Could not read saved folders: {error}"));
                self.notice
                    .set_tooltip_text(Some(&self.config_path.to_string_lossy()));
                self.update_status();
            }
        }
    }

    fn choose_folder(self: &Rc<Self>) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let weak = Rc::downgrade(self);
        let schemas = gio::SettingsSchemaSource::default();
        let opened = select_sample_folder(&window, schemas.as_ref(), None, move |result| {
            let Some(browser) = weak.upgrade() else {
                return;
            };
            match result {
                Ok(folder) => match folder.path() {
                    Some(path) => browser.add_source(&path),
                    None => browser.show_notice("Only local filesystem folders are supported."),
                },
                Err(error)
                    if error.matches(gtk::DialogError::Dismissed)
                        || error.matches(gtk::DialogError::Cancelled) => {}
                Err(error) => browser.show_notice(&format!("Could not choose a folder: {error}")),
            }
        });
        if let Err(message) = opened {
            self.show_notice(message);
        }
    }

    fn add_source(self: &Rc<Self>, path: &Path) {
        if self.scanning.get() || !self.config_loaded.get() {
            return;
        }
        let mut config = self.config.borrow().clone();
        match config.add_root(path) {
            Ok(true) => self.save_config(config),
            Ok(false) => self.show_notice("That folder is already in your library."),
            Err(error) => self.show_notice(&format!("Could not add the folder: {error}")),
        }
    }

    fn remove_source(self: &Rc<Self>) {
        if self.scanning.get() || !self.config_loaded.get() {
            return;
        }
        let Some(path) = self.selected_folder.borrow().clone() else {
            return;
        };
        let mut config = self.config.borrow().clone();
        if config.roots.contains(&path) {
            config.remove_root(&path);
            self.save_config(config);
        }
    }

    fn save_config(self: &Rc<Self>, config: SourceConfig) {
        match config.save(&self.config_path) {
            Ok(()) => {
                self.config.replace(config);
                self.scan();
            }
            Err(error) => self.show_notice(&format!("Could not save sample folders: {error}")),
        }
    }

    fn scan(self: &Rc<Self>) {
        self.notice.set_visible(false);
        let roots = self.config.borrow().roots.clone();
        if roots.is_empty() {
            self.apply_catalog(Catalog::default());
            return;
        }
        self.scanning.set(true);
        self.spinner.start();
        self.update_status();
        let task = gio::spawn_blocking(move || catalog::scan(&roots));
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let result = task.await;
            let Some(browser) = weak.upgrade() else {
                return;
            };
            if browser.window.upgrade().is_none() {
                return;
            }
            match result {
                Ok(catalog) => browser.apply_catalog(catalog),
                Err(_) => browser.show_notice("The scan failed unexpectedly. Try rescanning."),
            }
            browser.scanning.set(false);
            browser.spinner.stop();
            browser.update_status();
        });
    }

    fn apply_catalog(&self, catalog: Catalog) {
        let selected = self.selected_folder.borrow().clone();
        self.table.replace(catalog.samples);
        self.tree.replace(catalog.folders, selected.as_deref());
        self.selected_folder.replace(self.tree.selected_path());
        self.table.refilter();
        if !catalog.warnings.is_empty() {
            self.show_notice(&format!(
                "{} location(s) could not be read. {}",
                catalog.warnings.len(),
                catalog.warnings[0]
            ));
            self.notice.set_tooltip_text(Some(
                &catalog
                    .warnings
                    .iter()
                    .take(8)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join("\n"),
            ));
        }
        self.update_status();
    }

    fn show_notice(&self, text: &str) {
        self.notice.set_text(text);
        self.notice.set_tooltip_text(None);
        self.notice.set_visible(true);
    }

    fn update_status(&self) {
        let scanning = self.scanning.get();
        let selected = self.selected_folder.borrow();
        self.add_button
            .set_sensitive(!scanning && self.config_loaded.get());
        self.refresh_button.set_sensitive(!scanning);
        self.remove_button.set_sensitive(
            !scanning
                && self.config_loaded.get()
                && selected
                    .as_ref()
                    .is_some_and(|path| self.config.borrow().roots.contains(path)),
        );
        self.spinner.set_visible(scanning);
        self.scope.set_text(&selected.as_ref().map_or_else(
            || "All samples".into(),
            |path| {
                path.file_name()
                    .unwrap_or(path.as_os_str())
                    .to_string_lossy()
                    .into_owned()
            },
        ));
        self.scope.set_tooltip_text(
            selected
                .as_ref()
                .map(|path| path.to_string_lossy())
                .as_deref(),
        );
        if scanning {
            self.status.set_text("Scanning sample folders…");
        } else {
            self.status.set_text(&format!(
                "{} of {} samples",
                self.table.visible(),
                self.table.total()
            ));
        }
        if self.table.visible() == 0 {
            self.stack.set_visible_child_name("empty");
            self.empty_hint.set_text(if scanning {
                "Looking for audio files…"
            } else if self.config.borrow().roots.is_empty() {
                "Add a folder to start your library.\nSubfolders are scanned automatically."
            } else {
                "No supported audio files in this folder.\nChoose another folder or rescan."
            });
        } else {
            self.stack.set_visible_child_name("samples");
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::time::Duration;

    use super::*;

    fn key_pressed(browser: &Browser, key: gdk::Key, modifiers: gdk::ModifierType) -> bool {
        browser
            .playback_keys
            .emit_by_name("key-pressed", &[&key, &0u32, &modifiers])
    }

    fn space_pressed(browser: &Browser, modifiers: gdk::ModifierType) {
        assert!(key_pressed(browser, gdk::Key::space, modifiers));
        browser
            .playback_keys
            .emit_by_name::<()>("key-released", &[&gdk::Key::space, &0u32, &modifiers]);
    }

    fn wait_for_playback(browser: &Rc<Browser>) {
        if browser.playback.borrow().is_none() {
            return;
        }
        let main_loop = glib::MainLoop::new(None, false);
        let timed_out = Rc::new(Cell::new(false));
        let deadline_loop = main_loop.clone();
        let deadline_flag = Rc::clone(&timed_out);
        let deadline = glib::timeout_add_local_once(Duration::from_secs(10), move || {
            deadline_flag.set(true);
            deadline_loop.quit();
        });
        let completed_loop = main_loop.clone();
        let controller = Rc::clone(browser);
        let handler = browser.playback_status.connect_visible_notify(move |_| {
            if controller.playback.borrow().is_none() {
                completed_loop.quit();
            }
        });
        main_loop.run();
        browser.playback_status.disconnect(handler);
        if !timed_out.get() {
            deadline.remove();
        }
        assert!(!timed_out.get(), "audio should reach a terminal event");
    }

    fn write_silent_wav(path: &Path) {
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

    fn assert_keyboard_auditioning(app: &Application, sandbox: &Path) {
        gst::init().unwrap();
        let root = sandbox.join("Playback samples");
        fs::create_dir_all(root.join("Nested")).unwrap();
        let first = root.join("A.wav");
        let second = root.join("B.wav");
        let last = root.join("Nested/C.wav");
        for path in [&first, &second, &last] {
            write_silent_wav(path);
        }
        let (window, browser) =
            build_window_at(app, sandbox.join("playback-settings/sources.json"));
        browser.audio_sink.replace(Some(
            gst::ElementFactory::make("fakesink")
                .property("sync", true)
                .build()
                .unwrap(),
        ));
        window.present();
        browser.add_source(&root);
        wait_for_scan(&browser);
        assert_eq!(browser.table.total(), 3);
        assert_eq!(
            browser.playback_keys.propagation_phase(),
            gtk::PropagationPhase::Capture
        );

        space_pressed(&browser, gdk::ModifierType::empty());
        assert!(
            browser.playback.borrow().is_none(),
            "no selection should be a no-op"
        );
        browser.table.selection.set_selected(0);
        for modifier in [
            gdk::ModifierType::CONTROL_MASK,
            gdk::ModifierType::ALT_MASK,
            gdk::ModifierType::SUPER_MASK,
        ] {
            assert!(!key_pressed(&browser, gdk::Key::space, modifier));
            assert!(browser.playback.borrow().is_none());
        }
        assert!(browser.table.view.grab_focus());
        assert!(browser.table.focus.contains_focus());

        assert!(key_pressed(
            &browser,
            gdk::Key::space,
            gdk::ModifierType::empty()
        ));
        let id = browser.playback.borrow().as_ref().unwrap().id;
        assert_eq!(browser.playback.borrow().as_ref().unwrap().path, first);
        assert_eq!(browser.table.selected_path(), Some(first.clone()));
        assert!(browser.playback_status.get_visible());
        assert!(key_pressed(
            &browser,
            gdk::Key::space,
            gdk::ModifierType::empty()
        ));
        assert_eq!(
            browser.playback.borrow().as_ref().unwrap().id,
            id,
            "key repeat must not restart audio"
        );
        browser.playback_keys.emit_by_name::<()>(
            "key-released",
            &[&gdk::Key::space, &0u32, &gdk::ModifierType::empty()],
        );
        wait_for_playback(&browser);
        assert_eq!(browser.table.selected_path(), Some(second.clone()));
        assert!(browser.table.focus.contains_focus());
        assert!(
            browser.playback.borrow().is_none(),
            "the next row must not autoplay"
        );
        assert!(!browser.notice.get_visible());

        space_pressed(&browser, gdk::ModifierType::SHIFT_MASK);
        wait_for_playback(&browser);
        assert_eq!(browser.table.selected_path(), Some(second.clone()));

        browser.table.selection.set_selected(0);
        space_pressed(&browser, gdk::ModifierType::empty());
        let skipped_id = browser.playback.borrow().as_ref().unwrap().id;
        assert!(key_pressed(
            &browser,
            gdk::Key::space,
            gdk::ModifierType::empty()
        ));
        let next_id = browser.playback.borrow().as_ref().unwrap().id;
        assert_ne!(skipped_id, next_id);
        assert_eq!(browser.table.selected_path(), Some(second.clone()));
        assert_eq!(browser.playback.borrow().as_ref().unwrap().path, second);
        assert!(browser.table.focus.contains_focus());
        browser.finish_playback(skipped_id, PlaybackEvent::Finished);
        assert_eq!(browser.playback.borrow().as_ref().unwrap().id, next_id);
        assert_eq!(browser.table.selected_path(), Some(second.clone()));
        assert!(key_pressed(
            &browser,
            gdk::Key::space,
            gdk::ModifierType::empty()
        ));
        assert_eq!(browser.playback.borrow().as_ref().unwrap().id, next_id);
        assert_eq!(browser.table.selected_path(), Some(second.clone()));
        browser.playback_keys.emit_by_name::<()>(
            "key-released",
            &[&gdk::Key::space, &0u32, &gdk::ModifierType::empty()],
        );
        wait_for_playback(&browser);
        assert_eq!(browser.table.selected_path(), Some(last.clone()));
        assert!(browser.playback.borrow().is_none());

        browser.table.selection.set_selected(0);
        space_pressed(&browser, gdk::ModifierType::empty());
        browser.table.selection.set_selected(1);
        space_pressed(&browser, gdk::ModifierType::empty());
        assert_eq!(browser.table.selected_path(), Some(second.clone()));
        assert_eq!(browser.playback.borrow().as_ref().unwrap().path, second);
        wait_for_playback(&browser);
        assert_eq!(browser.table.selected_path(), Some(last.clone()));

        browser.table.selection.set_selected(2);
        space_pressed(&browser, gdk::ModifierType::empty());
        wait_for_playback(&browser);
        assert_eq!(
            browser.table.selected_path(),
            Some(last.clone()),
            "the last row must not wrap"
        );
        space_pressed(&browser, gdk::ModifierType::empty());
        let final_id = browser.playback.borrow().as_ref().unwrap().id;
        space_pressed(&browser, gdk::ModifierType::empty());
        assert!(browser.playback.borrow().is_none());
        assert_eq!(browser.table.selected_path(), Some(last.clone()));
        browser.finish_playback(final_id, PlaybackEvent::Finished);
        assert_eq!(browser.table.selected_path(), Some(last.clone()));

        let name = browser
            .table
            .view
            .columns()
            .item(0)
            .and_downcast::<gtk::ColumnViewColumn>()
            .unwrap();
        browser
            .table
            .view
            .sort_by_column(Some(&name), gtk::SortType::Descending);
        browser.table.selection.set_selected(0);
        assert_eq!(browser.table.selected_path(), Some(last.clone()));
        space_pressed(&browser, gdk::ModifierType::empty());
        wait_for_playback(&browser);
        assert_eq!(
            browser.table.selected_path(),
            Some(second.clone()),
            "advance must follow the visible sort order"
        );
        browser.table.selection.set_selected(0);
        space_pressed(&browser, gdk::ModifierType::empty());
        space_pressed(&browser, gdk::ModifierType::empty());
        assert_eq!(browser.table.selected_path(), Some(second.clone()));
        assert_eq!(browser.playback.borrow().as_ref().unwrap().path, second);
        wait_for_playback(&browser);
        assert_eq!(browser.table.selected_path(), Some(first.clone()));

        browser.table.selection.set_selected(0);
        space_pressed(&browser, gdk::ModifierType::empty());
        assert!(browser.add_button.grab_focus());
        wait_for_playback(&browser);
        assert_eq!(browser.table.selected_path(), Some(second.clone()));
        assert!(
            !browser.table.focus.contains_focus(),
            "advance must not steal focus"
        );
        assert!(browser.table.view.grab_focus());

        space_pressed(&browser, gdk::ModifierType::empty());
        browser.table.selection.set_selected(0);
        browser.table.selection.set_selected(1);
        wait_for_playback(&browser);
        assert_eq!(
            browser.table.selected_path(),
            Some(second.clone()),
            "manual navigation cancels deferred advance"
        );

        browser.tree.model.row(1).unwrap().set_expanded(true);
        browser.tree.selection.set_selected(2);
        assert_eq!(browser.table.visible(), 1);
        browser.table.selection.set_selected(0);
        space_pressed(&browser, gdk::ModifierType::empty());
        wait_for_playback(&browser);
        assert_eq!(browser.table.selected_path(), Some(last.clone()));
        assert_eq!(browser.tree.selected_path(), Some(root.join("Nested")));
        space_pressed(&browser, gdk::ModifierType::empty());
        space_pressed(&browser, gdk::ModifierType::empty());
        assert!(browser.playback.borrow().is_none());
        assert_eq!(browser.table.selected_path(), Some(last.clone()));
        assert_eq!(browser.table.visible(), 1);

        space_pressed(&browser, gdk::ModifierType::empty());
        browser.tree.selection.set_selected(1);
        wait_for_playback(&browser);
        assert_eq!(
            browser.table.selected_path(),
            Some(last.clone()),
            "folder navigation must cancel advance even when the clip stays visible"
        );

        browser.tree.selection.set_selected(0);
        browser.table.selection.set_selected(2);
        assert_eq!(browser.table.selected_path(), Some(first.clone()));
        space_pressed(&browser, gdk::ModifierType::empty());
        browser.tree.selection.set_selected(2);
        wait_for_playback(&browser);
        assert!(
            browser.table.selected_path().is_none(),
            "changing folders must not jump to unrelated samples"
        );

        browser.tree.selection.set_selected(0);
        browser
            .table
            .view
            .sort_by_column(Some(&name), gtk::SortType::Ascending);
        browser.table.selection.set_selected(0);
        space_pressed(&browser, gdk::ModifierType::empty());
        let old_id = browser.playback.borrow().as_ref().unwrap().id;
        space_pressed(&browser, gdk::ModifierType::SHIFT_MASK);
        let replacement_id = browser.playback.borrow().as_ref().unwrap().id;
        assert_ne!(old_id, replacement_id);
        browser.finish_playback(old_id, PlaybackEvent::Finished);
        assert_eq!(
            browser.playback.borrow().as_ref().unwrap().id,
            replacement_id
        );
        wait_for_playback(&browser);
        assert_eq!(browser.table.selected_path(), Some(first.clone()));

        space_pressed(&browser, gdk::ModifierType::empty());
        let stopped_id = browser.playback.borrow().as_ref().unwrap().id;
        assert!(key_pressed(
            &browser,
            gdk::Key::Escape,
            gdk::ModifierType::empty()
        ));
        assert!(browser.playback.borrow().is_none());
        browser.finish_playback(stopped_id, PlaybackEvent::Finished);
        assert_eq!(browser.table.selected_path(), Some(first.clone()));

        let broken = root.join("_broken.wav");
        fs::write(&broken, b"this is not audio").unwrap();
        browser.reload();
        wait_for_scan(&browser);
        browser.table.selection.set_selected(0);
        assert_eq!(browser.table.selected_path(), Some(broken.clone()));
        space_pressed(&browser, gdk::ModifierType::empty());
        wait_for_playback(&browser);
        assert_eq!(browser.table.selected_path(), Some(broken));
        assert!(browser.notice.get_visible());
        fs::remove_file(&first).unwrap();
        browser.table.selection.set_selected(1);
        space_pressed(&browser, gdk::ModifierType::empty());
        assert!(browser.playback.borrow().is_none());
        assert_eq!(browser.table.selected_path(), Some(first));

        browser.table.selection.set_selected(2);
        space_pressed(&browser, gdk::ModifierType::empty());
        assert!(browser.playback.borrow().is_some());
        window.close();
        assert!(
            browser.playback.borrow().is_none(),
            "closing must stop audio"
        );
    }

    fn assert_picker_opens_and_cancels(window: &ApplicationWindow) {
        let main_loop = glib::MainLoop::new(None, false);
        let completed_loop = main_loop.clone();
        let result = Rc::new(RefCell::new(None));
        let completed_result = Rc::clone(&result);
        let cancellable = gio::Cancellable::new();
        let schemas = gio::SettingsSchemaSource::default();
        select_sample_folder(
            window,
            schemas.as_ref(),
            Some(&cancellable),
            move |result| {
                completed_result.replace(Some(result));
                completed_loop.quit();
            },
        )
        .expect("the development environment should support the GTK file picker");

        glib::timeout_add_local_once(Duration::from_millis(100), move || cancellable.cancel());
        let timed_out = Rc::new(Cell::new(false));
        let deadline_flag = Rc::clone(&timed_out);
        let deadline_loop = main_loop.clone();
        let deadline = glib::timeout_add_local_once(Duration::from_secs(10), move || {
            deadline_flag.set(true);
            deadline_loop.quit();
        });
        main_loop.run();
        if !timed_out.get() {
            deadline.remove();
        }
        assert!(
            !timed_out.get(),
            "the picker should finish after cancellation"
        );
        let result = result
            .borrow_mut()
            .take()
            .expect("picker callback should run");
        let error = result.expect_err("cancelling must not select a sample folder");
        assert!(
            error.matches(gtk::DialogError::Cancelled)
                || error.matches(gio::IOErrorEnum::Cancelled),
            "unexpected picker error: {error}"
        );
    }

    fn wait_for_scan(browser: &Rc<Browser>) {
        if !browser.scanning.get() {
            return;
        }
        let main_loop = glib::MainLoop::new(None, false);
        let timed_out = Rc::new(Cell::new(false));
        let deadline_loop = main_loop.clone();
        let deadline_flag = Rc::clone(&timed_out);
        let timeout = glib::timeout_add_local_once(Duration::from_secs(10), move || {
            deadline_flag.set(true);
            deadline_loop.quit();
        });
        let completed_loop = main_loop.clone();
        let controller = Rc::clone(browser);
        let handler = browser.status.connect_label_notify(move |_| {
            if !controller.scanning.get() {
                completed_loop.quit();
            }
        });
        main_loop.run();
        browser.status.disconnect(handler);
        if !timed_out.get() {
            timeout.remove();
        }
        assert!(!timed_out.get(), "background scan should finish");
    }

    #[test]
    #[ignore = "requires a display; run with xvfb-run"]
    fn window_can_scan_filter_sort_and_persist_sources() {
        // Set private XDG paths before GTK/GIO cache them, without mutating the
        // environment of a multithreaded Rust test process. The subprocess also
        // keeps the picker away from real recent-file history and preferences.
        const CHILD: &str = "AUDITION_GUI_TEST_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let desktop = tempfile::tempdir().unwrap();
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "ui::tests::window_can_scan_filter_sort_and_persist_sources",
                    "--ignored",
                    "--test-threads=1",
                ])
                .env(CHILD, "1")
                .env("XDG_CONFIG_HOME", desktop.path().join("config"))
                .env("XDG_DATA_HOME", desktop.path().join("data"))
                .env("XDG_CACHE_HOME", desktop.path().join("cache"))
                .env("GSETTINGS_BACKEND", "memory")
                .status()
                .expect("the isolated GTK test should start");
            assert!(status.success(), "isolated GTK regression failed: {status}");
            return;
        }
        gtk::init().expect("GTK should initialize with a display");
        let app = Application::builder()
            .application_id("dev.audition.Audition.Tests")
            .flags(gio::ApplicationFlags::NON_UNIQUE)
            .build();
        app.register(None::<&gio::Cancellable>).unwrap();
        let sandbox = tempfile::tempdir().unwrap();
        let config_path = sandbox.path().join("settings/sources.json");
        let root = sandbox.path().join("Samples");
        fs::create_dir_all(root.join("Drums/Empty")).unwrap();
        fs::write(root.join("Z-kick.WAV"), b"1234").unwrap();
        fs::write(root.join("A-hat.aif"), b"12").unwrap();
        fs::write(root.join("Drums/snare.flac"), b"12345678").unwrap();
        fs::write(root.join("notes.txt"), b"ignored").unwrap();

        let (window, browser) = build_window_at(&app, config_path.clone());
        assert_eq!(window.title().as_deref(), Some("Audition"));
        assert!(window.titlebar().is_some());
        assert_eq!(browser.stack.visible_child_name().as_deref(), Some("empty"));
        assert!(browser.add_button.is_sensitive());
        assert!(!browser.remove_button.is_sensitive());
        window.present();
        let missing_schema = select_sample_folder(&window, None, None, |_| {
            panic!("a picker with missing schemas must not start")
        });
        assert!(
            missing_schema.is_err(),
            "missing schemas should be recoverable"
        );
        assert_picker_opens_and_cancels(&window);
        assert!(!config_path.exists(), "cancelling must not save a source");

        browser.add_source(&root);
        assert!(browser.scanning.get());
        assert!(!browser.add_button.is_sensitive());
        wait_for_scan(&browser);
        assert_eq!(browser.table.total(), 3);
        assert_eq!(browser.table.visible(), 3);
        assert_eq!(browser.tree.model.n_items(), 2);
        assert_eq!(
            SourceConfig::load(&config_path).unwrap().roots,
            vec![root.clone()]
        );

        let (restored_window, restored) = build_window_at(&app, config_path.clone());
        wait_for_scan(&restored);
        assert_eq!(restored.table.total(), 3);
        restored_window.close();

        let root_row = browser.tree.model.row(1).unwrap();
        root_row.set_expanded(true);
        assert_eq!(browser.tree.model.n_items(), 3);
        root_row.set_expanded(false);
        root_row.set_expanded(true);
        assert_eq!(browser.tree.model.n_items(), 3);
        browser.tree.selection.set_selected(2);
        assert_eq!(browser.table.visible(), 1);
        assert_eq!(browser.scope.text(), "Drums");
        assert!(!browser.remove_button.is_sensitive());

        fs::write(root.join("Drums/hat.opus"), b"12").unwrap();
        browser.reload();
        wait_for_scan(&browser);
        assert_eq!(browser.table.total(), 4);
        assert_eq!(browser.table.visible(), 2);
        assert_eq!(browser.tree.selected_path(), Some(root.join("Drums")));
        browser.tree.selection.set_selected(0);
        let size = browser
            .table
            .view
            .columns()
            .item(3)
            .and_downcast::<gtk::ColumnViewColumn>()
            .unwrap();
        browser
            .table
            .view
            .sort_by_column(Some(&size), gtk::SortType::Descending);
        let first = browser
            .table
            .view
            .model()
            .unwrap()
            .item(0)
            .and_downcast::<glib::BoxedAnyObject>()
            .unwrap();
        assert_eq!(first.borrow::<catalog::Sample>().size_bytes, 8);

        browser.add_source(&root);
        assert!(browser.notice.get_visible());
        assert_eq!(browser.config.borrow().roots.len(), 1);
        browser.tree.selection.set_selected(1);
        assert!(browser.remove_button.is_sensitive());
        browser.remove_source();
        assert_eq!(browser.table.total(), 0);
        assert!(SourceConfig::load(&config_path).unwrap().roots.is_empty());
        assert!(root.join("Drums/snare.flac").is_file());
        window.close();

        let broken_path = sandbox.path().join("broken.json");
        fs::write(&broken_path, b"invalid JSON").unwrap();
        let (broken_window, broken) = build_window_at(&app, broken_path.clone());
        assert!(broken.notice.get_visible());
        assert!(!broken.add_button.is_sensitive());
        broken.add_source(&root);
        assert_eq!(fs::read(&broken_path).unwrap(), b"invalid JSON");
        SourceConfig::default().save(&broken_path).unwrap();
        broken.reload();
        assert!(broken.add_button.is_sensitive());
        broken_window.close();
        assert_keyboard_auditioning(&app, sandbox.path());
    }
}
