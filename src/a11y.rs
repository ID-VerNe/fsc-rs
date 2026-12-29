//! Shared Win32 UI Automation (UIA) provider and live-region announcer.
//!
//! Exposes custom-painted GDI windows (main floating panel, preview editor,
//! capture overlays, and delay countdown HUD) as standard UI Automation trees
//! satisfying WCAG 2.2 SC 4.1.2 (Name, Role, Value) and SC 4.1.3 (Status
//! Messages) without replacing GDI rendering or adding child Win32 HWNDs.
//!
//! Architecture:
//! - Each accessible window registers a [`WindowUiaHost`] keyed by its `HWND`.
//! - The host stores a thread-safe `RwLock<TreeSnapshot>` of the window's
//!   logical UIA tree and an action callback (typically posting a Win32 message
//!   back to the window's UI thread so `Invoke` / `Select` / `SetFocus` run on
//!   the same command path as mouse/keyboard input with zero thread-affinity
//!   hazards), and exposes `HasKeyboardFocus` property updates.
//! - COM objects (`RootProvider` and `FragmentProvider`) use `#[repr(C)]`
//!   multi-interface vtable layouts with atomic reference counting.
//! - On `WM_DESTROY`, callers invoke [`disconnect_window`] which marks the host
//!   disconnected, calls `UiaDisconnectProvider` on all cached providers, and
//!   releases the host's owned COM references.

use std::collections::HashMap;
use std::ffi::c_void;
use std::mem;
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant};

use windows_sys::core::{BOOL, BSTR, GUID, HRESULT};
use windows_sys::Win32::Foundation::{
    SysAllocStringLen, SysFreeString, E_NOINTERFACE, E_POINTER, FALSE, HWND, LPARAM, LRESULT,
    POINT, RECT, S_OK, TRUE, WPARAM,
};
use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
use windows_sys::Win32::System::Com::SAFEARRAY;
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress, LoadLibraryA};
use windows_sys::Win32::System::Ole::{
    SafeArrayCreateVector, SafeArrayDestroy, SafeArrayPutElement,
};
use windows_sys::Win32::System::Variant::{
    VARIANT, VARIANT_0, VARIANT_0_0, VARIANT_0_0_0, VT_BOOL, VT_BSTR, VT_EMPTY, VT_I4, VT_UNKNOWN,
};
use windows_sys::Win32::UI::Accessibility::{
    NavigateDirection, NavigateDirection_FirstChild, NavigateDirection_LastChild,
    NavigateDirection_NextSibling, NavigateDirection_Parent, NavigateDirection_PreviousSibling,
    NotificationKind, NotificationKind_Other, NotificationProcessing,
    NotificationProcessing_MostRecent, ProviderOptions, ProviderOptions_ServerSideProvider,
    StructureChangeType, StructureChangeType_ChildrenBulkAdded,
    StructureChangeType_ChildrenBulkRemoved, StructureChangeType_ChildrenInvalidated,
    UIA_AutomationFocusChangedEventId, UIA_AutomationIdPropertyId, UIA_ButtonControlTypeId,
    UIA_ControlTypePropertyId, UIA_HasKeyboardFocusPropertyId, UIA_InvokePatternId,
    UIA_IsContentElementPropertyId, UIA_IsControlElementPropertyId, UIA_IsEnabledPropertyId,
    UIA_IsKeyboardFocusablePropertyId, UIA_IsOffscreenPropertyId, UIA_LiveRegionChangedEventId,
    UIA_LiveSettingPropertyId, UIA_NamePropertyId, UIA_PaneControlTypeId,
    UIA_ProviderDescriptionPropertyId, UIA_SelectionItemPatternId,
    UIA_SelectionItem_ElementSelectedEventId, UIA_SelectionPatternId, UIA_StatusBarControlTypeId,
    UIA_TabControlTypeId, UIA_TabItemControlTypeId, UIA_TextControlTypeId,
    UIA_ToolBarControlTypeId, UIA_WindowControlTypeId, UiaAppendRuntimeId, UiaDisconnectProvider,
    UiaHostProviderFromHwnd, UiaRaiseAutomationEvent, UiaRaiseAutomationPropertyChangedEvent,
    UiaRaiseStructureChangedEvent, UiaRect, UiaReturnRawElementProvider, UiaRootObjectId,
};
use windows_sys::Win32::UI::WindowsAndMessaging::GetWindowRect;

/// `UIA_E_ELEMENTNOTAVAILABLE` (`0x80040201`).
const UIA_E_ELEMENTNOTAVAILABLE: HRESULT = 0x8004_0201_u32 as HRESULT;
/// `UIA_SelectionItemIsSelectedPropertyId` (`30079`).
const UIA_SELECTION_ITEM_IS_SELECTED_PROPERTY_ID: i32 = 30079;

const VARIANT_TRUE: i16 = -1;
const VARIANT_FALSE: i16 = 0;

// --- COM Interface GUIDs (UIAutomationCore.h) ------------------------------

const IID_IUNKNOWN: GUID = GUID::from_u128(0x00000000_0000_0000_c000_000000000046);
const IID_IRAW_ELEMENT_PROVIDER_SIMPLE: GUID =
    GUID::from_u128(0xd6dd68d1_86fd_4332_8666_9abedea2d24c);
const IID_IRAW_ELEMENT_PROVIDER_FRAGMENT: GUID =
    GUID::from_u128(0xf7063da8_8359_439c_9297_bbc5299a7d87);
const IID_IRAW_ELEMENT_PROVIDER_FRAGMENT_ROOT: GUID =
    GUID::from_u128(0x620ce2a5_ab8f_40a9_86cb_de3c75599b58);
const IID_IINVOKE_PROVIDER: GUID = GUID::from_u128(0x54fcb24b_e18e_47a2_b4d3_eccbe77599a2);
const IID_ISELECTION_PROVIDER: GUID = GUID::from_u128(0xfb8b03af_3bdf_48d4_bd36_1a65793be168);
const IID_ISELECTION_ITEM_PROVIDER: GUID = GUID::from_u128(0x2acad808_b2d4_452d_a407_91ff1ad167b2);

// --- Public Tree Model -----------------------------------------------------

/// Stable per-window node identifier. `NodeId::ROOT` (`0`) is always the
/// window root fragment; child fragments use positive IDs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct NodeId(pub i32);

impl NodeId {
    pub const ROOT: Self = Self(0);
}

/// UI Automation control type exposed for a node.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlRole {
    Window,
    Pane,
    #[allow(dead_code)]
    ToolBar,
    Button,
    Tab,
    TabItem,
    StatusBar,
    #[allow(dead_code)]
    Text,
}

impl ControlRole {
    pub const fn control_type_id(self) -> i32 {
        match self {
            Self::Window => UIA_WindowControlTypeId,
            Self::Pane => UIA_PaneControlTypeId,
            Self::ToolBar => UIA_ToolBarControlTypeId,
            Self::Button => UIA_ButtonControlTypeId,
            Self::Tab => UIA_TabControlTypeId,
            Self::TabItem => UIA_TabItemControlTypeId,
            Self::StatusBar => UIA_StatusBarControlTypeId,
            Self::Text => UIA_TextControlTypeId,
        }
    }
}

/// UI Automation `LiveSetting` property value (`Off`, `Polite`, `Assertive`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiveSetting {
    #[allow(dead_code)]
    Off = 0,
    Polite = 1,
    Assertive = 2,
}

/// Selection state for nodes supporting `ISelectionItemProvider`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SelectionItemState {
    pub container: NodeId,
    pub selected: bool,
}

/// Declarative description of one node in a window's UI Automation tree.
#[derive(Clone)]
pub struct NodeInfo {
    pub id: NodeId,
    pub parent: Option<NodeId>,
    pub children: Vec<NodeId>,
    pub role: ControlRole,
    pub name: String,
    pub automation_id: String,
    /// Bounding rectangle in window client coordinates. For `NodeId::ROOT`,
    /// an empty rect falls back to `GetWindowRect(hwnd)`.
    pub rect_client: RECT,
    pub enabled: bool,
    pub offscreen: bool,
    pub live_setting: Option<LiveSetting>,
    pub can_invoke: bool,
    pub selection_container: bool,
    pub selection_item: Option<SelectionItemState>,
}

impl NodeInfo {
    pub fn button(
        id: NodeId,
        parent: NodeId,
        name: impl Into<String>,
        automation_id: impl Into<String>,
        rect_client: RECT,
        enabled: bool,
    ) -> Self {
        Self {
            id,
            parent: Some(parent),
            children: Vec::new(),
            role: ControlRole::Button,
            name: name.into(),
            automation_id: automation_id.into(),
            rect_client,
            enabled,
            offscreen: false,
            live_setting: None,
            can_invoke: true,
            selection_container: false,
            selection_item: None,
        }
    }
}

/// Complete snapshot of one window's UI Automation tree.
#[derive(Clone, Default)]
pub struct TreeSnapshot {
    pub nodes: HashMap<NodeId, NodeInfo>,
    pub focused: Option<NodeId>,
}

impl TreeSnapshot {
    pub fn new(root: NodeInfo) -> Self {
        let mut nodes = HashMap::new();
        nodes.insert(root.id, root);
        Self {
            nodes,
            focused: None,
        }
    }

    pub fn insert(&mut self, node: NodeInfo) {
        self.nodes.insert(node.id, node);
    }

    pub fn node(&self, id: NodeId) -> Option<&NodeInfo> {
        self.nodes.get(&id)
    }

    /// Build a simple single-root snapshot for overlays and HUD windows that
    /// expose a localized window name and live-region announcements.
    pub fn live_window(
        name: impl Into<String>,
        automation_id: impl Into<String>,
        role: ControlRole,
        live_setting: LiveSetting,
    ) -> Self {
        Self::new(NodeInfo {
            id: NodeId::ROOT,
            parent: None,
            children: Vec::new(),
            role,
            name: name.into(),
            automation_id: automation_id.into(),
            rect_client: RECT::default(),
            enabled: true,
            offscreen: false,
            live_setting: Some(live_setting),
            can_invoke: false,
            selection_container: false,
            selection_item: None,
        })
    }

    /// Deepest non-offscreen child node whose client rectangle contains `(cx, cy)`.
    pub fn hit_test_client(&self, cx: i32, cy: i32) -> Option<NodeId> {
        self.hit_test_subtree(NodeId::ROOT, cx, cy)
    }

    fn hit_test_subtree(&self, id: NodeId, cx: i32, cy: i32) -> Option<NodeId> {
        let node = self.nodes.get(&id)?;
        // Traverse children in reverse paint order so later siblings (such as a
        // tab's close button overlaid on the tab) win over earlier ones.
        for &child_id in node.children.iter().rev() {
            if let Some(hit) = self.hit_test_subtree(child_id, cx, cy) {
                return Some(hit);
            }
        }
        if id == NodeId::ROOT {
            return None;
        }
        let r = node.rect_client;
        if !node.offscreen && cx >= r.left && cx < r.right && cy >= r.top && cy < r.bottom {
            Some(id)
        } else {
            None
        }
    }

    /// Resolve a sibling or child navigation target from `id`.
    pub fn navigate(&self, id: NodeId, dir: NavigateDirection) -> Option<NodeId> {
        let node = self.nodes.get(&id)?;
        match dir {
            d if d == NavigateDirection_Parent => node.parent,
            d if d == NavigateDirection_FirstChild => node.children.first().copied(),
            d if d == NavigateDirection_LastChild => node.children.last().copied(),
            d if d == NavigateDirection_NextSibling => {
                let parent = self.nodes.get(&node.parent?)?;
                let pos = parent.children.iter().position(|&c| c == id)?;
                parent.children.get(pos + 1).copied()
            }
            d if d == NavigateDirection_PreviousSibling => {
                let parent = self.nodes.get(&node.parent?)?;
                let pos = parent.children.iter().position(|&c| c == id)?;
                pos.checked_sub(1)
                    .and_then(|prev| parent.children.get(prev).copied())
            }
            _ => None,
        }
    }

