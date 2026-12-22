// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The component gallery (`hadal --gallery DIR`): one PNG per section of the component sheet
//! (`sheet.rs`), cropped to the section. Each section is drawn alone in the same corner of the
//! window, so a change in one cannot move another and change its image.

use super::{App, Message, save_png, sheet};
use iced::widget::scrollable::{Direction, Scrollbar};
use iced::widget::{Space, container, opaque, scrollable, selector, stack};
use iced::{Element, Length, Rectangle, Task, window};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

/// The widget id of the section on screen, to find its bounds.
const SECTION: &str = "gallery-section";

/// Frames to draw before a capture, so text and icons are in the atlas (`--shot` waits as long).
const SETTLE: u32 = 20;

#[derive(Clone, Debug)]
pub enum Msg {
    /// The section's bounds in logical pixels, and the window's pixels.
    Captured(Option<Rectangle>, window::Screenshot),
}

/// How the run ended, read after the window closes. An error until the last image is saved, so a
/// window closed halfway is a failed run.
#[derive(Clone)]
pub struct Outcome(Arc<Mutex<Result<(), String>>>);

impl Default for Outcome {
    fn default() -> Outcome {
        Outcome(Arc::new(Mutex::new(Err("the window closed before every image was saved".into()))))
    }
}

impl Outcome {
    pub fn take(&self) -> Result<(), String> {
        self.0.lock().unwrap().clone().map_err(|e| format!("gallery: {e}"))
    }
}

pub struct Gallery {
    dir: PathBuf,
    /// Index of the section on screen.
    at: usize,
    /// Frames drawn since it came on screen.
    frames: u32,
    outcome: Outcome,
}

impl Gallery {
    pub fn new(dir: PathBuf, outcome: Outcome) -> Gallery {
        Gallery { dir, at: 0, frames: 0, outcome }
    }

    pub fn view<'a>(&self, app: &'a App) -> Element<'a, Message> {
        // `at` stays on the last section while the window closes.
        let section = sheet::sections().nth(self.at).expect("a section to show");
        page(app, section)
    }

    pub fn frame(&mut self) -> Task<Message> {
        self.frames += 1;
        if self.frames != SETTLE {
            return Task::none();
        }
        selector::find(iced::widget::Id::new(SECTION)).then(|found| {
            let bounds = found.map(|t| t.bounds());
            window::latest().and_then(window::screenshot).map(move |img| Message::Gallery(Msg::Captured(bounds, img)))
        })
    }

    pub fn update(&mut self, Msg::Captured(bounds, img): Msg) -> Task<Message> {
        let section = sheet::sections().nth(self.at).expect("a section to show");
        if let Err(e) = self.save(section.file, bounds, &img) {
            *self.outcome.0.lock().unwrap() = Err(format!("{}: {e}", section.file));
            return iced::exit();
        }
        if self.at + 1 == sheet::sections().count() {
            *self.outcome.0.lock().unwrap() = Ok(());
            return iced::exit();
        }
        self.at += 1;
        self.frames = 0;
        Task::none()
    }

    fn save(&self, file: &str, bounds: Option<Rectangle>, img: &window::Screenshot) -> Result<(), String> {
        let bounds = bounds.ok_or("not found in the window")?;
        let crop = img
            .crop(pixels(bounds, img.scale_factor))
            .map_err(|_| format!("does not fit in the window ({} x {} logical px)", bounds.width, bounds.height))?;
        std::fs::create_dir_all(&self.dir).map_err(|e| format!("cannot create {}: {e}", self.dir.display()))?;
        let path = self.dir.join(format!("{file}.png"));
        save_png(&path, &crop).map_err(|e| format!("cannot write {}: {e}", path.display()))?;
        println!("{}", path.display());
        Ok(())
    }
}

/// One section in the window's corner. It scrolls both ways so that a section larger than the
/// window keeps its real size, which the crop then refuses, instead of being squeezed or cut.
fn page<'a>(app: &'a App, section: &sheet::Section) -> Element<'a, Message> {
    let l = &app.look;
    let both = Direction::Both { vertical: Scrollbar::default(), horizontal: Scrollbar::default() };
    let body = container(sheet::section(app, section).id(SECTION)).padding(l.t.space.s6);
    let page = container(scrollable(body).direction(both).width(Length::Fill).height(Length::Fill)).style(l.fill(l.bg_app));
    // On top, so the live widgets never see the pointer and draw no hover state.
    stack![page, opaque(Space::new().width(Length::Fill).height(Length::Fill))].into()
}

/// Every physical pixel that logical `r` touches.
fn pixels(r: Rectangle, scale: f32) -> Rectangle<u32> {
    let (x, y) = ((r.x * scale).floor(), (r.y * scale).floor());
    Rectangle {
        x: x as u32,
        y: y as u32,
        width: (((r.x + r.width) * scale).ceil() - x) as u32,
        height: (((r.y + r.height) * scale).ceil() - y) as u32,
    }
}

#[cfg(test)]
mod tests {
    use super::super::WINDOW;
    use super::*;

    #[test]
    fn every_section_is_found_and_fits_the_window() {
        let app = super::super::tests::app_with(Default::default());
        for s in sheet::sections() {
            let mut ui = iced_test::simulator::Simulator::with_size(Default::default(), WINDOW, page(&app, s));
            let b = ui.find(iced::widget::Id::new(SECTION)).unwrap_or_else(|e| panic!("{}: {e}", s.file)).bounds();
            assert!(b.x + b.width <= WINDOW.0 && b.y + b.height <= WINDOW.1, "{} does not fit the window: {b:?}", s.file);
        }
    }

    #[test]
    fn a_crop_covers_every_pixel_the_section_touches() {
        let r = Rectangle { x: 24.0, y: 24.0, width: 100.3, height: 50.0 };
        assert_eq!(pixels(r, 2.0), Rectangle { x: 48, y: 48, width: 201, height: 100 });
        assert_eq!(pixels(r, 1.0), Rectangle { x: 24, y: 24, width: 101, height: 50 });
    }

    #[test]
    fn a_run_that_never_finished_is_an_error() {
        assert!(Outcome::default().take().is_err());
    }
}
