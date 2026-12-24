//! What makes this build Nautilus: the one constant the shared shell
//! takes its product strings, icon, and update source from.

use osmena_shell::osmena_core::update::{UpdateSource, build_channel, build_number};
use osmena_shell::osmena_core::{Brand, ChromeColor};

pub static BRAND: Brand = Brand {
    name: "Nautilus",
    binary: "nautilus",
    data_dir: "Nautilus",
    homepage: "https://www.wikipedia.org/",
    // The warm sand of a shell's inside; the settings window offers
    // the other swatches.
    chrome_color: ChromeColor::Shell,
    icon_png: include_bytes!("../../../assets/icons/nautilus-256.png"),
    version: env!("CARGO_PKG_VERSION"),
    // CI sets OSMENA_BUILD_NUMBER to the workflow run number when it
    // packages a build (.github/workflows/ci.yml); a local build has
    // none and never updates itself.
    build: build_number(option_env!("OSMENA_BUILD_NUMBER")),
    // CI sets OSMENA_BUILD_CHANNEL beside the number: `developer` for a
    // push to main, `stable` for the weekly release. Shown in the
    // build's description; nothing decides by it.
    channel: build_channel(option_env!("OSMENA_BUILD_CHANNEL")),
    // Stable releases are the only ones GitHub calls "latest", so the
    // first URL is the stable channel's manifest (and the one every
    // build before channels reads). `channel-developer` is a permanent
    // pre-release that holds the newest developer build's manifest.
    updates: Some(UpdateSource {
        manifest_url: "https://github.com/thomasmost/nautilus/releases/latest/download/latest.toml",
        developer_manifest_url: Some(
            "https://github.com/thomasmost/nautilus/releases/download/channel-developer/latest.toml",
        ),
    }),
    // The Google Cloud OAuth client the Launch Panel's Drive tile signs
    // in with (docs/LaunchPanelOps.md in browser-project explains the
    // registration). Read at compile time so CI stamps it from a
    // repository variable and nothing is committed; a build without it
    // has no Drive tile.
    google_client_id: option_env!("NAUTILUS_GOOGLE_CLIENT_ID"),
};
