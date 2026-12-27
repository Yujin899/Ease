//! Zero-polling WinEvent listener thread matching Smooth's foreground-thread tracking pattern.

use std::cell::{Cell, RefCell};
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetAncestor, GetForegroundWindow, GetMessageW, GetWindowThreadProcessId, IsWindowArranged,
    IsZoomed, PostThreadMessageW, EVENT_OBJECT_DESTROY, EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_SHOW,
    EVENT_OBJECT_UNCLOAKED, EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_MINIMIZEEND, EVENT_SYSTEM_MINIMIZESTART,
    EVENT_SYSTEM_MOVESIZEEND, EVENT_SYSTEM_MOVESIZESTART, GA_ROOT, MSG, OBJID_WINDOW, WINEVENT_OUTOFCONTEXT,
    WINEVENT_SKIPOWNPROCESS,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WinEvent {
    Foreground(isize),
    MoveSizeStart(isize),
    MoveSizeEnd(isize),
    LocationChange(isize),
    Shown(isize),
    MinimizeStart(isize),
    MinimizeEnd(isize),
    Destroyed(isize),
}

const LOCATION_THROTTLE: Duration = Duration::from_millis(40);

struct Context {
    tx: Sender<WinEvent>,
    main_thread_id: u32,
    wake_msg: u32,
}

thread_local! {
    static CTX: RefCell<Option<Context>> = const { RefCell::new(None) };
    static FOLLOWED: Cell<Option<HWINEVENTHOOK>> = const { Cell::new(None) };
    static LAST_LOC: Cell<Option<Instant>> = const { Cell::new(None) };
    static IN_MOVESIZE: Cell<bool> = const { Cell::new(false) };
}

unsafe extern "system" fn hook_proc(
    _: HWINEVENTHOOK,
    event: u32,
    h: HWND,
    obj: i32,
    child: i32,
    _: u32,
    _: u32,
) {
    if obj != OBJID_WINDOW.0 || child != 0 || h.is_invalid() {
        return;
    }

    let id = h.0 as isize;
    let ev = match event {
        EVENT_SYSTEM_FOREGROUND => {
            IN_MOVESIZE.set(false);
            follow_foreground_thread(h);
            WinEvent::Foreground(id)
        }
        EVENT_SYSTEM_MOVESIZESTART => {
            IN_MOVESIZE.set(true);
            WinEvent::MoveSizeStart(id)
        }
        EVENT_SYSTEM_MOVESIZEEND => {
            IN_MOVESIZE.set(false);
            WinEvent::MoveSizeEnd(id)
        }
        EVENT_SYSTEM_MINIMIZESTART => WinEvent::MinimizeStart(id),
        EVENT_SYSTEM_MINIMIZEEND => WinEvent::MinimizeEnd(id),
        EVENT_OBJECT_SHOW | EVENT_OBJECT_UNCLOAKED => WinEvent::Shown(id),
        EVENT_OBJECT_DESTROY => WinEvent::Destroyed(id),
        EVENT_OBJECT_LOCATIONCHANGE => {
            if unsafe { GetAncestor(h, GA_ROOT) } != h {
                return;
            }
            if !IN_MOVESIZE.get()
                && !unsafe { IsZoomed(h).as_bool() }
                && !unsafe { IsWindowArranged(h).as_bool() }
            {
                let now = Instant::now();
                if LAST_LOC.get().is_some_and(|t| now.saturating_duration_since(t) < LOCATION_THROTTLE) {
                    return;
                }
                LAST_LOC.set(Some(now));
            }
            WinEvent::LocationChange(id)
        }
        _ => return,
    };

    CTX.with_borrow(|ctx| {
        if let Some(ctx) = ctx {
            if ctx.tx.send(ev).is_ok() {
                unsafe {
                    let _ = PostThreadMessageW(ctx.main_thread_id, ctx.wake_msg, WPARAM(0), LPARAM(0));
                }
            }
        }
    });
}

/// Listen to `EVENT_OBJECT_LOCATIONCHANGE` only on the foreground window's thread to catch
/// Maximize button / Win+Up / Win+Arrow snaps immediately without global cursor-move noise.
fn follow_foreground_thread(h: HWND) {
    unsafe {
        if let Some(old) = FOLLOWED.take() {
            let _ = UnhookWinEvent(old);
        }
        if h.is_invalid() {
            return;
        }
        let thread = GetWindowThreadProcessId(h, None);
        if thread != 0 {
            let hook = SetWinEventHook(
                EVENT_OBJECT_LOCATIONCHANGE,
                EVENT_OBJECT_LOCATIONCHANGE,
                None,
                Some(hook_proc),
                0,
                thread,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            );
            if !hook.is_invalid() {
                FOLLOWED.set(Some(hook));
            }
        }
    }
}

/// Start listening for window lifecycle events on a dedicated background thread.
pub fn watch(main_thread_id: u32, wake_msg: u32, tx: Sender<WinEvent>) {
    let _ = std::thread::Builder::new()
        .name("ease-winevent".to_string())
        .spawn(move || unsafe {
            CTX.set(Some(Context {
                tx,
                main_thread_id,
                wake_msg,
            }));

            let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
            let ranges = [
                (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
                (EVENT_SYSTEM_MOVESIZESTART, EVENT_SYSTEM_MOVESIZEEND),
                (EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND),
                (EVENT_OBJECT_SHOW, EVENT_OBJECT_SHOW),
                (EVENT_OBJECT_UNCLOAKED, EVENT_OBJECT_UNCLOAKED),
                (EVENT_OBJECT_DESTROY, EVENT_OBJECT_DESTROY),
            ];
            for (min, max) in ranges {
                let _ = SetWinEventHook(min, max, None, Some(hook_proc), 0, 0, flags);
            }

            follow_foreground_thread(GetForegroundWindow());

            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                DispatchMessageW(&msg);
            }
        });
}