    /// Return all selected `NodeId`s belonging to `container`.
    pub fn selected_items(&self, container: NodeId) -> Vec<NodeId> {
        let Some(parent) = self.nodes.get(&container) else {
            return Vec::new();
        };
        parent
            .children
            .iter()
            .copied()
            .filter(|&cid| {
                self.nodes
                    .get(&cid)
                    .and_then(|n| n.selection_item)
                    .is_some_and(|s| s.container == container && s.selected)
            })
            .collect()
    }
}

/// Action requested by an assistive technology through UIA patterns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum A11yAction {
    Invoke(NodeId),
    Select(NodeId),
    SetFocus(NodeId),
}

pub type ActionCallback = Arc<dyn Fn(A11yAction) + Send + Sync>;

// --- Throttled Live Announcer ----------------------------------------------

/// Debounces rapid status announcements (such as mouse-move dimension or color
/// updates in capture overlays) so screen reader speech queues do not lag.
#[derive(Debug)]
pub struct ThrottledAnnouncer {
    min_interval: Duration,
    last_sent: Option<Instant>,
    last_text: String,
    /// Parent window for live notifications supplied via [`Self::attach`].
    hwnd: HWND,
}

impl ThrottledAnnouncer {
    pub fn new(min_interval: Duration) -> Self {
        Self {
            min_interval,
            last_sent: None,
            last_text: String::new(),
            hwnd: ptr::null_mut(),
        }
    }

    pub fn default_overlay() -> Self {
        Self::new(Duration::from_millis(200))
    }

    /// Returns `true` when `text` should be announced at `now`.
    pub fn should_announce(&mut self, text: &str, now: Instant) -> bool {
        if text.is_empty() || text == self.last_text {
            return false;
        }
        if let Some(prev) = self.last_sent {
            if now.saturating_duration_since(prev) < self.min_interval {
                return false;
            }
        }
        self.last_sent = Some(now);
        self.last_text.clear();
        self.last_text.push_str(text);
        true
    }

    /// Announce `text` on `hwnd` if the throttle window and deduplication allow it.
    pub fn announce_if_ready(&mut self, hwnd: HWND, text: &str, activity_id: &str) {
        if hwnd.is_null() {
            return;
        }
        if self.should_announce(text, Instant::now()) {
            announce_on_window(hwnd, text, NotificationProcessing_MostRecent, activity_id);
        }
    }

    /// Attach this announcer to the live window used by the compatibility
    /// helpers below (`announce` / `announce_immediate`).
    pub fn attach(&mut self, hwnd: HWND) {
        self.hwnd = hwnd;
    }

    /// Detach from the window on `WM_DESTROY` so no notification targets a
    /// destroyed HWND; the throttle history is reset for the next session.
    pub fn detach(&mut self) {
        self.hwnd = ptr::null_mut();
        self.last_sent = None;
        self.last_text.clear();
    }

    /// Throttled announcement on the attached window.
    pub fn announce(&mut self, text: &str) {
        self.announce_if_ready(self.hwnd, text, "capture.live");
    }

    /// Immediate announcement, bypassing the throttle window (deduplicating
    /// against the same text still applies).
    pub fn announce_immediate(&mut self, text: &str) {
        if text.is_empty() || text == self.last_text {
            return;
        }
        self.last_sent = Some(Instant::now());
        self.last_text.clear();
        self.last_text.push_str(text);
        if !self.hwnd.is_null() {
            announce_on_window(
                self.hwnd,
                text,
                NotificationProcessing_MostRecent,
                "capture.live",
            );
        }
    }
}

// --- Window Host Registry --------------------------------------------------

struct CachedProviders {
    disconnected: bool,
    root: *mut RootProvider,
    children: HashMap<NodeId, *mut FragmentProvider>,
}

// Safety: RootProvider and FragmentProvider are heap-allocated COM objects with
// atomic reference counting and thread-safe RwLock state.
unsafe impl Send for CachedProviders {}

/// RAII guard holding one COM reference (`AddRef`) to a cached [`RootProvider`].
/// Releases the reference automatically on drop unless transferred via
/// [`Self::into_root_vtbl_ptr`].
struct OwnedRootPtr(*mut RootProvider);

impl OwnedRootPtr {
    fn as_simple_ptr(&self) -> *mut c_void {
        self.0 as *mut c_void
    }

    fn into_root_vtbl_ptr(self) -> *mut c_void {
        let ptr = unsafe { ptr::addr_of!((*self.0).root_vtbl) as *mut c_void };
        mem::forget(self);
        ptr
    }
}

impl Drop for OwnedRootPtr {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                RootProvider::release_raw(self.0);
            }
        }
    }
}

/// RAII guard holding one COM reference (`AddRef`) to a cached
/// `IRawElementProviderSimple` (`RootProvider` or `FragmentProvider`).
enum OwnedSimplePtr {
    Root(*mut RootProvider),
    Fragment(*mut FragmentProvider),
}

impl OwnedSimplePtr {
    fn as_raw(&self) -> *mut c_void {
        match *self {
            Self::Root(p) => p as *mut c_void,
            Self::Fragment(p) => p as *mut c_void,
        }
    }

    fn into_raw(self) -> *mut c_void {
        let ptr = self.as_raw();
        mem::forget(self);
        ptr
    }
}

impl Drop for OwnedSimplePtr {
    fn drop(&mut self) {
        unsafe {
            match *self {
                Self::Root(p) if !p.is_null() => {
                    RootProvider::release_raw(p);
                }
                Self::Fragment(p) if !p.is_null() => {
                    FragmentProvider::release_raw(p);
                }
                _ => {}
            }
        }
    }
}

struct WindowUiaHost {
    hwnd: usize,
    disconnected: AtomicBool,
    snapshot: RwLock<TreeSnapshot>,
    on_action: ActionCallback,
    providers: Mutex<CachedProviders>,
}

impl WindowUiaHost {
    fn hwnd(&self) -> HWND {
        self.hwnd as HWND
    }

    fn is_disconnected(&self) -> bool {
        self.disconnected.load(Ordering::Acquire)
    }

    /// Look up (or lazily create) the cached root provider and increment its
    /// COM reference count while still holding `self.providers`. Returns `None`
    /// once [`Self::disconnect`] has run so callers never observe a freed or
    /// post-teardown provider.
    fn get_or_create_root_addref(self: &Arc<Self>) -> Option<OwnedRootPtr> {
        let mut guard = self.providers.lock().unwrap_or_else(|e| e.into_inner());
        if guard.disconnected {
            return None;
        }
        if guard.root.is_null() {
            guard.root = RootProvider::new(Arc::clone(self));
        }
        let root = guard.root;
        unsafe {
            RootProvider::add_ref_raw(root);
        }
        Some(OwnedRootPtr(root))
    }

    /// Look up (or lazily create) the cached `IRawElementProviderSimple` for
    /// `id` and hold a balanced RAII COM reference acquired under
    /// `self.providers`.
    fn simple_ptr_owned(self: &Arc<Self>, id: NodeId) -> Option<OwnedSimplePtr> {
        let mut guard = self.providers.lock().unwrap_or_else(|e| e.into_inner());
        if guard.disconnected {
            return None;
        }
        if id == NodeId::ROOT {
            if guard.root.is_null() {
                guard.root = RootProvider::new(Arc::clone(self));
            }
            let root = guard.root;
            unsafe {
                RootProvider::add_ref_raw(root);
            }
            Some(OwnedSimplePtr::Root(root))
        } else {
            let child = *guard
                .children
                .entry(id)
                .or_insert_with(|| FragmentProvider::new(Arc::clone(self), id));
            unsafe {
                FragmentProvider::add_ref_raw(child);
            }
            Some(OwnedSimplePtr::Fragment(child))
        }
    }

    /// Look up (or lazily create) `id` and return an `AddRef`'d
    /// `IRawElementProviderFragment` out-parameter pointer for COM callers.
    fn fragment_ptr_addref(self: &Arc<Self>, id: NodeId) -> Option<*mut c_void> {
        let mut guard = self.providers.lock().unwrap_or_else(|e| e.into_inner());
        if guard.disconnected {
            return None;
        }
        if id == NodeId::ROOT {
            if guard.root.is_null() {
                guard.root = RootProvider::new(Arc::clone(self));
            }
            let root = guard.root;
            unsafe {
                RootProvider::add_ref_raw(root);
                Some(ptr::addr_of!((*root).fragment_vtbl) as *mut c_void)
            }
        } else {
            let child = *guard
                .children
                .entry(id)
                .or_insert_with(|| FragmentProvider::new(Arc::clone(self), id));
            unsafe {
                FragmentProvider::add_ref_raw(child);
                Some(ptr::addr_of!((*child).fragment_vtbl) as *mut c_void)
            }
        }
    }

    /// Look up (or lazily create) `id` and return an `AddRef`'d
    /// `IRawElementProviderSimple` out-parameter pointer for COM callers.
    fn simple_ptr_addref(self: &Arc<Self>, id: NodeId) -> Option<*mut c_void> {
        self.simple_ptr_owned(id).map(OwnedSimplePtr::into_raw)
    }

    fn disconnect(&self) {
        self.disconnected.store(true, Ordering::Release);
        let (root, children) = {
            let mut guard = self.providers.lock().unwrap_or_else(|e| e.into_inner());
            guard.disconnected = true;
            let root = guard.root;
            guard.root = ptr::null_mut();
            let children: Vec<*mut FragmentProvider> =
                guard.children.drain().map(|(_, p)| p).collect();
            (root, children)
        };
        // Release `self.providers` before disconnecting/releasing COM objects so
        // any re-entrant UIA callback during teardown cannot deadlock on the mutex.
        unsafe {
            for child in children {
                if !child.is_null() {
                    let _ = UiaDisconnectProvider(child as *mut c_void);
                    FragmentProvider::release_raw(child);
                }
            }
            if !root.is_null() {
                let _ = UiaDisconnectProvider(root as *mut c_void);
                RootProvider::release_raw(root);
            }
        }
    }
}

static REGISTRY: OnceLock<Mutex<HashMap<usize, Arc<WindowUiaHost>>>> = OnceLock::new();

fn registry() -> &'static Mutex<HashMap<usize, Arc<WindowUiaHost>>> {
    REGISTRY.get_or_init(|| Mutex::new(HashMap::new()))
}

fn noop_action() -> ActionCallback {
    Arc::new(|_| {})
}

/// Register (or replace) the UI Automation tree host for `hwnd`.
pub fn register_window(hwnd: HWND, snapshot: TreeSnapshot, on_action: Option<ActionCallback>) {
    if hwnd.is_null() {
        return;
    }
    let key = hwnd as usize;
    let mut reg = registry().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(existing) = reg.get(&key) {
        if let Ok(mut snap) = existing.snapshot.write() {
            *snap = snapshot;
        }
        return;
    }
    let host = Arc::new(WindowUiaHost {
        hwnd: key,
        disconnected: AtomicBool::new(false),
        snapshot: RwLock::new(snapshot),
        on_action: on_action.unwrap_or_else(noop_action),
        providers: Mutex::new(CachedProviders {
            disconnected: false,
            root: ptr::null_mut(),
            children: HashMap::new(),
        }),
    });
    reg.insert(key, host);
}

