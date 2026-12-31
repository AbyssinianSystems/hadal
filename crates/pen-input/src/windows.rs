// SPDX-FileCopyrightText: 2026 Abyssinian Systems
// SPDX-License-Identifier: GPL-3.0-or-later

//! The pen on Windows. The window's messages pass through here before the toolkit's own window procedure
//! (a "subclass" in Windows' terms). The pointer messages of a pen that touched down in the region stop
//! here. Windows makes mouse and touch input only out of those that a window passes on, so that pen
//! arrives as nothing else.
//!
//! All of the crate's `unsafe` is in this file.
#![allow(unsafe_code)]

use crate::{End, Event, Region, Sample, Unavailable, lean};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::cell::Cell;
use std::sync::Arc;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
use windows_sys::Win32::System::Performance::QueryPerformanceFrequency;
use windows_sys::Win32::UI::Input::Pointer::{
    GetPointerDeviceRects, GetPointerPenInfo, GetPointerPenInfoHistory, GetPointerType, POINTER_FLAG_CANCELED, POINTER_INFO,
    POINTER_PEN_INFO,
};
use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    PEN_FLAG_ERASER, PEN_FLAG_INVERTED, PEN_MASK_PRESSURE, PEN_MASK_ROTATION, PEN_MASK_TILT_X, PEN_MASK_TILT_Y, PT_PEN, WM_NCDESTROY,
    WM_POINTERCAPTURECHANGED, WM_POINTERDOWN, WM_POINTERUP, WM_POINTERUPDATE,
};

struct Reader {
    region: Arc<Region>,
    sink: Box<dyn Fn(Vec<Event>)>,
    /// The pen that touched down in the region, until it lifts.
    held: Cell<Option<u32>>,
    /// Ticks of the system's fine clock in a millisecond.
    ticks: f64,
}

fn hwnd(window: &(impl HasWindowHandle + ?Sized)) -> Result<HWND, Unavailable> {
    match window.window_handle().map(|h| h.as_raw()) {
        Ok(RawWindowHandle::Win32(h)) => Ok(h.hwnd.get() as HWND),
        Ok(_) => Err(Unavailable::Refused("not a Win32 window".into())),
        Err(e) => Err(Unavailable::Refused(e.to_string())),
    }
}

pub fn listen(window: &(impl HasWindowHandle + ?Sized), region: Arc<Region>, sink: Box<dyn Fn(Vec<Event>)>) -> Result<(), Unavailable> {
    let hwnd = hwnd(window)?;
    let mut frequency = 0;
    // SAFETY: writes one i64 to a valid place.
    unsafe { QueryPerformanceFrequency(&mut frequency) };
    let ticks = frequency.max(1) as f64 / 1000.0;
    let reader = Box::into_raw(Box::new(Reader { region, sink, held: Cell::new(None), ticks }));
    // SAFETY: `window` lends a live window. `reader` stays allocated until `procedure` hears that the window
    // is gone, its last message. Its address tells this reader from another on the same window.
    if unsafe { SetWindowSubclass(hwnd, Some(procedure), reader as usize, reader as usize) } == 0 {
        // SAFETY: from `Box::into_raw` above, and Windows did not take it.
        drop(unsafe { Box::from_raw(reader) });
        // It refuses a window of another thread, too.
        return Err(Unavailable::Refused("cannot read this window's messages".into()));
    }
    Ok(())
}

unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM, id: usize, data: usize) -> LRESULT {
    if msg == WM_NCDESTROY {
        // SAFETY: the window's own thread, with the values `listen` registered. No message comes after
        // this one, so nothing else uses the reader.
        unsafe {
            RemoveWindowSubclass(hwnd, Some(procedure), id);
            drop(Box::from_raw(data as *mut Reader));
        }
    } else {
        // SAFETY: `data` is the reader from `listen`, which lives until `WM_NCDESTROY`. Only shared
        // references to it are ever made, and only on this thread.
        let reader = unsafe { &*(data as *const Reader) };
        if reader.takes(hwnd, msg, w) {
            return 0;
        }
    }
    // SAFETY: the arguments Windows called with.
    unsafe { DefSubclassProc(hwnd, msg, w, l) }
}

