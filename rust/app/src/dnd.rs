//! Drag and drop between the windows, and with other programs (`dragAndDropSource`,
//! `dragAndDropTarget`): downloads go from the list or the "completed" window to a category, a
//! queue or another program; links and text files come from other programs into the home window.
//! Slint only drags inside one window, so this is the drag and drop of Windows (OLE).
//!
//! The drag of our downloads runs in the UI thread, which `SHDoDragDrop` keeps until the drop.
//! It starts from a timer procedure, which the message loop of winit calls outside its own
//! handler: the windows go on drawing under the drag (from a Slint callback they would not).

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};

use atlas_engine::{Engine, ItemStatus};
use slint::platform::{PointerEventButton, WindowEvent};
use slint::{ComponentHandle, LogicalPosition};
use windows::Win32::Foundation::{COLORREF, HGLOBAL, HWND, POINT, POINTL, SIZE};
use windows::Win32::Graphics::Gdi::{
    BITMAPINFO, BITMAPINFOHEADER, CreateDIBSection, DIB_RGB_COLORS, DeleteObject, HBITMAP,
    ScreenToClient,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, CoCreateInstance, DVASPECT_CONTENT, FORMATETC, IDataObject, STGMEDIUM,
    STGMEDIUM_0, TYMED_HGLOBAL,
};
use windows::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows::Win32::System::Ole::{
    CF_HDROP, CF_UNICODETEXT, CLIPBOARD_FORMAT, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK,
    DROPEFFECT_MOVE, DROPEFFECT_NONE, IDropSource, IDropTarget, IDropTarget_Impl, RegisterDragDrop,
    ReleaseStgMedium, RevokeDragDrop,
};
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, ReleaseCapture, VK_LBUTTON, VK_RBUTTON, VK_SHIFT,
};
use windows::Win32::UI::Shell::{
    CLSID_DragDropHelper, DROPFILES, DragQueryFileW, HDROP, IDragSourceHelper,
    IShellItemImageFactory, SHCreateDataObject, SHCreateItemFromParsingName, SHDRAGIMAGE,
    SHDoDragDrop, SIIGBF_ICONONLY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, KillTimer, SM_SWAPBUTTON, SetTimer,
};
use windows::core::{Ref, implement};

use crate::add::Source;
use crate::ui::MainWindow;

/// `it.length() <= 1024 * 1024`: larger files are not read for links.
const LARGEST_LINK_FILE: u64 = 1024 * 1024;

/// A drag of our downloads, waiting for its timer.
struct Pending {
    ids: Vec<i64>,
    files: Vec<PathBuf>,
    hwnd: HWND,
    /// Ends the press in the Slint window: Windows gives the release to the drag.
    release: Box<dyn Fn()>,
}

thread_local! {
    static PENDING: RefCell<Option<Pending>> = const { RefCell::new(None) };
    /// The downloads of the running drag (`DownloadItemListDataFlavor`); empty without one.
    static DRAGGED: RefCell<Vec<i64>> = const { RefCell::new(Vec::new()) };
    /// `currentActiveDrops`: what the text or file over the home window would add.
    static LINKS: RefCell<Vec<Source>> = const { RefCell::new(Vec::new()) };
}

pub(crate) fn native_window(window: &slint::Window) -> Option<HWND> {
    use slint::winit_030::WinitWindowAccessor;
    use slint::winit_030::winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    window
        .with_winit_window(|w| match w.window_handle().ok()?.as_raw() {
            RawWindowHandle::Win32(h) => Some(HWND(h.hwnd.get() as *mut _)),
            _ => None,
        })
        .flatten()
}

/// The files other programs get (`javaFileListFlavor`). Kotlin gives the unfinished and the
/// deleted ones too, which no program can take.
fn files_of(engine: &Engine, ids: &[i64]) -> Vec<PathBuf> {
    ids.iter()
        .filter_map(|id| engine.snapshot(u64::try_from(*id).ok()?))
        .filter(|s| s.status == ItemStatus::Completed)
        .map(|s| s.output_file())
        .filter(|f| f.is_file())
        .collect()
}