/// Convenience helper for custom overlay/HUD windows that only need a root
/// UIA pane/window node with a `LiveSetting` for screen-reader announcements.
pub fn register_live_window(
    hwnd: HWND,
    name: impl Into<String>,
    automation_id: impl Into<String>,
    live_setting: LiveSetting,
) {
    let root = NodeInfo {
        id: NodeId::ROOT,
        parent: None,
        children: Vec::new(),
        role: ControlRole::Window,
        name: name.into(),
        automation_id: automation_id.into(),
        rect_client: RECT::default(),
        enabled: true,
        offscreen: false,
        live_setting: Some(live_setting),
        can_invoke: false,
        selection_container: false,
        selection_item: None,
    };
    register_window(hwnd, TreeSnapshot::new(root), None);
}

/// Pure focus-transition diff: returns `Some((old, new))` only when focus
/// actually changed, suppressing redundant UIA events during `WM_GETOBJECT`
/// or `WM_SIZE` refreshes.
pub const fn focus_transition(
    old: Option<NodeId>,
    new: Option<NodeId>,
) -> Option<(Option<NodeId>, Option<NodeId>)> {
    match (old, new) {
        (Some(a), Some(b)) if a.0 == b.0 => None,
        (None, None) => None,
        _ => Some((old, new)),
    }
}

/// Emit `UIA_HasKeyboardFocusPropertyId` property-changed events and
/// `UIA_AutomationFocusChangedEventId` for a focus transition.
///
/// Caller MUST release `host.snapshot` locks before calling this function so
/// synchronous re-entrant UIA callbacks cannot deadlock on the `RwLock`.
fn emit_focus_transition(
    host: &Arc<WindowUiaHost>,
    old_focused: Option<NodeId>,
    new_focused: Option<NodeId>,
) {
    if host.is_disconnected() {
        return;
    }
    if let Some(prev) = old_focused {
        if let Some(provider_guard) = host.simple_ptr_owned(prev) {
            unsafe {
                let _ = UiaRaiseAutomationPropertyChangedEvent(
                    provider_guard.as_raw(),
                    UIA_HasKeyboardFocusPropertyId,
                    variant_bool(true),
                    variant_bool(false),
                );
            }
        }
    }
    if let Some(next) = new_focused {
        if let Some(provider_guard) = host.simple_ptr_owned(next) {
            let raw = provider_guard.as_raw();
            unsafe {
                let _ = UiaRaiseAutomationPropertyChangedEvent(
                    raw,
                    UIA_HasKeyboardFocusPropertyId,
                    variant_bool(false),
                    variant_bool(true),
                );
                let _ = UiaRaiseAutomationEvent(raw, UIA_AutomationFocusChangedEventId);
            }
        }
    }
}

/// Update the snapshot for an already-registered window and emit UIA focus
/// events if `snapshot.focused` changed.
pub fn update_snapshot(hwnd: HWND, snapshot: TreeSnapshot) {
    if hwnd.is_null() {
        return;
    }
    let host = {
        let reg = registry().lock().unwrap_or_else(|e| e.into_inner());
        reg.get(&(hwnd as usize)).cloned()
    };
    if let Some(host) = host {
        let transition = {
            let Ok(mut snap) = host.snapshot.write() else {
                return;
            };
            let old_focused = snap.focused;
            let new_focused = snapshot.focused;
            *snap = snapshot;
            focus_transition(old_focused, new_focused)
        };
        if let Some((old_focused, new_focused)) = transition {
            emit_focus_transition(&host, old_focused, new_focused);
        }
    } else {
        register_window(hwnd, snapshot, None);
    }
}

/// Lightweight focus-only update for an already-registered window. Updates
/// `TreeSnapshot.focused` and emits UIA focus events only when focus changes.
pub fn set_focused_node(hwnd: HWND, focused: Option<NodeId>) {
    if hwnd.is_null() {
        return;
    }
    let host = {
        let reg = registry().lock().unwrap_or_else(|e| e.into_inner());
        reg.get(&(hwnd as usize)).cloned()
    };
    let Some(host) = host else {
        return;
    };
    let transition = {
        let Ok(mut snap) = host.snapshot.write() else {
            return;
        };
        let old_focused = snap.focused;
        snap.focused = focused;
        focus_transition(old_focused, focused)
    };
    if let Some((old_focused, new_focused)) = transition {
        emit_focus_transition(&host, old_focused, new_focused);
    }
}

/// Handle `WM_GETOBJECT`. Returns `Some(lresult)` when `lParam == UiaRootObjectId`
/// and `hwnd` is registered; otherwise `None` so the caller delegates to `DefWindowProc`.
pub unsafe fn handle_wm_getobject(hwnd: HWND, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
    if lp as i32 != UiaRootObjectId || hwnd.is_null() {
        return None;
    }
    let host = {
        let reg = registry().lock().unwrap_or_else(|e| e.into_inner());
        reg.get(&(hwnd as usize)).cloned()
    }?;
    let root = host.get_or_create_root_addref()?;
    Some(UiaReturnRawElementProvider(
        hwnd,
        wp,
        lp,
        root.as_simple_ptr(),
    ))
}

/// Disconnect and release all UI Automation providers associated with `hwnd`.
/// Must be called during `WM_DESTROY` to prevent dangling COM references.
pub fn disconnect_window(hwnd: HWND) {
    if hwnd.is_null() {
        return;
    }
    let host = {
        let mut reg = registry().lock().unwrap_or_else(|e| e.into_inner());
        reg.remove(&(hwnd as usize))
    };
    if let Some(host) = host {
        host.disconnect();
    }
}

// --- UIA Events & Live Announcements ---------------------------------------

type UiaRaiseNotificationEventFn = unsafe extern "system" fn(
    provider: *mut c_void,
    notification_kind: NotificationKind,
    notification_processing: NotificationProcessing,
    display_string: BSTR,
    activity_id: BSTR,
) -> HRESULT;

fn load_raise_notification_event() -> Option<UiaRaiseNotificationEventFn> {
    static FN_PTR: OnceLock<Option<UiaRaiseNotificationEventFn>> = OnceLock::new();
    *FN_PTR.get_or_init(|| unsafe {
        let dll = b"uiautomationcore.dll\0";
        let mut hmod = GetModuleHandleA(dll.as_ptr());
        if hmod.is_null() {
            hmod = LoadLibraryA(dll.as_ptr());
        }
        if hmod.is_null() {
            return None;
        }
        let proc = GetProcAddress(hmod, c"UiaRaiseNotificationEvent".as_ptr().cast());
        proc.map(|f| mem::transmute::<_, UiaRaiseNotificationEventFn>(f))
    })
}

/// Announce a live status message on `hwnd` without moving keyboard focus.
/// Uses `UiaRaiseNotificationEvent` when available and falls back to
/// `UiaRaiseAutomationEvent(..., UIA_LiveRegionChangedEventId)`.
pub fn announce_on_window(
    hwnd: HWND,
    text: &str,
    processing: NotificationProcessing,
    activity_id: &str,
) {
    if hwnd.is_null() || text.is_empty() {
        return;
    }
    let host = {
        let reg = registry().lock().unwrap_or_else(|e| e.into_inner());
        reg.get(&(hwnd as usize)).cloned()
    };
    let Some(host) = host else {
        return;
    };
    let Some(provider_guard) = host.get_or_create_root_addref() else {
        return;
    };
    let provider = provider_guard.as_simple_ptr();
    unsafe {
        if let Some(raise_notif) = load_raise_notification_event() {
            let bstr_text = alloc_bstr(text);
            let bstr_act = alloc_bstr(activity_id);
            let hr = raise_notif(
                provider,
                NotificationKind_Other,
                processing,
                bstr_text,
                bstr_act,
            );
            free_bstr(bstr_text);
            free_bstr(bstr_act);
            if hr >= 0 {
                return;
            }
        }
        let _ = UiaRaiseAutomationEvent(provider, UIA_LiveRegionChangedEventId);
    }
}

/// Raise a UIA structure-changed event on `parent_id` (e.g. tab added/removed
/// or icon-tier resize).
pub fn raise_structure_changed(hwnd: HWND, parent_id: NodeId, change_type: StructureChangeType) {
    if hwnd.is_null() {
        return;
    }
    let host = {
        let reg = registry().lock().unwrap_or_else(|e| e.into_inner());
        reg.get(&(hwnd as usize)).cloned()
    };
    let Some(host) = host else {
        return;
    };
    let Some(provider_guard) = host.simple_ptr_owned(parent_id) else {
        return;
    };
    let provider = provider_guard.as_raw();
    let mut rid = [
        UiaAppendRuntimeId as i32,
        (hwnd as usize & 0x7FFF_FFFF) as i32,
        parent_id.0,
    ];
    unsafe {
        let _ = UiaRaiseStructureChangedEvent(
            provider,
            change_type,
            rid.as_mut_ptr(),
            rid.len() as i32,
        );
    }
}

pub fn notify_children_invalidated(hwnd: HWND, parent_id: NodeId) {
    raise_structure_changed(hwnd, parent_id, StructureChangeType_ChildrenInvalidated);
}

pub fn notify_children_added(hwnd: HWND, parent_id: NodeId) {
    raise_structure_changed(hwnd, parent_id, StructureChangeType_ChildrenBulkAdded);
}

pub fn notify_children_removed(hwnd: HWND, parent_id: NodeId) {
    raise_structure_changed(hwnd, parent_id, StructureChangeType_ChildrenBulkRemoved);
}

/// Raise UIA selection events when a `TabItem` becomes selected.
pub fn raise_selection_event(hwnd: HWND, item_id: NodeId) {
    if hwnd.is_null() {
        return;
    }
    let host = {
        let reg = registry().lock().unwrap_or_else(|e| e.into_inner());
        reg.get(&(hwnd as usize)).cloned()
    };
    let Some(host) = host else {
        return;
    };
    let Some(provider_guard) = host.simple_ptr_owned(item_id) else {
        return;
    };
    let provider = provider_guard.as_raw();
    unsafe {
        let _ = UiaRaiseAutomationEvent(provider, UIA_SelectionItem_ElementSelectedEventId);
        let old_v = variant_bool(false);
        let new_v = variant_bool(true);
        let _ = UiaRaiseAutomationPropertyChangedEvent(
            provider,
            UIA_SELECTION_ITEM_IS_SELECTED_PROPERTY_ID,
            old_v,
            new_v,
        );
    }
}

/// Raise a UIA `Name` property-changed event (for status bars or dynamic labels).
pub fn raise_name_changed(hwnd: HWND, node_id: NodeId, old_name: &str, new_name: &str) {
    if hwnd.is_null() || old_name == new_name {
        return;
    }
    let host = {
        let reg = registry().lock().unwrap_or_else(|e| e.into_inner());
        reg.get(&(hwnd as usize)).cloned()
    };
    let Some(host) = host else {
        return;
    };
    let Some(provider_guard) = host.simple_ptr_owned(node_id) else {
        return;
    };
    let provider = provider_guard.as_raw();
    unsafe {
        let old_bstr = alloc_bstr(old_name);
        let new_bstr = alloc_bstr(new_name);
        let old_v = variant_bstr_raw(old_bstr);
        let new_v = variant_bstr_raw(new_bstr);
        let _ = UiaRaiseAutomationPropertyChangedEvent(provider, UIA_NamePropertyId, old_v, new_v);
        free_bstr(old_bstr);
        free_bstr(new_bstr);
    }
}

// --- Helper Utilities (BSTR, VARIANT, SAFEARRAY, Rects) --------------------

unsafe fn alloc_bstr(s: &str) -> BSTR {
    let utf16: Vec<u16> = s.encode_utf16().collect();
    SysAllocStringLen(utf16.as_ptr(), utf16.len() as u32)
}

unsafe fn free_bstr(b: BSTR) {
    if !b.is_null() {
        SysFreeString(b);
    }
}

