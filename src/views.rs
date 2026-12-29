use std::cell::{Cell, RefCell};
use std::cmp::Ordering;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use audition::bpm::{BpmFilter, BpmResult, BpmUpdate};
use audition::catalog::{Folder, Sample};
use audition::config::{AccentColor, SampleColumn};
use audition::search::SampleSearch;
use gtk::prelude::*;
use gtk::{gio, glib};

struct FolderItem(Option<Arc<Folder>>);

#[derive(Clone, Copy)]
pub enum RowNavigation {
    Previous,
    Next,
    First,
    Last,
}

impl RowNavigation {
    fn position(self, current: u32, count: u32) -> Option<u32> {
        let last = count.checked_sub(1)?;
        Some(match self {
            Self::First => 0,
            Self::Last => last,
            Self::Previous | Self::Next if current >= count => 0,
            Self::Previous => current.saturating_sub(1),
            Self::Next => current.saturating_add(1).min(last),
        })
    }
}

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

    pub fn focus_selected(&self) {
        if self.selection.selected_item().is_none() {
            self.selection.set_selected(0);
        }
        self.view.grab_focus();
        self.view
            .scroll_to(self.selection.selected(), gtk::ListScrollFlags::FOCUS, None);
    }

    pub fn navigate(&self, navigation: RowNavigation) {
        if let Some(position) =
            navigation.position(self.selection.selected(), self.selection.n_items())
        {
            self.selection.set_selected(position);
            self.focus_selected();
        }
    }

    pub fn collapse_or_parent(&self) {
        let Some(row) = self.model.row(self.selection.selected()) else {
            return;
        };
        if row.is_expanded() {
            row.set_expanded(false);
        } else if let Some(parent) = row.parent() {
            self.selection.set_selected(parent.position());
        }
        self.focus_selected();
    }

    /// Returns false at a leaf so Right/l can move into the sample results.
    pub fn expand_or_child(&self) -> bool {
        let Some(row) = self.model.row(self.selection.selected()) else {
            return false;
        };
        if !row.is_expandable() {
            return false;
        }
        if row.is_expanded() {
            self.selection.set_selected(row.position() + 1);
        } else {
            row.set_expanded(true);
        }
        self.focus_selected();
        true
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
    search: Rc<RefCell<SampleSearch>>,
    relevance: gtk::CustomSorter,
    query_display: gtk::EntryBuffer,
    display_serial: Cell<u64>,
    bpm_filter: Rc<RefCell<BpmFilter>>,
    bpm_column: gtk::ColumnViewColumn,
    pub columns: [(SampleColumn, gtk::ColumnViewColumn); 5],
    objects: RefCell<HashMap<PathBuf, glib::BoxedAnyObject>>,
    pub filtered: gtk::FilterListModel,
    pub selection: gtk::SingleSelection,
    pub focus: gtk::EventControllerFocus,
    pub view: gtk::ColumnView,
}

