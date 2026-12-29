mod live_spectrum;
mod ui;
mod views;
mod visualizers;

use gtk::prelude::*;
use gtk::{Application, glib};

const APP_ID: &str = "dev.audition.Audition";

fn main() -> glib::ExitCode {
    let app = Application::builder().application_id(APP_ID).build();
    app.connect_activate(|app| {
        if let Some(window) = app.active_window() {
            window.present();
        } else {
            ui::build_window(app).present();
        }
    });
    app.run()
}
