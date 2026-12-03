//! Nautilus: a desktop browser on Chromium (through CEF) with the osmena
//! shell. This crate is the brand, the engine's process preamble, the
//! command line, and the packaging metadata; the browser itself is
//! `osmena_shell` over `nautilus_engine`.

// Release builds on Windows are GUI-subsystem apps, so the Start menu shortcut
// opens no console window. Debug builds keep the console for logs.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod brand;

use std::process::ExitCode;

use clap::Parser;
use osmena_shell::{CliArgs, Launch};

#[derive(Parser, Debug)]
#[command(name = "nautilus", version, about = "Nautilus desktop browser")]
struct Cli {
    #[command(flatten)]
    base: CliArgs,
}

fn main() -> ExitCode {
    // Started as the exit watcher (`--diagnostics-watcher <run log>`),
    // this process only waits for the browser to end and writes its
    // post-mortem. That comes before everything: before Chromium's
    // helper dispatch, and before any call into Chromium. On macOS no
    // Chromium framework is loaded by then (`load_framework` in the
    // engine runs in `run_subprocess`, after this); on Windows the
    // library is a load-time import, which the loader resolves before
    // `main`, so the watcher's process has it mapped but calls none of
    // it. Making the call is also what lets the shell start a watcher.
    if let Some(code) = osmena_shell::diagnostics::watch_if_asked() {
        std::process::exit(code);
    }

    // Chromium's helper processes (renderers, GPU, network, utilities) are
    // this executable run again with Chromium's own arguments. They must be
    // dispatched before anything else of the browser's: before the command
    // line is parsed (clap would reject their arguments), before logging,
    // before windows.
    if let Some(code) = nautilus_engine::run_subprocess() {
        std::process::exit(code);
    }

    // The logger is built and handed to the shell, which puts its
    // recorder's tee in front of it: stderr shows what `RUST_LOG` asks
    // for, as before, and the run log gets the shell's and the engine's
    // lines at debug level whatever that is.
    let logger =
        env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).build();
    let shown = logger.filter();
    osmena_shell::diagnostics::install_logger(Box::new(logger), shown);

    let cli = Cli::parse();
    // One Chromium for every profile opened in this process; it shuts
    // down when the shell drops the closure, after the last engine.
    let chromium = nautilus_engine::Runtime::new();
    osmena_shell::run(Launch {
        brand: &brand::BRAND,
        engine: &nautilus_engine::INFO,
        args: cli.base,
        start_engine: Box::new(move |profile, waker| chromium.start(profile, waker)),
    })
}
