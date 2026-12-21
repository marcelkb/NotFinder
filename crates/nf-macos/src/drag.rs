//! Native file drags (spec 15): dragging items out of NotFinder as file
//! URLs (an NSDraggingSession on the window's view, so any app or NotFinder
//! itself can take them), the cursor badge for drops into NotFinder, and
//! the modifier keys held at drop time.
//!
//! Everything here runs on the main thread with a valid `NSView` pointer
//! (the window's content view, from raw-window-handle).

use std::cell::RefCell;
use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use objc2::rc::{autoreleasepool, Retained};
use objc2::runtime::{AnyObject, Imp, ProtocolObject, Sel};
use objc2::{
    define_class, msg_send, sel, AllocAnyThread, DefinedClass, MainThreadMarker, MainThreadOnly,
};
use objc2_app_kit::{
    NSApplication, NSDragOperation, NSDraggingContext, NSDraggingItem, NSDraggingSession,
    NSDraggingSource, NSEvent, NSEventModifierFlags, NSEventType, NSView, NSWorkspace,
};
use objc2_foundation::{NSArray, NSObject, NSObjectProtocol, NSPoint, NSRect, NSSize, NSString};

use crate::files::file_url;

/// Size of each item's icon under the pointer, and the offset between
/// items so a multi-item drag reads as a stack.
const ICON_SIZE: f64 = 48.0;
const STACK_OFFSET: f64 = 6.0;

#[derive(Default)]
struct SourceIvars {
    on_end: RefCell<Option<Box<dyn FnOnce()>>>,
    /// The view the drag started in (it never sees the mouse-up).
    view: std::cell::Cell<usize>,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements; no Drop impl.
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    #[ivars = SourceIvars]
    struct FileDragSource;

    // SAFETY: no safety requirements.
    unsafe impl NSObjectProtocol for FileDragSource {}

    // SAFETY: the signatures match NSDraggingSource.
    unsafe impl NSDraggingSource for FileDragSource {
        #[unsafe(method(draggingSession:sourceOperationMaskForDraggingContext:))]
        fn operation_mask(
            &self,
            _session: &NSDraggingSession,
            context: NSDraggingContext,
        ) -> NSDragOperation {
            if context == NSDraggingContext::WithinApplication {
                NSDragOperation::Copy | NSDragOperation::Move | NSDragOperation::Generic
            } else {
                // Other apps only ever get a copy; originals are never
                // moved or deleted by a drag out.
                NSDragOperation::Copy
            }
        }

        #[unsafe(method(draggingSession:endedAtPoint:operation:))]
        fn ended(
            &self,
            _session: &NSDraggingSession,
            _point: NSPoint,
            _operation: NSDragOperation,
        ) {
            release_mouse(self.ivars().view.get() as *mut c_void);
            if let Some(on_end) = self.ivars().on_end.borrow_mut().take() {
                on_end();
            }
            CURRENT_SOURCE.with(|current| current.borrow_mut().take());
        }
    }
);

/// The drag session swallowed the mouse-up the view was waiting for: give
/// it one far outside the window, so nothing stays pressed and nothing is
/// clicked.
fn release_mouse(view: *mut c_void) {
    if view.is_null() {
        return;
    }
    // SAFETY: `view` is the live NSView the drag started in.
    let view: &NSView = unsafe { &*(view as *const NSView) };
    let Some(window) = view.window() else {
        return;
    };
    let event = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
        NSEventType::LeftMouseUp,
        NSPoint::new(-10_000.0, -10_000.0),
        NSEventModifierFlags::empty(),
        0.0,
        window.windowNumber(),
        None,
        0,
        1,
        0.0,
    );
    if let Some(event) = event {
        // SAFETY: -[NSResponder mouseUp:] takes an NSEvent.
        let _: () = unsafe { msg_send![view, mouseUp: &*event] };
    }
}

thread_local! {
    /// The source of the running drag, kept alive until it ends.
    static CURRENT_SOURCE: RefCell<Option<Retained<FileDragSource>>> = const { RefCell::new(None) };
}

/// Whether a native file drag started by NotFinder is running.
pub fn is_dragging() -> bool {
    CURRENT_SOURCE.with(|current| current.borrow().is_some())
}

