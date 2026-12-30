//! `openbitfun.file-drag`: a file the user drags out of the app, with the icon
//! Finder shows for it. NSH takes files dropped on it but starts no such drag,
//! and System Settings adds an app to a privacy list only from a real file.
//!
//! The view is transparent apart from the icon and takes the pointer over its
//! whole area, so the card it covers drags as one piece.

use std::cell::{Cell, OnceCell, RefCell};
use std::path::Path;
use std::rc::Rc;

use nsh_core::JsonValue;
use nsh_platform_macos::{ComponentContext, Components, NativeComponent};
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{
    define_class, msg_send, AllocAnyThread, DefinedClass, MainThreadMarker, MainThreadOnly,
};
use objc2_app_kit::{
    NSCursor, NSDragOperation, NSDraggingContext, NSDraggingItem, NSDraggingSession,
    NSDraggingSource, NSEvent, NSImage, NSImageView, NSResponder, NSShadow, NSView, NSWorkspace,
};
use objc2_foundation::{
    NSArray, NSObject, NSObjectProtocol, NSPoint, NSRect, NSSize, NSString, NSURL,
};

/// The component name the UI renders it with.
pub(crate) const COMPONENT: &str = "openbitfun.file-drag";

/// How far the pointer moves before a press becomes a drag (points).
const DRAG_DISTANCE: f64 = 3.0;

pub(crate) fn register(components: &Components) {
    components.register(
        COMPONENT,
        Rc::new(|ctx| Box::new(FileDrag::new(ctx)) as Box<dyn NativeComponent>),
    );
}

struct State {
    ctx: ComponentContext,
    file: RefCell<Option<Retained<NSURL>>>,
    icon: OnceCell<Retained<NSImageView>>,
    /// The icon's side and its distance from the leading edge (points).
    icon_size: Cell<f64>,
    icon_inset: Cell<f64>,
    pressed: Cell<Option<NSPoint>>,
}

define_class!(
    // SAFETY: `NSView` has no subclassing requirements, and the class does not
    // implement `Drop`.
    #[unsafe(super(NSView, NSResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = State]
    #[name = "OpenBitFunFileDragView"]
    struct DragView;

    // SAFETY: `NSObjectProtocol` has no safety requirements.
    unsafe impl NSObjectProtocol for DragView {}

    impl DragView {
        /// The guide's window never becomes key, so the first press counts.
        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: Option<&NSEvent>) -> bool {
            true
        }

        #[unsafe(method(mouseDownCanMoveWindow))]
        fn mouse_down_can_move_window(&self) -> bool {
            false
        }

        /// The icon takes no presses of its own.
        #[unsafe(method_id(hitTest:))]
        fn hit_test(&self, point: NSPoint) -> Option<Retained<NSView>> {
            // SAFETY: `NSView` implements `hitTest:` with this signature.
            let hit: Option<Retained<NSView>> = unsafe { msg_send![super(self), hitTest: point] };
            hit.map(|_| Retained::into_super(objc2::Message::retain(self)))
        }

        #[unsafe(method(layout))]
        fn layout(&self) {
            // SAFETY: `NSView` implements `layout`, which must be called.
            let _: () = unsafe { msg_send![super(self), layout] };
            if let Some(icon) = self.ivars().icon.get() {
                icon.setFrame(self.icon_frame());
            }
        }

        #[unsafe(method(resetCursorRects))]
        fn reset_cursor_rects(&self) {
            self.addCursorRect_cursor(self.bounds(), &NSCursor::openHandCursor());
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            self.ivars().pressed.set(Some(event.locationInWindow()));
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, _event: &NSEvent) {
            self.ivars().pressed.set(None);
        }

        #[unsafe(method(mouseDragged:))]
        fn mouse_dragged(&self, event: &NSEvent) {
            let Some(start) = self.ivars().pressed.get() else {
                return;
            };
            let now = event.locationInWindow();
            if (now.x - start.x).hypot(now.y - start.y) < DRAG_DISTANCE {
                return;
            }
            self.ivars().pressed.set(None);
            self.start_drag(event);
        }
    }

    // SAFETY: the methods have the signatures the protocol declares.
    unsafe impl NSDraggingSource for DragView {
        /// Copy only: with any other operation Finder could move the app.
        #[unsafe(method(draggingSession:sourceOperationMaskForDraggingContext:))]
        fn operations(
            &self,
            _session: &NSDraggingSession,
            _context: NSDraggingContext,
        ) -> NSDragOperation {
            NSDragOperation::Copy
        }

        #[unsafe(method(draggingSession:endedAtPoint:operation:))]
        fn ended(&self, _session: &NSDraggingSession, _point: NSPoint, operation: NSDragOperation) {
            let accepted = operation != NSDragOperation::None;
            self.ivars()
                .ctx
                .emit("dragEnd", serde_json::json!({ "accepted": accepted }));
        }
    }
);