fn variant_empty() -> VARIANT {
    VARIANT {
        Anonymous: VARIANT_0 {
            Anonymous: VARIANT_0_0 {
                vt: VT_EMPTY,
                wReserved1: 0,
                wReserved2: 0,
                wReserved3: 0,
                Anonymous: VARIANT_0_0_0 { llVal: 0 },
            },
        },
    }
}

fn variant_i4(v: i32) -> VARIANT {
    VARIANT {
        Anonymous: VARIANT_0 {
            Anonymous: VARIANT_0_0 {
                vt: VT_I4,
                wReserved1: 0,
                wReserved2: 0,
                wReserved3: 0,
                Anonymous: VARIANT_0_0_0 { lVal: v },
            },
        },
    }
}

fn variant_bool(v: bool) -> VARIANT {
    VARIANT {
        Anonymous: VARIANT_0 {
            Anonymous: VARIANT_0_0 {
                vt: VT_BOOL,
                wReserved1: 0,
                wReserved2: 0,
                wReserved3: 0,
                Anonymous: VARIANT_0_0_0 {
                    boolVal: if v { VARIANT_TRUE } else { VARIANT_FALSE },
                },
            },
        },
    }
}

fn variant_bstr_raw(b: BSTR) -> VARIANT {
    VARIANT {
        Anonymous: VARIANT_0 {
            Anonymous: VARIANT_0_0 {
                vt: VT_BSTR,
                wReserved1: 0,
                wReserved2: 0,
                wReserved3: 0,
                Anonymous: VARIANT_0_0_0 { bstrVal: b },
            },
        },
    }
}

unsafe fn variant_bstr(s: &str) -> VARIANT {
    variant_bstr_raw(alloc_bstr(s))
}

fn client_rect_to_screen(hwnd: HWND, rc: RECT, is_root: bool) -> UiaRect {
    if is_root && rc.right <= rc.left && rc.bottom <= rc.top && !hwnd.is_null() {
        let mut wr = RECT::default();
        if unsafe { GetWindowRect(hwnd, &mut wr) } != 0 {
            return UiaRect {
                left: wr.left as f64,
                top: wr.top as f64,
                width: (wr.right - wr.left).max(0) as f64,
                height: (wr.bottom - wr.top).max(0) as f64,
            };
        }
    }
    let mut tl = POINT {
        x: rc.left,
        y: rc.top,
    };
    let mut br = POINT {
        x: rc.right,
        y: rc.bottom,
    };
    if !hwnd.is_null() {
        unsafe {
            ClientToScreen(hwnd, &mut tl);
            ClientToScreen(hwnd, &mut br);
        }
    }
    UiaRect {
        left: tl.x as f64,
        top: tl.y as f64,
        width: (br.x - tl.x).max(0) as f64,
        height: (br.y - tl.y).max(0) as f64,
    }
}

fn screen_to_client_point(hwnd: HWND, x: f64, y: f64) -> (i32, i32) {
    let mut pt = POINT {
        x: x.round() as i32,
        y: y.round() as i32,
    };
    if !hwnd.is_null() {
        let mut origin = POINT { x: 0, y: 0 };
        unsafe {
            ClientToScreen(hwnd, &mut origin);
        }
        pt.x -= origin.x;
        pt.y -= origin.y;
    }
    (pt.x, pt.y)
}

unsafe fn fill_node_property(
    node: &NodeInfo,
    is_focused: bool,
    property_id: i32,
    p_ret: *mut VARIANT,
) -> HRESULT {
    if p_ret.is_null() {
        return E_POINTER;
    }
    *p_ret = variant_empty();
    match property_id {
        id if id == UIA_ControlTypePropertyId => {
            *p_ret = variant_i4(node.role.control_type_id());
        }
        id if id == UIA_NamePropertyId => {
            if !node.name.is_empty() {
                *p_ret = variant_bstr(&node.name);
            }
        }
        id if id == UIA_AutomationIdPropertyId => {
            if !node.automation_id.is_empty() {
                *p_ret = variant_bstr(&node.automation_id);
            }
        }
        id if id == UIA_IsEnabledPropertyId => {
            *p_ret = variant_bool(node.enabled);
        }
        id if id == UIA_IsOffscreenPropertyId => {
            *p_ret = variant_bool(node.offscreen);
        }
        id if id == UIA_IsControlElementPropertyId => {
            *p_ret = variant_bool(true);
        }
        id if id == UIA_IsContentElementPropertyId => {
            let is_content = !matches!(node.role, ControlRole::ToolBar);
            *p_ret = variant_bool(is_content);
        }
        id if id == UIA_IsKeyboardFocusablePropertyId => {
            let focusable = node.enabled
                && (matches!(
                    node.role,
                    ControlRole::Button | ControlRole::TabItem | ControlRole::Pane
                ) || (node.id == NodeId::ROOT && is_focused));
            *p_ret = variant_bool(focusable);
        }
        id if id == UIA_HasKeyboardFocusPropertyId => {
            *p_ret = variant_bool(is_focused);
        }
        id if id == UIA_LiveSettingPropertyId => {
            if let Some(ls) = node.live_setting {
                *p_ret = variant_i4(ls as i32);
            }
        }
        id if id == UIA_ProviderDescriptionPropertyId && node.id == NodeId::ROOT => {
            *p_ret = variant_bstr("fsc-rs Win32 UI Automation Provider");
        }
        _ => {}
    }
    S_OK
}

fn guid_eq(a: &GUID, b: &GUID) -> bool {
    a.data1 == b.data1 && a.data2 == b.data2 && a.data3 == b.data3 && a.data4 == b.data4
}

// --- COM Vtable Definitions ------------------------------------------------

#[repr(C)]
struct IRawElementProviderSimpleVtbl {
    query_interface:
        unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    get_provider_options: unsafe extern "system" fn(*mut c_void, *mut ProviderOptions) -> HRESULT,
    get_pattern_provider: unsafe extern "system" fn(*mut c_void, i32, *mut *mut c_void) -> HRESULT,
    get_property_value: unsafe extern "system" fn(*mut c_void, i32, *mut VARIANT) -> HRESULT,
    get_host_raw_element_provider:
        unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT,
}

#[repr(C)]
struct IRawElementProviderFragmentVtbl {
    query_interface:
        unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    navigate:
        unsafe extern "system" fn(*mut c_void, NavigateDirection, *mut *mut c_void) -> HRESULT,
    get_runtime_id: unsafe extern "system" fn(*mut c_void, *mut *mut SAFEARRAY) -> HRESULT,
    get_bounding_rectangle: unsafe extern "system" fn(*mut c_void, *mut UiaRect) -> HRESULT,
    get_embedded_fragment_roots:
        unsafe extern "system" fn(*mut c_void, *mut *mut SAFEARRAY) -> HRESULT,
    set_focus: unsafe extern "system" fn(*mut c_void) -> HRESULT,
    get_fragment_root: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT,
}

#[repr(C)]
struct IRawElementProviderFragmentRootVtbl {
    query_interface:
        unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    element_provider_from_point:
        unsafe extern "system" fn(*mut c_void, f64, f64, *mut *mut c_void) -> HRESULT,
    get_focus: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT,
}

#[repr(C)]
struct IInvokeProviderVtbl {
    query_interface:
        unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    invoke: unsafe extern "system" fn(*mut c_void) -> HRESULT,
}

#[repr(C)]
struct ISelectionProviderVtbl {
    query_interface:
        unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    get_selection: unsafe extern "system" fn(*mut c_void, *mut *mut SAFEARRAY) -> HRESULT,
    get_can_select_multiple: unsafe extern "system" fn(*mut c_void, *mut BOOL) -> HRESULT,
    get_is_selection_required: unsafe extern "system" fn(*mut c_void, *mut BOOL) -> HRESULT,
}

#[repr(C)]
struct ISelectionItemProviderVtbl {
    query_interface:
        unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    select: unsafe extern "system" fn(*mut c_void) -> HRESULT,
    add_to_selection: unsafe extern "system" fn(*mut c_void) -> HRESULT,
    remove_from_selection: unsafe extern "system" fn(*mut c_void) -> HRESULT,
    get_is_selected: unsafe extern "system" fn(*mut c_void, *mut BOOL) -> HRESULT,
    get_selection_container: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT,
}

// --- RootProvider COM Object -----------------------------------------------

#[repr(C)]
struct RootProvider {
    simple_vtbl: *const IRawElementProviderSimpleVtbl,
    fragment_vtbl: *const IRawElementProviderFragmentVtbl,
    root_vtbl: *const IRawElementProviderFragmentRootVtbl,
    ref_count: AtomicU32,
    host: Arc<WindowUiaHost>,
}

impl RootProvider {
    fn new(host: Arc<WindowUiaHost>) -> *mut Self {
        Box::into_raw(Box::new(Self {
            simple_vtbl: &ROOT_SIMPLE_VTBL,
            fragment_vtbl: &ROOT_FRAGMENT_VTBL,
            root_vtbl: &ROOT_FRAGMENT_ROOT_VTBL,
            ref_count: AtomicU32::new(1),
            host,
        }))
    }

    unsafe fn from_simple(this: *mut c_void) -> *mut Self {
        this as *mut Self
    }

    unsafe fn from_fragment(this: *mut c_void) -> *mut Self {
        (this as *mut u8).sub(mem::offset_of!(Self, fragment_vtbl)) as *mut Self
    }

    unsafe fn from_root(this: *mut c_void) -> *mut Self {
        (this as *mut u8).sub(mem::offset_of!(Self, root_vtbl)) as *mut Self
    }

    unsafe fn add_ref_raw(this: *mut Self) -> u32 {
        (&*this).ref_count.fetch_add(1, Ordering::Relaxed) + 1
    }

    unsafe fn release_raw(this: *mut Self) -> u32 {
        let prev = (&*this).ref_count.fetch_sub(1, Ordering::Release);
        if prev == 1 {
            std::sync::atomic::fence(Ordering::Acquire);
            drop(Box::from_raw(this));
            0
        } else {
            prev - 1
        }
    }

    unsafe fn qi_raw(this: *mut Self, riid: *const GUID, ppv: *mut *mut c_void) -> HRESULT {
        if ppv.is_null() {
            return E_POINTER;
        }
        *ppv = ptr::null_mut();
        if riid.is_null() {
            return E_POINTER;
        }
        let iid = &*riid;
        if guid_eq(iid, &IID_IUNKNOWN) || guid_eq(iid, &IID_IRAW_ELEMENT_PROVIDER_SIMPLE) {
            Self::add_ref_raw(this);
            *ppv = ptr::addr_of!((*this).simple_vtbl) as *mut c_void;
            S_OK
        } else if guid_eq(iid, &IID_IRAW_ELEMENT_PROVIDER_FRAGMENT) {
            Self::add_ref_raw(this);
            *ppv = ptr::addr_of!((*this).fragment_vtbl) as *mut c_void;
            S_OK
        } else if guid_eq(iid, &IID_IRAW_ELEMENT_PROVIDER_FRAGMENT_ROOT) {
            Self::add_ref_raw(this);
            *ppv = ptr::addr_of!((*this).root_vtbl) as *mut c_void;
            S_OK
        } else {
            E_NOINTERFACE
        }
    }
}

unsafe extern "system" fn root_simple_qi(
    this: *mut c_void,
    riid: *const GUID,
    ppv: *mut *mut c_void,
) -> HRESULT {
    RootProvider::qi_raw(RootProvider::from_simple(this), riid, ppv)
}
unsafe extern "system" fn root_simple_addref(this: *mut c_void) -> u32 {
    RootProvider::add_ref_raw(RootProvider::from_simple(this))
}
unsafe extern "system" fn root_simple_release(this: *mut c_void) -> u32 {
    RootProvider::release_raw(RootProvider::from_simple(this))
}

