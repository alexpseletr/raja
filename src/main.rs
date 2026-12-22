mod config;
mod devices;
mod i18n;
mod model;
mod tab;
mod window;

use gtk4::prelude::*;
use libadwaita as adw;

fn main() -> glib::ExitCode {
    // Load config early to pick language
    let cfg = config::load();
    let lang = if cfg.language == "system" {
        None
    } else {
        Some(cfg.language.as_str())
    };
    i18n::init_with(lang);

    let app = adw::Application::builder()
        .application_id("com.raja.FileManager")
        .flags(gio::ApplicationFlags::HANDLES_OPEN)
        .build();

    app.connect_startup(|_app| {
        // Load CSS
        let css = gtk4::CssProvider::new();
        css.load_from_data(
            ".raja-file-item { padding: 4px; background: none; border: none; box-shadow: none; }\n\
             .raja-file-item:hover { background: alpha(@accent_bg_color, 0.15); border-radius: 8px; }\n\
             .raja-file-item image, .raja-file-item label { background: none; }\n\
             .raja-file-item label { max-width: 130px; }\n\
             .raja-menubar { }\n\
             .raja-location { min-width: 220px; }\n\
             .type-hint { background: alpha(@accent_bg_color, 0.92); color: white; padding: 4px 12px; border-radius: 6px; font-weight: bold; }\n\
             .search-popup { background: @popover_bg_color; border-radius: 8px; box-shadow: 0 2px 10px alpha(black, 0.35); padding: 4px; }\n\
             .navigation-sidebar row, .devices-view row, gridview > listitem, listbox > row, treeview > row { background: none; border: none; box-shadow: none; }\n\
             notebook > header { margin: 4px 6px 0 6px; }
             notebook > header tabs > tab { padding: 5px 12px; margin: 0 2px; border-radius: 8px 8px 0 0; }
             notebook > header tabs > tab:checked { background: alpha(@accent_bg_color, 0.2); }
             notebook > header tabs > tab:hover { background: alpha(@accent_fg_color, 0.08); }\n",
        );
        if let Some(display) = gdk4::Display::default() {
            gtk4::style_context_add_provider_for_display(
                &display,
                &css,
                gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
        }
    });

    app.connect_activate(|app| {
        let win = window::FmWindow::build(app.upcast_ref());
        win.window.present();
    });

    // Open files/dirs passed as arguments in a new tab.
    app.connect_open(|app, files, _hint| {
        let win = window::FmWindow::build(app.upcast_ref());
        if let Some(f) = files.first() {
            if let Some(path) = f.path() {
                win.open_path(path);
            }
        }
        win.window.present();
    });

    app.run()
}
