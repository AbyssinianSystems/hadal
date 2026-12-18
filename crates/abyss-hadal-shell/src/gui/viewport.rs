// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The canvas: `gpu_canvas` drawn through iced's shader widget.
//!
//! Input becomes commands: a left drag runs `view.pan`, the wheel runs `view.zoom_at`. The view
//! itself lives in the document (core); this module only reads it.

use super::Message;
use abyss_hadal_core::{Image, Invocation, Value, View};
use gpu_canvas::render::{CanvasRenderer, FrameInfo};
use iced::widget::shader;
use iced::{Rectangle, mouse};
use std::sync::{Arc, Mutex};

/// Per-frame renderer numbers, shared with the app for `--bench`.
pub type FrameLog = Arc<Mutex<Vec<FrameInfo>>>;

pub struct Canvas {
    pub image: Image,
    /// In logical pixels.
    pub view: View,
    /// Linear RGBA.
    pub surround: [f64; 4],
    pub log: Option<FrameLog>,
}

#[derive(Default)]
pub struct State {
    drag: Option<iced::Point>,
    size: Option<[f32; 2]>,
}

fn run(id: &str, args: &[(&str, f64)]) -> Message {
    Message::Run(args.iter().fold(Invocation::new(id, 1), |i, (k, v)| i.arg(k, Value::Float(*v))))
}

impl shader::Program<Message> for Canvas {
    type State = State;
    type Primitive = Primitive;

    fn update(&self, state: &mut State, event: &iced::Event, bounds: Rectangle, cursor: mouse::Cursor) -> Option<shader::Action<Message>> {
        let size = [bounds.width, bounds.height];
        if state.size != Some(size) {
            state.size = Some(size);
            return Some(shader::Action::publish(Message::CanvasSize(size)));
        }
        let iced::Event::Mouse(ev) = event else { return None };
        match ev {
            mouse::Event::ButtonPressed(mouse::Button::Left) => {
                state.drag = cursor.position_in(bounds);
                state.drag.map(|_| shader::Action::capture())
            }
            mouse::Event::ButtonReleased(mouse::Button::Left) => {
                state.drag = None;
                None
            }
            mouse::Event::CursorMoved { .. } => {
                let from = state.drag?;
                // Keep panning when the cursor leaves the canvas mid-drag.
                let to = cursor.position()? - iced::Vector::new(bounds.x, bounds.y);
                state.drag = Some(to);
                Some(
                    shader::Action::publish(run("view.pan", &[("dx", (to.x - from.x) as f64), ("dy", (to.y - from.y) as f64)]))
                        .and_capture(),
                )
            }
            mouse::Event::WheelScrolled { delta } => {
                let at = cursor.position_in(bounds)?;
                let steps = match delta {
                    mouse::ScrollDelta::Lines { y, .. } => *y as f64,
                    mouse::ScrollDelta::Pixels { y, .. } => *y as f64 / 50.0,
                };
                let factor = 1.25f64.powf(steps).clamp(1.0 / 64.0, 64.0);
                Some(
                    shader::Action::publish(run("view.zoom_at", &[("factor", factor), ("x", at.x as f64), ("y", at.y as f64)]))
                        .and_capture(),
                )
            }
            _ => None,
        }
    }

    fn draw(&self, _state: &State, _cursor: mouse::Cursor, bounds: Rectangle) -> Primitive {
        // The document's view was computed for the last reported size; use the drawn size.
        let view = View { size: [bounds.width as f64, bounds.height as f64], ..self.view };
        Primitive { image: self.image.clone(), view, surround: self.surround, log: self.log.clone() }
    }
}

pub struct Primitive {
    image: Image,
    view: View,
    surround: [f64; 4],
    log: Option<FrameLog>,
}

impl std::fmt::Debug for Primitive {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("canvas::Primitive").field("image", &self.image).field("view", &self.view).finish()
    }
}

pub struct Pipeline(CanvasRenderer);

impl shader::Pipeline for Pipeline {
    fn new(device: &wgpu::Device, _queue: &wgpu::Queue, format: wgpu::TextureFormat) -> Pipeline {
        Pipeline(CanvasRenderer::new(device, format))
    }
}

impl shader::Primitive for Primitive {
    type Pipeline = Pipeline;

    fn prepare(&self, p: &mut Pipeline, device: &wgpu::Device, queue: &wgpu::Queue, bounds: &Rectangle, viewport: &shader::Viewport) {
        // The renderer works in physical pixels; iced sets the pass viewport to these bounds.
        let scale = viewport.scale_factor() as f64;
        let view = self.view.scaled(scale);
        p.0.prepare(device, queue, &self.image.pyramid, self.image.id, &view, self.surround);
        p.0.set_origin(queue, [(bounds.x as f64 * scale) as f32, (bounds.y as f64 * scale) as f32]);
        if let Some(log) = &self.log {
            log.lock().unwrap().push(p.0.last);
        }
    }

    fn draw(&self, p: &Pipeline, pass: &mut wgpu::RenderPass<'_>) -> bool {
        p.0.draw(pass);
        true
    }
}