unsafe extern "system" fn root_get_provider_options(
    _this: *mut c_void,
    p_ret: *mut ProviderOptions,
) -> HRESULT {
    if p_ret.is_null() {
        return E_POINTER;
    }
    *p_ret = ProviderOptions_ServerSideProvider;
    S_OK
}

unsafe extern "system" fn root_get_pattern_provider(
    _this: *mut c_void,
    _pattern_id: i32,
    p_ret: *mut *mut c_void,
) -> HRESULT {
    if p_ret.is_null() {
        return E_POINTER;
    }
    *p_ret = ptr::null_mut();
    S_OK
}

unsafe extern "system" fn root_get_property_value(
    this: *mut c_void,
    property_id: i32,
    p_ret: *mut VARIANT,
) -> HRESULT {
    let base = &*RootProvider::from_simple(this);
    if base.host.is_disconnected() {
        return UIA_E_ELEMENTNOTAVAILABLE;
    }
    let Ok(snap) = base.host.snapshot.read() else {
        return UIA_E_ELEMENTNOTAVAILABLE;
    };
    let Some(node) = snap.node(NodeId::ROOT) else {
        return UIA_E_ELEMENTNOTAVAILABLE;
    };
    let is_focused = snap.focused == Some(NodeId::ROOT);
    fill_node_property(node, is_focused, property_id, p_ret)
}

unsafe extern "system" fn root_get_host_raw_element_provider(
    this: *mut c_void,
    p_ret: *mut *mut c_void,
) -> HRESULT {
    if p_ret.is_null() {
        return E_POINTER;
    }
    *p_ret = ptr::null_mut();
    let base = &*RootProvider::from_simple(this);
    let hwnd = base.host.hwnd();
    if hwnd.is_null() {
        return S_OK;
    }
    UiaHostProviderFromHwnd(hwnd, p_ret)
}

unsafe extern "system" fn root_frag_qi(
    this: *mut c_void,
    riid: *const GUID,
    ppv: *mut *mut c_void,
) -> HRESULT {
    RootProvider::qi_raw(RootProvider::from_fragment(this), riid, ppv)
}
unsafe extern "system" fn root_frag_addref(this: *mut c_void) -> u32 {
    RootProvider::add_ref_raw(RootProvider::from_fragment(this))
}
unsafe extern "system" fn root_frag_release(this: *mut c_void) -> u32 {
    RootProvider::release_raw(RootProvider::from_fragment(this))
}

unsafe extern "system" fn root_navigate(
    this: *mut c_void,
    dir: NavigateDirection,
    p_ret: *mut *mut c_void,
) -> HRESULT {
    if p_ret.is_null() {
        return E_POINTER;
    }
    *p_ret = ptr::null_mut();
    let base = &*RootProvider::from_fragment(this);
    if base.host.is_disconnected() {
        return UIA_E_ELEMENTNOTAVAILABLE;
    }
    let target = {
        let Ok(snap) = base.host.snapshot.read() else {
            return UIA_E_ELEMENTNOTAVAILABLE;
        };
        snap.navigate(NodeId::ROOT, dir)
    };
    if let Some(target_id) = target {
        let Some(ptr) = base.host.fragment_ptr_addref(target_id) else {
            return UIA_E_ELEMENTNOTAVAILABLE;
        };
        *p_ret = ptr;
    }
    S_OK
}

unsafe extern "system" fn root_get_runtime_id(
    _this: *mut c_void,
    p_ret: *mut *mut SAFEARRAY,
) -> HRESULT {
    if p_ret.is_null() {
        return E_POINTER;
    }
    // Root fragments defer RuntimeId to their HWND host provider.
    *p_ret = ptr::null_mut();
    S_OK
}

unsafe extern "system" fn root_get_bounding_rectangle(
    this: *mut c_void,
    p_ret: *mut UiaRect,
) -> HRESULT {
    if p_ret.is_null() {
        return E_POINTER;
    }
    let base = &*RootProvider::from_fragment(this);
    if base.host.is_disconnected() {
        return UIA_E_ELEMENTNOTAVAILABLE;
    }
    let rc = base
        .host
        .snapshot
        .read()
        .ok()
        .and_then(|s| s.node(NodeId::ROOT).map(|n| n.rect_client))
        .unwrap_or_default();
    *p_ret = client_rect_to_screen(base.host.hwnd(), rc, true);
    S_OK
}

unsafe extern "system" fn root_get_embedded_fragment_roots(
    _this: *mut c_void,
    p_ret: *mut *mut SAFEARRAY,
) -> HRESULT {
    if p_ret.is_null() {
        return E_POINTER;
    }
    *p_ret = ptr::null_mut();
    S_OK
}

unsafe extern "system" fn root_set_focus(this: *mut c_void) -> HRESULT {
    let base = &*RootProvider::from_fragment(this);
    if base.host.is_disconnected() {
        return UIA_E_ELEMENTNOTAVAILABLE;
    }
    let enabled = {
        let Ok(snap) = base.host.snapshot.read() else {
            return UIA_E_ELEMENTNOTAVAILABLE;
        };
        snap.node(NodeId::ROOT).map(|n| n.enabled)
    };
    match enabled {
        None => UIA_E_ELEMENTNOTAVAILABLE,
        Some(false) => S_OK,
        Some(true) => {
            (base.host.on_action)(A11yAction::SetFocus(NodeId::ROOT));
            S_OK
        }
    }
}

unsafe extern "system" fn root_get_fragment_root(
    this: *mut c_void,
    p_ret: *mut *mut c_void,
) -> HRESULT {
    if p_ret.is_null() {
        return E_POINTER;
    }
    let base = RootProvider::from_fragment(this);
    RootProvider::add_ref_raw(base);
    *p_ret = ptr::addr_of!((*base).root_vtbl) as *mut c_void;
    S_OK
}

unsafe extern "system" fn root_froot_qi(
    this: *mut c_void,
    riid: *const GUID,
    ppv: *mut *mut c_void,
) -> HRESULT {
    RootProvider::qi_raw(RootProvider::from_root(this), riid, ppv)
}
unsafe extern "system" fn root_froot_addref(this: *mut c_void) -> u32 {
    RootProvider::add_ref_raw(RootProvider::from_root(this))
}
unsafe extern "system" fn root_froot_release(this: *mut c_void) -> u32 {
    RootProvider::release_raw(RootProvider::from_root(this))
}

unsafe extern "system" fn root_element_provider_from_point(
    this: *mut c_void,
    x: f64,
    y: f64,
    p_ret: *mut *mut c_void,
) -> HRESULT {
    if p_ret.is_null() {
        return E_POINTER;
    }
    *p_ret = ptr::null_mut();
    let base = &*RootProvider::from_root(this);
    if base.host.is_disconnected() {
        return UIA_E_ELEMENTNOTAVAILABLE;
    }
    let (cx, cy) = screen_to_client_point(base.host.hwnd(), x, y);
    let hit = {
        let Ok(snap) = base.host.snapshot.read() else {
            return UIA_E_ELEMENTNOTAVAILABLE;
        };
        snap.hit_test_client(cx, cy)
    };
    let target_id = hit.unwrap_or(NodeId::ROOT);
    let Some(ptr) = base.host.fragment_ptr_addref(target_id) else {
        return UIA_E_ELEMENTNOTAVAILABLE;
    };
    *p_ret = ptr;
    S_OK
}

unsafe extern "system" fn root_get_focus(this: *mut c_void, p_ret: *mut *mut c_void) -> HRESULT {
    if p_ret.is_null() {
        return E_POINTER;
    }
    *p_ret = ptr::null_mut();
    let base = &*RootProvider::from_root(this);
    if base.host.is_disconnected() {
        return UIA_E_ELEMENTNOTAVAILABLE;
    }
    let focused = {
        let Ok(snap) = base.host.snapshot.read() else {
            return UIA_E_ELEMENTNOTAVAILABLE;
        };
        snap.focused
    };
    if let Some(id) = focused {
        let Some(ptr) = base.host.fragment_ptr_addref(id) else {
            return UIA_E_ELEMENTNOTAVAILABLE;
        };
        *p_ret = ptr;
    }
    S_OK
}

static ROOT_SIMPLE_VTBL: IRawElementProviderSimpleVtbl = IRawElementProviderSimpleVtbl {
    query_interface: root_simple_qi,
    add_ref: root_simple_addref,
    release: root_simple_release,
    get_provider_options: root_get_provider_options,
    get_pattern_provider: root_get_pattern_provider,
    get_property_value: root_get_property_value,
    get_host_raw_element_provider: root_get_host_raw_element_provider,
};

static ROOT_FRAGMENT_VTBL: IRawElementProviderFragmentVtbl = IRawElementProviderFragmentVtbl {
    query_interface: root_frag_qi,
    add_ref: root_frag_addref,
    release: root_frag_release,
    navigate: root_navigate,
    get_runtime_id: root_get_runtime_id,
    get_bounding_rectangle: root_get_bounding_rectangle,
    get_embedded_fragment_roots: root_get_embedded_fragment_roots,
    set_focus: root_set_focus,
    get_fragment_root: root_get_fragment_root,
};

static ROOT_FRAGMENT_ROOT_VTBL: IRawElementProviderFragmentRootVtbl =
    IRawElementProviderFragmentRootVtbl {
        query_interface: root_froot_qi,
        add_ref: root_froot_addref,
        release: root_froot_release,
        element_provider_from_point: root_element_provider_from_point,
        get_focus: root_get_focus,
    };

// --- FragmentProvider COM Object -------------------------------------------

#[repr(C)]
struct FragmentProvider {
    simple_vtbl: *const IRawElementProviderSimpleVtbl,
    fragment_vtbl: *const IRawElementProviderFragmentVtbl,
    invoke_vtbl: *const IInvokeProviderVtbl,
    selection_vtbl: *const ISelectionProviderVtbl,
    selection_item_vtbl: *const ISelectionItemProviderVtbl,
    ref_count: AtomicU32,
    host: Arc<WindowUiaHost>,
    node_id: NodeId,
}

impl FragmentProvider {
    fn new(host: Arc<WindowUiaHost>, node_id: NodeId) -> *mut Self {
        Box::into_raw(Box::new(Self {
            simple_vtbl: &FRAG_SIMPLE_VTBL,
            fragment_vtbl: &FRAG_FRAGMENT_VTBL,
            invoke_vtbl: &FRAG_INVOKE_VTBL,
            selection_vtbl: &FRAG_SELECTION_VTBL,
            selection_item_vtbl: &FRAG_SELECTION_ITEM_VTBL,
            ref_count: AtomicU32::new(1),
            host,
            node_id,
        }))
    }

    unsafe fn from_simple(this: *mut c_void) -> *mut Self {
        this as *mut Self
    }
    unsafe fn from_fragment(this: *mut c_void) -> *mut Self {
        (this as *mut u8).sub(mem::offset_of!(Self, fragment_vtbl)) as *mut Self
    }
    unsafe fn from_invoke(this: *mut c_void) -> *mut Self {
        (this as *mut u8).sub(mem::offset_of!(Self, invoke_vtbl)) as *mut Self
    }
    unsafe fn from_selection(this: *mut c_void) -> *mut Self {
        (this as *mut u8).sub(mem::offset_of!(Self, selection_vtbl)) as *mut Self
    }
    unsafe fn from_selection_item(this: *mut c_void) -> *mut Self {
        (this as *mut u8).sub(mem::offset_of!(Self, selection_item_vtbl)) as *mut Self
    }

    unsafe fn add_ref_raw(this: *mut Self) -> u32 {
        (&*this).ref_count.fetch_add(1, Ordering::Relaxed) + 1
    }

    unsafe fn release_raw(this: *mut Self) -> u32 {
        let prev = (&*this).ref_count.fetch_sub(1, Ordering::Release);
        if prev == 1 {
            std::sync::atomic::fence(Ordering::Acquire);
            drop(Box::from_raw(this));
            0
        } else {
            prev - 1
        }
    }

