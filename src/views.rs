use std::cell::RefCell;
use std::cmp::Ordering;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use audition::catalog::{Folder, Sample};
use gtk::prelude::*;
use gtk::{gio, glib};

struct FolderItem(Option<Arc<Folder>>);

pub struct FolderTree {
    store: gio::ListStore,
    pub model: gtk::TreeListModel,
    pub selection: gtk::SingleSelection,
    pub view: gtk::ListView,
}

impl FolderTree {
    pub fn new() -> Self {
        let store = gio::ListStore::new::<glib::BoxedAnyObject>();
        let model = gtk::TreeListModel::new(store.clone(), false, false, |object| {
            let item = object
                .downcast_ref::<glib::BoxedAnyObject>()
                .expect("folder model contains boxed folders")
                .borrow::<FolderItem>();
            let folder = item.0.as_ref()?;
            if folder.children.is_empty() {
                return None;
            }
            let children = gio::ListStore::new::<glib::BoxedAnyObject>();
            let objects: Vec<_> = folder
                .children
                .iter()
                .map(|child| glib::BoxedAnyObject::new(FolderItem(Some(Arc::clone(child)))))
                .collect();
            children.extend_from_slice(&objects);
            Some(children.upcast())
        });
        let selection = gtk::SingleSelection::builder()
            .model(&model)
            .autoselect(false)
            .can_unselect(false)
            .build();
        let factory = gtk::SignalListItemFactory::new();
        factory.connect_setup(|_, object| {
            let item = object.downcast_ref::<gtk::ListItem>().unwrap();
            let label = gtk::Label::builder()
                .xalign(0.0)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .margin_top(6)
                .margin_bottom(6)
                .margin_end(8)
                .build();
            let expander = gtk::TreeExpander::builder().child(&label).build();
            item.set_child(Some(&expander));
        });
        factory.connect_bind(|_, object| {
            let item = object.downcast_ref::<gtk::ListItem>().unwrap();
            let row = item.item().and_downcast::<gtk::TreeListRow>().unwrap();
            let object = row.item().and_downcast::<glib::BoxedAnyObject>().unwrap();
            let folder = object.borrow::<FolderItem>();
            let expander = item.child().and_downcast::<gtk::TreeExpander>().unwrap();
            let label = expander.child().and_downcast::<gtk::Label>().unwrap();
            match &folder.0 {
                Some(folder) => {
                    let name = folder
                        .path
                        .file_name()
                        .unwrap_or(folder.path.as_os_str())
                        .to_string_lossy();
                    label.set_text(&name);
                    label.set_tooltip_text(Some(&folder.path.to_string_lossy()));
                }
                None => {
                    label.set_text("All samples");
                    label.set_tooltip_text(None);
                }
            }
            expander.set_list_row(Some(&row));
        });
        factory.connect_unbind(|_, object| {
            let item = object.downcast_ref::<gtk::ListItem>().unwrap();
            let expander = item.child().and_downcast::<gtk::TreeExpander>().unwrap();
            expander.set_list_row(None::<&gtk::TreeListRow>);
        });
        let view = gtk::ListView::new(Some(selection.clone()), Some(factory));
        view.add_css_class("navigation-sidebar");
        let tree = Self {
            store,
            model,
            selection,
            view,
        };
        tree.replace(Vec::new(), None);
        tree
    }

    pub fn selected_path(&self) -> Option<PathBuf> {
        let row = self
            .selection
            .selected_item()?
            .downcast::<gtk::TreeListRow>()
            .ok()?;
        folder_path(&row)
    }

    pub fn replace(&self, folders: Vec<Arc<Folder>>, selected: Option<&Path>) {
        let mut objects = vec![glib::BoxedAnyObject::new(FolderItem(None))];
        objects.extend(
            folders
                .into_iter()
                .map(|folder| glib::BoxedAnyObject::new(FolderItem(Some(folder)))),
        );
        self.store.splice(0, self.store.n_items(), &objects);

        // Expand ancestors so a selected subfolder survives a rescan.
        let mut position = 0;
        while position < self.model.n_items() {
            let row = self.model.row(position).unwrap();
            let path = folder_path(&row);
            if path.as_deref() == selected {
                self.selection.set_selected(position);
                return;
            }
            if let (Some(selected), Some(path)) = (selected, path) {
                if selected.starts_with(path) {
                    row.set_expanded(true);
                }
            }
            position += 1;
        }
        self.selection.set_selected(0);
    }
}

fn folder_path(row: &gtk::TreeListRow) -> Option<PathBuf> {
    let object = row.item()?.downcast::<glib::BoxedAnyObject>().ok()?;
    let item = object.borrow::<FolderItem>();
    item.0.as_ref().map(|folder| folder.path.clone())
}

pub struct SampleTable {
    store: gio::ListStore,
    filter: gtk::CustomFilter,
    pub filtered: gtk::FilterListModel,
    pub selection: gtk::SingleSelection,
    pub focus: gtk::EventControllerFocus,
    pub view: gtk::ColumnView,
}

