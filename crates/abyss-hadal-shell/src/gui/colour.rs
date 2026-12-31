// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! `colour_widgets` drawn through iced's shader widget.
//!
//! The widgets' state lives in the app. This module turns iced's pointer events into
//! [`Input`], their shapes into a primitive, and token looks into theirs.

use super::Message;
use super::style::Look;
use colour_widgets::render::{Frame, Prepared, Renderer};
use colour_widgets::{GraphLook, Input, Picker, PickerLayout, PickerLook, Point, Shape, Space};
use design_components as dc;
use iced::widget::shader;
use iced::{Element, Rectangle, keyboard, mouse, window};
use std::sync::Mutex;

pub fn picker_layout(l: &Look) -> PickerLayout {
    let p = dc::picker(&l.t);
    PickerLayout::square(p.sv_size, p.hue_width, l.t.space.s3)
}

pub fn wheel_layout(l: &Look) -> PickerLayout {
    let p = dc::picker(&l.t);
    PickerLayout::wheel(p.wheel_size, p.hue_width, l.t.space.s3)
}

pub fn graph_look(l: &Look) -> GraphLook {
    let g = dc::graph(&l.t);
    GraphLook {
        fill: g.fill.srgb_f32(),
        border: g.border.srgb_f32(),
        radius: g.radius,
        grid: g.grid.srgb_f32(),
        histogram: g.histogram.srgb_f32(),
        line: g.line.color.srgb_f32(),
        line_width: g.line.width,
        handle: g.handle.srgb_f32(),
        handle_active: g.handle_active.srgb_f32(),
        handle_edge: g.handle_edge.srgb_f32(),
        handle_radius: g.handle_size / 2.0,
    }
}

/// What a pointer event on a widget sends.
pub type OnInput<'a> = Box<dyn Fn(Input) -> Message + 'a>;

/// `on_input`: `None` draws the picker and ignores the pointer.
pub fn picker<'a>(l: &Look, picker: &Picker, layout: &PickerLayout, on_input: Option<OnInput<'a>>) -> Element<'a, Message> {
    let p = dc::picker(&l.t);
    let look = PickerLook {
        radius: p.radius,
        marker: p.marker.srgb_f32(),
        marker_edge: p.marker_edge.srgb_f32(),
        marker_radius: p.marker_size / 2.0,
    };
    surface(picker.shapes(layout, &look), layout.size(), picker.space().clone(), on_input)
}

/// A widget's shapes at their own size. `space`: what its gradients are in.
pub fn surface<'a>(shapes: Vec<Shape>, (width, height): (f32, f32), space: Space, on_input: Option<OnInput<'a>>) -> Element<'a, Message> {
    shader(Surface { shapes, space, on_input }).width(width).height(height).into()
}

struct Surface<'a> {
    shapes: Vec<Shape>,
    space: Space,
    on_input: Option<OnInput<'a>>,
}

impl shader::Program<Message> for Surface<'_> {
    /// Whether the left button went down here and is still held.
    type State = bool;
    type Primitive = Primitive;

    fn update(&self, held: &mut bool, event: &iced::Event, bounds: Rectangle, cursor: mouse::Cursor) -> Option<shader::Action<Message>> {
        let on_input = self.on_input.as_ref()?;
        let send = |i: Input| Some(shader::Action::publish(on_input(i)).and_capture());
        match event {
            iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                let p = cursor.position_in(bounds)?;
                *held = true;
                send(Input::Press(Point::new(p.x, p.y)))
            }
            // The drag goes on when the pointer leaves the widget.
            iced::Event::Mouse(mouse::Event::CursorMoved { .. }) if *held => {
                let p = cursor.position()?;
                send(Input::Move(Point::new(p.x - bounds.x, p.y - bounds.y)))
            }
            // Not captured: other widgets watch for the release too.
            iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) if *held => {
                *held = false;
                Some(shader::Action::publish(on_input(Input::Release)))
            }
            iced::Event::Keyboard(keyboard::Event::KeyPressed { key: keyboard::Key::Named(keyboard::key::Named::Escape), .. })
            | iced::Event::Window(window::Event::Unfocused)
                if *held =>
            {
                *held = false;
                send(Input::Cancel)
            }
            _ => None,
        }
    }

    fn draw(&self, _held: &bool, _cursor: mouse::Cursor, bounds: Rectangle) -> Primitive {
        Primitive {
            shapes: self.shapes.clone(),
            size: [bounds.width, bounds.height],
            space: self.space.clone(),
            prepared: Mutex::default(),
        }
    }
}