    unsafe fn qi_raw(this: *mut Self, riid: *const GUID, ppv: *mut *mut c_void) -> HRESULT {
        if ppv.is_null() {
            return E_POINTER;
        }
        *ppv = ptr::null_mut();
        if riid.is_null() {
            return E_POINTER;
        }
        let iid = &*riid;
        if guid_eq(iid, &IID_IUNKNOWN) || guid_eq(iid, &IID_IRAW_ELEMENT_PROVIDER_SIMPLE) {
            Self::add_ref_raw(this);
            *ppv = ptr::addr_of!((*this).simple_vtbl) as *mut c_void;
            return S_OK;
        }
        if guid_eq(iid, &IID_IRAW_ELEMENT_PROVIDER_FRAGMENT) {
            Self::add_ref_raw(this);
            *ppv = ptr::addr_of!((*this).fragment_vtbl) as *mut c_void;
            return S_OK;
        }
        let this_ref = &*this;
        let Ok(snap) = this_ref.host.snapshot.read() else {
            return E_NOINTERFACE;
        };
        let Some(node) = snap.node(this_ref.node_id) else {
            return E_NOINTERFACE;
        };
        if guid_eq(iid, &IID_IINVOKE_PROVIDER) && node.can_invoke {
            Self::add_ref_raw(this);
            *ppv = ptr::addr_of!((*this).invoke_vtbl) as *mut c_void;
            S_OK
        } else if guid_eq(iid, &IID_ISELECTION_PROVIDER) && node.selection_container {
            Self::add_ref_raw(this);
            *ppv = ptr::addr_of!((*this).selection_vtbl) as *mut c_void;
            S_OK
        } else if guid_eq(iid, &IID_ISELECTION_ITEM_PROVIDER) && node.selection_item.is_some() {
            Self::add_ref_raw(this);
            *ppv = ptr::addr_of!((*this).selection_item_vtbl) as *mut c_void;
            S_OK
        } else {
            E_NOINTERFACE
        }
    }
}

unsafe extern "system" fn frag_simple_qi(
    this: *mut c_void,
    riid: *const GUID,
    ppv: *mut *mut c_void,
) -> HRESULT {
    FragmentProvider::qi_raw(FragmentProvider::from_simple(this), riid, ppv)
}
unsafe extern "system" fn frag_simple_addref(this: *mut c_void) -> u32 {
    FragmentProvider::add_ref_raw(FragmentProvider::from_simple(this))
}
unsafe extern "system" fn frag_simple_release(this: *mut c_void) -> u32 {
    FragmentProvider::release_raw(FragmentProvider::from_simple(this))
}

unsafe extern "system" fn frag_get_provider_options(
    _this: *mut c_void,
    p_ret: *mut ProviderOptions,
) -> HRESULT {
    if p_ret.is_null() {
        return E_POINTER;
    }
    *p_ret = ProviderOptions_ServerSideProvider;
    S_OK
}

unsafe extern "system" fn frag_get_pattern_provider(
    this: *mut c_void,
    pattern_id: i32,
    p_ret: *mut *mut c_void,
) -> HRESULT {
    if p_ret.is_null() {
        return E_POINTER;
    }
    *p_ret = ptr::null_mut();
    let base_ptr = FragmentProvider::from_simple(this);
    let base = &*base_ptr;
    if base.host.is_disconnected() {
        return UIA_E_ELEMENTNOTAVAILABLE;
    }
    let Ok(snap) = base.host.snapshot.read() else {
        return UIA_E_ELEMENTNOTAVAILABLE;
    };
    let Some(node) = snap.node(base.node_id) else {
        return UIA_E_ELEMENTNOTAVAILABLE;
    };
    if pattern_id == UIA_InvokePatternId && node.can_invoke {
        FragmentProvider::add_ref_raw(base_ptr);
        *p_ret = ptr::addr_of!((*base_ptr).invoke_vtbl) as *mut c_void;
    } else if pattern_id == UIA_SelectionPatternId && node.selection_container {
        FragmentProvider::add_ref_raw(base_ptr);
        *p_ret = ptr::addr_of!((*base_ptr).selection_vtbl) as *mut c_void;
    } else if pattern_id == UIA_SelectionItemPatternId && node.selection_item.is_some() {
        FragmentProvider::add_ref_raw(base_ptr);
        *p_ret = ptr::addr_of!((*base_ptr).selection_item_vtbl) as *mut c_void;
    }
    S_OK
}

unsafe extern "system" fn frag_get_property_value(
    this: *mut c_void,
    property_id: i32,
    p_ret: *mut VARIANT,
) -> HRESULT {
    let base = &*FragmentProvider::from_simple(this);
    if base.host.is_disconnected() {
        return UIA_E_ELEMENTNOTAVAILABLE;
    }
    let Ok(snap) = base.host.snapshot.read() else {
        return UIA_E_ELEMENTNOTAVAILABLE;
    };
    let Some(node) = snap.node(base.node_id) else {
        return UIA_E_ELEMENTNOTAVAILABLE;
    };
    let is_focused = snap.focused == Some(base.node_id);
    fill_node_property(node, is_focused, property_id, p_ret)
}

unsafe extern "system" fn frag_get_host_raw_element_provider(
    _this: *mut c_void,
    p_ret: *mut *mut c_void,
) -> HRESULT {
    if p_ret.is_null() {
        return E_POINTER;
    }
    *p_ret = ptr::null_mut();
    S_OK
}

unsafe extern "system" fn frag_frag_qi(
    this: *mut c_void,
    riid: *const GUID,
    ppv: *mut *mut c_void,
) -> HRESULT {
    FragmentProvider::qi_raw(FragmentProvider::from_fragment(this), riid, ppv)
}
unsafe extern "system" fn frag_frag_addref(this: *mut c_void) -> u32 {
    FragmentProvider::add_ref_raw(FragmentProvider::from_fragment(this))
}
unsafe extern "system" fn frag_frag_release(this: *mut c_void) -> u32 {
    FragmentProvider::release_raw(FragmentProvider::from_fragment(this))
}

unsafe extern "system" fn frag_navigate(
    this: *mut c_void,
    dir: NavigateDirection,
    p_ret: *mut *mut c_void,
) -> HRESULT {
    if p_ret.is_null() {
        return E_POINTER;
    }
    *p_ret = ptr::null_mut();
    let base = &*FragmentProvider::from_fragment(this);
    if base.host.is_disconnected() {
        return UIA_E_ELEMENTNOTAVAILABLE;
    }
    let target = {
        let Ok(snap) = base.host.snapshot.read() else {
            return UIA_E_ELEMENTNOTAVAILABLE;
        };
        snap.navigate(base.node_id, dir)
    };
    if let Some(target_id) = target {
        let Some(ptr) = base.host.fragment_ptr_addref(target_id) else {
            return UIA_E_ELEMENTNOTAVAILABLE;
        };
        *p_ret = ptr;
    }
    S_OK
}

unsafe extern "system" fn frag_get_runtime_id(
    this: *mut c_void,
    p_ret: *mut *mut SAFEARRAY,
) -> HRESULT {
    if p_ret.is_null() {
        return E_POINTER;
    }
    *p_ret = ptr::null_mut();
    let base = &*FragmentProvider::from_fragment(this);
    let ids = [
        UiaAppendRuntimeId as i32,
        (base.host.hwnd & 0x7FFF_FFFF) as i32,
        base.node_id.0,
    ];
    let sa = SafeArrayCreateVector(VT_I4, 0, ids.len() as u32);
    if sa.is_null() {
        return UIA_E_ELEMENTNOTAVAILABLE;
    }
    for (idx, val) in ids.iter().enumerate() {
        let i = idx as i32;
        let hr = SafeArrayPutElement(sa, &i, val as *const i32 as *const c_void);
        if hr < 0 {
            let _ = SafeArrayDestroy(sa);
            return hr;
        }
    }
    *p_ret = sa;
    S_OK
}

unsafe extern "system" fn frag_get_bounding_rectangle(
    this: *mut c_void,
    p_ret: *mut UiaRect,
) -> HRESULT {
    if p_ret.is_null() {
        return E_POINTER;
    }
    let base = &*FragmentProvider::from_fragment(this);
    if base.host.is_disconnected() {
        return UIA_E_ELEMENTNOTAVAILABLE;
    }
    let rc = {
        let Ok(snap) = base.host.snapshot.read() else {
            return UIA_E_ELEMENTNOTAVAILABLE;
        };
        let Some(node) = snap.node(base.node_id) else {
            return UIA_E_ELEMENTNOTAVAILABLE;
        };
        node.rect_client
    };
    *p_ret = client_rect_to_screen(base.host.hwnd(), rc, false);
    S_OK
}

unsafe extern "system" fn frag_get_embedded_fragment_roots(
    _this: *mut c_void,
    p_ret: *mut *mut SAFEARRAY,
) -> HRESULT {
    if p_ret.is_null() {
        return E_POINTER;
    }
    *p_ret = ptr::null_mut();
    S_OK
}

unsafe extern "system" fn frag_set_focus(this: *mut c_void) -> HRESULT {
    let base = &*FragmentProvider::from_fragment(this);
    if base.host.is_disconnected() {
        return UIA_E_ELEMENTNOTAVAILABLE;
    }
    let enabled = {
        let Ok(snap) = base.host.snapshot.read() else {
            return UIA_E_ELEMENTNOTAVAILABLE;
        };
        snap.node(base.node_id).map(|n| n.enabled)
    };
    match enabled {
        None => UIA_E_ELEMENTNOTAVAILABLE,
        Some(false) => S_OK,
        Some(true) => {
            (base.host.on_action)(A11yAction::SetFocus(base.node_id));
            S_OK
        }
    }
}

unsafe extern "system" fn frag_get_fragment_root(
    this: *mut c_void,
    p_ret: *mut *mut c_void,
) -> HRESULT {
    if p_ret.is_null() {
        return E_POINTER;
    }
    *p_ret = ptr::null_mut();
    let base = &*FragmentProvider::from_fragment(this);
    let Some(root) = base.host.get_or_create_root_addref() else {
        return UIA_E_ELEMENTNOTAVAILABLE;
    };
    *p_ret = root.into_root_vtbl_ptr();
    S_OK
}

// --- IInvokeProvider -------------------------------------------------------

unsafe extern "system" fn frag_invoke_qi(
    this: *mut c_void,
    riid: *const GUID,
    ppv: *mut *mut c_void,
) -> HRESULT {
    FragmentProvider::qi_raw(FragmentProvider::from_invoke(this), riid, ppv)
}
unsafe extern "system" fn frag_invoke_addref(this: *mut c_void) -> u32 {
    FragmentProvider::add_ref_raw(FragmentProvider::from_invoke(this))
}
unsafe extern "system" fn frag_invoke_release(this: *mut c_void) -> u32 {
    FragmentProvider::release_raw(FragmentProvider::from_invoke(this))
}
unsafe extern "system" fn frag_invoke(this: *mut c_void) -> HRESULT {
    let base = &*FragmentProvider::from_invoke(this);
    if base.host.is_disconnected() {
        return UIA_E_ELEMENTNOTAVAILABLE;
    }
    let enabled = base
        .host
        .snapshot
        .read()
        .ok()
        .and_then(|s| s.node(base.node_id).map(|n| n.enabled && n.can_invoke))
        .unwrap_or(false);
    if !enabled {
        return UIA_E_ELEMENTNOTAVAILABLE;
    }
    (base.host.on_action)(A11yAction::Invoke(base.node_id));
    S_OK
}

// --- ISelectionProvider ----------------------------------------------------