/// Start a native drag of `paths` from the current mouse event (call it
/// while handling a left-mouse-dragged event). `on_end` runs when the
/// session ends, wherever the items were dropped (the view gets a
/// synthetic mouse-up outside the window first, since the session
/// swallows the real one). Returns false
/// if no drag could start.
///
/// # Safety
/// `ns_view` must point to a live `NSView` in a window.
pub unsafe fn begin_file_drag(
    ns_view: *mut c_void,
    paths: &[PathBuf],
    on_end: Box<dyn FnOnce()>,
) -> bool {
    let Some(mtm) = MainThreadMarker::new() else {
        return false;
    };
    if paths.is_empty() || ns_view.is_null() || is_dragging() {
        return false;
    }
    autoreleasepool(|_| {
        // SAFETY: the caller guarantees a live NSView.
        let view: &NSView = unsafe { &*(ns_view as *const NSView) };
        let Some(event) = NSApplication::sharedApplication(mtm).currentEvent() else {
            return false;
        };
        if !matches!(
            event.r#type(),
            NSEventType::LeftMouseDragged | NSEventType::LeftMouseDown
        ) {
            return false;
        }
        let at = view.convertPoint_fromView(event.locationInWindow(), None);
        let down = if view.isFlipped() { 1.0 } else { -1.0 };
        let workspace = NSWorkspace::sharedWorkspace();
        let items: Vec<Retained<NSDraggingItem>> = paths
            .iter()
            .enumerate()
            .map(|(i, path)| {
                let writer = ProtocolObject::from_retained(file_url(path));
                let item =
                    NSDraggingItem::initWithPasteboardWriter(NSDraggingItem::alloc(), &writer);
                let icon = workspace.iconForFile(&NSString::from_str(&path.to_string_lossy()));
                let offset = (i.min(8)) as f64 * STACK_OFFSET;
                let frame = NSRect::new(
                    NSPoint::new(
                        at.x - ICON_SIZE / 2.0 + offset,
                        at.y - ICON_SIZE / 2.0 + down * offset,
                    ),
                    NSSize::new(ICON_SIZE, ICON_SIZE),
                );
                let contents: &AnyObject = &icon;
                // SAFETY: an NSImage is valid dragging contents.
                unsafe { item.setDraggingFrame_contents(frame, Some(contents)) };
                item
            })
            .collect();
        let source = FileDragSource::alloc(mtm).set_ivars(SourceIvars {
            on_end: RefCell::new(Some(on_end)),
            view: std::cell::Cell::new(ns_view as usize),
        });
        // SAFETY: NSObject's init.
        let source: Retained<FileDragSource> = unsafe { msg_send![super(source), init] };
        let session = view.beginDraggingSessionWithItems_event_source(
            &NSArray::from_retained_slice(&items),
            &event,
            ProtocolObject::from_ref(&*source),
        );
        session.setAnimatesToStartingPositionsOnCancelOrFail(true);
        CURRENT_SOURCE.with(|current| *current.borrow_mut() = Some(source));
        true
    })
}

pub use nf_core::desktop::HeldModifiers;

pub fn held_modifiers() -> HeldModifiers {
    let flags = objc2_app_kit::NSEvent::modifierFlags_class();
    HeldModifiers {
        option: flags.contains(NSEventModifierFlags::Option),
        command: flags.contains(NSEventModifierFlags::Command),
    }
}

pub use nf_core::desktop::DropBadge;

static DROP_BADGE: AtomicUsize = AtomicUsize::new(NSDragOperation::Copy.0);
static HOOK_INSTALLED: AtomicBool = AtomicBool::new(false);
static ORIGINAL_ENTERED: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL_UPDATED: AtomicUsize = AtomicUsize::new(0);

/// Set the badge the next drag update reports (call it from the app's
/// drag-move handling, which runs inside the update).
pub fn set_drop_badge(badge: DropBadge) {
    let op = match badge {
        DropBadge::None => NSDragOperation::None,
        DropBadge::Copy => NSDragOperation::Copy,
        DropBadge::Move => NSDragOperation::Move,
    };
    DROP_BADGE.store(op.0, Ordering::Relaxed);
}

type DragHandler = unsafe extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject) -> usize;

unsafe fn call_original(
    slot: &AtomicUsize,
    this: *mut AnyObject,
    sel: Sel,
    info: *mut AnyObject,
) -> usize {
    let raw = slot.load(Ordering::Relaxed);
    if raw == 0 {
        return NSDragOperation::Copy.0;
    }
    // SAFETY: `raw` is the original implementation of this selector, which
    // has exactly this signature (`-(NSDragOperation)dragging…:(id)info`).
    let original: DragHandler = unsafe { std::mem::transmute::<usize, DragHandler>(raw) };
    unsafe { original(this, sel, info) }
}

unsafe extern "C-unwind" fn badge_entered(
    this: *mut AnyObject,
    sel: Sel,
    info: *mut AnyObject,
) -> usize {
    let op = unsafe { call_original(&ORIGINAL_ENTERED, this, sel, info) };
    if op == 0 {
        0
    } else {
        DROP_BADGE.load(Ordering::Relaxed)
    }
}

unsafe extern "C-unwind" fn badge_updated(
    this: *mut AnyObject,
    sel: Sel,
    info: *mut AnyObject,
) -> usize {
    let op = unsafe { call_original(&ORIGINAL_UPDATED, this, sel, info) };
    if op == 0 {
        0
    } else {
        DROP_BADGE.load(Ordering::Relaxed)
    }
}

/// Let the app choose the drag badge (copy "+" or move) for drops on this
/// view: the view's `draggingEntered:` / `draggingUpdated:` run as before,
/// then report the operation set with [`set_drop_badge`]. Installed once
/// per process.
///
/// # Safety
/// `ns_view` must point to a live `NSView` whose class implements both
/// dragging-destination methods.
pub unsafe fn install_drop_badge_hook(ns_view: *mut c_void) {
    if ns_view.is_null() || HOOK_INSTALLED.swap(true, Ordering::SeqCst) {
        return;
    }
    // SAFETY: the caller guarantees a live object.
    let object: &AnyObject = unsafe { &*(ns_view as *const AnyObject) };
    let class = object.class();
    let hooks: [(Sel, &AtomicUsize, DragHandler); 2] = [
        (sel!(draggingEntered:), &ORIGINAL_ENTERED, badge_entered),
        (sel!(draggingUpdated:), &ORIGINAL_UPDATED, badge_updated),
    ];
    for (sel, slot, hook) in hooks {
        let Some(method) = class.instance_method(sel) else {
            continue;
        };
        // SAFETY: replacing an implementation with one of the same
        // signature; the old one is kept and called first.
        let hook: Imp = unsafe { std::mem::transmute::<DragHandler, Imp>(hook) };
        let previous = unsafe { method.set_implementation(hook) };
        slot.store(previous as usize, Ordering::Relaxed);
    }
}
