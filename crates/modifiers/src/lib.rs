//! AppKit delivers standalone Command, Control and Option transitions through
//! flagsChanged: rather than keyDown:. Observe only this application's flags.
#![cfg(target_os = "macos")]

use block2::RcBlock;
use objc2::{MainThreadMarker, rc::Retained, runtime::AnyObject};
use objc2_app_kit::{NSEvent, NSEventMask, NSEventModifierFlags as Flags};
use std::ptr::NonNull;

pub struct Monitor {
    token: Retained<AnyObject>,
    _main: MainThreadMarker,
}
impl Monitor {
    pub fn install(notify: impl Fn(bool, bool, bool, bool) + 'static) -> Option<Self> {
        let main = MainThreadMarker::new()?;
        let block = RcBlock::new(move |event: NonNull<NSEvent>| {
            // SAFETY: AppKit supplies a live non-null event for this callback.
            let m = unsafe { event.as_ref() }.modifierFlags();
            notify(
                m.contains(Flags::Command),
                m.contains(Flags::Control),
                m.contains(Flags::Option),
                m.contains(Flags::Shift),
            );
            event.as_ptr()
        });
        // SAFETY: return the original event unchanged. AppKit copies the block,
        // and the lifetime of the retained token is tied to this main-thread guard.
        let token = unsafe {
            NSEvent::addLocalMonitorForEventsMatchingMask_handler(NSEventMask::FlagsChanged, &block)
        }?;
        Some(Self { token, _main: main })
    }
}
impl Drop for Monitor {
    fn drop(&mut self) {
        // SAFETY: the token is the original AppKit object and removed once.
        unsafe { NSEvent::removeMonitor(&self.token) }
    }
}