#[derive(Debug)]
pub struct Primitive {
    shapes: Vec<Shape>,
    size: [f32; 2],
    space: Space,
    /// Made in `prepare`, read in `draw`, dropped with the frame.
    prepared: Mutex<Option<Prepared>>,
}

pub struct Pipeline(Renderer);

impl shader::Pipeline for Pipeline {
    fn new(device: &wgpu::Device, _queue: &wgpu::Queue, format: wgpu::TextureFormat) -> Pipeline {
        Pipeline(Renderer::new(device, format))
    }
}

impl shader::Primitive for Primitive {
    type Pipeline = Pipeline;

    fn prepare(&self, p: &mut Pipeline, device: &wgpu::Device, _queue: &wgpu::Queue, _bounds: &Rectangle, viewport: &shader::Viewport) {
        // The window is taken to be sRGB, like the canvas, until there is a colour pipeline (#172).
        let display = Space::srgb();
        let frame = Frame { shapes: &self.shapes, size: self.size, scale: viewport.scale_factor(), space: &self.space, display: &display };
        *self.prepared.lock().unwrap() = Some(p.0.prepare(device, &frame));
    }

    fn draw(&self, p: &Pipeline, pass: &mut wgpu::RenderPass<'_>) -> bool {
        if let Some(widget) = &*self.prepared.lock().unwrap() {
            p.0.draw(widget, pass);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::widget::shader::Program;

    const BOUNDS: Rectangle = Rectangle { x: 100.0, y: 50.0, width: 40.0, height: 40.0 };

    fn send(held: &mut bool, event: iced::Event, at: (f32, f32)) -> Option<Input> {
        let s = Surface {
            shapes: vec![],
            space: Space::srgb(),
            on_input: Some(Box::new(|i| Message::Brush(super::super::brush::Msg::Pick(i)))),
        };
        let action = s.update(held, &event, BOUNDS, mouse::Cursor::Available(at.into()))?;
        match action.into_inner().0 {
            Some(Message::Brush(super::super::brush::Msg::Pick(i))) => Some(i),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_drag_is_sent_in_the_widgets_own_coordinates_until_release() {
        let press = iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left));
        let release = iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left));
        let moved = iced::Event::Mouse(mouse::Event::CursorMoved { position: iced::Point::ORIGIN });
        let mut held = false;
        assert_eq!(send(&mut held, press.clone(), (10.0, 10.0)), None, "outside");
        assert_eq!(send(&mut held, moved.clone(), (110.0, 60.0)), None, "nothing held");
        assert_eq!(send(&mut held, press.clone(), (110.0, 70.0)), Some(Input::Press(Point::new(10.0, 20.0))));
        assert_eq!(send(&mut held, moved.clone(), (90.0, 200.0)), Some(Input::Move(Point::new(-10.0, 150.0))));
        assert_eq!(send(&mut held, release.clone(), (90.0, 200.0)), Some(Input::Release));
        assert_eq!(send(&mut held, release, (90.0, 200.0)), None);
        send(&mut held, press, (110.0, 70.0));
        assert_eq!(send(&mut held, iced::Event::Window(window::Event::Unfocused), (0.0, 0.0)), Some(Input::Cancel));
        assert_eq!(send(&mut held, moved, (110.0, 60.0)), None);
    }
}
