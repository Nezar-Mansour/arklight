//! Dragging something from the stash into another program. Delegates the OLE `DoDragDrop`
//! transaction to `smooth_platform::drag` and keeps `Msg::Dragged` pointer ticks flowing so
//! Arklight's floating drag preview tracks smoothly across every window on screen.
use crate::jobs::{Link, Msg};
use smooth_platform::drag;
use smooth_platform::util::{cursor, thread};
use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::System::Threading::GetCurrentThreadId;

pub use smooth_platform::drag::{Load, OURS};

/// Begin, while the button is down. The answer is `Msg::Taken`; `false` if there will be none.
pub fn start(link: &Link, load: Load) -> bool {
    let ui = unsafe { GetCurrentThreadId() };
    let done_link = link.clone();
    let eyes = link.clone();
    let ok = drag::start_detached(load, ui, move |dropped| {
        done_link.send(Msg::Taken(dropped));
    });
    if ok {
        thread("pointer", move || watch(&eyes));
    }
    ok
}

/// Tell about the pointer once in every picture on the screen, for as long as something is dragged.
/// The loop of Windows speaks up only over programs that take such things.
fn watch(link: &Link) {
    let mut was = None;
    while OURS.load(Relaxed) {
        if unsafe { DwmFlush() }.is_err() {
            std::thread::sleep(Duration::from_millis(8));
        }
        let at = Some(cursor());
        if at != was {
            was = at;
            link.send(Msg::Dragged);
        }
    }
}
