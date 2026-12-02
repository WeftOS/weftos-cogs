//! weft-t8l-scope: the egui companion for the T8L radio cogs (`t8l-link`, `gamepad-in`,
//! `gamepad-map`, `virtual-pad-out`). It owns no hardware: it starts the cogs, shows what they
//! report and sends them commands. Three tabs: **Device** (the radio's settings, with every
//! write behind a confirm click), **Controller** (raw and mapped input live, and the active
//! profile's deadzone, curve and calibration) and **Games** (profiles, and launching a game).
//!
//! Native: the cogs run as child processes ([`process::ProcessChain`]). Web: the pure cog
//! libraries run in the page ([`inproc::InProcChain`]) on a simulated radio or the browser
//! Gamepad API. Both sit behind the [`chain::Chain`] trait.

pub mod actions;
pub mod app;
pub mod args;
pub mod chain;
pub mod connect;
pub mod inproc;
pub mod launch;
pub mod library;
pub mod model;
pub mod ports;
#[cfg(not(target_arch = "wasm32"))]
pub mod process;
pub mod settings;
pub mod theme;
mod ui_controller;
mod ui_device;
mod ui_games;
mod widgets;

pub use app::{App, Caps};

#[cfg(test)]
mod app_tests;

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use crate::app::{App, Caps, Mode};
    use crate::args::Args;
    use crate::chain::VirtualOut;
    use crate::library::{FsLibrary, MemLibrary, ProfileLibrary};
    use crate::model::Tone;
    use crate::process::ProcessChain;

    /// The window title.
    const TITLE: &str = "WeftOS T8L scope";

    /// Build the app the command line describes, starting the chain when it asks to.
    pub fn build(args: &Args) -> App {
        let dir = args
            .cogs_dir
            .clone()
            .unwrap_or_else(ProcessChain::default_dir);
        let profiles = args.profiles_dir.clone().or_else(FsLibrary::default_dir);
        let no_dir = profiles.is_none();
        let library: Box<dyn ProfileLibrary> = match profiles {
            Some(d) => Box::new(FsLibrary::new(d)),
            None => Box::new(MemLibrary::default()),
        };
        let mut app = App::new(Box::new(ProcessChain::new(dir)), library, Caps::native());
        if no_dir {
            app.say(Tone::Warn, "this platform has no config directory: profiles are not saved (use --profiles-dir)");
        }
        if args.simulate {
            app.connect.mode = Mode::Simulate;
            // The whole chain on made-up data: the virtual pad only prints, it never presents
            // a controller to the system.
            app.connect.virtual_out = VirtualOut::DryRun;
            app.start();
        } else if let Some(port) = &args.device {
            app.connect.mode = Mode::T8lPort;
            app.connect.port.clone_from(port);
            app.start();
        }
        app
    }

    /// Run the native window.
    ///
    /// # Errors
    /// The window or graphics backend failed.
    pub fn run(args: &Args) -> eframe::Result<()> {
        let app = build(args);
        let options = eframe::NativeOptions {
            viewport: eframe::egui::ViewportBuilder::default()
                .with_inner_size([1180.0, 780.0])
                .with_min_inner_size([860.0, 540.0])
                .with_title(TITLE),
            ..Default::default()
        };
        eframe::run_native(
            TITLE,
            options,
            Box::new(move |cc| {
                crate::theme::apply(&cc.egui_ctx);
                Ok(Box::new(app))
            }),
        )
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub use native::{build as build_native, run as run_native};

/// Browser entry: mounts on `<canvas id=canvas_id>` and starts the simulated radio.
#[cfg(target_arch = "wasm32")]
#[wasm_bindgen::prelude::wasm_bindgen]
pub async fn t8l_start(canvas_id: String) -> Result<(), wasm_bindgen::JsValue> {
    use wasm_bindgen::JsCast;
    console_error_panic_hook::set_once();
    let document = web_sys::window()
        .and_then(|w| w.document())
        .ok_or_else(|| wasm_bindgen::JsValue::from_str("no document"))?;
    let canvas = document
        .get_element_by_id(&canvas_id)
        .ok_or_else(|| wasm_bindgen::JsValue::from_str("canvas not found"))?
        .dyn_into::<web_sys::HtmlCanvasElement>()?;
    let mut app = App::new(
        Box::new(inproc::InProcChain::new()),
        Box::new(library::MemLibrary::default()),
        Caps::web(),
    );
    app.start();
    eframe::WebRunner::new()
        .start(
            canvas,
            eframe::WebOptions::default(),
            Box::new(move |cc| {
                theme::apply(&cc.egui_ctx);
                Ok(Box::new(app))
            }),
        )
        .await
}