/// `dragAndDropSource`: the button is down in `component` and the pointer moved.
pub fn start<C: ComponentHandle + 'static>(component: &C, engine: &Engine, ids: Vec<i64>) {
    let busy = PENDING.with(|p| p.borrow().is_some()) || DRAGGED.with(|d| !d.borrow().is_empty());
    let Some(hwnd) = native_window(component.window()) else {
        return;
    };
    if busy || ids.is_empty() {
        return;
    }
    let weak = component.as_weak();
    let pending = Pending {
        files: files_of(engine, &ids),
        ids,
        hwnd,
        release: Box::new(move || {
            if let Some(c) = weak.upgrade() {
                release_pointer(c.window());
            }
        }),
    };
    PENDING.with(|p| *p.borrow_mut() = Some(pending));
    // SAFETY: a timer of this thread without a window; `run` stops it.
    if unsafe { SetTimer(None, 0, 0, Some(run)) } == 0 {
        PENDING.with(|p| p.borrow_mut().take());
    }
}

/// The left button comes up outside every element, so nothing is clicked.
fn release_pointer(window: &slint::Window) {
    window.dispatch_event(WindowEvent::PointerReleased {
        position: LogicalPosition::new(-1.0, -1.0),
        button: PointerEventButton::Left,
    });
    window.dispatch_event(WindowEvent::PointerExited);
}

/// Whether the main button is still down, also with swapped buttons.
fn button_down() -> bool {
    // SAFETY: plain state queries.
    unsafe {
        let key = if GetSystemMetrics(SM_SWAPBUTTON) != 0 {
            VK_RBUTTON
        } else {
            VK_LBUTTON
        };
        GetAsyncKeyState(i32::from(key.0)) < 0
    }
}

unsafe extern "system" fn run(_: HWND, _: u32, timer: usize, _: u32) {
    // SAFETY: the timer of `start`.
    unsafe {
        let _ = KillTimer(None, timer);
    }
    let Some(drag) = PENDING.with(|p| p.borrow_mut().take()) else {
        return;
    };
    if !button_down() {
        return;
    }
    (drag.release)();
    let Ok(data) = data_object(&drag.files) else {
        return;
    };
    // Without a picture Windows draws a white square; a drag works without one all the same.
    let _ = set_picture(&data, drag.files.first().map(PathBuf::as_path));
    // Shift moves the files, else they are copied.
    // SAFETY: plain state query.
    let shift = unsafe { GetAsyncKeyState(i32::from(VK_SHIFT.0)) } < 0;
    let effect = if shift {
        DROPEFFECT_MOVE
    } else {
        DROPEFFECT_COPY
    };
    DRAGGED.with(|d| *d.borrow_mut() = drag.ids);
    // SAFETY: the window and the data live until the call returns; this is the UI thread, where
    // winit has started OLE.
    unsafe {
        let _ = ReleaseCapture();
        let _ = SHDoDragDrop(Some(drag.hwnd), &data, None::<&IDropSource>, effect);
    }
    DRAGGED.with(|d| d.borrow_mut().clear());
}

/// `DROPFILES` with the paths, each ended by a zero and one more at the end.
fn hdrop(files: &[PathBuf]) -> Vec<u8> {
    use std::os::windows::ffi::OsStrExt;
    let mut bytes = vec![0u8; size_of::<DROPFILES>()];
    // `pFiles` first, `fWide` last: the place of the paths, and that they are UTF-16.
    let offset = bytes.len() as u32;
    bytes[..4].copy_from_slice(&offset.to_le_bytes());
    let end = bytes.len();
    bytes[end - 4..].copy_from_slice(&1u32.to_le_bytes());
    for f in files {
        for unit in f.as_os_str().encode_wide().chain([0]) {
            bytes.extend(unit.to_le_bytes());
        }
    }
    bytes.extend([0, 0]);
    bytes
}

fn format(id: CLIPBOARD_FORMAT) -> FORMATETC {
    FORMATETC {
        cfFormat: id.0,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
    }
}

