use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use audition::catalog::{self, Catalog};
use audition::config::SourceConfig;
use gtk::prelude::*;
use gtk::{Application, ApplicationWindow, Box, Button, Label, Orientation, gio, glib};

use crate::views::{FolderTree, SampleTable};

struct Browser {
    window: glib::WeakRef<ApplicationWindow>,
    config_path: PathBuf,
    config: RefCell<SourceConfig>,
    config_loaded: Cell<bool>,
    scanning: Cell<bool>,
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
    content.append(&footer);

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
                browser
                    .selected_folder
                    .replace(browser.tree.selected_path());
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
    }
}
