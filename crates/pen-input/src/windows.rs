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
use std::rc::Rc;
use std::sync::Arc;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
use windows_sys::Win32::System::Performance::QueryPerformanceFrequency;
use windows_sys::Win32::UI::Input::Pointer::{
    GetPointerDeviceRects, GetPointerPenInfo, GetPointerPenInfoHistory, GetPointerType, POINTER_FLAG_CANCELED, POINTER_FLAG_INCONTACT,
    POINTER_INFO, POINTER_PEN_INFO,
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
    let reader = Rc::into_raw(Rc::new(Reader { region, sink, held: Cell::new(None), ticks }));
    // SAFETY: `window` lends a live window. The count that `into_raw` left behind keeps the reader until
    // `procedure` hears that the window is gone, its last message. The reader's address tells it from another
    // on the same window.
    if unsafe { SetWindowSubclass(hwnd, Some(procedure), reader as usize, reader as usize) } == 0 {
        // SAFETY: from `Rc::into_raw` above, and Windows did not take it.
        drop(unsafe { Rc::from_raw(reader) });
        // It refuses a window of another thread, too.
        return Err(Unavailable::Refused("cannot read this window's messages".into()));
    }
    Ok(())
}

unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM, id: usize, data: usize) -> LRESULT {
    let reader = data as *const Reader;
    if msg == WM_NCDESTROY {
        // SAFETY: the window's own thread, with the values `listen` registered. No message comes after this
        // one, so the count from `listen` is given back once.
        unsafe {
            RemoveWindowSubclass(hwnd, Some(procedure), id);
            drop(Rc::from_raw(reader));
        }
    } else {
        // SAFETY: from `Rc::into_raw` in `listen`, whose count is given back only at `WM_NCDESTROY`, and only
        // on this thread. The count of its own keeps the reader if the sink closes the window.
        let reader = unsafe {
            Rc::increment_strong_count(reader);
            Rc::from_raw(reader)
        };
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
        let held = self.held.get() == Some(id);
        match msg {
            WM_POINTERDOWN if is_pen(id) => {
                // A pen whose end never came must not keep out all that follow. Its number may be used again.
                if self.held.get().is_some_and(|old| old == id || pen(old).is_none()) {
                    self.held.set(None);
                    (self.sink)(vec![Event::Lost]);
                }
                if self.held.get().is_some() {
                    return false;
                }
                let Some(sample) = pen(id).map(|p| self.sample(hwnd, &p)) else { return false };
                if !self.region.contains(sample.at) {
                    return false;
                }
                self.held.set(Some(id));
                (self.sink)(vec![Event::Down(sample)]);
                true
            }
            // It hovers, so its end was missed.
            WM_POINTERUPDATE if held && pen(id).is_some_and(|p| p.pointerInfo.pointerFlags & POINTER_FLAG_INCONTACT == 0) => {
                self.held.set(None);
                (self.sink)(vec![Event::Lost]);
                false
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
        f64::from(start) + (f64::from(at) - f64::from(from)) * (f64::from(end) - f64::from(start)) / (f64::from(to) - f64::from(from))
    };
    let fine = [
        along(p.ptHimetricLocation.x, (pen.left, pen.right), (screen.left, screen.right)),
        along(p.ptHimetricLocation.y, (pen.top, pen.bottom), (screen.top, screen.bottom)),
    ];
    // Only ever a refinement, by no more than rounding explains: a driver with odd rectangles must not move the
    // pen, nor put a kink in a line where the two grow apart. Not a number fails too.
    if (0..2).all(|i| (fine[i] - whole[i]).abs() <= 1.0) { fine } else { whole }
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
        InjectSyntheticPointerInput, POINTER_FLAG_DOWN, POINTER_FLAG_INRANGE, POINTER_FLAG_UP, POINTER_FLAG_UPDATE,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GWL_EXSTYLE, GetWindowLongPtrW, GetWindowThreadProcessId, HWND_TOPMOST, IsWindowVisible, SWP_NOSIZE, SetWindowPos,
        WS_EX_TOOLWINDOW,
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
            Pen::over_window(hwnd(window).map_err(|e| e.to_string())? as isize)
        }

        /// A pen over the window of another process, which it moves to the top left of the screen and in
        /// front of all others. `None` while that has no window.
        pub fn over_process(pid: u32) -> Option<Result<Pen, String>> {
            let mut search = (pid, 0isize);
            // SAFETY: `found` gets the address of `search`, which outlives the call and nothing else uses.
            unsafe { EnumWindows(Some(found), &raw mut search as LPARAM) };
            let window = Some(search.1).filter(|w| *w != 0)?;
            // SAFETY: plain values. For a window that is gone it fails.
            if unsafe { SetWindowPos(window as HWND, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOSIZE) } == 0 {
                return Some(Err(format!("cannot move the window: {}", std::io::Error::last_os_error())));
            }
            Some(Pen::over_window(window))
        }

        fn over_window(window: isize) -> Result<Pen, String> {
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
                // Windows drops the flags of the eraser end from a pen like this one, so there is no way to
                // play it (Windows Server 2025).
                penFlags: 0,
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

    /// Keeps the first window of the process that a person could see, and ends the search there.
    unsafe extern "system" fn found(window: HWND, search: LPARAM) -> windows_sys::core::BOOL {
        // SAFETY: from `over_process`: a valid pair for as long as the search runs.
        let (pid, first) = unsafe { &mut *(search as *mut (u32, isize)) };
        let mut owner = 0;
        // SAFETY: a window of the search, and a valid place for its process.
        let (seen, style) = unsafe {
            GetWindowThreadProcessId(window, &mut owner);
            (IsWindowVisible(window) != 0, GetWindowLongPtrW(window, GWL_EXSTYLE))
        };
        if owner != *pid || !seen || style as u32 & WS_EX_TOOLWINDOW != 0 {
            return 1;
        }
        *first = window as isize;
        0
    }

    impl Drop for Pen {
        fn drop(&mut self) {
            // SAFETY: made in `over`, destroyed once.
            unsafe { DestroySyntheticPointerDevice(self.device as HSYNTHETICPOINTERDEVICE) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What an injected pen cannot show: its eraser end, and a pen that measures nothing.
    #[test]
    #[allow(non_snake_case)]
    fn a_sample_has_what_the_pen_says_it_measured() {
        let reader = Reader { region: Arc::default(), sink: Box::new(|_| ()), held: Cell::new(None), ticks: 1000.0 };
        let pointerInfo = POINTER_INFO { ptPixelLocation: POINT { x: 30, y: 40 }, PerformanceCount: 5_000, ..Default::default() };
        let sample = |penFlags, penMask| {
            let pen = POINTER_PEN_INFO { pointerInfo, penFlags, penMask, pressure: 512, rotation: 90, tiltX: 0, tiltY: 45 };
            reader.sample(std::ptr::null_mut(), &pen)
        };
        let all = PEN_MASK_PRESSURE | PEN_MASK_ROTATION | PEN_MASK_TILT_X | PEN_MASK_TILT_Y;
        let s = sample(0, all);
        assert_eq!((s.at, s.pressure, s.rotation, s.time, s.end), ([30.0, 40.0], 0.5, 0.25, 5.0, End::Tip));
        assert!((s.tilt - 0.5).abs() < 1e-6 && (s.tilt_direction - 0.25).abs() < 1e-6, "{s:?}");
        let s = sample(0, 0);
        assert_eq!((s.pressure, s.tilt, s.tilt_direction, s.rotation), (1.0, 0.0, 0.0, 0.0));
        for flags in [PEN_FLAG_ERASER, PEN_FLAG_INVERTED, PEN_FLAG_ERASER | PEN_FLAG_INVERTED] {
            assert_eq!(sample(flags, all).end, End::Eraser);
        }
    }
}