impl DragView {
    fn new(ctx: ComponentContext, mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(State {
            ctx,
            file: RefCell::new(None),
            icon: OnceCell::new(),
            icon_size: Cell::new(32.0),
            icon_inset: Cell::new(0.0),
            pressed: Cell::new(None),
        });
        // SAFETY: `NSView`'s `init` takes no arguments and returns the view.
        let this: Retained<Self> = unsafe { msg_send![super(this), init] };
        let icon = NSImageView::new(mtm);
        // Shadow just the icon's silhouette, leaving the drag image unchanged.
        let shadow = NSShadow::new();
        shadow.setShadowOffset(NSSize::new(0.0, -2.0));
        shadow.setShadowBlurRadius(3.0);
        icon.setWantsLayer(true);
        icon.setShadow(Some(&shadow));
        this.addSubview(&icon);
        let _ = this.ivars().icon.set(icon);
        this
    }

    fn icon_frame(&self) -> NSRect {
        let size = self.ivars().icon_size.get();
        NSRect::new(
            NSPoint::new(
                self.ivars().icon_inset.get(),
                (self.bounds().size.height - size) / 2.0,
            ),
            NSSize::new(size, size),
        )
    }

    fn set_file(&self, path: Option<&str>) {
        // A missing file has a generic icon and nothing to drag.
        let path = path.filter(|path| Path::new(path).is_absolute() && Path::new(path).exists());
        let path = path.map(NSString::from_str);
        let image = path
            .as_deref()
            .map(|path| NSWorkspace::sharedWorkspace().iconForFile(path));
        if let Some(icon) = self.ivars().icon.get() {
            icon.setImage(image.as_deref());
        }
        *self.ivars().file.borrow_mut() = path.as_deref().map(NSURL::fileURLWithPath);
    }

    fn start_drag(&self, event: &NSEvent) {
        let Some(file) = self.ivars().file.borrow().clone() else {
            return;
        };
        let item = NSDraggingItem::initWithPasteboardWriter(
            NSDraggingItem::alloc(),
            ProtocolObject::from_ref(&*file),
        );
        let image: Option<Retained<NSImage>> =
            self.ivars().icon.get().and_then(|icon| icon.image());
        // SAFETY: `contents` accepts an `NSImage`.
        unsafe {
            item.setDraggingFrame_contents(self.icon_frame(), image.as_deref().map(|i| i.as_ref()))
        };
        self.beginDraggingSessionWithItems_event_source(
            &NSArray::from_retained_slice(&[item]),
            event,
            ProtocolObject::from_ref(self),
        );
    }
}

struct FileDrag(Retained<DragView>);

impl FileDrag {
    fn new(ctx: ComponentContext) -> Self {
        let mtm = MainThreadMarker::new().expect("native components are made on the main thread");
        Self(DragView::new(ctx, mtm))
    }
}

impl NativeComponent for FileDrag {
    fn view(&self) -> Retained<NSView> {
        Retained::into_super(self.0.clone())
    }

    fn set_prop(&mut self, name: &str, value: Option<&JsonValue>) {
        let number = || value.and_then(JsonValue::as_f64).unwrap_or(0.0).max(0.0);
        match name {
            "path" => self.0.set_file(value.and_then(JsonValue::as_str)),
            "iconSize" => self.0.ivars().icon_size.set(number()),
            "iconInset" => self.0.ivars().icon_inset.set(number()),
            _ => return,
        }
        self.0.setNeedsLayout(true);
    }
}