impl SampleTable {
    pub fn new(
        selected_folder: Rc<RefCell<Option<PathBuf>>>,
        accent_display: &gtk::EntryBuffer,
    ) -> Self {
        let store = gio::ListStore::new::<glib::BoxedAnyObject>();
        let search = Rc::new(RefCell::new(SampleSearch::default()));
        let bpm_filter = Rc::new(RefCell::new(BpmFilter::default()));
        let filter_bpm = Rc::clone(&bpm_filter);
        let filter_search = Rc::clone(&search);
        let filter = gtk::CustomFilter::new(move |object| {
            let sample = object
                .downcast_ref::<glib::BoxedAnyObject>()
                .expect("sample model contains boxed samples")
                .borrow::<Sample>();
            selected_folder
                .borrow()
                .as_ref()
                .is_none_or(|folder| sample.is_in_folder(folder))
                && filter_search.borrow_mut().matches(&sample.path)
                && filter_bpm.borrow().matches(sample.bpm.as_ref())
        });
        let filtered = gtk::FilterListModel::new(Some(store.clone()), Some(filter.clone()));
        let sorted = gtk::SortListModel::new(Some(filtered.clone()), None::<gtk::Sorter>);
        let selection = gtk::SingleSelection::builder()
            .model(&sorted)
            .autoselect(false)
            .can_unselect(true)
            .build();
        let view = gtk::ColumnView::new(Some(selection.clone()));
        view.add_css_class("audition-samples");
        let focus = gtk::EventControllerFocus::new();
        view.add_controller(focus.clone());
        let query_display = gtk::EntryBuffer::new(None::<&str>);
        let columns = SampleColumn::ALL.map(|field| {
            let (expand, width) = match field {
                SampleColumn::Name | SampleColumn::Folder => (true, 240),
                SampleColumn::Format => (false, 80),
                SampleColumn::Size => (false, 100),
                // Let GTK measure the header and realized tempo labels. Their
                // natural width changes as analysis arrives or fonts change.
                SampleColumn::Bpm => (false, -1),
            };
            let column = sample_column(
                field.title(),
                field,
                expand,
                width,
                &search,
                &query_display,
                accent_display,
            );
            view.append_column(&column);
            (field, column)
        });
        let name = &columns[0].1;
        let bpm_column = columns[4].1.clone();
        let ranking_search = Rc::clone(&search);
        let relevance = gtk::CustomSorter::new(move |a, b| {
            let mut search = ranking_search.borrow_mut();
            if search.is_empty() {
                return gtk::Ordering::Equal;
            }
            let a = a
                .downcast_ref::<glib::BoxedAnyObject>()
                .unwrap()
                .borrow::<Sample>();
            let b = b
                .downcast_ref::<glib::BoxedAnyObject>()
                .unwrap()
                .borrow::<Sample>();
            to_gtk_order(search.score(&b.path).cmp(&search.score(&a.path)))
        });
        let sorter = gtk::MultiSorter::new();
        sorter.append(relevance.clone());
        if let Some(columns) = view.sorter() {
            sorter.append(columns);
        }
        sorted.set_sorter(Some(&sorter));
        view.sort_by_column(Some(name), gtk::SortType::Ascending);
        Self {
            store,
            filter,
            search,
            relevance,
            query_display,
            display_serial: Cell::new(0),
            bpm_filter,
            bpm_column,
            columns,
            objects: RefCell::new(HashMap::new()),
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
        self.search.borrow_mut().clear_cache();
        let objects: Vec<_> = samples.into_iter().map(glib::BoxedAnyObject::new).collect();
        self.objects.replace(
            objects
                .iter()
                .map(|object| (object.borrow::<Sample>().path.clone(), object.clone()))
                .collect(),
        );
        self.store.splice(0, self.store.n_items(), &objects);
    }

    pub fn samples(&self) -> Vec<Sample> {
        (0..self.store.n_items())
            .map(|position| {
                self.store
                    .item(position)
                    .and_downcast::<glib::BoxedAnyObject>()
                    .unwrap()
                    .borrow::<Sample>()
                    .clone()
            })
            .collect()
    }

    pub fn update_bpm(&self, updates: Vec<BpmUpdate>) {
        if updates.is_empty() {
            return;
        }
        {
            let objects = self.objects.borrow();
            for update in updates {
                if let Some(object) = objects.get(&update.path) {
                    object.borrow_mut::<Sample>().bpm = Some(update.result);
                }
            }
        }
        // Keep row objects intact so updates do not restart visualizers or
        // playback. One revision refreshes all realized labels per batch.
        self.refresh_labels();
        if self.bpm_filter.borrow().is_active() {
            self.refilter();
        }
        if let Some(sorter) = self.view.sorter().and_downcast::<gtk::ColumnViewSorter>() {
            // Other columns already provide a total order. Avoid re-sorting
            // the entire library when only unused tempo metadata changed.
            if sorter.primary_sort_column().as_ref() == Some(&self.bpm_column) {
                sorter.changed(gtk::SorterChange::Different);
            }
        }
    }

    fn refresh_labels(&self) {
        let serial = self.display_serial.get().wrapping_add(1);
        self.display_serial.set(serial);
        self.query_display.set_text(serial.to_string());
    }

    pub fn set_bpm_filter(&self, filter: BpmFilter) {
        self.bpm_filter.replace(filter);
        self.refilter();
    }

    pub fn has_filters(&self) -> bool {
        self.has_query() || self.bpm_filter.borrow().is_active()
    }

    pub fn refilter(&self) {
        self.filter.changed(gtk::FilterChange::Different);
    }

    pub fn set_query(&self, query: &str) {
        let changed = self.search.borrow_mut().set_query(query);
        // Release the mutable borrow before GTK synchronously invokes the filter.
        if changed {
            self.refilter();
            self.relevance.changed(gtk::SorterChange::Different);
            self.refresh_labels();
        }
    }

    pub fn has_query(&self) -> bool {
        !self.search.borrow().is_empty()
    }

    pub fn focus_result(&self) {
        if self.selection.n_items() == 0 {
            return;
        }
        let position = if self.selection.selected_item().is_some() {
            self.selection.selected()
        } else {
            self.selection.set_selected(0);
            0
        };
        // Scrolling may wait for row realization; move focus into the list now.
        self.view.grab_focus();
        self.view
            .scroll_to(position, None, gtk::ListScrollFlags::FOCUS, None);
    }

    pub fn navigate(&self, navigation: RowNavigation) {
        if let Some(position) =
            navigation.position(self.selection.selected(), self.selection.n_items())
        {
            self.selection.set_selected(position);
            self.focus_result();
        }
    }

    pub fn total(&self) -> u32 {
        self.store.n_items()
    }

    pub fn visible(&self) -> u32 {
        self.filtered.n_items()
    }
}

trait SampleColumnDisplay {
    fn text(self, sample: &Sample) -> String;
    fn compare(self, a: &Sample, b: &Sample) -> Ordering;
}

impl SampleColumnDisplay for SampleColumn {
    fn text(self, sample: &Sample) -> String {
        match self {
            Self::Name => sample.name.clone(),
            Self::Format => sample.format.clone(),
            Self::Folder => sample.folder().to_string_lossy().into_owned(),
            Self::Size => glib::format_size(sample.size_bytes).into(),
            Self::Bpm => match sample.bpm.as_ref() {
                Some(BpmResult::Estimated { bpm, .. }) => format!("≈{bpm:.1}"),
                Some(BpmResult::Unavailable(_)) => "—".into(),
                None => "…".into(),
            },
        }
    }