impl SampleTable {
    pub fn new(selected_folder: Rc<RefCell<Option<PathBuf>>>) -> Self {
        let store = gio::ListStore::new::<glib::BoxedAnyObject>();
        let filter = gtk::CustomFilter::new(move |object| {
            let sample = object
                .downcast_ref::<glib::BoxedAnyObject>()
                .expect("sample model contains boxed samples")
                .borrow::<Sample>();
            selected_folder
                .borrow()
                .as_ref()
                .is_none_or(|folder| sample.is_in_folder(folder))
        });
        let filtered = gtk::FilterListModel::new(Some(store.clone()), Some(filter.clone()));
        let sorted = gtk::SortListModel::new(Some(filtered.clone()), None::<gtk::Sorter>);
        let selection = gtk::SingleSelection::builder()
            .model(&sorted)
            .autoselect(false)
            .can_unselect(true)
            .build();
        let view = gtk::ColumnView::new(Some(selection.clone()));
        let focus = gtk::EventControllerFocus::new();
        view.add_controller(focus.clone());
        let name = sample_column("Sample", SampleColumn::Name, true, 240);
        view.append_column(&name);
        view.append_column(&sample_column("Format", SampleColumn::Format, false, 80));
        view.append_column(&sample_column("Folder", SampleColumn::Folder, true, 240));
        view.append_column(&sample_column("Size", SampleColumn::Size, false, 100));
        sorted.set_sorter(view.sorter().as_ref());
        view.sort_by_column(Some(&name), gtk::SortType::Ascending);
        Self {
            store,
            filter,
            filtered,
            selection,
            focus,
            view,
        }
    }

    pub fn selected_path(&self) -> Option<PathBuf> {
        let object = self
            .selection
            .selected_item()?
            .downcast::<glib::BoxedAnyObject>()
            .ok()?;
        Some(object.borrow::<Sample>().path.clone())
    }

    pub fn select_next(&self) -> bool {
        if let Some(next) = self.selection.selected().checked_add(1) {
            if next < self.selection.n_items() {
                self.selection.set_selected(next);
                let flags = if self.focus.contains_focus() {
                    gtk::ListScrollFlags::FOCUS
                } else {
                    gtk::ListScrollFlags::NONE
                };
                self.view.scroll_to(next, None, flags, None);
                return true;
            }
        }
        false
    }

    pub fn replace(&self, samples: Vec<Sample>) {
        let objects: Vec<_> = samples.into_iter().map(glib::BoxedAnyObject::new).collect();
        self.store.splice(0, self.store.n_items(), &objects);
    }

    pub fn refilter(&self) {
        self.filter.changed(gtk::FilterChange::Different);
    }

    pub fn total(&self) -> u32 {
        self.store.n_items()
    }

    pub fn visible(&self) -> u32 {
        self.filtered.n_items()
    }
}

#[derive(Clone, Copy)]
enum SampleColumn {
    Name,
    Format,
    Folder,
    Size,
}

impl SampleColumn {
    fn text(self, sample: &Sample) -> String {
        match self {
            Self::Name => sample.name.clone(),
            Self::Format => sample.format.clone(),
            Self::Folder => sample.folder().to_string_lossy().into_owned(),
            Self::Size => glib::format_size(sample.size_bytes).into(),
        }
    }

    fn compare(self, a: &Sample, b: &Sample) -> Ordering {
        let order = match self {
            Self::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
            Self::Format => a.format.cmp(&b.format),
            Self::Folder => a.folder().cmp(b.folder()),
            Self::Size => a.size_bytes.cmp(&b.size_bytes),
        };
        order.then_with(|| a.path.cmp(&b.path))
    }
}

fn sample_column(
    title: &str,
    field: SampleColumn,
    expand: bool,
    width: i32,
) -> gtk::ColumnViewColumn {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(move |_, object| {
        let item = object.downcast_ref::<gtk::ListItem>().unwrap();
        let label = gtk::Label::builder()
            .xalign(if matches!(field, SampleColumn::Size) {
                1.0
            } else {
                0.0
            })
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .margin_top(8)
            .margin_bottom(8)
            .margin_start(12)
            .margin_end(12)
            .build();
        item.set_child(Some(&label));
    });
    factory.connect_bind(move |_, object| {
        let item = object.downcast_ref::<gtk::ListItem>().unwrap();
        let object = item.item().and_downcast::<glib::BoxedAnyObject>().unwrap();
        let sample = object.borrow::<Sample>();
        let label = item.child().and_downcast::<gtk::Label>().unwrap();
        label.set_text(&field.text(&sample));
        label.set_tooltip_text(Some(&sample.path.to_string_lossy()));
    });
    let sorter = gtk::CustomSorter::new(move |a, b| {
        let a = a
            .downcast_ref::<glib::BoxedAnyObject>()
            .unwrap()
            .borrow::<Sample>();
        let b = b
            .downcast_ref::<glib::BoxedAnyObject>()
            .unwrap()
            .borrow::<Sample>();
        match field.compare(&a, &b) {
            Ordering::Less => gtk::Ordering::Smaller,
            Ordering::Equal => gtk::Ordering::Equal,
            Ordering::Greater => gtk::Ordering::Larger,
        }
    });
    gtk::ColumnViewColumn::builder()
        .title(title)
        .factory(&factory)
        .sorter(&sorter)
        .resizable(true)
        .expand(expand)
        .fixed_width(width)
        .build()
}
