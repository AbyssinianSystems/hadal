// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The asset browser's state in the shell and the `harbor.*` commands that change it (ADR-025).
//! Reading folders and sidecars is `abyss-hadal-harbor`'s; this keeps the open folder, its last
//! listing and the filter, so a panel only draws them.

use crate::context::Context;
use crate::jobs::Job;
use abyss_hadal_harbor::{Asset, Listing, MAX_RATING, Query};
use command_registry::{Args, CommandSpec, Effect, Kind::App, ParamKind, ParamSpec, Registry, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The panel that shows the browser.
pub(crate) const PANEL: &str = "harbor";

/// What `harbor.filter` was last given. Empty text and a rating of 0 keep everything.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Filter {
    pub name: String,
    pub min_rating: i8,
    pub tag: String,
}

/// The folder the asset browser shows.
#[derive(Debug, Default)]
pub struct Browser {
    /// `None` until a folder is opened.
    pub(crate) folder: Option<PathBuf>,
    /// `None` until the folder's first read finishes.
    pub(crate) listing: Option<Result<Arc<Listing>, String>>,
    pub(crate) filter: Filter,
    query: Query,
    /// The latest read asked for; the result of an earlier one is dropped.
    pub(crate) wanted: u64,
    pub(crate) reading: bool,
}

impl Browser {
    pub fn folder(&self) -> Option<&Path> {
        self.folder.as_deref()
    }

    /// The folder's contents, or why they could not be read. `None` while the first read runs.
    pub fn listing(&self) -> Option<Result<&Listing, &str>> {
        self.listing.as_ref().map(|r| r.as_ref().map(|l| &**l).map_err(String::as_str))
    }

    pub fn filter(&self) -> &Filter {
        &self.filter
    }

    /// The files the filter keeps.
    pub fn shown(&self) -> impl Iterator<Item = &Asset> {
        let all = self.listing.as_ref().and_then(|r| r.as_ref().ok()).map(|l| l.assets.as_slice()).unwrap_or_default();
        all.iter().filter(|a| self.query.matches(a))
    }

    /// "3 of 12 files in /shots".
    pub(crate) fn summary(&self) -> String {
        let total = self.listing.as_ref().and_then(|r| r.as_ref().ok()).map_or(0, |l| l.assets.len());
        let folder = self.folder.as_ref().map(|f| f.display().to_string()).unwrap_or_default();
        format!("{} of {total} file{} in {folder}", self.shown().count(), if total == 1 { "" } else { "s" })
    }
}

/// Queues a read of the open folder.
fn read_folder(ctx: &mut Context) -> Result<(), String> {
    let b = &mut ctx.ui.harbor;
    let folder = b.folder.clone().ok_or("no folder open in Harbor")?;
    b.wanted += 1;
    b.reading = true;
    ctx.jobs.push(Job::scan(folder, b.wanted));
    Ok(())
}

/// Shows a changed file's new details without reading the whole folder again.
fn changed(ctx: &mut Context, new: Asset) -> Result<(), String> {
    if let Some(Ok(l)) = &mut ctx.ui.harbor.listing
        && let Some(i) = l.assets.iter().position(|a| a.path == new.path)
    {
        Arc::make_mut(l).assets[i] = new;
    }
    // A read already running may have seen the file before the change.
    if ctx.ui.harbor.reading { read_folder(ctx) } else { Ok(()) }
}

fn absolute(a: &Args) -> Result<PathBuf, String> {
    let p = a.text("path");
    std::path::absolute(p).map_err(|e| format!("{p}: {e}"))
}

pub(crate) fn register(r: &mut Registry<Context>) {
    let file = || ParamSpec::required("path", ParamKind::Path, "File to change");
    let rating = ParamKind::Int { min: Some(0), max: Some(MAX_RATING as i64) };

    r.register(
        CommandSpec::new("harbor.browse", 1, "Browse folder", App)
            .menu("File")
            .param(ParamSpec::required("path", ParamKind::Path, "Folder to show"))
            .help("Shows a folder's files in the Harbor panel, with their ratings and tags"),
        |ctx, a| {
            let folder = absolute(a)?;
            if !folder.is_dir() {
                return Err(format!("not a folder: {}", folder.display()));
            }
            let b = &mut ctx.ui.harbor;
            if b.folder.as_ref() != Some(&folder) {
                b.listing = None;
            }
            b.folder = Some(folder.clone());
            ctx.ui.layout.select(PANEL).map_err(|e| e.to_string())?;
            read_folder(ctx)?;
            ctx.say(format!("Reading {}", folder.display()));
            Ok(Effect::Done)
        },
    );
    r.register(CommandSpec::new("harbor.refresh", 1, "Refresh Harbor", App).help("Reads the open folder again"), |ctx, _| {
        read_folder(ctx)?;
        Ok(Effect::Done)
    });
    r.register(
        CommandSpec::new("harbor.filter", 1, "Filter Harbor", App)
            .param(ParamSpec::optional(
                "name",
                ParamKind::Text,
                Value::Text(String::new()),
                "Text in the name, or a pattern with * and ?; empty: any",
            ))
            .param(ParamSpec::optional("min_rating", rating.clone(), Value::Int(0), "Lowest rating to show"))
            .param(ParamSpec::optional("tag", ParamKind::Text, Value::Text(String::new()), "Tag to show; empty: any"))
            .help("Sets which files the Harbor panel shows; with no arguments, all of them"),
        |ctx, a| {
            let f = Filter { name: a.text("name").into(), min_rating: a.int("min_rating") as i8, tag: a.text("tag").trim().into() };
            let mut q = Query::default().name(&f.name)?;
            q.min_rating = (f.min_rating > 0).then_some(f.min_rating);
            q.tags = Some(f.tag.clone()).filter(|t| !t.is_empty()).into_iter().collect();
            let b = &mut ctx.ui.harbor;
            (b.filter, b.query) = (f, q);
            if b.folder.is_some() {
                let line = b.summary();
                ctx.say(line);
            }
            Ok(Effect::Done)
        },
    );
    r.register(
        CommandSpec::new("harbor.rate", 1, "Rate file", App)
            .param(file())
            .param(ParamSpec::required("rating", rating, "0 (unrated) to 5"))
            .help("Writes the rating to the file's XMP sidecar"),
        |ctx, a| {
            let new = abyss_hadal_harbor::rate(&absolute(a)?, a.int("rating") as i8)?;
            ctx.say(format!("Rated {} {}", new.name(), new.meta.rating));
            changed(ctx, new)?;
            Ok(Effect::Done)
        },
    );
    r.register(
        CommandSpec::new("harbor.tag", 1, "Tag file", App)
            .param(file())
            .param(ParamSpec::required("tag", ParamKind::Text, "Tag to add"))
            .help("Adds a tag to the file's XMP sidecar"),
        |ctx, a| {
            let new = abyss_hadal_harbor::tag(&absolute(a)?, a.text("tag"))?;
            ctx.say(format!("Tagged {} {}", new.name(), a.text("tag").trim()));
            changed(ctx, new)?;
            Ok(Effect::Done)
        },
    );
    r.register(
        CommandSpec::new("harbor.untag", 1, "Remove tag from file", App)
            .param(file())
            .param(ParamSpec::required("tag", ParamKind::Text, "Tag to remove"))
            .help("Removes a tag from the file's XMP sidecar"),
        |ctx, a| {
            let new = abyss_hadal_harbor::untag(&absolute(a)?, a.text("tag"))?;
            ctx.say(format!("Removed tag {} from {}", a.text("tag").trim(), new.name()));
            changed(ctx, new)?;
            Ok(Effect::Done)
        },
    );
}