unsafe extern "system" fn frag_sel_qi(
    this: *mut c_void,
    riid: *const GUID,
    ppv: *mut *mut c_void,
) -> HRESULT {
    FragmentProvider::qi_raw(FragmentProvider::from_selection(this), riid, ppv)
}
unsafe extern "system" fn frag_sel_addref(this: *mut c_void) -> u32 {
    FragmentProvider::add_ref_raw(FragmentProvider::from_selection(this))
}
unsafe extern "system" fn frag_sel_release(this: *mut c_void) -> u32 {
    FragmentProvider::release_raw(FragmentProvider::from_selection(this))
}
unsafe extern "system" fn frag_sel_get_selection(
    this: *mut c_void,
    p_ret: *mut *mut SAFEARRAY,
) -> HRESULT {
    if p_ret.is_null() {
        return E_POINTER;
    }
    *p_ret = ptr::null_mut();
    let base = &*FragmentProvider::from_selection(this);
    if base.host.is_disconnected() {
        return UIA_E_ELEMENTNOTAVAILABLE;
    }
    let selected = {
        let Ok(snap) = base.host.snapshot.read() else {
            return UIA_E_ELEMENTNOTAVAILABLE;
        };
        snap.selected_items(base.node_id)
    };
    let sa = SafeArrayCreateVector(VT_UNKNOWN, 0, selected.len() as u32);
    if sa.is_null() {
        return UIA_E_ELEMENTNOTAVAILABLE;
    }
    for (idx, item_id) in selected.into_iter().enumerate() {
        let i = idx as i32;
        // Acquire a temporary RAII reference under `self.providers` so teardown
        // cannot free `elem` before `SafeArrayPutElement` adds its own VT_UNKNOWN ref.
        let Some(elem) = base.host.simple_ptr_owned(item_id) else {
            let _ = SafeArrayDestroy(sa);
            return UIA_E_ELEMENTNOTAVAILABLE;
        };
        let hr = SafeArrayPutElement(sa, &i, elem.as_raw());
        drop(elem);
        if hr < 0 {
            let _ = SafeArrayDestroy(sa);
            return hr;
        }
    }
    *p_ret = sa;
    S_OK
}
unsafe extern "system" fn frag_sel_can_select_multiple(
    _this: *mut c_void,
    p_ret: *mut BOOL,
) -> HRESULT {
    if p_ret.is_null() {
        return E_POINTER;
    }
    *p_ret = FALSE;
    S_OK
}
unsafe extern "system" fn frag_sel_is_selection_required(
    _this: *mut c_void,
    p_ret: *mut BOOL,
) -> HRESULT {
    if p_ret.is_null() {
        return E_POINTER;
    }
    *p_ret = TRUE;
    S_OK
}

// --- ISelectionItemProvider ------------------------------------------------

unsafe extern "system" fn frag_selitem_qi(
    this: *mut c_void,
    riid: *const GUID,
    ppv: *mut *mut c_void,
) -> HRESULT {
    FragmentProvider::qi_raw(FragmentProvider::from_selection_item(this), riid, ppv)
}
unsafe extern "system" fn frag_selitem_addref(this: *mut c_void) -> u32 {
    FragmentProvider::add_ref_raw(FragmentProvider::from_selection_item(this))
}
unsafe extern "system" fn frag_selitem_release(this: *mut c_void) -> u32 {
    FragmentProvider::release_raw(FragmentProvider::from_selection_item(this))
}
unsafe extern "system" fn frag_selitem_select(this: *mut c_void) -> HRESULT {
    let base = &*FragmentProvider::from_selection_item(this);
    if base.host.is_disconnected() {
        return UIA_E_ELEMENTNOTAVAILABLE;
    }
    (base.host.on_action)(A11yAction::Select(base.node_id));
    S_OK
}
unsafe extern "system" fn frag_selitem_add_to_selection(this: *mut c_void) -> HRESULT {
    frag_selitem_select(this)
}
unsafe extern "system" fn frag_selitem_remove_from_selection(_this: *mut c_void) -> HRESULT {
    S_OK
}
unsafe extern "system" fn frag_selitem_get_is_selected(
    this: *mut c_void,
    p_ret: *mut BOOL,
) -> HRESULT {
    if p_ret.is_null() {
        return E_POINTER;
    }
    let base = &*FragmentProvider::from_selection_item(this);
    if base.host.is_disconnected() {
        return UIA_E_ELEMENTNOTAVAILABLE;
    }
    let is_selected = base
        .host
        .snapshot
        .read()
        .ok()
        .and_then(|s| s.node(base.node_id).and_then(|n| n.selection_item))
        .map(|s| s.selected)
        .unwrap_or(false);
    *p_ret = if is_selected { TRUE } else { FALSE };
    S_OK
}
unsafe extern "system" fn frag_selitem_get_selection_container(
    this: *mut c_void,
    p_ret: *mut *mut c_void,
) -> HRESULT {
    if p_ret.is_null() {
        return E_POINTER;
    }
    *p_ret = ptr::null_mut();
    let base = &*FragmentProvider::from_selection_item(this);
    if base.host.is_disconnected() {
        return UIA_E_ELEMENTNOTAVAILABLE;
    }
    let container = base
        .host
        .snapshot
        .read()
        .ok()
        .and_then(|s| s.node(base.node_id).and_then(|n| n.selection_item))
        .map(|s| s.container);
    if let Some(cid) = container {
        let Some(ptr) = base.host.simple_ptr_addref(cid) else {
            return UIA_E_ELEMENTNOTAVAILABLE;
        };
        *p_ret = ptr;
    }
    S_OK
}

static FRAG_SIMPLE_VTBL: IRawElementProviderSimpleVtbl = IRawElementProviderSimpleVtbl {
    query_interface: frag_simple_qi,
    add_ref: frag_simple_addref,
    release: frag_simple_release,
    get_provider_options: frag_get_provider_options,
    get_pattern_provider: frag_get_pattern_provider,
    get_property_value: frag_get_property_value,
    get_host_raw_element_provider: frag_get_host_raw_element_provider,
};

static FRAG_FRAGMENT_VTBL: IRawElementProviderFragmentVtbl = IRawElementProviderFragmentVtbl {
    query_interface: frag_frag_qi,
    add_ref: frag_frag_addref,
    release: frag_frag_release,
    navigate: frag_navigate,
    get_runtime_id: frag_get_runtime_id,
    get_bounding_rectangle: frag_get_bounding_rectangle,
    get_embedded_fragment_roots: frag_get_embedded_fragment_roots,
    set_focus: frag_set_focus,
    get_fragment_root: frag_get_fragment_root,
};

static FRAG_INVOKE_VTBL: IInvokeProviderVtbl = IInvokeProviderVtbl {
    query_interface: frag_invoke_qi,
    add_ref: frag_invoke_addref,
    release: frag_invoke_release,
    invoke: frag_invoke,
};

static FRAG_SELECTION_VTBL: ISelectionProviderVtbl = ISelectionProviderVtbl {
    query_interface: frag_sel_qi,
    add_ref: frag_sel_addref,
    release: frag_sel_release,
    get_selection: frag_sel_get_selection,
    get_can_select_multiple: frag_sel_can_select_multiple,
    get_is_selection_required: frag_sel_is_selection_required,
};