/// The data of a drag: the files, or nothing another program can take.
fn data_object(files: &[PathBuf]) -> windows::core::Result<IDataObject> {
    // SAFETY: an empty data object of the shell.
    let data: IDataObject = unsafe { SHCreateDataObject(None, None, None::<&IDataObject>)? };
    if !files.is_empty() {
        set_data(&data, CF_HDROP, &hdrop(files))?;
    }
    Ok(data)
}

fn set_data(data: &IDataObject, id: CLIPBOARD_FORMAT, bytes: &[u8]) -> windows::core::Result<()> {
    // SAFETY: the memory is as large as `bytes`; with `true` the data object frees it.
    unsafe {
        let memory = GlobalAlloc(GMEM_MOVEABLE, bytes.len())?;
        let at = GlobalLock(memory);
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), at.cast(), bytes.len());
        let _ = GlobalUnlock(memory);
        let medium = STGMEDIUM {
            tymed: TYMED_HGLOBAL.0 as u32,
            u: STGMEDIUM_0 { hGlobal: memory },
            pUnkForRelease: std::mem::ManuallyDrop::new(None),
        };
        data.SetData(&format(id), &medium, true)
    }
}

/// What the pointer carries: the icon of `file`, or nothing to see without a file
/// (`drawDragDecoration = {}`).
fn set_picture(data: &IDataObject, file: Option<&Path>) -> windows::core::Result<()> {
    let (bitmap, side) = match file.and_then(|f| file_icon(f).ok()) {
        Some(icon) => (icon, ICON_SIDE),
        None => (clear_bitmap()?, 1),
    };
    let picture = SHDRAGIMAGE {
        sizeDragImage: SIZE { cx: side, cy: side },
        // The pointer is at the middle of the lower edge, as in Explorer.
        ptOffset: POINT {
            x: side / 2,
            y: side,
        },
        hbmpDragImage: bitmap,
        crColorKey: COLORREF(0xFFFF_FFFF),
    };
    // SAFETY: COM runs on this thread (OLE). The helper owns the bitmap once it took it.
    unsafe {
        let done = CoCreateInstance(&CLSID_DragDropHelper, None, CLSCTX_INPROC_SERVER)
            .and_then(|helper: IDragSourceHelper| helper.InitializeFromBitmap(&picture, data));
        if done.is_err() {
            let _ = DeleteObject(bitmap.into());
        }
        done
    }
}

/// The side of the icon under the pointer, in pixels.
const ICON_SIDE: i32 = 48;

/// The icon Explorer shows for `file`.
fn file_icon(file: &Path) -> windows::core::Result<HBITMAP> {
    let path = windows::core::HSTRING::from(file);
    let size = SIZE {
        cx: ICON_SIDE,
        cy: ICON_SIDE,
    };
    // SAFETY: `path` lives until the call returns; the caller owns the bitmap.
    unsafe {
        let item: IShellItemImageFactory = SHCreateItemFromParsingName(&path, None)?;
        item.GetImage(size, SIIGBF_ICONONLY)
    }
}

/// One transparent pixel.
fn clear_bitmap() -> windows::core::Result<HBITMAP> {
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: 1,
            biHeight: 1,
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits = std::ptr::null_mut();
    // SAFETY: `info` and `bits` live until the call returns; new bits are zero.
    unsafe { CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0) }
}

/// The data in `id`, read by `read`; `None` when the drag does not have it.
fn with_data<R>(
    data: &IDataObject,
    id: CLIPBOARD_FORMAT,
    read: impl FnOnce(HGLOBAL) -> R,
) -> Option<R> {
    // SAFETY: the medium is an `HGLOBAL` as asked for, and is released once.
    unsafe {
        let mut medium = data.GetData(&format(id)).ok()?;
        let result = (medium.tymed == TYMED_HGLOBAL.0 as u32).then(|| read(medium.u.hGlobal));
        ReleaseStgMedium(&mut medium);
        result
    }
}

/// `stringFlavor`.
fn text_of(data: &IDataObject) -> Option<String> {
    with_data(data, CF_UNICODETEXT, |memory| {
        // SAFETY: the memory is read within its size, before it is unlocked.
        unsafe {
            let at = GlobalLock(memory).cast::<u16>();
            if at.is_null() {
                return String::new();
            }
            let all = std::slice::from_raw_parts(at, GlobalSize(memory) / 2);
            let end = all.iter().position(|&u| u == 0).unwrap_or(all.len());
            let text = String::from_utf16_lossy(&all[..end]);
            let _ = GlobalUnlock(memory);
            text
        }
    })
}

