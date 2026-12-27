use gtk::prelude::*;
use gtk::{Application, ApplicationWindow, Box, HeaderBar, Label, Orientation, Paned};

pub fn build_window(app: &Application) -> ApplicationWindow {
    let title = Label::new(Some("Audition"));
    title.add_css_class("title");
    let header = HeaderBar::builder().title_widget(&title).build();

    let sidebar = Box::new(Orientation::Vertical, 12);
    sidebar.set_margin_top(16);
    sidebar.set_margin_bottom(16);
    sidebar.set_margin_start(16);
    sidebar.set_margin_end(16);
    sidebar.set_width_request(200);
    let sidebar_title = Label::builder().label("Sample folders").xalign(0.0).build();
    sidebar_title.add_css_class("heading");
    sidebar.append(&sidebar_title);
    let sidebar_hint = Label::builder()
        .label("Your sample library will live here.")
        .wrap(true)
        .xalign(0.0)
        .build();
    sidebar_hint.add_css_class("dim-label");
    sidebar.append(&sidebar_hint);

    let content = Box::new(Orientation::Vertical, 12);
    content.set_halign(gtk::Align::Center);
    content.set_valign(gtk::Align::Center);
    let heading = Label::new(Some("Your samples, organized."));
    heading.add_css_class("title-1");
    content.append(&heading);
    let hint = Label::new(Some("A minimal home for your sounds."));
    hint.add_css_class("dim-label");
    content.append(&hint);

    let panes = Paned::builder()
        .orientation(Orientation::Horizontal)
        .start_child(&sidebar)
        .end_child(&content)
        .position(240)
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
    window
}

#[cfg(test)]
mod tests {
    use super::*;
    use gtk::glib;

    #[test]
    #[ignore = "requires a display; run with xvfb-run"]
    fn window_can_be_constructed() {
        gtk::init().expect("GTK should initialize with a display");
        let app = Application::builder()
            .application_id("dev.audition.Audition.Tests")
            .flags(gtk::gio::ApplicationFlags::NON_UNIQUE)
            .build();
        app.register(None::<&gtk::gio::Cancellable>)
            .expect("test application should register");
        let window = build_window(&app);
        assert_eq!(window.title().as_deref(), Some("Audition"));
        assert!(window.child().is_some());
        assert!(window.titlebar().is_some());
        window.present();
        while glib::MainContext::default().pending() {
            glib::MainContext::default().iteration(false);
        }
        window.close();
    }
}
