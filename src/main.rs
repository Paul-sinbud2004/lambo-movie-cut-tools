mod ffmpeg;
mod model;
mod output;
mod project;
mod subtitles;
mod ui;

use gtk4::gio::prelude::*;

fn main() {
    gtk4::init().expect("GTK 初始化失败");
    let app = gtk4::Application::new(
        Some("cn.lanbo.moviecut"),
        gtk4::gio::ApplicationFlags::NON_UNIQUE,
    );
    app.connect_activate(|app| {
        ui::App::new(app);
    });
    let code = app.run();
    std::process::exit(code.value());
}
