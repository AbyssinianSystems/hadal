// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! A panel group's tab bar inside a `pane_grid` title bar (#258).
//!
//! `pane_grid` drags a group only by the part of its title bar that the content leaves free, so
//! this widget takes no more room than its tabs. It still draws the divider across the whole bar
//! and reports hover over all of it, so a dragged tab can be dropped on the empty end.

use iced::advanced::widget::{Operation, Tree, tree};
use iced::advanced::{Clipboard, Layout, Shell, Widget, layout, renderer};
use iced::{Color, Element, Event, Length, Rectangle, Size, mouse};

use super::Message;

/// The divider's thickness, as in [`super::App::tab_bar`].
pub const DIVIDER: f32 = 1.0;

pub struct TabStrip<'a> {
    pub tabs: Element<'a, Message>,
    pub divider: Color,
    pub on_enter: Message,
    pub on_exit: Message,
}

#[derive(Default)]
struct State {
    /// The width of the whole bar, from the last layout.
    width: f32,
    inside: bool,
}

fn bar(tree: &Tree, layout: Layout<'_>) -> Rectangle {
    Rectangle { width: tree.state.downcast_ref::<State>().width, ..layout.bounds() }
}

impl Widget<Message, iced::Theme, iced::Renderer> for TabStrip<'_> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.tabs)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.tabs));
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Shrink, Length::Shrink)
    }

    fn layout(&mut self, tree: &mut Tree, renderer: &iced::Renderer, limits: &layout::Limits) -> layout::Node {
        tree.state.downcast_mut::<State>().width = limits.max().width;
        let tabs = self.tabs.as_widget_mut().layout(&mut tree.children[0], renderer, limits);
        let size = tabs.size();
        layout::Node::with_children(Size::new(size.width, size.height + DIVIDER), vec![tabs])
    }

    fn operate(&mut self, tree: &mut Tree, layout: Layout<'_>, renderer: &iced::Renderer, operation: &mut dyn Operation) {
        let tabs = layout.children().next().expect("tabs");
        self.tabs.as_widget_mut().operate(&mut tree.children[0], tabs, renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let tabs = layout.children().next().expect("tabs");
        self.tabs.as_widget_mut().update(&mut tree.children[0], event, tabs, cursor, renderer, clipboard, shell, viewport);
        let inside = cursor.is_over(bar(tree, layout));
        let state = tree.state.downcast_mut::<State>();
        if inside != state.inside {
            state.inside = inside;
            shell.publish(if inside { self.on_enter.clone() } else { self.on_exit.clone() });
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        let tabs = layout.children().next().expect("tabs");
        self.tabs.as_widget().mouse_interaction(&tree.children[0], tabs, cursor, viewport, renderer)
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let tabs = layout.children().next().expect("tabs");
        self.tabs.as_widget().draw(&tree.children[0], renderer, theme, style, tabs, cursor, viewport);
        let bar = bar(tree, layout);
        let line = Rectangle { y: bar.y + bar.height - DIVIDER, height: DIVIDER, ..bar };
        renderer::Renderer::fill_quad(renderer, renderer::Quad { bounds: line, ..Default::default() }, self.divider);
    }
}

impl<'a> From<TabStrip<'a>> for Element<'a, Message> {
    fn from(s: TabStrip<'a>) -> Self {
        Element::new(s)
    }
}