impl Reader {
    /// Whether the message is about the pen this reader holds. Then it has been dealt with.
    fn takes(&self, hwnd: HWND, msg: u32, w: WPARAM) -> bool {
        let id = (w & 0xFFFF) as u32;
        if (WM_POINTERUPDATE..=WM_POINTERUP).contains(&msg) && is_pen(id) {
            let p = pen(id).unwrap();
            println!("RAW msg={msg:#x} pointer={:#x} pen={:#x} mask={:#x}", p.pointerInfo.pointerFlags, p.penFlags, p.penMask);
        }
        let held = self.held.get() == Some(id);
        match msg {
            WM_POINTERDOWN if self.held.get().is_none() && is_pen(id) => {
                let Some(sample) = pen(id).map(|p| self.sample(hwnd, &p)) else { return false };
                if !self.region.contains(sample.at) {
                    return false;
                }
                self.held.set(Some(id));
                (self.sink)(vec![Event::Down(sample)]);
                true
            }
            WM_POINTERUPDATE if held => {
                let moves: Vec<Event> = history(id).iter().rev().map(|p| Event::Move(self.sample(hwnd, p))).collect();
                if !moves.is_empty() {
                    (self.sink)(moves);
                }
                true
            }
            WM_POINTERUP if held => {
                self.held.set(None);
                let up = pen(id).filter(|p| p.pointerInfo.pointerFlags & POINTER_FLAG_CANCELED == 0);
                (self.sink)(vec![up.map_or(Event::Lost, |p| Event::Up(self.sample(hwnd, &p)))]);
                true
            }
            WM_POINTERCAPTURECHANGED if held => {
                self.held.set(None);
                (self.sink)(vec![Event::Lost]);
                true
            }
            _ => false,
        }
    }

    fn sample(&self, hwnd: HWND, p: &POINTER_PEN_INFO) -> Sample {
        let has = |bit: u32| p.penMask & bit != 0;
        let angle = |bit, degrees: i32| if has(bit) { f64::from(degrees.clamp(-90, 90)) } else { 0.0 };
        let (tilt, tilt_direction) = lean(angle(PEN_MASK_TILT_X, p.tiltX), angle(PEN_MASK_TILT_Y, p.tiltY));
        let mut origin = POINT::default();
        // SAFETY: writes to a valid point. For a window that is gone it does nothing.
        unsafe { ClientToScreen(hwnd, &mut origin) };
        let [x, y] = on_screen(&p.pointerInfo);
        Sample {
            at: [x - f64::from(origin.x), y - f64::from(origin.y)],
            pressure: if has(PEN_MASK_PRESSURE) { p.pressure.min(1024) as f32 / 1024.0 } else { 1.0 },
            tilt,
            tilt_direction,
            rotation: if has(PEN_MASK_ROTATION) { (p.rotation % 360) as f32 / 360.0 } else { 0.0 },
            time: p.pointerInfo.PerformanceCount as f64 / self.ticks,
            end: if p.penFlags & (PEN_FLAG_ERASER | PEN_FLAG_INVERTED) == 0 { End::Tip } else { End::Eraser },
        }
    }
}

fn is_pen(id: u32) -> bool {
    let mut kind = 0;
    // SAFETY: writes one value to a valid place.
    unsafe { GetPointerType(id, &mut kind) != 0 && kind == PT_PEN }
}

fn pen(id: u32) -> Option<POINTER_PEN_INFO> {
    let mut info = POINTER_PEN_INFO::default();
    // SAFETY: writes one value to a valid place.
    (unsafe { GetPointerPenInfo(id, &mut info) } != 0).then_some(info)
}

/// Every place of the pen that Windows folded into the current message, newest first.
fn history(id: u32) -> Vec<POINTER_PEN_INFO> {
    let Some(newest) = pen(id) else { return vec![] };
    let mut all = vec![POINTER_PEN_INFO::default(); newest.pointerInfo.historyCount.max(1) as usize];
    let mut count = all.len() as u32;
    // SAFETY: `count` is the length of `all`, and Windows writes no more than that.
    if unsafe { GetPointerPenInfoHistory(id, &mut count, all.as_mut_ptr()) } == 0 {
        return vec![newest];
    }
    // It answers with how many there are, which can be more than fit.
    all.truncate(count as usize);
    all
}

/// In pixels of the screen. Windows gives whole pixels, and the pen's own finer units, which map onto the
/// screen by the ratio of two rectangles.
fn on_screen(p: &POINTER_INFO) -> [f64; 2] {
    let whole = [f64::from(p.ptPixelLocation.x), f64::from(p.ptPixelLocation.y)];
    let (mut pen, mut screen) = (RECT::default(), RECT::default());
    // SAFETY: writes to two valid rectangles.
    if unsafe { GetPointerDeviceRects(p.sourceDevice, &mut pen, &mut screen) } == 0 {
        return whole;
    }
    let along = |at: i32, (from, to): (i32, i32), (start, end): (i32, i32)| {
        f64::from(start) + f64::from(at) * (f64::from(end) - f64::from(start)) / (f64::from(to) - f64::from(from))
    };
    let fine = [
        along(p.ptHimetricLocation.x, (pen.left, pen.right), (screen.left, screen.right)),
        along(p.ptHimetricLocation.y, (pen.top, pen.bottom), (screen.top, screen.bottom)),
    ];
    // Only ever a refinement: a driver with odd rectangles must not move the pen. Not a number fails too.
    if (0..2).all(|i| (fine[i] - whole[i]).abs() <= 2.0) { fine } else { whole }
}

