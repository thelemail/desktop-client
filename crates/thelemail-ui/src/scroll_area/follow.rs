use std::cell::RefCell;
use std::rc::Rc;

use gpui_kit::{
    AnyElement, App, Bounds, Element, ElementId, GlobalElementId, InspectorElementId, LayoutId,
    Pixels, ScrollHandle, Window,
};

type Place = Box<dyn FnOnce(Bounds<Pixels>, &ScrollHandle, &mut Window, &mut App)>;

thread_local! {
    static SCOPES: RefCell<Vec<Scope>> = const { RefCell::new(Vec::new()) };
}

#[derive(Clone)]
pub struct Scope {
    handle: ScrollHandle,
    place: Rc<RefCell<Option<Place>>>,
}

impl Scope {
    pub fn current() -> Option<Self> {
        SCOPES.with(|scopes| scopes.borrow().last().cloned())
    }

    pub fn handle(&self) -> &ScrollHandle {
        &self.handle
    }

    pub fn before_placement(
        &self,
        place: impl FnOnce(Bounds<Pixels>, &ScrollHandle, &mut Window, &mut App) + 'static,
    ) {
        *self.place.borrow_mut() = Some(Box::new(place));
    }
}

struct Entered;

impl Entered {
    fn new(scope: Scope) -> Self {
        SCOPES.with(|scopes| scopes.borrow_mut().push(scope));
        Self
    }
}

impl Drop for Entered {
    fn drop(&mut self) {
        SCOPES.with(|scopes| scopes.borrow_mut().pop());
    }
}

pub(super) struct Follow {
    child: AnyElement,
    scope: Scope,
}

impl Follow {
    pub fn new(child: AnyElement, handle: ScrollHandle) -> Self {
        Self {
            child,
            scope: Scope {
                handle,
                place: Rc::default(),
            },
        }
    }
}

impl Element for Follow {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let _entered = Entered::new(self.scope.clone());
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let place = self.scope.place.borrow_mut().take();
        if let Some(place) = place {
            place(bounds, &self.scope.handle, window, cx);
        }
        self.child.prepaint(window, cx);
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.paint(window, cx);
    }
}
