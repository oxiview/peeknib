//! Bridge Finder document events to PeekNib before AppKit finishes launching.
//! The delegate and its weak registration live on the application thread.

use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, rc::Retained,
    runtime::ProtocolObject,
};
use objc2_app_kit::{NSApplication, NSApplicationDelegate};
use objc2_foundation::{NSArray, NSObject, NSObjectProtocol, NSURL};
use std::{path::PathBuf, sync::mpsc::Sender};

struct Delivery {
    paths: Sender<PathBuf>,
    wake: Box<dyn Fn()>,
}

impl Delivery {
    fn enqueue(&self, urls: &NSArray<NSURL>) {
        let mut queued = false;
        for url in urls {
            if url.isFileURL()
                && let Some(path) = url.to_file_path()
                && self.paths.send(path).is_ok()
            {
                queued = true;
            }
        }
        if queued {
            (self.wake)();
        }
    }
}

define_class!(
    // SAFETY: The NSObject subclass owns its Rust state and stays on the main thread.
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    #[ivars = Delivery]
    struct PeekNibDocumentDelegate;

    // SAFETY: NSObject supplies the required NSObjectProtocol methods.
    unsafe impl NSObjectProtocol for PeekNibDocumentDelegate {}
    // SAFETY: AppKit calls the declared delegate method on its main thread.
    unsafe impl NSApplicationDelegate for PeekNibDocumentDelegate {
        #[unsafe(method(application:openURLs:))]
        fn open_urls(&self, app: &NSApplication, urls: &NSArray<NSURL>) {
            self.ivars().enqueue(urls);
            // At cold launch oxiview has not created its window yet.
            if let Some(window) = app.windows().iter().find(|w| w.canBecomeMainWindow()) {
                if window.isMiniaturized() {
                    window.deminiaturize(None);
                }
                window.makeKeyAndOrderFront(None);
            }
        }
    }
);

/// Keeps the delegate alive for the duration of the native application loop.
pub struct DocumentEvents {
    app: Retained<NSApplication>,
    delegate: Retained<PeekNibDocumentDelegate>,
}

impl DocumentEvents {
    pub fn install(
        paths: Sender<PathBuf>,
        wake: impl Fn() + 'static,
    ) -> Result<Self, &'static str> {
        let main = MainThreadMarker::new().ok_or("AppKit requires the main thread")?;
        let app = NSApplication::sharedApplication(main);
        if app.delegate().is_some() {
            return Err("An application delegate is already installed");
        }
        let delegate = PeekNibDocumentDelegate::alloc(main).set_ivars(Delivery {
            paths,
            wake: Box::new(wake),
        });
        // SAFETY: Initialize the newly allocated subclass exactly once through NSObject.
        let delegate: Retained<PeekNibDocumentDelegate> =
            unsafe { msg_send![super(delegate), init] };
        app.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        Ok(Self { app, delegate })
    }
}

impl Drop for DocumentEvents {
    fn drop(&mut self) {
        if self.app.delegate().is_some_and(|current| {
            std::ptr::eq(&*current, ProtocolObject::from_ref(&*self.delegate))
        }) {
            self.app.setDelegate(None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2_foundation::NSString;
    use std::{cell::Cell, path::Path, rc::Rc, sync::mpsc};

    #[test]
    fn finder_delivers_local_paths_in_order_and_wakes_once() {
        let (paths, received) = mpsc::channel();
        let count = Rc::new(Cell::new(0));
        let wakes = count.clone();
        let delivery = Delivery {
            paths,
            wake: Box::new(move || wakes.set(wakes.get() + 1)),
        };
        let a = Path::new("/docs/中文 #1 %2F.md");
        let b = Path::new("/docs/notes.txt");
        let first = NSURL::from_file_path(a).unwrap();
        let second = NSURL::from_file_path(b).unwrap();
        let web = NSURL::URLWithString(&NSString::from_str("https://example.org/a.md")).unwrap();
        delivery.enqueue(&NSArray::from_slice(&[&*web]));
        assert_eq!(count.get(), 0);
        delivery.enqueue(&NSArray::from_slice(&[&*first, &*web, &*second]));
        assert_eq!(received.try_iter().collect::<Vec<_>>(), [a, b]);
        assert_eq!(count.get(), 1);
    }
}