/// A pen for tests, which Windows takes for a real one.
#[cfg(feature = "inject")]
pub mod inject {
    use super::*;
    use windows_sys::Win32::UI::Controls::{
        CreateSyntheticPointerDevice, DestroySyntheticPointerDevice, HSYNTHETICPOINTERDEVICE, POINTER_FEEDBACK_DEFAULT, POINTER_TYPE_INFO,
        POINTER_TYPE_INFO_0,
    };
    use windows_sys::Win32::UI::Input::Pointer::{
        InjectSyntheticPointerInput, POINTER_FLAG_DOWN, POINTER_FLAG_INCONTACT, POINTER_FLAG_INRANGE, POINTER_FLAG_UP, POINTER_FLAG_UPDATE,
    };

    /// What to do with the pen. As in [`Event`], but in the system's own units.
    #[derive(Clone, Copy, Debug)]
    pub struct Pose {
        /// In whole physical pixels of the window's content.
        pub at: [i32; 2],
        /// 0 to 1024.
        pub pressure: u32,
        /// Degrees to the right and down, -90 to 90.
        pub tilt: [i32; 2],
        /// Degrees, 0 to 359.
        pub rotation: u32,
        pub eraser: bool,
        pub raw: [u32; 2],
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    pub enum Step {
        Hover,
        Down,
        Move,
        Up,
    }

    /// Handles as numbers, so that it can move to the thread that plays the pen.
    #[derive(Debug)]
    pub struct Pen {
        device: isize,
        window: isize,
    }

    impl Pen {
        /// A pen over `window`, which has to stay open and in front.
        pub fn over(window: &(impl HasWindowHandle + ?Sized)) -> Result<Pen, String> {
            let window = hwnd(window).map_err(|e| e.to_string())? as isize;
            // SAFETY: plain values.
            let device = unsafe { CreateSyntheticPointerDevice(PT_PEN, 1, POINTER_FEEDBACK_DEFAULT) } as isize;
            if device == 0 {
                return Err(format!("no pen: {}", std::io::Error::last_os_error()));
            }
            Ok(Pen { device, window })
        }

        pub fn play(&self, step: Step, pose: Pose) -> Result<(), String> {
            let mut at = POINT { x: pose.at[0], y: pose.at[1] };
            // SAFETY: changes a valid point.
            unsafe { ClientToScreen(self.window as HWND, &mut at) };
            let pointer = POINTER_INFO {
                pointerType: PT_PEN,
                pointerFlags: match step {
                    Step::Hover => POINTER_FLAG_INRANGE | POINTER_FLAG_UPDATE,
                    Step::Down => POINTER_FLAG_INRANGE | POINTER_FLAG_INCONTACT | POINTER_FLAG_DOWN,
                    Step::Move => POINTER_FLAG_INRANGE | POINTER_FLAG_INCONTACT | POINTER_FLAG_UPDATE,
                    Step::Up => POINTER_FLAG_INRANGE | POINTER_FLAG_UP,
                },
                ptPixelLocation: at,
                ..Default::default()
            };
            let down = matches!(step, Step::Down | Step::Move);
            let pen = POINTER_PEN_INFO {
                pointerInfo: pointer,
                penFlags: pose.raw[usize::from(down)],
                penMask: PEN_MASK_PRESSURE | PEN_MASK_ROTATION | PEN_MASK_TILT_X | PEN_MASK_TILT_Y,
                pressure: if down { pose.pressure } else { 0 },
                rotation: pose.rotation,
                tiltX: pose.tilt[0],
                tiltY: pose.tilt[1],
            };
            let info = POINTER_TYPE_INFO { r#type: PT_PEN, Anonymous: POINTER_TYPE_INFO_0 { penInfo: pen } };
            // SAFETY: the device is ours until it is dropped, and `info` is one valid entry.
            if unsafe { InjectSyntheticPointerInput(self.device as HSYNTHETICPOINTERDEVICE, &info, 1) } == 0 {
                return Err(format!("{step:?} refused: {}", std::io::Error::last_os_error()));
            }
            Ok(())
        }
    }

    impl Drop for Pen {
        fn drop(&mut self) {
            // SAFETY: made in `over`, destroyed once.
            unsafe { DestroySyntheticPointerDevice(self.device as HSYNTHETICPOINTERDEVICE) };
        }
    }
}