/// `javaFileListFlavor`.
fn files_in(data: &IDataObject) -> Option<Vec<PathBuf>> {
    use std::os::windows::ffi::OsStringExt;
    with_data(data, CF_HDROP, |memory| {
        let drop = HDROP(memory.0);
        // SAFETY: `drop` is a `CF_HDROP` memory; the buffers have the length the call gave.
        unsafe {
            (0..DragQueryFileW(drop, u32::MAX, None))
                .map(|i| {
                    let mut name = vec![0u16; DragQueryFileW(drop, i, None) as usize + 1];
                    let length = DragQueryFileW(drop, i, Some(&mut name)) as usize;
                    std::ffi::OsString::from_wide(&name[..length]).into()
                })
                .collect()
        }
    })
}

/// `onExternalFilesDraggedIn`: the links in the first file that is not too large.
fn links_in_files(files: &[PathBuf]) -> Vec<Source> {
    let small = |f: &&PathBuf| {
        std::fs::metadata(f.as_path()).is_ok_and(|m| m.is_file() && m.len() <= LARGEST_LINK_FILE)
    };
    files
        .iter()
        .find(small)
        .and_then(|f| read_text(f))
        .map(|text| crate::share::sources_in(&text))
        .unwrap_or_default()
}

fn read_text(file: &Path) -> Option<String> {
    let bytes = std::fs::read(file).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// What is over the home window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Over {
    #[default]
    Nothing,
    /// Our downloads: for a category or a queue.
    Downloads,
    /// Text or files of another program.
    Links,
}

/// `dragAndDropTarget`s of the home page, of its categories and of its queues.
#[implement(IDropTarget)]
struct Target {
    window: slint::Weak<MainWindow>,
    hwnd: HWND,
    over: Cell<Over>,
    /// The effects the source allows, from `DragEnter` on.
    accepted: Cell<DROPEFFECT>,
}

impl Target {
    fn new(window: &MainWindow, hwnd: HWND) -> Self {
        Target {
            window: window.as_weak(),
            hwnd,
            over: Cell::default(),
            accepted: Cell::new(DROPEFFECT_NONE),
        }
    }

    /// The pointer of a drag moved: the row under it says its key (`drop-key`).
    fn moved(&self, w: &MainWindow, at: &POINTL) {
        let mut point = POINT { x: at.x, y: at.y };
        // SAFETY: `point` is a local.
        unsafe {
            let _ = ScreenToClient(self.hwnd, &mut point);
        }
        let scale = w.window().scale_factor();
        row_under(
            w,
            LogicalPosition::new(point.x as f32 / scale, point.y as f32 / scale),
        );
    }

    fn effect(&self, w: &MainWindow) -> DROPEFFECT {
        match self.over.get() {
            Over::Downloads if !w.get_drop_key().is_empty() => self.accepted.get(),
            Over::Links => self.accepted.get(),
            _ => DROPEFFECT_NONE,
        }
    }

    fn end(&self, w: &MainWindow) {
        if self.over.replace(Over::Nothing) == Over::Downloads {
            w.window().dispatch_event(WindowEvent::PointerExited);
        }
        w.set_items_dragging(false);
        w.set_drop_key("".into());
        w.set_drop_open(false);
    }
}

/// Moves Slint's pointer; a category or queue under it puts its key into `drop-key`.
fn row_under(w: &MainWindow, position: LogicalPosition) {
    w.set_drop_key("".into());
    w.window()
        .dispatch_event(WindowEvent::PointerMoved { position });
}

/// Of what the source allows, a copy or a link for foreign data (a move would delete the text
/// in its program), anything for our own.
fn accept(allowed: DROPEFFECT, over: Over) -> DROPEFFECT {
    let order: &[DROPEFFECT] = if over == Over::Downloads {
        &[DROPEFFECT_COPY, DROPEFFECT_MOVE]
    } else {
        &[DROPEFFECT_COPY, DROPEFFECT_LINK]
    };
    order
        .iter()
        .copied()
        .find(|e| allowed.contains(*e))
        .unwrap_or(DROPEFFECT_NONE)
}