    fn compare(self, a: &Sample, b: &Sample) -> Ordering {
        let order = match self {
            Self::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
            Self::Format => a.format.cmp(&b.format),
            Self::Folder => a.folder().cmp(b.folder()),
            Self::Size => a.size_bytes.cmp(&b.size_bytes),
            Self::Bpm => match (
                a.bpm.as_ref().and_then(BpmResult::tempo),
                b.bpm.as_ref().and_then(BpmResult::tempo),
            ) {
                (Some(a), Some(b)) => a.total_cmp(&b),
                (Some(_), None) => Ordering::Less,
                (None, Some(_)) => Ordering::Greater,
                (None, None) => Ordering::Equal,
            },
        };
        order.then_with(|| a.path.cmp(&b.path))
    }
}

fn sample_column(
    title: &str,
    field: SampleColumn,
    expand: bool,
    width: i32,
    search: &Rc<RefCell<SampleSearch>>,
    query_display: &gtk::EntryBuffer,
    accent_display: &gtk::EntryBuffer,
) -> gtk::ColumnViewColumn {
    let factory = gtk::SignalListItemFactory::new();
    let cell_search = Rc::clone(search);
    let cell_query = query_display.clone();
    let cell_accent = accent_display.clone();
    factory.connect_setup(move |_, object| {
        let item = object.downcast_ref::<gtk::ListItem>().unwrap();
        let label = gtk::Label::builder()
            .use_markup(true)
            .xalign(if matches!(field, SampleColumn::Size) {
                1.0
            } else {
                0.0
            })
            // An ellipsized label reports a tiny minimum width, allowing the
            // last column to squeeze tempos down to just one or two digits.
            .ellipsize(if matches!(field, SampleColumn::Bpm) {
                gtk::pango::EllipsizeMode::None
            } else {
                gtk::pango::EllipsizeMode::End
            })
            .margin_top(8)
            .margin_bottom(8)
            .margin_start(12)
            .margin_end(12)
            .build();
        let model_item = gtk::PropertyExpression::new(
            gtk::ListItem::static_type(),
            None::<&gtk::Expression>,
            "item",
        );
        let query = gtk::PropertyExpression::new(
            gtk::EntryBuffer::static_type(),
            Some(gtk::ConstantExpression::new(&cell_query)),
            "text",
        );
        let search = Rc::clone(&cell_search);
        let accent = gtk::PropertyExpression::new(
            gtk::EntryBuffer::static_type(),
            Some(gtk::ConstantExpression::new(&cell_accent)),
            "text",
        );
        let selected = gtk::PropertyExpression::new(
            gtk::ListItem::static_type(),
            None::<&gtk::Expression>,
            "selected",
        );
        let text = gtk::ClosureExpression::new::<String>(
            [model_item, query, accent, selected],
            glib::closure_local!(move |_: glib::Object,
                                       object: Option<glib::BoxedAnyObject>,
                                       _query: String,
                                       accent: String,
                                       selected: bool| {
                let Some(object) = object else {
                    return String::new();
                };
                let sample = object.borrow::<Sample>();
                let text = field.text(&sample);
                if matches!(field, SampleColumn::Name | SampleColumn::Folder) {
                    let accent = AccentColor::try_from(accent).ok();
                    highlighted_text(&mut search.borrow_mut(), &text, accent.as_ref(), selected)
                } else {
                    glib::markup_escape_text(&text).into()
                }
            }),
        );
        // Expressions track both recycled list items and changed search text,
        // and detach automatically when the target label is destroyed.
        text.bind(&label, "label", Some(item));
        if matches!(field, SampleColumn::Bpm) {
            let model_item = gtk::PropertyExpression::new(
                gtk::ListItem::static_type(),
                None::<&gtk::Expression>,
                "item",
            );
            let revision = gtk::PropertyExpression::new(
                gtk::EntryBuffer::static_type(),
                Some(gtk::ConstantExpression::new(&cell_query)),
                "text",
            );
            gtk::ClosureExpression::new::<String>(
                [model_item, revision],
                glib::closure_local!(
                    move |_: glib::Object,
                          object: Option<glib::BoxedAnyObject>,
                          _revision: String| {
                        object.map_or_else(String::new, |object| {
                            object.borrow::<Sample>().bpm.as_ref().map_or_else(
                                || "BPM has not been analyzed yet.".into(),
                                BpmResult::tooltip,
                            )
                        })
                    }
                ),
            )
            .bind(&label, "tooltip-text", Some(item));
        }
        item.set_child(Some(&label));
    });
    factory.connect_bind(move |_, object| {
        let item = object.downcast_ref::<gtk::ListItem>().unwrap();
        let object = item.item().and_downcast::<glib::BoxedAnyObject>().unwrap();
        let sample = object.borrow::<Sample>();
        let label = item.child().and_downcast::<gtk::Label>().unwrap();
        if !matches!(field, SampleColumn::Bpm) {
            label.set_tooltip_text(Some(&sample.path.to_string_lossy()));
        }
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
        to_gtk_order(field.compare(&a, &b))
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

fn to_gtk_order(order: Ordering) -> gtk::Ordering {
    match order {
        Ordering::Less => gtk::Ordering::Smaller,
        Ordering::Equal => gtk::Ordering::Equal,
        Ordering::Greater => gtk::Ordering::Larger,
    }
}

fn highlighted_text(
    search: &mut SampleSearch,
    text: &str,
    accent: Option<&AccentColor>,
    selected: bool,
) -> String {
    let mut markup = String::new();
    let mut previous = 0;
    for range in search.matching_ranges(text) {
        markup.push_str(&glib::markup_escape_text(&text[previous..range.start]));
        markup.push_str("<b><u>");
        let accent = accent.filter(|accent| !selected || accent.is_opaque());
        if let Some(accent) = accent {
            let foreground = if selected {
                accent.foreground()
            } else {
                accent.rgb()
            };
            if selected || accent.is_opaque() {
                markup.push_str(&format!("<span foreground=\"{foreground}\">"));
            } else {
                // RGBA foreground syntax also supports alpha 00. Pango's
                // separate alpha attribute rejects zero, even as a percentage.
                markup.push_str(&format!("<span foreground=\"{}\">", accent.as_str()));
            }
        }
        markup.push_str(&glib::markup_escape_text(&text[range.clone()]));
        if accent.is_some() {
            markup.push_str("</span>");
        }
        markup.push_str("</u></b>");
        previous = range.end;
    }
    markup.push_str(&glib::markup_escape_text(&text[previous..]));
    markup
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn row_navigation_handles_empty_unselected_and_boundary_positions() {
        use RowNavigation::*;
        for navigation in [Previous, Next, First, Last] {
            assert_eq!(navigation.position(gtk::INVALID_LIST_POSITION, 0), None);
            assert_eq!(navigation.position(0, 1), Some(0));
        }
        assert_eq!(Next.position(gtk::INVALID_LIST_POSITION, 5), Some(0));
        assert_eq!(Previous.position(gtk::INVALID_LIST_POSITION, 5), Some(0));
        assert_eq!(Previous.position(0, 5), Some(0));
        assert_eq!(Previous.position(3, 5), Some(2));
        assert_eq!(Next.position(3, 5), Some(4));
        assert_eq!(Next.position(4, 5), Some(4));
        assert_eq!(First.position(4, 5), Some(0));
        assert_eq!(Last.position(0, 5), Some(4));
    }

    #[test]
    fn highlight_markup_escapes_filenames_and_clears_with_the_query() {
        let mut search = SampleSearch::default();
        search.set_query("snare");
        assert_eq!(
            highlighted_text(&mut search, "Snare <&>.wav", None, false),
            "<b><u>Snare</u></b> &lt;&amp;&gt;.wav"
        );
        search.set_query("kck drms");
        assert_eq!(
            highlighted_text(&mut search, "Kick.wav", None, false),
            "<b><u>K</u></b>i<b><u>ck</u></b>.wav"
        );
        search.set_query("");
        assert_eq!(
            highlighted_text(&mut search, "Kick <&>.wav", None, false),
            "Kick &lt;&amp;&gt;.wav"
        );
    }

    #[test]
    fn accent_highlights_keep_selected_text_readable() {
        let mut search = SampleSearch::default();
        search.set_query("snare");
        let color = AccentColor::try_from("#003366".to_owned()).unwrap();
        assert!(
            highlighted_text(&mut search, "Snare.wav", Some(&color), false)
                .contains("foreground=\"#003366\"")
        );
        assert!(
            highlighted_text(&mut search, "Snare.wav", Some(&color), true)
                .contains("foreground=\"#ffffff\"")
        );
        search.set_query("");
        assert_eq!(
            highlighted_text(&mut search, "Snare.wav", Some(&color), false),
            "Snare.wav"
        );
    }

    #[test]
    fn rgba_highlights_use_pango_alpha_without_dimming_selected_text() {
        let mut search = SampleSearch::default();
        search.set_query("snare");
        for (value, alpha) in [("#3366ff80", 32896), ("#3366ff00", 0)] {
            let accent = AccentColor::try_from(value.to_owned()).unwrap();
            let markup = highlighted_text(&mut search, "Snare <&>.wav", Some(&accent), false);
            assert!(markup.contains(&format!("foreground=\"{value}\"")));
            let (attributes, text, _) = gtk::pango::parse_markup(&markup, '\0').unwrap();
            assert_eq!(text, "Snare <&>.wav");
            let attribute = attributes
                .iterator()
                .get(gtk::pango::AttrType::ForegroundAlpha)
                .unwrap();
            assert_eq!(
                attribute
                    .downcast_ref::<gtk::pango::AttrInt>()
                    .unwrap()
                    .value(),
                alpha
            );
            let selected = highlighted_text(&mut search, "Snare.wav", Some(&accent), true);
            assert_eq!(selected, "<b><u>Snare</u></b>.wav");
        }
        let opaque = AccentColor::try_from("#3366ffff".to_owned()).unwrap();
        let markup = highlighted_text(&mut search, "Snare.wav", Some(&opaque), false);
        assert!(markup.contains("foreground=\"#3366ff\""));
        assert!(!markup.contains("alpha="));
    }
}
