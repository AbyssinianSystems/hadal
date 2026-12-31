// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The apps that are still linked into `hadal`. Only this crate names them: the shell knows an app by what
//! it says of itself ([`Link`]), as it will when the app is a program of its own (ADR-062). An app that
//! becomes one leaves this crate, and the last one takes the crate along.

use abyss_hadal_app::{Images, Link, link};
use abyss_hadal_stub::StubApp;
use abyss_hadal_tyrian::Tyrian;
use std::path::PathBuf;
use std::sync::Arc;

/// Where the manifest of each app's adapter is, or why its engine cannot run.
pub struct Adapters {
    pub stub: Result<PathBuf, String>,
    pub raster: Result<PathBuf, String>,
}

/// Every app, in link order. App 0 is the stub.
pub fn apps(adapters: Adapters, images: Arc<dyn Images>) -> Vec<Arc<dyn Link>> {
    let stub = match adapters.stub {
        Ok(manifest) => abyss_hadal_stub::EngineLaunch::Manifest(manifest),
        Err(why) => abyss_hadal_stub::EngineLaunch::Off(why),
    };
    let raster = match adapters.raster {
        Ok(manifest) => abyss_hadal_tyrian::EngineLaunch::Manifest(manifest),
        Err(why) => abyss_hadal_tyrian::EngineLaunch::Off(why),
    };
    vec![link(StubApp::new(stub)), link(Tyrian::new(raster, images))]
}
