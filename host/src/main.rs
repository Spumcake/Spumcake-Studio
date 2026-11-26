mod apps;
mod assets;
mod ask;
mod canvas;
mod cells;
mod chain_cells;
mod chat;
mod deliver_card;
mod dialogs;
mod env_file;
mod doc;
mod grid;
mod history_card;
mod html_page;
mod icons;
mod items;
mod endpoints;
mod film;
mod frames;
mod keys;
mod markdown;
mod new_film;
mod notices;
mod outliner;
mod panel;
mod process;
mod project_panel;
mod raster;
mod sessions;
mod settings_panel;
mod skills_checkout;
mod skills_setup;
mod route;
mod runner;
mod plan_card;
mod prompt_page;
mod prices;
mod publish_card;
mod report;
mod tablet;
mod tabs;
mod timeline;
mod tool_catalogue;
mod toolbar;
mod transport;
mod typescale;
mod view3d;
mod widgets;
mod window;
mod workspace;

fn main() -> eframe::Result<()> {
    env_file::load(&env_file::files(workspace::data_folder()));
    // The lock is taken here, outside the window, so the window's own checks
    // never take it. The system releases it when this process ends.
    let _lock = match workspace::acquire_lock() {
        Ok(lock) => lock,
        Err(fail) => {
            if workspace::second_start_message(fail).is_some() {
                dialogs::already_open();
            } else {
                dialogs::unavailable();
            }
            return Ok(());
        }
    };
    let specs = apps::launch()
        .into_iter()
        .map(|app| window::AppSpec {
            id: app.manifest.id,
            name: app.manifest.name,
            executable: Some(app.executable),
        })
        .collect();
    window::run(specs)
}