impl IDropTarget_Impl for Target_Impl {
    fn DragEnter(
        &self,
        data: Ref<IDataObject>,
        _: MODIFIERKEYS_FLAGS,
        at: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> windows::core::Result<()> {
        // SAFETY: OLE gives a valid pointer.
        let effect = unsafe { &mut *effect };
        let Some(w) = self.window.upgrade() else {
            *effect = DROPEFFECT_NONE;
            return Ok(());
        };
        let over = if DRAGGED.with(|d| !d.borrow().is_empty()) {
            w.set_items_dragging(true);
            self.moved(&w, at);
            Over::Downloads
        } else {
            let data = data.ok()?;
            // Text first: a dragged link of a browser has files and text.
            let links = match text_of(data) {
                Some(text) => Some(crate::share::sources_in(&text)),
                None => files_in(data).map(|files| links_in_files(&files)),
            };
            match links {
                Some(links) => {
                    w.set_drop_links(i32::try_from(links.len()).unwrap_or(i32::MAX));
                    w.set_drop_open(true);
                    LINKS.with(|l| *l.borrow_mut() = links);
                    Over::Links
                }
                None => Over::Nothing,
            }
        };
        self.over.set(over);
        self.accepted.set(accept(*effect, over));
        *effect = self.effect(&w);
        Ok(())
    }

    fn DragOver(
        &self,
        _: MODIFIERKEYS_FLAGS,
        at: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> windows::core::Result<()> {
        // SAFETY: OLE gives a valid pointer.
        let effect = unsafe { &mut *effect };
        let Some(w) = self.window.upgrade() else {
            *effect = DROPEFFECT_NONE;
            return Ok(());
        };
        if self.over.get() == Over::Downloads {
            self.moved(&w, at);
            // Our own drag holds winit's loop, which runs these.
            slint::platform::update_timers_and_animations();
        }
        *effect = self.effect(&w);
        Ok(())
    }

    fn DragLeave(&self) -> windows::core::Result<()> {
        LINKS.with(|l| l.borrow_mut().clear());
        if let Some(w) = self.window.upgrade() {
            self.end(&w);
        }
        Ok(())
    }

    fn Drop(
        &self,
        _: Ref<IDataObject>,
        _: MODIFIERKEYS_FLAGS,
        at: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> windows::core::Result<()> {
        // SAFETY: OLE gives a valid pointer.
        let effect = unsafe { &mut *effect };
        let links = LINKS.with(|l| std::mem::take(&mut *l.borrow_mut()));
        let Some(w) = self.window.upgrade() else {
            *effect = DROPEFFECT_NONE;
            return Ok(());
        };
        let over = self.over.get();
        if over == Over::Downloads {
            self.moved(&w, at);
        }
        *effect = self.effect(&w);
        let key = w.get_drop_key();
        self.end(&w);
        match over {
            Over::Downloads if !key.is_empty() => w.invoke_items_dropped(key),
            // The other program waits for this call: the add window opens after it.
            Over::Links => slint::Timer::single_shot(std::time::Duration::ZERO, move || {
                crate::add::open_sources(links);
            }),
            _ => {}
        }
        Ok(())
    }
}

/// The downloads of the running drag.
pub fn dragged() -> Vec<i64> {
    DRAGGED.with(|d| d.borrow().clone())
}

/// Makes the native home window a drop target, instead of winit's, which only takes files. A
/// closed window gets a new native one when it opens again.
pub fn register(window: &MainWindow) {
    let Some(hwnd) = native_window(window.window()) else {
        return;
    };
    let target: IDropTarget = Target::new(window, hwnd).into();
    // SAFETY: the window belongs to this thread; OLE keeps its own reference to the target.
    unsafe {
        let _ = RevokeDragDrop(hwnd);
        if let Err(e) = RegisterDragDrop(hwnd, &target) {
            eprintln!("drag and drop does not work: {e}");
        }
    }
}

#[cfg(test)]
#[path = "dnd_tests.rs"]
mod tests;