static FRAG_SELECTION_ITEM_VTBL: ISelectionItemProviderVtbl = ISelectionItemProviderVtbl {
    query_interface: frag_selitem_qi,
    add_ref: frag_selitem_addref,
    release: frag_selitem_release,
    select: frag_selitem_select,
    add_to_selection: frag_selitem_add_to_selection,
    remove_from_selection: frag_selitem_remove_from_selection,
    get_is_selected: frag_selitem_get_is_selected,
    get_selection_container: frag_selitem_get_selection_container,
};

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_tree() -> TreeSnapshot {
        let mut snap = TreeSnapshot::new(NodeInfo {
            id: NodeId::ROOT,
            parent: None,
            children: vec![NodeId(1), NodeId(2), NodeId(10)],
            role: ControlRole::Window,
            name: "Test Window".into(),
            automation_id: "root".into(),
            rect_client: RECT {
                left: 0,
                top: 0,
                right: 300,
                bottom: 100,
            },
            enabled: true,
            offscreen: false,
            live_setting: None,
            can_invoke: false,
            selection_container: false,
            selection_item: None,
        });
        snap.insert(NodeInfo::button(
            NodeId(1),
            NodeId::ROOT,
            "Open",
            "btn.open",
            RECT {
                left: 5,
                top: 26,
                right: 28,
                bottom: 49,
            },
            true,
        ));
        snap.insert(NodeInfo::button(
            NodeId(2),
            NodeId::ROOT,
            "Disabled",
            "btn.disabled",
            RECT {
                left: 30,
                top: 26,
                right: 53,
                bottom: 49,
            },
            false,
        ));
        snap.insert(NodeInfo {
            id: NodeId(10),
            parent: Some(NodeId::ROOT),
            children: vec![NodeId(11), NodeId(12)],
            role: ControlRole::Tab,
            name: "Tabs".into(),
            automation_id: "tabs".into(),
            rect_client: RECT {
                left: 0,
                top: 60,
                right: 300,
                bottom: 82,
            },
            enabled: true,
            offscreen: false,
            live_setting: None,
            can_invoke: false,
            selection_container: true,
            selection_item: None,
        });
        snap.insert(NodeInfo {
            id: NodeId(11),
            parent: Some(NodeId(10)),
            children: Vec::new(),
            role: ControlRole::TabItem,
            name: "Capture 1".into(),
            automation_id: "tab.0".into(),
            rect_client: RECT {
                left: 6,
                top: 62,
                right: 134,
                bottom: 81,
            },
            enabled: true,
            offscreen: false,
            live_setting: None,
            can_invoke: false,
            selection_container: false,
            selection_item: Some(SelectionItemState {
                container: NodeId(10),
                selected: true,
            }),
        });
        snap.insert(NodeInfo {
            id: NodeId(12),
            parent: Some(NodeId(10)),
            children: Vec::new(),
            role: ControlRole::TabItem,
            name: "Capture 2".into(),
            automation_id: "tab.1".into(),
            rect_client: RECT {
                left: 136,
                top: 62,
                right: 264,
                bottom: 81,
            },
            enabled: true,
            offscreen: false,
            live_setting: None,
            can_invoke: false,
            selection_container: false,
            selection_item: Some(SelectionItemState {
                container: NodeId(10),
                selected: false,
            }),
        });
        snap
    }

    #[test]
    fn tree_navigation_hit_test_and_selection_work() {
        let snap = sample_tree();
        assert_eq!(
            snap.navigate(NodeId::ROOT, NavigateDirection_FirstChild),
            Some(NodeId(1))
        );
        assert_eq!(
            snap.navigate(NodeId::ROOT, NavigateDirection_LastChild),
            Some(NodeId(10))
        );
        assert_eq!(
            snap.navigate(NodeId(1), NavigateDirection_NextSibling),
            Some(NodeId(2))
        );
        assert_eq!(
            snap.navigate(NodeId(2), NavigateDirection_PreviousSibling),
            Some(NodeId(1))
        );
        assert_eq!(
            snap.navigate(NodeId(11), NavigateDirection_Parent),
            Some(NodeId(10))
        );
        assert_eq!(snap.hit_test_client(10, 35), Some(NodeId(1)));
        assert_eq!(snap.hit_test_client(150, 70), Some(NodeId(12)));
        assert_eq!(snap.hit_test_client(299, 99), None);
        assert_eq!(snap.selected_items(NodeId(10)), vec![NodeId(11)]);
    }

    #[test]
    fn throttled_announcer_debounces_and_deduplicates() {
        let mut ann = ThrottledAnnouncer::new(Duration::from_millis(200));
        let t0 = Instant::now();
        assert!(!ann.should_announce("", t0));
        assert!(ann.should_announce("100 x 80 px", t0));
        assert!(
            !ann.should_announce("100 x 80 px", t0 + Duration::from_millis(500)),
            "duplicate text must not re-announce"
        );
        assert!(
            !ann.should_announce("120 x 80 px", t0 + Duration::from_millis(100)),
            "updates within the debounce interval must be suppressed"
        );
        assert!(
            ann.should_announce("120 x 80 px", t0 + Duration::from_millis(210)),
            "updates after the debounce interval must announce"
        );
    }

    #[test]
    fn com_providers_support_qi_invoke_and_select_without_leaking() {
        let log: Arc<Mutex<Vec<A11yAction>>> = Arc::new(Mutex::new(Vec::new()));
        let log_cb = Arc::clone(&log);
        let host = Arc::new(WindowUiaHost {
            hwnd: 0,
            disconnected: AtomicBool::new(false),
            snapshot: RwLock::new(sample_tree()),
            on_action: Arc::new(move |act| {
                log_cb.lock().unwrap().push(act);
            }),
            providers: Mutex::new(CachedProviders {
                disconnected: false,
                root: ptr::null_mut(),
                children: HashMap::new(),
            }),
        });

        unsafe {
            let root = host
                .get_or_create_root_addref()
                .expect("root provider available before disconnect");
            let mut frag_ptr: *mut c_void = ptr::null_mut();
            let hr = root_simple_qi(
                root.as_simple_ptr(),
                &IID_IRAW_ELEMENT_PROVIDER_FRAGMENT,
                &mut frag_ptr,
            );
            assert_eq!(hr, S_OK);
            assert!(!frag_ptr.is_null());
            drop(root);
            assert_eq!(root_frag_release(frag_ptr), 1);

            // Invoke enabled button (NodeId(1)) and verify disabled button (NodeId(2)) rejects invoke.
            let btn = host
                .simple_ptr_owned(NodeId(1))
                .expect("button provider available");
            let mut inv_ptr: *mut c_void = ptr::null_mut();
            assert_eq!(
                frag_get_pattern_provider(btn.as_raw(), UIA_InvokePatternId, &mut inv_ptr),
                S_OK
            );
            assert!(!inv_ptr.is_null());
            assert_eq!(frag_invoke(inv_ptr), S_OK);
            drop(btn);
            assert_eq!(frag_invoke_release(inv_ptr), 1);

            let disabled_btn = host
                .simple_ptr_owned(NodeId(2))
                .expect("disabled button provider available");
            let mut dis_inv: *mut c_void = ptr::null_mut();
            assert_eq!(
                frag_get_pattern_provider(disabled_btn.as_raw(), UIA_InvokePatternId, &mut dis_inv),
                S_OK
            );
            assert_eq!(frag_invoke(dis_inv), UIA_E_ELEMENTNOTAVAILABLE);
            drop(disabled_btn);
            assert_eq!(frag_invoke_release(dis_inv), 1);

            // Select second tab item (NodeId(12)).
            let tab2 = host
                .simple_ptr_owned(NodeId(12))
                .expect("tab provider available");
            let mut sel_item_ptr: *mut c_void = ptr::null_mut();
            assert_eq!(
                frag_get_pattern_provider(
                    tab2.as_raw(),
                    UIA_SelectionItemPatternId,
                    &mut sel_item_ptr
                ),
                S_OK
            );
            assert!(!sel_item_ptr.is_null());
            let mut is_sel: BOOL = TRUE;
            assert_eq!(
                frag_selitem_get_is_selected(sel_item_ptr, &mut is_sel),
                S_OK
            );
            assert_eq!(is_sel, FALSE);
            assert_eq!(frag_selitem_select(sel_item_ptr), S_OK);
            drop(tab2);
            assert_eq!(frag_selitem_release(sel_item_ptr), 1);
        }

        let actions = log.lock().unwrap().clone();
        assert_eq!(
            actions,
            vec![
                A11yAction::Invoke(NodeId(1)),
                A11yAction::Select(NodeId(12)),
            ]
        );
        host.disconnect();
        assert!(host.is_disconnected());
        assert!(host.get_or_create_root_addref().is_none());
        assert!(host.simple_ptr_owned(NodeId(1)).is_none());
        assert!(host.fragment_ptr_addref(NodeId(1)).is_none());
        assert!(host.simple_ptr_addref(NodeId(1)).is_none());
    }

    #[test]
    fn concurrent_provider_lookups_race_safely_with_disconnect() {
        use std::sync::Barrier;

        for round in 0..32 {
            let host = Arc::new(WindowUiaHost {
                hwnd: 0,
                disconnected: AtomicBool::new(false),
                snapshot: RwLock::new(sample_tree()),
                on_action: noop_action(),
                providers: Mutex::new(CachedProviders {
                    disconnected: false,
                    root: ptr::null_mut(),
                    children: HashMap::new(),
                }),
            });

            let worker_count = 4;
            let barrier = Arc::new(Barrier::new(worker_count + 1));
            let mut handles = Vec::with_capacity(worker_count);

            for tid in 0..worker_count {
                let host_c = Arc::clone(&host);
                let barrier_c = Arc::clone(&barrier);
                handles.push(std::thread::spawn(move || {
                    barrier_c.wait();
                    let ids = [NodeId::ROOT, NodeId(1), NodeId(2), NodeId(10), NodeId(11)];
                    for iter in 0..64 {
                        let id = ids[(iter + tid + round) % ids.len()];
                        if let Some(root) = host_c.get_or_create_root_addref() {
                            let _ = root.as_simple_ptr();
                            drop(root);
                        }
                        if let Some(simple) = host_c.simple_ptr_owned(id) {
                            let _ = simple.as_raw();
                            drop(simple);
                        }
                        if let Some(frag_ptr) = host_c.fragment_ptr_addref(id) {
                            unsafe {
                                let vtbl =
                                    *(frag_ptr as *const *const IRawElementProviderFragmentVtbl);
                                ((*vtbl).release)(frag_ptr);
                            }
                        }
                        if let Some(simple_ptr) = host_c.simple_ptr_addref(id) {
                            unsafe {
                                let vtbl =
                                    *(simple_ptr as *const *const IRawElementProviderSimpleVtbl);
                                ((*vtbl).release)(simple_ptr);
                            }
                        }
                    }
                }));
            }

            barrier.wait();
            if round % 2 == 0 {
                std::thread::yield_now();
            }
            host.disconnect();

            for h in handles {
                h.join().expect("worker thread must not panic");
            }

            assert!(host.is_disconnected());
            assert!(host.get_or_create_root_addref().is_none());
            assert!(host.simple_ptr_owned(NodeId(1)).is_none());
            assert!(host.fragment_ptr_addref(NodeId::ROOT).is_none());
            assert!(host.fragment_ptr_addref(NodeId(1)).is_none());
            assert!(host.simple_ptr_addref(NodeId(10)).is_none());
            let guard = host.providers.lock().unwrap();
            assert!(guard.disconnected);
            assert!(guard.root.is_null());
            assert!(guard.children.is_empty());
        }
    }

    #[test]
    fn focus_transition_suppresses_redundant_events_and_detects_changes() {
        assert_eq!(focus_transition(None, None), None);
        assert_eq!(focus_transition(Some(NodeId(1)), Some(NodeId(1))), None);
        assert_eq!(
            focus_transition(None, Some(NodeId(1))),
            Some((None, Some(NodeId(1))))
        );
        assert_eq!(
            focus_transition(Some(NodeId(1)), Some(NodeId(2))),
            Some((Some(NodeId(1)), Some(NodeId(2))))
        );
        assert_eq!(
            focus_transition(Some(NodeId(2)), None),
            Some((Some(NodeId(2)), None))
        );
    }

    #[test]
    fn has_keyboard_focus_property_root_get_focus_and_set_focus_dispatch() {
        let log: Arc<Mutex<Vec<A11yAction>>> = Arc::new(Mutex::new(Vec::new()));
        let log_cb = Arc::clone(&log);
        let mut tree = sample_tree();
        tree.focused = Some(NodeId(1));

        let host = Arc::new(WindowUiaHost {
            hwnd: 0,
            disconnected: AtomicBool::new(false),
            snapshot: RwLock::new(tree),
            on_action: Arc::new(move |act| {
                log_cb.lock().unwrap().push(act);
            }),
            providers: Mutex::new(CachedProviders {
                disconnected: false,
                root: ptr::null_mut(),
                children: HashMap::new(),
            }),
        });

        unsafe {
            // Focused button (NodeId(1)) reports HasKeyboardFocus = true; unfocused (NodeId(2)) = false.
            let btn1 = host.simple_ptr_owned(NodeId(1)).expect("btn1");
            let mut v1 = variant_empty();
            assert_eq!(
                frag_get_property_value(btn1.as_raw(), UIA_HasKeyboardFocusPropertyId, &mut v1),
                S_OK
            );
            assert_eq!(v1.Anonymous.Anonymous.vt, VT_BOOL);
            assert_eq!(v1.Anonymous.Anonymous.Anonymous.boolVal, VARIANT_TRUE);

            let btn2 = host.simple_ptr_owned(NodeId(2)).expect("btn2");
            let mut v2 = variant_empty();
            assert_eq!(
                frag_get_property_value(btn2.as_raw(), UIA_HasKeyboardFocusPropertyId, &mut v2),
                S_OK
            );
            assert_eq!(v2.Anonymous.Anonymous.vt, VT_BOOL);
            assert_eq!(v2.Anonymous.Anonymous.Anonymous.boolVal, VARIANT_FALSE);

            drop(btn1);
            drop(btn2);

            // Root reports HasKeyboardFocus = false while child is focused.
            let root = host.get_or_create_root_addref().expect("root");
            let mut vr = variant_empty();
            assert_eq!(
                root_get_property_value(
                    root.as_simple_ptr(),
                    UIA_HasKeyboardFocusPropertyId,
                    &mut vr
                ),
                S_OK
            );
            assert_eq!(vr.Anonymous.Anonymous.vt, VT_BOOL);
            assert_eq!(vr.Anonymous.Anonymous.Anonymous.boolVal, VARIANT_FALSE);

            // root_get_focus returns FragmentProvider when focused, and null when None.
            let mut focused_ptr: *mut c_void = ptr::null_mut();
            let root_froot = ptr::addr_of!((*root.0).root_vtbl) as *mut c_void;
            assert_eq!(root_get_focus(root_froot, &mut focused_ptr), S_OK);
            assert!(!focused_ptr.is_null());
            assert_eq!(frag_frag_release(focused_ptr), 1);

            host.snapshot.write().unwrap().focused = None;
            let mut empty_focus: *mut c_void = ptr::null_mut();
            assert_eq!(root_get_focus(root_froot, &mut empty_focus), S_OK);
            assert!(empty_focus.is_null());

            // frag_set_focus dispatches SetFocus for enabled node, ignores disabled node.
            let f1 = host.fragment_ptr_addref(NodeId(1)).expect("frag1");
            assert_eq!(frag_set_focus(f1), S_OK);
            assert_eq!(frag_frag_release(f1), 1);

            let f2 = host.fragment_ptr_addref(NodeId(2)).expect("frag2");
            assert_eq!(frag_set_focus(f2), S_OK);
            assert_eq!(frag_frag_release(f2), 1);

            // root_set_focus dispatches SetFocus(NodeId::ROOT).
            let root_frag = ptr::addr_of!((*root.0).fragment_vtbl) as *mut c_void;
            assert_eq!(root_set_focus(root_frag), S_OK);

            drop(root);
        }

        let actions = log.lock().unwrap().clone();
        assert_eq!(
            actions,
            vec![
                A11yAction::SetFocus(NodeId(1)),
                A11yAction::SetFocus(NodeId::ROOT),
            ]
        );
        host.disconnect();
    }
}
