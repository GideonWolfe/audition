use std::time::Duration;

use audition::config::{AccentColor, ThemeConfig};
use audition::theme::AppTheme;
use gtk::prelude::*;
use gtk::{gdk, gio, glib};

fn settle_styles() {
    let main_loop = glib::MainLoop::new(None, false);
    let ready = main_loop.clone();
    glib::timeout_add_local_once(Duration::from_millis(30), move || ready.quit());
    main_loop.run();
}

#[test]
#[ignore = "requires a display; run with xvfb-run"]
fn translucent_theme_keeps_alpha_and_restores_native_colors() {
    gtk::init().unwrap();
    let app = gtk::Application::builder()
        .application_id("dev.audition.ThemeAlpha.Tests")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let items = gtk::StringList::new(&["Snare.wav"]);
    let selection = gtk::SingleSelection::new(Some(items));
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(|_, object| {
        let item = object.downcast_ref::<gtk::ListItem>().unwrap();
        item.set_child(Some(&gtk::Label::new(Some("Snare.wav"))));
    });
    let view = gtk::ColumnView::new(Some(selection));
    view.add_css_class("audition-samples");
    view.append_column(&gtk::ColumnViewColumn::new(Some("Sample"), Some(factory)));
    let window = gtk::ApplicationWindow::builder()
        .application(&app)
        .child(&view)
        .default_width(360)
        .default_height(180)
        .build();
    let buffer = gtk::EntryBuffer::new(None::<&str>);
    let mut theme = AppTheme::new(&window, buffer.clone());
    window.present();
    settle_styles();
    let inherited = theme.accent_color(&view);
    for (hex, alpha) in [
        ("#3366ff80", 128.0 / 255.0),
        ("#3366ff00", 0.0),
        ("#3366ffff", 1.0),
    ] {
        theme.apply(&ThemeConfig {
            accent_color: Some(AccentColor::try_from(hex.to_owned()).unwrap()),
        });
        settle_styles();
        let actual = theme.accent_color(&view);
        assert!((actual.alpha() - alpha).abs() < 0.000001);
        assert!((actual.red() - 51.0 / 255.0).abs() < 0.000001);
        assert_eq!(buffer.text(), hex);
    }
    theme.reset();
    settle_styles();
    assert!(buffer.text().is_empty());
    assert!(theme.accent_override().is_none());
    assert_eq!(theme.accent_color(&view), inherited);
    assert!(gdk::RGBA::parse("rgba(51, 102, 255, 0.5)").is_ok());
    window.close();
}
