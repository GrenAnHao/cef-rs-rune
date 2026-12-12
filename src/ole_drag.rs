//! Win32 OLE drag-and-drop bridge (COM `IDataObject`, `IDropSource`, `IDropTarget`,
//! `IDragSourceHelper`, and `IDropTargetHelper`) for `CefRuneBrowser`.
//!
//! Uses direct `#[repr(C)]` COM vtables and Win32 FFI with zero external Win32
//! crate additions to `Cargo.lock`.

use std::{
    cell::{Cell, RefCell},
    ffi::c_void,
    num::NonZeroUsize,
    ptr,
    rc::Rc,
    sync::{
        OnceLock,
        atomic::{AtomicU32, AtomicU64, Ordering},
    },
};

use cef_rs_core::{
    inbound_drag::{
        InboundDragCommand, InboundDragPayload, MAX_INBOUND_DRAG_FILES, MAX_INBOUND_HTML_BYTES,
        MAX_INBOUND_TEXT_BYTES, MAX_INBOUND_URL_BYTES, parse_cf_html_fragment,
    },
    outbound_drag::{
        DRAG_OP_COPY, DRAG_OP_LINK, DRAG_OP_MOVE, DragImage, DragOperationMask, DragSessionId,
        DraggedFileContents, DraggedPayload, OutboundDragStart,
    },
    ports::MouseModifiers,
};

// ============================================================================
// Win32 / COM Constants & Types (x86_64 MSVC)
// ============================================================================

const S_OK: i32 = 0;
const S_FALSE: i32 = 1;
const E_NOINTERFACE: i32 = -2_147_467_262_i32; // 0x80004002
const E_POINTER: i32 = -2_147_467_261_i32; // 0x80004003
const E_FAIL: i32 = -2_147_467_259_i32; // 0x80004005
const E_INVALIDARG: i32 = -2_147_024_809_i32; // 0x80070057
const E_OUTOFMEMORY: i32 = -2_147_024_882_i32; // 0x8007000E
const E_NOTIMPL: i32 = -2_147_467_263_i32; // 0x80004001
const DV_E_FORMATETC: i32 = -2_147_221_404_i32; // 0x80040064
const DV_E_LINDEX: i32 = -2_147_221_400_i32; // 0x80040068
const DV_E_TYMED: i32 = -2_147_221_399_i32; // 0x80040069
const DV_E_DVASPECT: i32 = -2_147_221_397_i32; // 0x8004006B
const OLE_E_ADVISENOTSUPPORTED: i32 = -2_147_221_501_i32; // 0x80040003
const DATA_S_SAMEFORMATETC: i32 = 0x0004_0130;
const DRAGDROP_S_DROP: i32 = 0x0004_0100;
const DRAGDROP_S_CANCEL: i32 = 0x0004_0101;
const DRAGDROP_S_USEDEFAULTCURSORS: i32 = 0x0004_0102;

const DROPEFFECT_NONE: u32 = 0;
const DROPEFFECT_COPY: u32 = 1;
const DROPEFFECT_MOVE: u32 = 2;
const DROPEFFECT_LINK: u32 = 4;

const MK_LBUTTON: u32 = 0x0001;
const MK_SHIFT: u32 = 0x0004;
const MK_CONTROL: u32 = 0x0008;
const MK_ALT: u32 = 0x0020;

const CF_UNICODETEXT: u16 = 13;
const CF_HDROP: u16 = 15;

const DVASPECT_CONTENT: u32 = 1;
const TYMED_HGLOBAL: u32 = 1;
const TYMED_ISTREAM: u32 = 4;
const TYMED_ISTORAGE: u32 = 8;
const DATADIR_GET: u32 = 1;

const CLSCTX_INPROC_SERVER: u32 = 1;
const DSH_ALLOWDROPDESCRIPTIONTEXT: u32 = 1;

const GMEM_MOVEABLE: u32 = 0x0002;
const GMEM_ZEROINIT: u32 = 0x0040;
const BI_RGB: u32 = 0;
const DIB_RGB_COLORS: u32 = 0;

const FD_FILESIZE: u32 = 0x0000_0040;
const FD_PROGRESSUI: u32 = 0x0000_4000;

const HWND_MESSAGE: isize = -3;
const GWLP_USERDATA: i32 = -21;
const WM_DESTROY: u32 = 0x0002;
const WM_NCDESTROY: u32 = 0x0082;
const WM_APP_RUN_DRAG: u32 = 0x8000 + 0x42;

const OLE_SUBCLASS_ID: usize = 0x4345_464F; // "CEFO"
const OLE_PROP_UTF16: &[u16] = &[
    b'C' as u16,
    b'e' as u16,
    b'f' as u16,
    b'R' as u16,
    b's' as u16,
    b'R' as u16,
    b'u' as u16,
    b'n' as u16,
    b'e' as u16,
    b'.' as u16,
    b'O' as u16,
    b'l' as u16,
    b'e' as u16,
    b'D' as u16,
    b'r' as u16,
    b'a' as u16,
    b'g' as u16,
    0,
];

#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq)]
struct Guid {
    data1: u32,
    data2: u16,
    data3: u16,
    data4: [u8; 8],
}

impl Guid {
    const fn from_u128(uuid: u128) -> Self {
        Self {
            data1: (uuid >> 96) as u32,
            data2: ((uuid >> 80) & 0xffff) as u16,
            data3: ((uuid >> 64) & 0xffff) as u16,
            data4: (uuid as u64).to_be_bytes(),
        }
    }
}

const IID_IUNKNOWN: Guid = Guid::from_u128(0x0000_0000_0000_0000_c000_0000_0000_0046);
const IID_IDATAOBJECT: Guid = Guid::from_u128(0x0000_010e_0000_0000_c000_0000_0000_0046);
const IID_IENUMFORMATETC: Guid = Guid::from_u128(0x0000_0103_0000_0000_c000_0000_0000_0046);
const IID_IDROPSOURCE: Guid = Guid::from_u128(0x0000_0121_0000_0000_c000_0000_0000_0046);
const IID_IDROPTARGET: Guid = Guid::from_u128(0x0000_0122_0000_0000_c000_0000_0000_0046);
const CLSID_DRAG_DROP_HELPER: Guid = Guid::from_u128(0x4657_278a_411b_11d2_839a_00c0_4fd9_18d0);
const IID_IDRAG_SOURCE_HELPER: Guid = Guid::from_u128(0xde5b_f786_477a_11d2_839d_00c0_4fd9_18d0);
const IID_IDRAG_SOURCE_HELPER2: Guid = Guid::from_u128(0x83e0_7d0d_0c5f_4163_bf1a_60b2_7405_1e40);
const IID_IDROP_TARGET_HELPER: Guid = Guid::from_u128(0x4657_278b_411b_11d2_839a_00c0_4fd9_18d0);

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Point {
    x: i32,
    y: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct PointL {
    x: i32,
    y: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Size {
    cx: i32,
    cy: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct FileTime {
    dw_low_date_time: u32,
    dw_high_date_time: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct FormatEtc {
    cf_format: u16,
    ptd: *mut c_void,
    dw_aspect: u32,
    lindex: i32,
    tymed: u32,
}

impl Default for FormatEtc {
    fn default() -> Self {
        Self {
            cf_format: 0,
            ptd: ptr::null_mut(),
            dw_aspect: 0,
            lindex: -1,
            tymed: 0,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
struct StgMedium {
    tymed: u32,
    data: usize,
    p_unk_for_release: *mut c_void,
}

impl Default for StgMedium {
    fn default() -> Self {
        Self {
            tymed: 0,
            data: 0,
            p_unk_for_release: ptr::null_mut(),
        }
    }
}

#[repr(C, packed(1))]
#[derive(Clone, Copy, Default)]
struct DropFiles {
    p_files: u32,
    pt: Point,
    f_nc: i32,
    f_wide: i32,
}

#[repr(C, packed(1))]
#[derive(Clone, Copy)]
struct FileDescriptorW {
    dw_flags: u32,
    clsid: Guid,
    sizel: Size,
    pointl: PointL,
    dw_file_attributes: u32,
    ft_creation_time: FileTime,
    ft_last_access_time: FileTime,
    ft_last_write_time: FileTime,
    n_file_size_high: u32,
    n_file_size_low: u32,
    c_file_name: [u16; 260],
}

impl Default for FileDescriptorW {
    fn default() -> Self {
        // SAFETY: All-zero bit pattern is valid for this plain C struct.
        unsafe { std::mem::zeroed() }
    }
}

#[repr(C, packed(1))]
#[derive(Clone, Copy)]
struct FileGroupDescriptorW {
    c_items: u32,
    fgd: [FileDescriptorW; 1],
}

impl Default for FileGroupDescriptorW {
    fn default() -> Self {
        // SAFETY: All-zero bit pattern is valid for this plain C struct.
        unsafe { std::mem::zeroed() }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct ShDragImage {
    size_drag_image: Size,
    pt_offset: Point,
    hbmp_drag_image: isize,
    cr_color_key: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct BitmapInfoHeader {
    bi_size: u32,
    bi_width: i32,
    bi_height: i32,
    bi_planes: u16,
    bi_bit_count: u16,
    bi_compression: u32,
    bi_size_image: u32,
    bi_x_pels_per_meter: i32,
    bi_y_pels_per_meter: i32,
    bi_clr_used: u32,
    bi_clr_important: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct BitmapInfo {
    bmi_header: BitmapInfoHeader,
    bmi_colors: [u32; 1],
}

#[repr(C)]
struct WndClassExW {
    cb_size: u32,
    style: u32,
    lpfn_wnd_proc: Option<unsafe extern "system" fn(isize, u32, usize, isize) -> isize>,
    cb_cls_extra: i32,
    cb_wnd_extra: i32,
    h_instance: isize,
    h_icon: isize,
    h_cursor: isize,
    hbr_background: isize,
    lpsz_menu_name: *const u16,
    lpsz_class_name: *const u16,
    h_icon_sm: isize,
}

const _: () = assert!(std::mem::size_of::<Guid>() == 16);
const _: () = assert!(std::mem::size_of::<FormatEtc>() == 32);
const _: () = assert!(std::mem::size_of::<StgMedium>() == 24);
const _: () = assert!(std::mem::size_of::<DropFiles>() == 20);
const _: () = assert!(std::mem::size_of::<FileDescriptorW>() == 592);
const _: () = assert!(std::mem::size_of::<FileGroupDescriptorW>() == 596);
const _: () = assert!(std::mem::size_of::<ShDragImage>() == 32);
const _: () = assert!(std::mem::size_of::<BitmapInfoHeader>() == 40);
const _: () = assert!(std::mem::size_of::<WndClassExW>() == 80);

// ============================================================================
// COM Vtables
// ============================================================================

#[repr(C)]
struct IUnknownVtbl {
    query_interface: unsafe extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void) -> i32,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
}

#[repr(C)]
struct IDataObjectVtbl {
    base: IUnknownVtbl,
    get_data: unsafe extern "system" fn(*mut c_void, *const FormatEtc, *mut StgMedium) -> i32,
    get_data_here: unsafe extern "system" fn(*mut c_void, *const FormatEtc, *mut StgMedium) -> i32,
    query_get_data: unsafe extern "system" fn(*mut c_void, *const FormatEtc) -> i32,
    get_canonical_format_etc:
        unsafe extern "system" fn(*mut c_void, *const FormatEtc, *mut FormatEtc) -> i32,
    set_data:
        unsafe extern "system" fn(*mut c_void, *const FormatEtc, *const StgMedium, i32) -> i32,
    enum_format_etc: unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> i32,
    d_advise:
        unsafe extern "system" fn(*mut c_void, *const FormatEtc, u32, *mut c_void, *mut u32) -> i32,
    d_unadvise: unsafe extern "system" fn(*mut c_void, u32) -> i32,
    enum_d_advise: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> i32,
}

#[repr(C)]
struct IEnumFormatEtcVtbl {
    base: IUnknownVtbl,
    next: unsafe extern "system" fn(*mut c_void, u32, *mut FormatEtc, *mut u32) -> i32,
    skip: unsafe extern "system" fn(*mut c_void, u32) -> i32,
    reset: unsafe extern "system" fn(*mut c_void) -> i32,
    clone: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> i32,
}

#[repr(C)]
struct IDropSourceVtbl {
    base: IUnknownVtbl,
    query_continue_drag: unsafe extern "system" fn(*mut c_void, i32, u32) -> i32,
    give_feedback: unsafe extern "system" fn(*mut c_void, u32) -> i32,
}

#[repr(C)]
struct IDropTargetVtbl {
    base: IUnknownVtbl,
    drag_enter: unsafe extern "system" fn(*mut c_void, *mut c_void, u32, PointL, *mut u32) -> i32,
    drag_over: unsafe extern "system" fn(*mut c_void, u32, PointL, *mut u32) -> i32,
    drag_leave: unsafe extern "system" fn(*mut c_void) -> i32,
    drop: unsafe extern "system" fn(*mut c_void, *mut c_void, u32, PointL, *mut u32) -> i32,
}

#[repr(C)]
struct IDragSourceHelperVtbl {
    base: IUnknownVtbl,
    initialize_from_bitmap:
        unsafe extern "system" fn(*mut c_void, *const ShDragImage, *mut c_void) -> i32,
    initialize_from_window:
        unsafe extern "system" fn(*mut c_void, isize, *const Point, *mut c_void) -> i32,
}

#[repr(C)]
struct IDragSourceHelper2Vtbl {
    base: IDragSourceHelperVtbl,
    set_flags: unsafe extern "system" fn(*mut c_void, u32) -> i32,
}

#[repr(C)]
struct IDropTargetHelperVtbl {
    base: IUnknownVtbl,
    drag_enter:
        unsafe extern "system" fn(*mut c_void, isize, *mut c_void, *const Point, u32) -> i32,
    drag_leave: unsafe extern "system" fn(*mut c_void) -> i32,
    drag_over: unsafe extern "system" fn(*mut c_void, *const Point, u32) -> i32,
    drop: unsafe extern "system" fn(*mut c_void, *mut c_void, *const Point, u32) -> i32,
    show: unsafe extern "system" fn(*mut c_void, i32) -> i32,
}

// ============================================================================
// Native Win32 FFI Bindings
// ============================================================================

type SubclassProc = unsafe extern "system" fn(
    hwnd: isize,
    msg: u32,
    wparam: usize,
    lparam: isize,
    id_subclass: usize,
    ref_data: usize,
) -> isize;

#[link(name = "ole32")]
unsafe extern "system" {
    fn OleInitialize(pv_reserved: *mut c_void) -> i32;
    fn OleUninitialize();
    fn RegisterDragDrop(hwnd: isize, p_drop_target: *mut c_void) -> i32;
    fn RevokeDragDrop(hwnd: isize) -> i32;
    fn DoDragDrop(
        p_data_obj: *mut c_void,
        p_drop_source: *mut c_void,
        dw_ok_effects: u32,
        pdw_effect: *mut u32,
    ) -> i32;
    fn ReleaseStgMedium(p_medium: *mut StgMedium);
    fn CoCreateInstance(
        rclsid: *const Guid,
        p_unk_outer: *mut c_void,
        dw_cls_context: u32,
        riid: *const Guid,
        ppv: *mut *mut c_void,
    ) -> i32;
    fn CreateStreamOnHGlobal(
        hglobal: *mut c_void,
        f_delete_on_release: i32,
        ppstm: *mut *mut c_void,
    ) -> i32;
}

#[link(name = "shell32")]
unsafe extern "system" {
    fn DragQueryFileW(hdrop: *mut c_void, i_file: u32, lpsz_file: *mut u16, cch: u32) -> u32;
}

#[link(name = "user32")]
unsafe extern "system" {
    fn RegisterClipboardFormatW(lpsz_format: *const u16) -> u32;
    fn ScreenToClient(hwnd: isize, lp_point: *mut Point) -> i32;
    fn GetCursorPos(lp_point: *mut Point) -> i32;
    fn GetDpiForWindow(hwnd: isize) -> u32;
    fn IsWindow(hwnd: isize) -> i32;
    fn GetWindowThreadProcessId(hwnd: isize, lpdw_process_id: *mut u32) -> u32;
    fn RegisterClassExW(lpwcx: *const WndClassExW) -> u16;
    fn CreateWindowExW(
        dw_ex_style: u32,
        lp_class_name: *const u16,
        lp_window_name: *const u16,
        dw_style: u32,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        hwnd_parent: isize,
        h_menu: isize,
        h_instance: isize,
        lp_param: *mut c_void,
    ) -> isize;
    fn DestroyWindow(hwnd: isize) -> i32;
    fn DefWindowProcW(hwnd: isize, msg: u32, wparam: usize, lparam: isize) -> isize;
    fn PostMessageW(hwnd: isize, msg: u32, wparam: usize, lparam: isize) -> i32;
    fn SetWindowLongPtrW(hwnd: isize, n_index: i32, dw_new_long: isize) -> isize;
    fn GetPropW(hwnd: isize, lp_string: *const u16) -> isize;
    fn SetPropW(hwnd: isize, lp_string: *const u16, h_data: isize) -> i32;
    fn RemovePropW(hwnd: isize, lp_string: *const u16) -> isize;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GlobalAlloc(u_flags: u32, dw_bytes: usize) -> *mut c_void;
    fn GlobalLock(h_mem: *mut c_void) -> *mut c_void;
    fn GlobalUnlock(h_mem: *mut c_void) -> i32;
    fn GlobalFree(h_mem: *mut c_void) -> *mut c_void;
    fn GlobalSize(h_mem: *mut c_void) -> usize;
    fn GetCurrentThreadId() -> u32;
    fn GetModuleHandleW(lp_module_name: *const u16) -> isize;
}

#[link(name = "gdi32")]
unsafe extern "system" {
    fn CreateDIBSection(
        hdc: isize,
        pbmi: *const BitmapInfo,
        usage: u32,
        ppv_bits: *mut *mut c_void,
        h_section: *mut c_void,
        offset: u32,
    ) -> isize;
    fn DeleteObject(ho: isize) -> i32;
}

#[link(name = "comctl32")]
unsafe extern "system" {
    fn DefSubclassProc(hwnd: isize, msg: u32, wparam: usize, lparam: isize) -> isize;
    fn RemoveWindowSubclass(hwnd: isize, pfn_subclass: Option<SubclassProc>, id: usize) -> i32;
    fn SetWindowSubclass(
        hwnd: isize,
        pfn_subclass: Option<SubclassProc>,
        id: usize,
        ref_data: usize,
    ) -> i32;
}

// ============================================================================
// Clipboard Formats & Pure Encoding / Effect / Modifier Helpers
// ============================================================================

fn utf16_nul(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn register_format(name: &str) -> u16 {
    let wide = utf16_nul(name);
    // SAFETY: `wide` is NUL-terminated UTF-16.
    (unsafe { RegisterClipboardFormatW(wide.as_ptr()) }) as u16
}

fn cf_html() -> u16 {
    static FMT: OnceLock<u16> = OnceLock::new();
    *FMT.get_or_init(|| register_format("HTML Format"))
}

fn cf_url_w() -> u16 {
    static FMT: OnceLock<u16> = OnceLock::new();
    *FMT.get_or_init(|| register_format("UniformResourceLocatorW"))
}

fn cf_url_a() -> u16 {
    static FMT: OnceLock<u16> = OnceLock::new();
    *FMT.get_or_init(|| register_format("UniformResourceLocator"))
}

fn cf_file_descriptor_w() -> u16 {
    static FMT: OnceLock<u16> = OnceLock::new();
    *FMT.get_or_init(|| register_format("FileGroupDescriptorW"))
}

fn cf_file_contents() -> u16 {
    static FMT: OnceLock<u16> = OnceLock::new();
    *FMT.get_or_init(|| register_format("FileContents"))
}

/// Formats an HTML fragment into Windows `CF_HTML` (`HTML Format`) bytes with exact
/// UTF-8 byte offsets and trailing NUL terminator.
pub(crate) fn build_cf_html(fragment: &str, source_url: Option<&str>) -> Vec<u8> {
    let source_line = match source_url
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.contains('\r') && !s.contains('\n') && !s.contains('\0'))
    {
        Some(url) => format!("SourceURL:{url}\r\n"),
        None => String::new(),
    };
    let prefix = "<html><body><!--StartFragment-->";
    let suffix = "<!--EndFragment--></body></html>";
    let header_len = format!(
        "Version:0.9\r\nStartHTML:{:010}\r\nEndHTML:{:010}\r\nStartFragment:{:010}\r\nEndFragment:{:010}\r\n{}",
        0, 0, 0, 0, source_line
    )
    .len();
    let start_html = header_len;
    let start_fragment = start_html + prefix.len();
    let end_fragment = start_fragment + fragment.len();
    let end_html = end_fragment + suffix.len();
    let header = format!(
        "Version:0.9\r\nStartHTML:{start_html:010}\r\nEndHTML:{end_html:010}\r\nStartFragment:{start_fragment:010}\r\nEndFragment:{end_fragment:010}\r\n{source_line}"
    );
    let mut out = Vec::with_capacity(end_html + 1);
    out.extend_from_slice(header.as_bytes());
    out.extend_from_slice(prefix.as_bytes());
    out.extend_from_slice(fragment.as_bytes());
    out.extend_from_slice(suffix.as_bytes());
    out.push(0);
    out
}

/// Formats wide `CF_HDROP` (`DROPFILES` + NUL-separated UTF-16LE paths + double NUL).
pub(crate) fn build_hdrop_bytes(paths: &[String]) -> Vec<u8> {
    let header = DropFiles {
        p_files: std::mem::size_of::<DropFiles>() as u32,
        pt: Point::default(),
        f_nc: 0,
        f_wide: 1,
    };
    let mut out = Vec::with_capacity(std::mem::size_of::<DropFiles>() + 64);
    // SAFETY: `DropFiles` is `#[repr(C, packed(1))]` with no uninitialized padding.
    let header_bytes = unsafe {
        std::slice::from_raw_parts(
            (&raw const header).cast::<u8>(),
            std::mem::size_of::<DropFiles>(),
        )
    };
    out.extend_from_slice(header_bytes);
    for path in paths {
        let win_path = path.replace('/', "\\");
        for unit in win_path.encode_utf16() {
            out.extend_from_slice(&unit.to_le_bytes());
        }
        out.extend_from_slice(&0u16.to_le_bytes());
    }
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

/// Formats `CFSTR_FILEDESCRIPTORW` (`FILEGROUPDESCRIPTORW`) for one virtual file.
pub(crate) fn build_file_group_descriptor_w(file: &DraggedFileContents) -> Vec<u8> {
    let size = file.bytes.len() as u64;
    let mut name_buf = [0u16; 260];
    for (len, unit) in file.file_name.encode_utf16().enumerate() {
        if len + 1 >= name_buf.len() {
            break;
        }
        name_buf[len] = unit;
    }
    let mut desc = FileDescriptorW {
        dw_flags: FD_FILESIZE | FD_PROGRESSUI,
        n_file_size_high: (size >> 32) as u32,
        n_file_size_low: size as u32,
        ..Default::default()
    };
    desc.c_file_name = name_buf;

    let fgd = FileGroupDescriptorW {
        c_items: 1,
        fgd: [desc],
    };
    // SAFETY: `FileGroupDescriptorW` is `#[repr(C, packed(1))]` and fully initialized.
    unsafe {
        std::slice::from_raw_parts(
            (&raw const fgd).cast::<u8>(),
            std::mem::size_of::<FileGroupDescriptorW>(),
        )
        .to_vec()
    }
}

pub(crate) const fn drag_mask_to_ole_effects(mask: DragOperationMask) -> u32 {
    let mut eff = DROPEFFECT_NONE;
    if mask.contains(DRAG_OP_COPY) {
        eff |= DROPEFFECT_COPY;
    }
    if mask.contains(DRAG_OP_MOVE) {
        eff |= DROPEFFECT_MOVE;
    }
    if mask.contains(DRAG_OP_LINK) {
        eff |= DROPEFFECT_LINK;
    }
    eff
}

pub(crate) const fn ole_effect_to_drag_mask(effect: u32) -> DragOperationMask {
    let mut mask = 0u32;
    if (effect & DROPEFFECT_COPY) != 0 {
        mask |= DRAG_OP_COPY;
    }
    if (effect & DROPEFFECT_MOVE) != 0 {
        mask |= DRAG_OP_MOVE;
    }
    if (effect & DROPEFFECT_LINK) != 0 {
        mask |= DRAG_OP_LINK;
    }
    DragOperationMask(mask)
}

pub(crate) const fn modifiers_from_ole_key_state(grf_key_state: u32) -> MouseModifiers {
    MouseModifiers {
        shift: (grf_key_state & MK_SHIFT) != 0,
        control: (grf_key_state & MK_CONTROL) != 0,
        alt: (grf_key_state & MK_ALT) != 0,
        platform: false,
    }
}

pub(crate) const fn choose_external_drop_effect(allowed_ole: u32, grf_key_state: u32) -> u32 {
    let valid = allowed_ole & (DROPEFFECT_COPY | DROPEFFECT_MOVE | DROPEFFECT_LINK);
    if valid == DROPEFFECT_NONE {
        return DROPEFFECT_NONE;
    }
    let ctrl = (grf_key_state & MK_CONTROL) != 0;
    let shift = (grf_key_state & MK_SHIFT) != 0;
    let alt = (grf_key_state & MK_ALT) != 0;

    if ((ctrl && shift) || alt) && (valid & DROPEFFECT_LINK) != 0 {
        return DROPEFFECT_LINK;
    }
    if ctrl && !shift && (valid & DROPEFFECT_COPY) != 0 {
        return DROPEFFECT_COPY;
    }
    if shift && !ctrl && (valid & DROPEFFECT_MOVE) != 0 {
        return DROPEFFECT_MOVE;
    }
    if (valid & DROPEFFECT_COPY) != 0 {
        DROPEFFECT_COPY
    } else if (valid & DROPEFFECT_MOVE) != 0 {
        DROPEFFECT_MOVE
    } else if (valid & DROPEFFECT_LINK) != 0 {
        DROPEFFECT_LINK
    } else {
        DROPEFFECT_NONE
    }
}

pub(crate) const fn choose_self_drag_effect(
    cef_cursor: DragOperationMask,
    allowed_ole: u32,
) -> u32 {
    let requested = drag_mask_to_ole_effects(cef_cursor);
    let masked = requested & allowed_ole;
    if masked == DROPEFFECT_NONE {
        DROPEFFECT_NONE
    } else if (masked & DROPEFFECT_COPY) != 0 {
        DROPEFFECT_COPY
    } else if (masked & DROPEFFECT_MOVE) != 0 {
        DROPEFFECT_MOVE
    } else if (masked & DROPEFFECT_LINK) != 0 {
        DROPEFFECT_LINK
    } else {
        DROPEFFECT_NONE
    }
}

// ============================================================================
// COM Helpers & HGLOBAL Allocation
// ============================================================================

unsafe fn com_add_ref(ptr: *mut c_void) {
    if ptr.is_null() {
        return;
    }
    // SAFETY: Caller passes a valid COM interface pointer whose first field is `*const IUnknownVtbl`.
    unsafe {
        let vtbl = *(ptr as *const *const IUnknownVtbl);
        ((*vtbl).add_ref)(ptr);
    }
}

unsafe fn com_release(ptr: *mut c_void) {
    if ptr.is_null() {
        return;
    }
    // SAFETY: Caller passes a valid COM interface pointer whose first field is `*const IUnknownVtbl`.
    unsafe {
        let vtbl = *(ptr as *const *const IUnknownVtbl);
        ((*vtbl).release)(ptr);
    }
}

fn alloc_hglobal(bytes: &[u8]) -> Option<*mut c_void> {
    // SAFETY: Allocates at least 1 zeroed byte so Windows GlobalLock never fails on empty slices.
    unsafe {
        let h = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, bytes.len().max(1));
        if h.is_null() {
            return None;
        }
        let locked = GlobalLock(h);
        if locked.is_null() {
            GlobalFree(h);
            return None;
        }
        if !bytes.is_empty() {
            ptr::copy_nonoverlapping(bytes.as_ptr(), locked.cast::<u8>(), bytes.len());
        }
        GlobalUnlock(h);
        Some(h)
    }
}

fn clone_hglobal(src: *mut c_void) -> Option<*mut c_void> {
    if src.is_null() {
        return None;
    }
    // SAFETY: `src` is a live HGLOBAL owned by an extra `SetData` medium.
    unsafe {
        let size = GlobalSize(src);
        let dst = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, size.max(1));
        if dst.is_null() {
            return None;
        }
        if size > 0 {
            let src_ptr = GlobalLock(src);
            if src_ptr.is_null() {
                GlobalFree(dst);
                return None;
            }
            let dst_ptr = GlobalLock(dst);
            if dst_ptr.is_null() {
                GlobalUnlock(src);
                GlobalFree(dst);
                return None;
            }
            ptr::copy_nonoverlapping(src_ptr.cast::<u8>(), dst_ptr.cast::<u8>(), size);
            GlobalUnlock(dst);
            GlobalUnlock(src);
        }
        Some(dst)
    }
}

fn read_hglobal_bytes(hglobal: *mut c_void, max_bytes: usize) -> Option<Vec<u8>> {
    if hglobal.is_null() {
        return None;
    }
    // SAFETY: Reads bounded bytes from a live HGLOBAL locked for the duration of the copy.
    unsafe {
        let size = GlobalSize(hglobal);
        if size == 0 {
            return Some(Vec::new());
        }
        let capped = size.min(max_bytes);
        let ptr = GlobalLock(hglobal);
        if ptr.is_null() {
            return None;
        }
        let slice = std::slice::from_raw_parts(ptr.cast::<u8>(), capped);
        let out = slice.to_vec();
        GlobalUnlock(hglobal);
        Some(out)
    }
}

fn make_hglobal_medium(bytes: &[u8]) -> Option<StgMedium> {
    let h = alloc_hglobal(bytes)?;
    Some(StgMedium {
        tymed: TYMED_HGLOBAL,
        data: h as usize,
        p_unk_for_release: ptr::null_mut(),
    })
}

fn make_stream_medium(bytes: &[u8]) -> Option<StgMedium> {
    let h = alloc_hglobal(bytes)?;
    let mut stm: *mut c_void = ptr::null_mut();
    // SAFETY: `CreateStreamOnHGlobal` takes ownership of `h` when `fDeleteOnRelease == 1` and S_OK.
    let hr = unsafe { CreateStreamOnHGlobal(h, 1, &mut stm) };
    if hr < 0 || stm.is_null() {
        unsafe {
            GlobalFree(h);
        }
        return None;
    }
    Some(StgMedium {
        tymed: TYMED_ISTREAM,
        data: stm as usize,
        p_unk_for_release: ptr::null_mut(),
    })
}

// ============================================================================
// COM IEnumFORMATETC Implementation
// ============================================================================

#[repr(C)]
struct CefEnumFormatEtc {
    vtbl: *const IEnumFormatEtcVtbl,
    ref_count: AtomicU32,
    formats: Vec<FormatEtc>,
    index: Cell<usize>,
}

static IENUM_FORMAT_ETC_VTBL: IEnumFormatEtcVtbl = IEnumFormatEtcVtbl {
    base: IUnknownVtbl {
        query_interface: enum_query_interface,
        add_ref: enum_add_ref,
        release: enum_release,
    },
    next: enum_next,
    skip: enum_skip,
    reset: enum_reset,
    clone: enum_clone,
};

impl CefEnumFormatEtc {
    #[allow(clippy::new_ret_no_self)]
    fn new(formats: Vec<FormatEtc>, index: usize) -> *mut c_void {
        let obj = Box::new(Self {
            vtbl: &IENUM_FORMAT_ETC_VTBL,
            ref_count: AtomicU32::new(1),
            formats,
            index: Cell::new(index),
        });
        Box::into_raw(obj).cast::<c_void>()
    }
}

unsafe extern "system" fn enum_query_interface(
    this: *mut c_void,
    riid: *const Guid,
    ppv: *mut *mut c_void,
) -> i32 {
    if ppv.is_null() {
        return E_POINTER;
    }
    unsafe {
        *ppv = ptr::null_mut();
    }
    if riid.is_null() {
        return E_INVALIDARG;
    }
    let iid = unsafe { *riid };
    if iid == IID_IUNKNOWN || iid == IID_IENUMFORMATETC {
        unsafe {
            *ppv = this;
            enum_add_ref(this);
        }
        S_OK
    } else {
        E_NOINTERFACE
    }
}

unsafe extern "system" fn enum_add_ref(this: *mut c_void) -> u32 {
    let me = unsafe { &*(this as *const CefEnumFormatEtc) };
    me.ref_count.fetch_add(1, Ordering::Relaxed) + 1
}

unsafe extern "system" fn enum_release(this: *mut c_void) -> u32 {
    let me = unsafe { &*(this as *const CefEnumFormatEtc) };
    let prev = me.ref_count.fetch_sub(1, Ordering::Release);
    if prev == 1 {
        std::sync::atomic::fence(Ordering::Acquire);
        unsafe {
            drop(Box::from_raw(this as *mut CefEnumFormatEtc));
        }
        0
    } else {
        prev - 1
    }
}

unsafe extern "system" fn enum_next(
    this: *mut c_void,
    celt: u32,
    rgelt: *mut FormatEtc,
    pcelt_fetched: *mut u32,
) -> i32 {
    if rgelt.is_null() {
        return E_POINTER;
    }
    if celt > 1 && pcelt_fetched.is_null() {
        return E_INVALIDARG;
    }
    let me = unsafe { &*(this as *const CefEnumFormatEtc) };
    let mut cur = me.index.get();
    let mut copied = 0u32;
    while copied < celt && cur < me.formats.len() {
        let mut f = me.formats[cur];
        f.ptd = ptr::null_mut();
        unsafe {
            ptr::write(rgelt.add(copied as usize), f);
        }
        cur += 1;
        copied += 1;
    }
    me.index.set(cur);
    if !pcelt_fetched.is_null() {
        unsafe {
            *pcelt_fetched = copied;
        }
    }
    if copied == celt { S_OK } else { S_FALSE }
}

unsafe extern "system" fn enum_skip(this: *mut c_void, celt: u32) -> i32 {
    let me = unsafe { &*(this as *const CefEnumFormatEtc) };
    let cur = me.index.get();
    let next = cur.saturating_add(celt as usize);
    if next <= me.formats.len() {
        me.index.set(next);
        S_OK
    } else {
        me.index.set(me.formats.len());
        S_FALSE
    }
}

unsafe extern "system" fn enum_reset(this: *mut c_void) -> i32 {
    let me = unsafe { &*(this as *const CefEnumFormatEtc) };
    me.index.set(0);
    S_OK
}

unsafe extern "system" fn enum_clone(this: *mut c_void, pp_enum: *mut *mut c_void) -> i32 {
    if pp_enum.is_null() {
        return E_POINTER;
    }
    let me = unsafe { &*(this as *const CefEnumFormatEtc) };
    let cloned = CefEnumFormatEtc::new(me.formats.clone(), me.index.get());
    unsafe {
        *pp_enum = cloned;
    }
    S_OK
}

// ============================================================================
// COM IDataObject Implementation
// ============================================================================

struct DynamicEntry {
    format: FormatEtc,
    medium: StgMedium,
}

impl Drop for DynamicEntry {
    fn drop(&mut self) {
        if self.medium.tymed != 0 {
            // SAFETY: Releases owned COM/HGLOBAL medium stored via `SetData(..., TRUE)`.
            unsafe {
                ReleaseStgMedium(&mut self.medium);
            }
        }
    }
}

#[repr(C)]
struct CefDataObject {
    vtbl: *const IDataObjectVtbl,
    ref_count: AtomicU32,
    payload: DraggedPayload,
    extras: RefCell<Vec<DynamicEntry>>,
}

static IDATA_OBJECT_VTBL: IDataObjectVtbl = IDataObjectVtbl {
    base: IUnknownVtbl {
        query_interface: data_query_interface,
        add_ref: data_add_ref,
        release: data_release,
    },
    get_data: data_get_data,
    get_data_here: data_get_data_here,
    query_get_data: data_query_get_data,
    get_canonical_format_etc: data_get_canonical_format_etc,
    set_data: data_set_data,
    enum_format_etc: data_enum_format_etc,
    d_advise: data_d_advise,
    d_unadvise: data_d_unadvise,
    enum_d_advise: data_enum_d_advise,
};

impl CefDataObject {
    #[allow(clippy::new_ret_no_self)]
    fn new(payload: DraggedPayload) -> *mut c_void {
        let obj = Box::new(Self {
            vtbl: &IDATA_OBJECT_VTBL,
            ref_count: AtomicU32::new(1),
            payload,
            extras: RefCell::new(Vec::new()),
        });
        Box::into_raw(obj).cast::<c_void>()
    }

    fn builtin_formats(&self) -> Vec<FormatEtc> {
        let mut out = Vec::new();
        let make_fmt = |cf: u16, lindex: i32, tymed: u32| FormatEtc {
            cf_format: cf,
            ptd: ptr::null_mut(),
            dw_aspect: DVASPECT_CONTENT,
            lindex,
            tymed,
        };
        if self.payload.text.is_some() || self.payload.url.is_some() {
            out.push(make_fmt(CF_UNICODETEXT, -1, TYMED_HGLOBAL));
        }
        if self.payload.html.is_some() {
            let fmt = cf_html();
            if fmt != 0 {
                out.push(make_fmt(fmt, -1, TYMED_HGLOBAL));
            }
        }
        if self.payload.url.is_some() {
            let w = cf_url_w();
            if w != 0 {
                out.push(make_fmt(w, -1, TYMED_HGLOBAL));
            }
            let a = cf_url_a();
            if a != 0 {
                out.push(make_fmt(a, -1, TYMED_HGLOBAL));
            }
        }
        if !self.payload.file_paths.is_empty() {
            out.push(make_fmt(CF_HDROP, -1, TYMED_HGLOBAL));
        }
        if self.payload.file_contents.is_some() {
            let fd = cf_file_descriptor_w();
            if fd != 0 {
                out.push(make_fmt(fd, -1, TYMED_HGLOBAL));
            }
            let fc = cf_file_contents();
            if fc != 0 {
                out.push(make_fmt(fc, 0, TYMED_ISTREAM | TYMED_HGLOBAL));
            }
        }
        out
    }

    fn query_match(&self, req: &FormatEtc) -> i32 {
        if (req.dw_aspect & DVASPECT_CONTENT) == 0 && req.dw_aspect != 0 {
            return DV_E_DVASPECT;
        }
        // Check extra SetData entries first (used by IDragSourceHelper / DropDescription).
        for entry in self.extras.borrow().iter() {
            if entry.format.cf_format == req.cf_format
                && (entry.format.lindex == req.lindex || entry.format.lindex == -1)
            {
                return if (entry.format.tymed & req.tymed) != 0 {
                    S_OK
                } else {
                    DV_E_TYMED
                };
            }
        }

        let cf = req.cf_format;
        if cf == CF_UNICODETEXT && (self.payload.text.is_some() || self.payload.url.is_some()) {
            return check_std_format(req, TYMED_HGLOBAL, false);
        }
        if cf != 0 && cf == cf_html() && self.payload.html.is_some() {
            return check_std_format(req, TYMED_HGLOBAL, false);
        }
        if cf != 0 && (cf == cf_url_w() || cf == cf_url_a()) && self.payload.url.is_some() {
            return check_std_format(req, TYMED_HGLOBAL, false);
        }
        if cf == CF_HDROP && !self.payload.file_paths.is_empty() {
            return check_std_format(req, TYMED_HGLOBAL, false);
        }
        if cf != 0 && cf == cf_file_descriptor_w() && self.payload.file_contents.is_some() {
            return check_std_format(req, TYMED_HGLOBAL, false);
        }
        if cf != 0 && cf == cf_file_contents() && self.payload.file_contents.is_some() {
            return check_std_format(req, TYMED_ISTREAM | TYMED_HGLOBAL, true);
        }
        DV_E_FORMATETC
    }

    fn get_data_inner(&self, req: &FormatEtc) -> Result<StgMedium, i32> {
        let match_res = self.query_match(req);
        if match_res != S_OK {
            return Err(match_res);
        }

        for entry in self.extras.borrow().iter() {
            if entry.format.cf_format == req.cf_format
                && (entry.format.lindex == req.lindex || entry.format.lindex == -1)
                && (entry.medium.tymed & req.tymed) != 0
            {
                if entry.medium.tymed == TYMED_HGLOBAL && entry.medium.p_unk_for_release.is_null() {
                    let cloned =
                        clone_hglobal(entry.medium.data as *mut c_void).ok_or(E_OUTOFMEMORY)?;
                    return Ok(StgMedium {
                        tymed: TYMED_HGLOBAL,
                        data: cloned as usize,
                        p_unk_for_release: ptr::null_mut(),
                    });
                }
                if !entry.medium.p_unk_for_release.is_null() {
                    unsafe { com_add_ref(entry.medium.p_unk_for_release) };
                    return Ok(entry.medium);
                }
                if (entry.medium.tymed == TYMED_ISTREAM || entry.medium.tymed == TYMED_ISTORAGE)
                    && entry.medium.data != 0
                {
                    unsafe { com_add_ref(entry.medium.data as *mut c_void) };
                    return Ok(entry.medium);
                }
            }
        }

        let cf = req.cf_format;
        if cf == CF_UNICODETEXT {
            let text = self
                .payload
                .text
                .as_deref()
                .or(self.payload.url.as_deref())
                .ok_or(DV_E_FORMATETC)?;
            let units = utf16_nul(text);
            let bytes =
                unsafe { std::slice::from_raw_parts(units.as_ptr().cast::<u8>(), units.len() * 2) };
            return make_hglobal_medium(bytes).ok_or(E_OUTOFMEMORY);
        }
        if cf != 0 && cf == cf_html() {
            let html = self.payload.html.as_deref().ok_or(DV_E_FORMATETC)?;
            let bytes = build_cf_html(html, self.payload.url.as_deref());
            return make_hglobal_medium(&bytes).ok_or(E_OUTOFMEMORY);
        }
        if cf != 0 && cf == cf_url_w() {
            let url = self.payload.url.as_deref().ok_or(DV_E_FORMATETC)?;
            let units = utf16_nul(url);
            let bytes =
                unsafe { std::slice::from_raw_parts(units.as_ptr().cast::<u8>(), units.len() * 2) };
            return make_hglobal_medium(bytes).ok_or(E_OUTOFMEMORY);
        }
        if cf != 0 && cf == cf_url_a() {
            let url = self.payload.url.as_deref().ok_or(DV_E_FORMATETC)?;
            let mut bytes = url.as_bytes().to_vec();
            bytes.push(0);
            return make_hglobal_medium(&bytes).ok_or(E_OUTOFMEMORY);
        }
        if cf == CF_HDROP && !self.payload.file_paths.is_empty() {
            let bytes = build_hdrop_bytes(&self.payload.file_paths);
            return make_hglobal_medium(&bytes).ok_or(E_OUTOFMEMORY);
        }
        if cf != 0 && cf == cf_file_descriptor_w() {
            let fc = self.payload.file_contents.as_ref().ok_or(DV_E_FORMATETC)?;
            let bytes = build_file_group_descriptor_w(fc);
            return make_hglobal_medium(&bytes).ok_or(E_OUTOFMEMORY);
        }
        if cf != 0 && cf == cf_file_contents() {
            let fc = self.payload.file_contents.as_ref().ok_or(DV_E_FORMATETC)?;
            if (req.tymed & TYMED_ISTREAM) != 0 {
                return make_stream_medium(&fc.bytes).ok_or(E_OUTOFMEMORY);
            }
            if (req.tymed & TYMED_HGLOBAL) != 0 {
                return make_hglobal_medium(&fc.bytes).ok_or(E_OUTOFMEMORY);
            }
            return Err(DV_E_TYMED);
        }
        Err(DV_E_FORMATETC)
    }
}

const fn check_std_format(req: &FormatEtc, supported_tymed: u32, allow_zero_lindex: bool) -> i32 {
    if req.lindex != -1 && !(allow_zero_lindex && req.lindex == 0) {
        return DV_E_LINDEX;
    }
    if (req.tymed & supported_tymed) == 0 {
        return DV_E_TYMED;
    }
    S_OK
}

unsafe extern "system" fn data_query_interface(
    this: *mut c_void,
    riid: *const Guid,
    ppv: *mut *mut c_void,
) -> i32 {
    if ppv.is_null() {
        return E_POINTER;
    }
    unsafe {
        *ppv = ptr::null_mut();
    }
    if riid.is_null() {
        return E_INVALIDARG;
    }
    let iid = unsafe { *riid };
    if iid == IID_IUNKNOWN || iid == IID_IDATAOBJECT {
        unsafe {
            *ppv = this;
            data_add_ref(this);
        }
        S_OK
    } else {
        E_NOINTERFACE
    }
}

unsafe extern "system" fn data_add_ref(this: *mut c_void) -> u32 {
    let me = unsafe { &*(this as *const CefDataObject) };
    me.ref_count.fetch_add(1, Ordering::Relaxed) + 1
}

unsafe extern "system" fn data_release(this: *mut c_void) -> u32 {
    let me = unsafe { &*(this as *const CefDataObject) };
    let prev = me.ref_count.fetch_sub(1, Ordering::Release);
    if prev == 1 {
        std::sync::atomic::fence(Ordering::Acquire);
        unsafe {
            drop(Box::from_raw(this as *mut CefDataObject));
        }
        0
    } else {
        prev - 1
    }
}

unsafe extern "system" fn data_get_data(
    this: *mut c_void,
    p_formatetc_in: *const FormatEtc,
    p_medium: *mut StgMedium,
) -> i32 {
    if p_formatetc_in.is_null() || p_medium.is_null() {
        return E_INVALIDARG;
    }
    unsafe {
        *p_medium = StgMedium::default();
    }
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let me = unsafe { &*(this as *const CefDataObject) };
        let req = unsafe { *p_formatetc_in };
        match me.get_data_inner(&req) {
            Ok(med) => {
                unsafe {
                    *p_medium = med;
                }
                S_OK
            }
            Err(hr) => hr,
        }
    }))
    .unwrap_or(E_FAIL)
}

unsafe extern "system" fn data_get_data_here(
    _this: *mut c_void,
    _p_formatetc: *const FormatEtc,
    _p_medium: *mut StgMedium,
) -> i32 {
    E_NOTIMPL
}

unsafe extern "system" fn data_query_get_data(
    this: *mut c_void,
    p_formatetc: *const FormatEtc,
) -> i32 {
    if p_formatetc.is_null() {
        return E_INVALIDARG;
    }
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let me = unsafe { &*(this as *const CefDataObject) };
        let req = unsafe { *p_formatetc };
        me.query_match(&req)
    }))
    .unwrap_or(E_FAIL)
}

unsafe extern "system" fn data_get_canonical_format_etc(
    _this: *mut c_void,
    p_formatect_in: *const FormatEtc,
    p_formatetc_out: *mut FormatEtc,
) -> i32 {
    if p_formatetc_out.is_null() {
        return E_POINTER;
    }
    if p_formatect_in.is_null() {
        return E_INVALIDARG;
    }
    unsafe {
        let mut out = *p_formatect_in;
        out.ptd = ptr::null_mut();
        *p_formatetc_out = out;
    }
    DATA_S_SAMEFORMATETC
}

unsafe extern "system" fn data_set_data(
    this: *mut c_void,
    p_formatetc: *const FormatEtc,
    p_medium: *const StgMedium,
    f_release: i32,
) -> i32 {
    if p_formatetc.is_null() || p_medium.is_null() {
        return E_INVALIDARG;
    }
    if f_release == 0 {
        return E_NOTIMPL;
    }
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let me = unsafe { &*(this as *const CefDataObject) };
        let mut fmt = unsafe { *p_formatetc };
        fmt.ptd = ptr::null_mut();
        let med = unsafe { *p_medium };
        let mut extras = me.extras.borrow_mut();
        extras.retain(|e| !(e.format.cf_format == fmt.cf_format && e.format.lindex == fmt.lindex));
        extras.push(DynamicEntry {
            format: fmt,
            medium: med,
        });
        S_OK
    }))
    .unwrap_or(E_FAIL)
}

unsafe extern "system" fn data_enum_format_etc(
    this: *mut c_void,
    dw_direction: u32,
    pp_enum_format_etc: *mut *mut c_void,
) -> i32 {
    if pp_enum_format_etc.is_null() {
        return E_POINTER;
    }
    unsafe {
        *pp_enum_format_etc = ptr::null_mut();
    }
    if dw_direction != DATADIR_GET {
        return E_NOTIMPL;
    }
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let me = unsafe { &*(this as *const CefDataObject) };
        let mut formats = me.builtin_formats();
        for entry in me.extras.borrow().iter() {
            if !formats
                .iter()
                .any(|f| f.cf_format == entry.format.cf_format && f.lindex == entry.format.lindex)
            {
                formats.push(entry.format);
            }
        }
        let enum_obj = CefEnumFormatEtc::new(formats, 0);
        unsafe {
            *pp_enum_format_etc = enum_obj;
        }
        S_OK
    }))
    .unwrap_or(E_FAIL)
}

unsafe extern "system" fn data_d_advise(
    _this: *mut c_void,
    _p_formatetc: *const FormatEtc,
    _advf: u32,
    _p_adv_sink: *mut c_void,
    _pdw_connection: *mut u32,
) -> i32 {
    OLE_E_ADVISENOTSUPPORTED
}

unsafe extern "system" fn data_d_unadvise(_this: *mut c_void, _dw_connection: u32) -> i32 {
    OLE_E_ADVISENOTSUPPORTED
}

unsafe extern "system" fn data_enum_d_advise(
    _this: *mut c_void,
    _pp_enum_advise: *mut *mut c_void,
) -> i32 {
    OLE_E_ADVISENOTSUPPORTED
}

// ============================================================================
// COM IDropSource Implementation & Drag Ghost Bitmap
// ============================================================================

#[repr(C)]
struct CefDropSource {
    vtbl: *const IDropSourceVtbl,
    ref_count: AtomicU32,
}

static IDROP_SOURCE_VTBL: IDropSourceVtbl = IDropSourceVtbl {
    base: IUnknownVtbl {
        query_interface: source_query_interface,
        add_ref: source_add_ref,
        release: source_release,
    },
    query_continue_drag: source_query_continue_drag,
    give_feedback: source_give_feedback,
};

impl CefDropSource {
    #[allow(clippy::new_ret_no_self)]
    fn new() -> *mut c_void {
        let obj = Box::new(Self {
            vtbl: &IDROP_SOURCE_VTBL,
            ref_count: AtomicU32::new(1),
        });
        Box::into_raw(obj).cast::<c_void>()
    }
}

unsafe extern "system" fn source_query_interface(
    this: *mut c_void,
    riid: *const Guid,
    ppv: *mut *mut c_void,
) -> i32 {
    if ppv.is_null() {
        return E_POINTER;
    }
    unsafe {
        *ppv = ptr::null_mut();
    }
    if riid.is_null() {
        return E_INVALIDARG;
    }
    let iid = unsafe { *riid };
    if iid == IID_IUNKNOWN || iid == IID_IDROPSOURCE {
        unsafe {
            *ppv = this;
            source_add_ref(this);
        }
        S_OK
    } else {
        E_NOINTERFACE
    }
}

unsafe extern "system" fn source_add_ref(this: *mut c_void) -> u32 {
    let me = unsafe { &*(this as *const CefDropSource) };
    me.ref_count.fetch_add(1, Ordering::Relaxed) + 1
}

unsafe extern "system" fn source_release(this: *mut c_void) -> u32 {
    let me = unsafe { &*(this as *const CefDropSource) };
    let prev = me.ref_count.fetch_sub(1, Ordering::Release);
    if prev == 1 {
        std::sync::atomic::fence(Ordering::Acquire);
        unsafe {
            drop(Box::from_raw(this as *mut CefDropSource));
        }
        0
    } else {
        prev - 1
    }
}

unsafe extern "system" fn source_query_continue_drag(
    _this: *mut c_void,
    f_escape_pressed: i32,
    grf_key_state: u32,
) -> i32 {
    if f_escape_pressed != 0 {
        return DRAGDROP_S_CANCEL;
    }
    if (grf_key_state & MK_LBUTTON) == 0 {
        return DRAGDROP_S_DROP;
    }
    S_OK
}

unsafe extern "system" fn source_give_feedback(_this: *mut c_void, _dw_effect: u32) -> i32 {
    DRAGDROP_S_USEDEFAULTCURSORS
}

fn create_premultiplied_bgra_dib(image: &DragImage) -> Option<ShDragImage> {
    let w = i32::try_from(image.width).ok()?;
    let h = i32::try_from(image.height).ok()?;
    let expected = (w as usize).checked_mul(h as usize)?.checked_mul(4)?;
    if w <= 0 || h <= 0 || image.bgra.len() != expected {
        return None;
    }
    let bmi = BitmapInfo {
        bmi_header: BitmapInfoHeader {
            bi_size: std::mem::size_of::<BitmapInfoHeader>() as u32,
            bi_width: w,
            bi_height: -h, // top-down DIB
            bi_planes: 1,
            bi_bit_count: 32,
            bi_compression: BI_RGB,
            bi_size_image: 0,
            bi_x_pels_per_meter: 0,
            bi_y_pels_per_meter: 0,
            bi_clr_used: 0,
            bi_clr_important: 0,
        },
        bmi_colors: [0],
    };
    let mut bits: *mut c_void = ptr::null_mut();
    // SAFETY: Creates a 32bpp top-down DIB section; `bits` is valid for `expected` bytes.
    let hbmp = unsafe { CreateDIBSection(0, &bmi, DIB_RGB_COLORS, &mut bits, ptr::null_mut(), 0) };
    if hbmp == 0 || bits.is_null() {
        if hbmp != 0 {
            unsafe {
                DeleteObject(hbmp);
            }
        }
        return None;
    }
    // SAFETY: `bits` points to `w * h * 4` writable bytes inside the newly allocated DIB section.
    let dst = unsafe { std::slice::from_raw_parts_mut(bits.cast::<u8>(), expected) };
    for (out_px, src_px) in dst
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(image.bgra.as_chunks::<4>().0.iter())
    {
        let a = u32::from(src_px[3]);
        let pre = |c: u8| ((u32::from(c) * a + 127) / 255) as u8;
        out_px[0] = pre(src_px[0]);
        out_px[1] = pre(src_px[1]);
        out_px[2] = pre(src_px[2]);
        out_px[3] = src_px[3];
    }
    Some(ShDragImage {
        size_drag_image: Size { cx: w, cy: h },
        pt_offset: Point {
            x: image.hotspot_x.clamp(0, w),
            y: image.hotspot_y.clamp(0, h),
        },
        hbmp_drag_image: hbmp,
        cr_color_key: 0xFFFF_FFFF,
    })
}

unsafe fn attach_drag_image(data_obj: *mut c_void, payload: &DraggedPayload) {
    let mut helper: *mut c_void = ptr::null_mut();
    // SAFETY: Runs on STA UI thread with live COM `data_obj`.
    let hr = unsafe {
        CoCreateInstance(
            &CLSID_DRAG_DROP_HELPER,
            ptr::null_mut(),
            CLSCTX_INPROC_SERVER,
            &IID_IDRAG_SOURCE_HELPER,
            &mut helper,
        )
    };
    if hr < 0 || helper.is_null() {
        return;
    }
    unsafe {
        let vtbl = *(helper as *const *const IDragSourceHelperVtbl);
        let mut helper2: *mut c_void = ptr::null_mut();
        if ((*vtbl).base.query_interface)(helper, &IID_IDRAG_SOURCE_HELPER2, &mut helper2) >= 0
            && !helper2.is_null()
        {
            let vtbl2 = *(helper2 as *const *const IDragSourceHelper2Vtbl);
            let _ = ((*vtbl2).set_flags)(helper2, DSH_ALLOWDROPDESCRIPTIONTEXT);
            com_release(helper2);
        }

        if let Some(img) = payload.image.as_ref()
            && let Some(shdi) = create_premultiplied_bgra_dib(img)
        {
            let init_hr = ((*vtbl).initialize_from_bitmap)(helper, &shdi, data_obj);
            if init_hr < 0 {
                DeleteObject(shdi.hbmp_drag_image);
            }
        } else if !payload.file_paths.is_empty() {
            let _ = ((*vtbl).initialize_from_window)(helper, 0, ptr::null(), data_obj);
        }
        com_release(helper);
    }
}

// ============================================================================
// Asynchronous Outbound `DoDragDrop` Scheduler (Message-Only Helper Window)
// ============================================================================

pub(crate) struct OutboundDragTask {
    pub(crate) owner_hwnd: Option<NonZeroUsize>,
    pub(crate) scale: f32,
    pub(crate) view_origin_dip: [f32; 2],
    pub(crate) view_size_dip: [f32; 2],
    pub(crate) start: OutboundDragStart,
    pub(crate) on_complete: Box<dyn FnOnce(DragSessionId, i32, i32, DragOperationMask, bool)>,
}

struct ScheduledDrag {
    id: u64,
    task: OutboundDragTask,
}

thread_local! {
    static HELPER_STATE: RefCell<Option<OutboundHostState>> = const { RefCell::new(None) };
    static PENDING_OUTBOUND: RefCell<Option<ScheduledDrag>> = const { RefCell::new(None) };
    static OUTBOUND_ACTIVE: Cell<bool> = const { Cell::new(false) };
}

static NEXT_OUTBOUND_TASK_ID: AtomicU64 = AtomicU64::new(1);
static REGISTER_HELPER_CLASS: std::sync::Once = std::sync::Once::new();
const HELPER_CLASS_NAME: &str = "CefRsRuneOleDragHost";

struct OutboundHostState {
    helper_hwnd: isize,
}

impl Drop for OutboundHostState {
    fn drop(&mut self) {
        if self.helper_hwnd != 0 {
            // SAFETY: Destroys the thread-owned message-only helper window on thread teardown.
            unsafe {
                let _ = DestroyWindow(self.helper_hwnd);
            }
            self.helper_hwnd = 0;
        }
    }
}

struct OutboundActiveGuard;

impl Drop for OutboundActiveGuard {
    fn drop(&mut self) {
        OUTBOUND_ACTIVE.with(|f| f.set(false));
    }
}

#[must_use]
pub(crate) fn is_outbound_drag_in_progress() -> bool {
    OUTBOUND_ACTIVE.with(Cell::get)
}

fn ensure_outbound_helper_hwnd() -> Option<isize> {
    let existing = HELPER_STATE.with(|s| s.borrow().as_ref().map(|h| h.helper_hwnd));
    if let Some(hwnd) = existing
        && hwnd != 0
        && unsafe { IsWindow(hwnd) } != 0
    {
        return Some(hwnd);
    }

    let instance = unsafe { GetModuleHandleW(ptr::null()) };
    let class_w = utf16_nul(HELPER_CLASS_NAME);
    REGISTER_HELPER_CLASS.call_once(|| {
        let wc = WndClassExW {
            cb_size: std::mem::size_of::<WndClassExW>() as u32,
            style: 0,
            lpfn_wnd_proc: Some(outbound_helper_wnd_proc),
            cb_cls_extra: 0,
            cb_wnd_extra: 0,
            h_instance: instance,
            h_icon: 0,
            h_cursor: 0,
            hbr_background: 0,
            lpsz_menu_name: ptr::null(),
            lpsz_class_name: class_w.as_ptr(),
            h_icon_sm: 0,
        };
        unsafe {
            let _ = RegisterClassExW(&wc);
        }
    });

    let hwnd = unsafe {
        CreateWindowExW(
            0,
            class_w.as_ptr(),
            ptr::null(),
            0,
            0,
            0,
            0,
            0,
            HWND_MESSAGE,
            0,
            instance,
            ptr::null_mut(),
        )
    };
    if hwnd == 0 {
        return None;
    }
    HELPER_STATE.with(|s| {
        *s.borrow_mut() = Some(OutboundHostState { helper_hwnd: hwnd });
    });
    Some(hwnd)
}

unsafe extern "system" fn outbound_helper_wnd_proc(
    hwnd: isize,
    msg: u32,
    wparam: usize,
    lparam: isize,
) -> isize {
    match msg {
        WM_APP_RUN_DRAG => {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                run_scheduled_outbound_drag(wparam as u64);
            }));
            0
        }
        WM_DESTROY => {
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            }
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

/// Schedules an asynchronous Win32 `DoDragDrop` loop on the UI thread message pump.
/// Must be called outside any `BrowserInner` `RefCell` borrow.
pub(crate) fn schedule_outbound_drag(task: OutboundDragTask) {
    if is_outbound_drag_in_progress() {
        let drag_id = task.start.drag_id;
        let x = task.start.x;
        let y = task.start.y;
        (task.on_complete)(drag_id, x, y, DragOperationMask::NONE, false);
        return;
    }
    let Some(hwnd) = task
        .owner_hwnd
        .filter(|h| unsafe { IsWindow(h.get() as isize) } != 0)
    else {
        let drag_id = task.start.drag_id;
        let x = task.start.x;
        let y = task.start.y;
        (task.on_complete)(drag_id, x, y, DragOperationMask::NONE, false);
        return;
    };
    let _ = hwnd;
    let Some(helper_hwnd) = ensure_outbound_helper_hwnd() else {
        let drag_id = task.start.drag_id;
        let x = task.start.x;
        let y = task.start.y;
        (task.on_complete)(drag_id, x, y, DragOperationMask::NONE, false);
        return;
    };

    let id = NEXT_OUTBOUND_TASK_ID.fetch_add(1, Ordering::Relaxed);
    let displaced =
        PENDING_OUTBOUND.with(|slot| slot.borrow_mut().replace(ScheduledDrag { id, task }));
    if let Some(old) = displaced {
        let drag_id = old.task.start.drag_id;
        let x = old.task.start.x;
        let y = old.task.start.y;
        (old.task.on_complete)(drag_id, x, y, DragOperationMask::NONE, true);
    }

    if unsafe { PostMessageW(helper_hwnd, WM_APP_RUN_DRAG, id as usize, 0) } == 0
        && let Some(taken) = PENDING_OUTBOUND.with(|slot| {
            let mut guard = slot.borrow_mut();
            if guard.as_ref().is_some_and(|s| s.id == id) {
                guard.take()
            } else {
                None
            }
        })
    {
        let drag_id = taken.task.start.drag_id;
        let x = taken.task.start.x;
        let y = taken.task.start.y;
        (taken.task.on_complete)(drag_id, x, y, DragOperationMask::NONE, false);
    }
}

fn run_scheduled_outbound_drag(id: u64) {
    let Some(scheduled) = PENDING_OUTBOUND.with(|slot| {
        let mut guard = slot.borrow_mut();
        if guard.as_ref().is_some_and(|s| s.id == id) {
            guard.take()
        } else {
            None
        }
    }) else {
        return;
    };
    let task = scheduled.task;
    let drag_id = task.start.drag_id;
    let start_x = task.start.x;
    let start_y = task.start.y;

    if OUTBOUND_ACTIVE.with(|f| f.replace(true)) {
        (task.on_complete)(drag_id, start_x, start_y, DragOperationMask::NONE, false);
        return;
    }
    let _guard = OutboundActiveGuard;

    let ole_hr = unsafe { OleInitialize(ptr::null_mut()) };
    if ole_hr < 0 {
        (task.on_complete)(drag_id, start_x, start_y, DragOperationMask::NONE, false);
        return;
    }

    let (end_x, end_y, result_op) = {
        let data_obj = CefDataObject::new(task.start.payload.clone());
        let drop_source = CefDropSource::new();
        unsafe {
            attach_drag_image(data_obj, &task.start.payload);
        }
        let ok_effects = drag_mask_to_ole_effects(task.start.allowed_ops);
        let mut dw_effect = DROPEFFECT_NONE;
        let hr = unsafe { DoDragDrop(data_obj, drop_source, ok_effects, &mut dw_effect) };
        unsafe {
            com_release(drop_source);
            com_release(data_obj);
        }

        let op = if hr == DRAGDROP_S_DROP {
            ole_effect_to_drag_mask(dw_effect)
        } else {
            DragOperationMask::NONE
        };
        let (x, y) = resolve_end_local_point(
            task.owner_hwnd,
            task.scale,
            task.view_origin_dip,
            task.view_size_dip,
            (start_x, start_y),
        );
        (x, y, op)
    };

    unsafe {
        OleUninitialize();
    }

    (task.on_complete)(drag_id, end_x, end_y, result_op, true);
}

fn resolve_end_local_point(
    owner_hwnd: Option<NonZeroUsize>,
    scale: f32,
    view_origin_dip: [f32; 2],
    view_size_dip: [f32; 2],
    fallback: (i32, i32),
) -> (i32, i32) {
    let Some(hwnd) = owner_hwnd else {
        return fallback;
    };
    let raw_hwnd = hwnd.get() as isize;
    if unsafe { IsWindow(raw_hwnd) } == 0 {
        return fallback;
    }
    let mut pt = Point::default();
    if unsafe { GetCursorPos(&mut pt) } == 0 || unsafe { ScreenToClient(raw_hwnd, &mut pt) } == 0 {
        return fallback;
    }
    let eff_scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        let dpi = unsafe { GetDpiForWindow(raw_hwnd) };
        if dpi > 0 { dpi as f32 / 96.0 } else { 1.0 }
    };
    let local_x = (pt.x as f32 / eff_scale) - view_origin_dip[0];
    let local_y = (pt.y as f32 / eff_scale) - view_origin_dip[1];
    let max_x = (view_size_dip[0].round() - 1.0).max(0.0);
    let max_y = (view_size_dip[1].round() - 1.0).max(0.0);
    let cx = if local_x.is_finite() {
        local_x.clamp(0.0, max_x).round() as i32
    } else {
        fallback.0
    };
    let cy = if local_y.is_finite() {
        local_y.clamp(0.0, max_y).round() as i32
    } else {
        fallback.1
    };
    (cx, cy)
}

// ============================================================================
// Multi-Tab Browser Endpoint Registry Per HWND (for Inbound IDropTarget)
// ============================================================================

pub(crate) trait OleDropEndpoint {
    fn is_visible_and_live(&self) -> bool;
    fn view_rect_dip(&self) -> [f32; 4];
    fn is_self_outbound_drag_active(&self) -> bool;
    fn pump_self_drag_cursor(&self) -> Option<DragOperationMask>;
    fn drag_target_operation(&self) -> DragOperationMask;
    fn submit_drag_target(&self, cmd: InboundDragCommand) -> bool;
}

struct RegisteredEndpoint {
    id: u64,
    endpoint: Rc<dyn OleDropEndpoint>,
}

struct InstalledWindow {
    ole_initialized: bool,
}

thread_local! {
    static WINDOW_ENDPOINTS: RefCell<std::collections::HashMap<isize, Vec<RegisteredEndpoint>>> =
        RefCell::new(std::collections::HashMap::new());
    static INSTALLED_WINDOWS: RefCell<std::collections::HashMap<isize, InstalledWindow>> =
        RefCell::new(std::collections::HashMap::new());
}

static NEXT_ENDPOINT_ID: AtomicU64 = AtomicU64::new(1);

pub(crate) fn register_drop_endpoint(hwnd: NonZeroUsize, endpoint: Rc<dyn OleDropEndpoint>) -> u64 {
    let id = NEXT_ENDPOINT_ID.fetch_add(1, Ordering::Relaxed);
    WINDOW_ENDPOINTS.with(|map| {
        map.borrow_mut()
            .entry(hwnd.get() as isize)
            .or_default()
            .push(RegisteredEndpoint { id, endpoint });
    });
    id
}

pub(crate) fn unregister_drop_endpoint(hwnd: NonZeroUsize, id: u64) {
    let _ = WINDOW_ENDPOINTS.try_with(|map| {
        let mut map = map.borrow_mut();
        let key = hwnd.get() as isize;
        if let Some(list) = map.get_mut(&key) {
            list.retain(|item| item.id != id);
            if list.is_empty() {
                map.remove(&key);
            }
        }
    });
}

struct HitTarget {
    id: u64,
    endpoint: Rc<dyn OleDropEndpoint>,
    local_x: i32,
    local_y: i32,
}

fn hit_test_endpoint(hwnd: isize, pt: PointL) -> Option<HitTarget> {
    let mut client_pt = Point { x: pt.x, y: pt.y };
    if unsafe { ScreenToClient(hwnd, &mut client_pt) } == 0 {
        return None;
    }
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    let scale = if dpi > 0 { dpi as f32 / 96.0 } else { 1.0 };
    let dip_x = client_pt.x as f32 / scale;
    let dip_y = client_pt.y as f32 / scale;

    WINDOW_ENDPOINTS.with(|map| {
        let map = map.borrow();
        let list = map.get(&hwnd)?;
        for item in list.iter().rev() {
            if !item.endpoint.is_visible_and_live() {
                continue;
            }
            let rect = item.endpoint.view_rect_dip();
            if rect[2] <= 0.0 || rect[3] <= 0.0 {
                continue;
            }
            if dip_x >= rect[0]
                && dip_x < rect[0] + rect[2]
                && dip_y >= rect[1]
                && dip_y < rect[1] + rect[3]
            {
                let max_x = (rect[2].round() - 1.0).max(0.0);
                let max_y = (rect[3].round() - 1.0).max(0.0);
                let lx = (dip_x - rect[0]).clamp(0.0, max_x).round() as i32;
                let ly = (dip_y - rect[1]).clamp(0.0, max_y).round() as i32;
                return Some(HitTarget {
                    id: item.id,
                    endpoint: Rc::clone(&item.endpoint),
                    local_x: lx,
                    local_y: ly,
                });
            }
        }
        None
    })
}

// ============================================================================
// Inbound IDataObject Extraction
// ============================================================================

unsafe fn get_hglobal_data(
    data_obj: *mut c_void,
    cf_format: u16,
    max_bytes: usize,
) -> Option<Vec<u8>> {
    if data_obj.is_null() || cf_format == 0 {
        return None;
    }
    let fmt = FormatEtc {
        cf_format,
        ptd: ptr::null_mut(),
        dw_aspect: DVASPECT_CONTENT,
        lindex: -1,
        tymed: TYMED_HGLOBAL,
    };
    let mut medium = StgMedium::default();
    // SAFETY: Caller passes a live COM `IDataObject` pointer.
    let hr = unsafe {
        let vtbl = *(data_obj as *const *const IDataObjectVtbl);
        ((*vtbl).get_data)(data_obj, &fmt, &mut medium)
    };
    if hr < 0 {
        return None;
    }
    let bytes = if medium.tymed == TYMED_HGLOBAL {
        read_hglobal_bytes(medium.data as *mut c_void, max_bytes)
    } else {
        None
    };
    unsafe {
        ReleaseStgMedium(&mut medium);
    }
    bytes
}

unsafe fn extract_hdrop_files(data_obj: *mut c_void) -> Vec<std::path::PathBuf> {
    if data_obj.is_null() {
        return Vec::new();
    }
    let fmt = FormatEtc {
        cf_format: CF_HDROP,
        ptd: ptr::null_mut(),
        dw_aspect: DVASPECT_CONTENT,
        lindex: -1,
        tymed: TYMED_HGLOBAL,
    };
    let mut medium = StgMedium::default();
    let hr = unsafe {
        let vtbl = *(data_obj as *const *const IDataObjectVtbl);
        ((*vtbl).get_data)(data_obj, &fmt, &mut medium)
    };
    if hr < 0 {
        return Vec::new();
    }
    let mut paths = Vec::new();
    if medium.tymed == TYMED_HGLOBAL && medium.data != 0 {
        let hdrop = medium.data as *mut c_void;
        let count = unsafe { DragQueryFileW(hdrop, u32::MAX, ptr::null_mut(), 0) };
        let capped = (count as usize).min(MAX_INBOUND_DRAG_FILES);
        for i in 0..capped {
            let len = unsafe { DragQueryFileW(hdrop, i as u32, ptr::null_mut(), 0) } as usize;
            if len == 0 || len > 4096 {
                continue;
            }
            let mut buf = vec![0u16; len + 1];
            let got = unsafe { DragQueryFileW(hdrop, i as u32, buf.as_mut_ptr(), buf.len() as u32) }
                as usize;
            if got == len {
                let s = String::from_utf16_lossy(&buf[..len]);
                if !s.is_empty() && !s.contains('\0') {
                    paths.push(std::path::PathBuf::from(s));
                }
            }
        }
    }
    unsafe {
        ReleaseStgMedium(&mut medium);
    }
    paths
}

fn decode_utf16_z(bytes: &[u8]) -> String {
    let mut units = Vec::with_capacity(bytes.len() / 2);
    for chunk in bytes.as_chunks::<2>().0 {
        let u = u16::from_le_bytes([chunk[0], chunk[1]]);
        if u == 0 {
            break;
        }
        units.push(u);
    }
    String::from_utf16_lossy(&units)
}

fn truncate_utf8_clean(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_owned();
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_owned()
}

fn sanitize_url_string(raw: &str) -> Option<String> {
    let cleaned: String = raw
        .chars()
        .take_while(|&c| c != '\0')
        .filter(|&c| c != '\r' && c != '\n')
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(truncate_utf8_clean(trimmed, MAX_INBOUND_URL_BYTES))
}

unsafe fn extract_inbound_drag_payload(data_obj: *mut c_void) -> Option<InboundDragPayload> {
    let files = unsafe { extract_hdrop_files(data_obj) };

    let (html, html_base_url) = if let Some(raw_html) =
        unsafe { get_hglobal_data(data_obj, cf_html(), MAX_INBOUND_HTML_BYTES) }
    {
        let end = raw_html
            .iter()
            .position(|&b| b == 0)
            .unwrap_or(raw_html.len());
        match parse_cf_html_fragment(&raw_html[..end]) {
            Some((frag, src)) => (
                (!frag.is_empty()).then(|| truncate_utf8_clean(&frag, MAX_INBOUND_HTML_BYTES)),
                src.and_then(|s| sanitize_url_string(&s)),
            ),
            None => (None, None),
        }
    } else {
        (None, None)
    };

    let url = if let Some(raw_url_w) =
        unsafe { get_hglobal_data(data_obj, cf_url_w(), MAX_INBOUND_URL_BYTES * 2) }
    {
        sanitize_url_string(&decode_utf16_z(&raw_url_w))
    } else if let Some(raw_url_a) =
        unsafe { get_hglobal_data(data_obj, cf_url_a(), MAX_INBOUND_URL_BYTES) }
    {
        let end = raw_url_a
            .iter()
            .position(|&b| b == 0)
            .unwrap_or(raw_url_a.len());
        sanitize_url_string(&String::from_utf8_lossy(&raw_url_a[..end]))
    } else {
        None
    };

    let text = if let Some(raw_text) =
        unsafe { get_hglobal_data(data_obj, CF_UNICODETEXT, MAX_INBOUND_TEXT_BYTES * 2) }
    {
        let decoded = decode_utf16_z(&raw_text);
        let cleaned = decoded.replace('\0', "");
        if cleaned.is_empty() {
            None
        } else {
            Some(truncate_utf8_clean(&cleaned, MAX_INBOUND_TEXT_BYTES))
        }
    } else {
        None
    };

    let payload = InboundDragPayload {
        files,
        url,
        url_title: None,
        text,
        html,
        html_base_url,
    };
    if payload.validate().is_ok() {
        Some(payload)
    } else {
        None
    }
}

// ============================================================================
// COM IDropTarget Implementation (with IDropTargetHelper)
// ============================================================================

struct ActiveDropSession {
    payload: InboundDragPayload,
    entered: Option<(u64, Rc<dyn OleDropEndpoint>)>,
}

#[repr(C)]
struct CefDropTarget {
    vtbl: *const IDropTargetVtbl,
    ref_count: AtomicU32,
    hwnd: isize,
    helper: RefCell<Option<*mut c_void>>,
    session: RefCell<Option<ActiveDropSession>>,
}

static IDROP_TARGET_VTBL: IDropTargetVtbl = IDropTargetVtbl {
    base: IUnknownVtbl {
        query_interface: target_query_interface,
        add_ref: target_add_ref,
        release: target_release,
    },
    drag_enter: target_drag_enter,
    drag_over: target_drag_over,
    drag_leave: target_drag_leave,
    drop: target_drop,
};

impl Drop for CefDropTarget {
    fn drop(&mut self) {
        if let Some(sess) = self.session.borrow_mut().take()
            && let Some((_, ep)) = sess.entered
        {
            let _ = ep.submit_drag_target(InboundDragCommand::Leave);
        }
        if let Some(helper) = self.helper.borrow_mut().take() {
            unsafe {
                com_release(helper);
            }
        }
    }
}

impl CefDropTarget {
    #[allow(clippy::new_ret_no_self)]
    fn new(hwnd: isize) -> *mut c_void {
        let obj = Box::new(Self {
            vtbl: &IDROP_TARGET_VTBL,
            ref_count: AtomicU32::new(1),
            hwnd,
            helper: RefCell::new(None),
            session: RefCell::new(None),
        });
        Box::into_raw(obj).cast::<c_void>()
    }

    fn ensure_helper(&self) -> Option<*mut c_void> {
        if let Some(h) = *self.helper.borrow() {
            return Some(h);
        }
        let mut h: *mut c_void = ptr::null_mut();
        let hr = unsafe {
            CoCreateInstance(
                &CLSID_DRAG_DROP_HELPER,
                ptr::null_mut(),
                CLSCTX_INPROC_SERVER,
                &IID_IDROP_TARGET_HELPER,
                &mut h,
            )
        };
        if hr >= 0 && !h.is_null() {
            *self.helper.borrow_mut() = Some(h);
            Some(h)
        } else {
            None
        }
    }

    fn resolve_effect(
        hit: &HitTarget,
        allowed_ole: u32,
        grf_key_state: u32,
        _is_enter: bool,
    ) -> u32 {
        if hit.endpoint.is_self_outbound_drag_active() {
            match hit.endpoint.pump_self_drag_cursor() {
                Some(op) => choose_self_drag_effect(op, allowed_ole),
                None => choose_external_drop_effect(allowed_ole, grf_key_state),
            }
        } else {
            let op = hit.endpoint.drag_target_operation();
            if op != DragOperationMask::NONE {
                choose_self_drag_effect(op, allowed_ole)
            } else {
                choose_external_drop_effect(allowed_ole, grf_key_state)
            }
        }
    }
}

unsafe extern "system" fn target_query_interface(
    this: *mut c_void,
    riid: *const Guid,
    ppv: *mut *mut c_void,
) -> i32 {
    if ppv.is_null() {
        return E_POINTER;
    }
    unsafe {
        *ppv = ptr::null_mut();
    }
    if riid.is_null() {
        return E_INVALIDARG;
    }
    let iid = unsafe { *riid };
    if iid == IID_IUNKNOWN || iid == IID_IDROPTARGET {
        unsafe {
            *ppv = this;
            target_add_ref(this);
        }
        S_OK
    } else {
        E_NOINTERFACE
    }
}

unsafe extern "system" fn target_add_ref(this: *mut c_void) -> u32 {
    let me = unsafe { &*(this as *const CefDropTarget) };
    me.ref_count.fetch_add(1, Ordering::Relaxed) + 1
}

unsafe extern "system" fn target_release(this: *mut c_void) -> u32 {
    let me = unsafe { &*(this as *const CefDropTarget) };
    let prev = me.ref_count.fetch_sub(1, Ordering::Release);
    if prev == 1 {
        std::sync::atomic::fence(Ordering::Acquire);
        unsafe {
            drop(Box::from_raw(this as *mut CefDropTarget));
        }
        0
    } else {
        prev - 1
    }
}

unsafe extern "system" fn target_drag_enter(
    this: *mut c_void,
    p_data_obj: *mut c_void,
    grf_key_state: u32,
    pt: PointL,
    pdw_effect: *mut u32,
) -> i32 {
    let allowed = if pdw_effect.is_null() {
        DROPEFFECT_NONE
    } else {
        unsafe { *pdw_effect }
    };
    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let me = unsafe { &*(this as *const CefDropTarget) };
        if let Some(old) = me.session.borrow_mut().take()
            && let Some((_, old_ep)) = old.entered
        {
            let _ = old_ep.submit_drag_target(InboundDragCommand::Leave);
        }

        let hit = hit_test_endpoint(me.hwnd, pt);
        let extracted = unsafe { extract_inbound_drag_payload(p_data_obj) };
        let payload = extracted.or_else(|| {
            hit.as_ref()
                .filter(|h| h.endpoint.is_self_outbound_drag_active())
                .map(|_| InboundDragPayload {
                    text: Some(" ".to_owned()),
                    ..Default::default()
                })
        });

        let mut effect = DROPEFFECT_NONE;
        if let Some(payload) = payload {
            let mut entered = None;
            if let Some(ref hit) = hit {
                let mods = modifiers_from_ole_key_state(grf_key_state);
                let allowed_ops = ole_effect_to_drag_mask(allowed);
                if hit.endpoint.submit_drag_target(InboundDragCommand::Enter {
                    payload: payload.clone(),
                    x: hit.local_x,
                    y: hit.local_y,
                    modifiers: mods,
                    allowed_ops,
                }) {
                    entered = Some((hit.id, Rc::clone(&hit.endpoint)));
                    effect = CefDropTarget::resolve_effect(hit, allowed, grf_key_state, true);
                }
            }
            *me.session.borrow_mut() = Some(ActiveDropSession { payload, entered });
        }

        if !pdw_effect.is_null() {
            unsafe {
                *pdw_effect = effect;
            }
        }
        if let Some(helper) = me.ensure_helper()
            && !p_data_obj.is_null()
        {
            let helper_pt = Point { x: pt.x, y: pt.y };
            unsafe {
                let vtbl = *(helper as *const *const IDropTargetHelperVtbl);
                let _ = ((*vtbl).drag_enter)(helper, me.hwnd, p_data_obj, &helper_pt, effect);
            }
        }
        S_OK
    }));
    match res {
        Ok(hr) => hr,
        Err(_) => {
            if !pdw_effect.is_null() {
                unsafe {
                    *pdw_effect = DROPEFFECT_NONE;
                }
            }
            S_OK
        }
    }
}

unsafe extern "system" fn target_drag_over(
    this: *mut c_void,
    grf_key_state: u32,
    pt: PointL,
    pdw_effect: *mut u32,
) -> i32 {
    let allowed = if pdw_effect.is_null() {
        DROPEFFECT_NONE
    } else {
        unsafe { *pdw_effect }
    };
    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let me = unsafe { &*(this as *const CefDropTarget) };
        let hit = hit_test_endpoint(me.hwnd, pt);
        let mods = modifiers_from_ole_key_state(grf_key_state);
        let allowed_ops = ole_effect_to_drag_mask(allowed);

        let mut effect = DROPEFFECT_NONE;
        let mut session_guard = me.session.borrow_mut();
        if let Some(sess) = session_guard.as_mut() {
            match (&sess.entered, &hit) {
                (Some((old_id, old_ep)), Some(new_hit)) if *old_id == new_hit.id => {
                    let _ = new_hit
                        .endpoint
                        .submit_drag_target(InboundDragCommand::Over {
                            x: new_hit.local_x,
                            y: new_hit.local_y,
                            modifiers: mods,
                            allowed_ops,
                        });
                    effect = CefDropTarget::resolve_effect(new_hit, allowed, grf_key_state, false);
                }
                (Some((_, old_ep)), Some(new_hit)) => {
                    let _ = old_ep.submit_drag_target(InboundDragCommand::Leave);
                    sess.entered = None;
                    if new_hit
                        .endpoint
                        .submit_drag_target(InboundDragCommand::Enter {
                            payload: sess.payload.clone(),
                            x: new_hit.local_x,
                            y: new_hit.local_y,
                            modifiers: mods,
                            allowed_ops,
                        })
                    {
                        sess.entered = Some((new_hit.id, Rc::clone(&new_hit.endpoint)));
                        effect =
                            CefDropTarget::resolve_effect(new_hit, allowed, grf_key_state, true);
                    }
                }
                (Some((_, old_ep)), None) => {
                    let _ = old_ep.submit_drag_target(InboundDragCommand::Leave);
                    sess.entered = None;
                }
                (None, Some(new_hit)) => {
                    if new_hit
                        .endpoint
                        .submit_drag_target(InboundDragCommand::Enter {
                            payload: sess.payload.clone(),
                            x: new_hit.local_x,
                            y: new_hit.local_y,
                            modifiers: mods,
                            allowed_ops,
                        })
                    {
                        sess.entered = Some((new_hit.id, Rc::clone(&new_hit.endpoint)));
                        effect =
                            CefDropTarget::resolve_effect(new_hit, allowed, grf_key_state, true);
                    }
                }
                (None, None) => {}
            }
        }
        drop(session_guard);

        if !pdw_effect.is_null() {
            unsafe {
                *pdw_effect = effect;
            }
        }
        if let Some(helper) = *me.helper.borrow() {
            let helper_pt = Point { x: pt.x, y: pt.y };
            unsafe {
                let vtbl = *(helper as *const *const IDropTargetHelperVtbl);
                let _ = ((*vtbl).drag_over)(helper, &helper_pt, effect);
            }
        }
        S_OK
    }));
    match res {
        Ok(hr) => hr,
        Err(_) => {
            if !pdw_effect.is_null() {
                unsafe {
                    *pdw_effect = DROPEFFECT_NONE;
                }
            }
            S_OK
        }
    }
}

unsafe extern "system" fn target_drag_leave(this: *mut c_void) -> i32 {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let me = unsafe { &*(this as *const CefDropTarget) };
        if let Some(sess) = me.session.borrow_mut().take()
            && let Some((_, ep)) = sess.entered
        {
            let _ = ep.submit_drag_target(InboundDragCommand::Leave);
        }
        if let Some(helper) = *me.helper.borrow() {
            unsafe {
                let vtbl = *(helper as *const *const IDropTargetHelperVtbl);
                let _ = ((*vtbl).drag_leave)(helper);
            }
        }
    }));
    S_OK
}

unsafe extern "system" fn target_drop(
    this: *mut c_void,
    p_data_obj: *mut c_void,
    grf_key_state: u32,
    pt: PointL,
    pdw_effect: *mut u32,
) -> i32 {
    let allowed = if pdw_effect.is_null() {
        DROPEFFECT_NONE
    } else {
        unsafe { *pdw_effect }
    };
    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let me = unsafe { &*(this as *const CefDropTarget) };
        let hit = hit_test_endpoint(me.hwnd, pt);
        let mods = modifiers_from_ole_key_state(grf_key_state);
        let allowed_ops = ole_effect_to_drag_mask(allowed);

        let mut sess = me.session.borrow_mut().take();
        let mut effect = DROPEFFECT_NONE;
        if let Some(ref hit) = hit {
            effect = CefDropTarget::resolve_effect(hit, allowed, grf_key_state, false);
            let old_entered = sess.as_mut().and_then(|s| s.entered.take());
            if let Some((old_id, old_ep)) = &old_entered
                && *old_id != hit.id
            {
                let _ = old_ep.submit_drag_target(InboundDragCommand::Leave);
            }
            if effect != DROPEFFECT_NONE {
                let needs_enter = !matches!(&old_entered, Some((old_id, _)) if *old_id == hit.id);
                let enter_ok = if needs_enter {
                    let payload = sess
                        .as_ref()
                        .map(|s| s.payload.clone())
                        .or_else(|| unsafe { extract_inbound_drag_payload(p_data_obj) })
                        .or_else(|| {
                            hit.endpoint.is_self_outbound_drag_active().then(|| {
                                InboundDragPayload {
                                    text: Some(" ".to_owned()),
                                    ..Default::default()
                                }
                            })
                        });
                    payload.is_some_and(|p| {
                        hit.endpoint.submit_drag_target(InboundDragCommand::Enter {
                            payload: p,
                            x: hit.local_x,
                            y: hit.local_y,
                            modifiers: mods,
                            allowed_ops,
                        })
                    })
                } else {
                    true
                };
                if enter_ok {
                    let _ = hit.endpoint.submit_drag_target(InboundDragCommand::Drop {
                        x: hit.local_x,
                        y: hit.local_y,
                        modifiers: mods,
                    });
                } else {
                    effect = DROPEFFECT_NONE;
                }
            } else if let Some((old_id, old_ep)) = old_entered
                && old_id == hit.id
            {
                let _ = old_ep.submit_drag_target(InboundDragCommand::Leave);
            }
        } else if let Some(s) = sess.as_mut()
            && let Some((_, old_ep)) = s.entered.take()
        {
            let _ = old_ep.submit_drag_target(InboundDragCommand::Leave);
        }

        if !pdw_effect.is_null() {
            unsafe {
                *pdw_effect = effect;
            }
        }
        if let Some(helper) = *me.helper.borrow()
            && !p_data_obj.is_null()
        {
            let helper_pt = Point { x: pt.x, y: pt.y };
            unsafe {
                let vtbl = *(helper as *const *const IDropTargetHelperVtbl);
                let _ = ((*vtbl).drop)(helper, p_data_obj, &helper_pt, effect);
            }
        }
        S_OK
    }));
    match res {
        Ok(hr) => hr,
        Err(_) => {
            if !pdw_effect.is_null() {
                unsafe {
                    *pdw_effect = DROPEFFECT_NONE;
                }
            }
            S_OK
        }
    }
}

// ============================================================================
// Public HWND Installation / Uninstallation
// ============================================================================

/// Installs the custom Win32 OLE `IDropTarget` on `window` (for OSR hosts).
///
/// Safe to call in `App::on_window`; revokes any pre-existing drop target and
/// installs an idempotent `WM_NCDESTROY` cleanup subclass.
pub fn install_win32_ole_drag(window: &rune::WindowHandle) -> bool {
    let Some(hwnd) = crate::surface::window_hwnd(window) else {
        return false;
    };
    install_win32_ole_drag_hwnd(hwnd)
}

/// Installs the custom Win32 OLE `IDropTarget` on a live UI-thread `HWND`.
pub fn install_win32_ole_drag_hwnd(hwnd: NonZeroUsize) -> bool {
    let raw_hwnd = hwnd.get() as isize;
    unsafe {
        if IsWindow(raw_hwnd) == 0 {
            return false;
        }
        let owner_tid = GetWindowThreadProcessId(raw_hwnd, ptr::null_mut());
        if owner_tid == 0 || owner_tid != GetCurrentThreadId() {
            return false;
        }
        if GetPropW(raw_hwnd, OLE_PROP_UTF16.as_ptr()) != 0 {
            return true;
        }

        let ole_hr = OleInitialize(ptr::null_mut());
        let ole_initialized = ole_hr >= 0;
        if !ole_initialized {
            return false;
        }

        // Cleanly take over if another target was registered on this HWND.
        let _ = RevokeDragDrop(raw_hwnd);

        let drop_target = CefDropTarget::new(raw_hwnd);
        let reg_hr = RegisterDragDrop(raw_hwnd, drop_target);
        com_release(drop_target);
        if reg_hr < 0 {
            if ole_initialized {
                OleUninitialize();
            }
            return false;
        }

        if SetWindowSubclass(raw_hwnd, Some(ole_subclass_proc), OLE_SUBCLASS_ID, 0) == 0 {
            let _ = RevokeDragDrop(raw_hwnd);
            if ole_initialized {
                OleUninitialize();
            }
            return false;
        }
        if SetPropW(raw_hwnd, OLE_PROP_UTF16.as_ptr(), 1) == 0 {
            let _ = RemoveWindowSubclass(raw_hwnd, Some(ole_subclass_proc), OLE_SUBCLASS_ID);
            let _ = RevokeDragDrop(raw_hwnd);
            if ole_initialized {
                OleUninitialize();
            }
            return false;
        }

        INSTALLED_WINDOWS.with(|m| {
            m.borrow_mut()
                .insert(raw_hwnd, InstalledWindow { ole_initialized });
        });
        true
    }
}

/// Uninstalls the custom Win32 OLE `IDropTarget` from `window` (idempotent).
pub fn uninstall_win32_ole_drag(window: &rune::WindowHandle) {
    if let Some(hwnd) = crate::surface::window_hwnd(window) {
        uninstall_win32_ole_drag_hwnd(hwnd);
    }
}

/// Uninstalls the custom Win32 OLE `IDropTarget` from `hwnd` (idempotent).
pub fn uninstall_win32_ole_drag_hwnd(hwnd: NonZeroUsize) {
    let raw_hwnd = hwnd.get() as isize;
    let entry = INSTALLED_WINDOWS
        .try_with(|m| m.borrow_mut().remove(&raw_hwnd))
        .ok()
        .flatten();
    let Some(entry) = entry else {
        return;
    };

    unsafe {
        if IsWindow(raw_hwnd) != 0 {
            let _ = RemovePropW(raw_hwnd, OLE_PROP_UTF16.as_ptr());
            let _ = RemoveWindowSubclass(raw_hwnd, Some(ole_subclass_proc), OLE_SUBCLASS_ID);
            let _ = RevokeDragDrop(raw_hwnd);
        }
        if entry.ole_initialized {
            OleUninitialize();
        }
    }
}

unsafe extern "system" fn ole_subclass_proc(
    hwnd: isize,
    msg: u32,
    wparam: usize,
    lparam: isize,
    _id_subclass: usize,
    _ref_data: usize,
) -> isize {
    if msg == WM_NCDESTROY
        && let Some(nz) = NonZeroUsize::new(hwnd as usize)
    {
        uninstall_win32_ole_drag_hwnd(nz);
    }
    unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
}

// ============================================================================
// Unit Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cf_html_round_trips_through_core_parser() {
        let frag = "<span>Hello 世界</span>";
        let raw = build_cf_html(frag, Some("https://example.com/page"));
        let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
        let (parsed_frag, parsed_url) =
            parse_cf_html_fragment(&raw[..end]).expect("valid CF_HTML bytes");
        assert_eq!(parsed_frag, frag);
        assert_eq!(parsed_url.as_deref(), Some("https://example.com/page"));
    }

    #[test]
    fn hdrop_and_file_descriptor_encode_valid_layouts() {
        let hdrop = build_hdrop_bytes(&[r"C:/tmp/hello.txt".into(), r"C:\tmp\world.png".into()]);
        assert_eq!(u32::from_le_bytes(hdrop[0..4].try_into().unwrap()), 20);
        assert_eq!(u32::from_le_bytes(hdrop[16..20].try_into().unwrap()), 1);
        assert!(hdrop.ends_with(&[0, 0, 0, 0]));

        let fc = DraggedFileContents::bounded(Some("pic.png"), b"\x89PNG\r\n\x1A\n12345".to_vec())
            .expect("valid virtual file");
        let fgd_bytes = build_file_group_descriptor_w(&fc);
        assert_eq!(fgd_bytes.len(), std::mem::size_of::<FileGroupDescriptorW>());
        assert_eq!(u32::from_le_bytes(fgd_bytes[0..4].try_into().unwrap()), 1);
    }

    #[test]
    fn ole_effect_modifier_and_self_drag_cursor_mapping() {
        let all = DROPEFFECT_COPY | DROPEFFECT_MOVE | DROPEFFECT_LINK;
        assert_eq!(choose_external_drop_effect(all, 0), DROPEFFECT_COPY);
        assert_eq!(choose_external_drop_effect(all, MK_SHIFT), DROPEFFECT_MOVE);
        assert_eq!(
            choose_external_drop_effect(all, MK_CONTROL),
            DROPEFFECT_COPY
        );
        assert_eq!(choose_external_drop_effect(all, MK_ALT), DROPEFFECT_LINK);
        assert_eq!(
            choose_external_drop_effect(all, MK_CONTROL | MK_SHIFT),
            DROPEFFECT_LINK
        );
        assert_eq!(
            choose_external_drop_effect(DROPEFFECT_NONE, 0),
            DROPEFFECT_NONE
        );

        assert_eq!(
            choose_self_drag_effect(DragOperationMask::NONE, all),
            DROPEFFECT_NONE
        );
        assert_eq!(
            choose_self_drag_effect(DragOperationMask::COPY, all),
            DROPEFFECT_COPY
        );
        assert_eq!(
            choose_self_drag_effect(DragOperationMask::MOVE, all),
            DROPEFFECT_MOVE
        );
        assert_eq!(
            choose_self_drag_effect(DragOperationMask::LINK, all),
            DROPEFFECT_LINK
        );
        assert_eq!(
            modifiers_from_ole_key_state(MK_SHIFT | MK_CONTROL | MK_ALT),
            MouseModifiers {
                shift: true,
                control: true,
                alt: true,
                platform: false,
            }
        );
    }

    #[test]
    fn in_process_com_data_object_serves_and_extracts_all_formats() {
        let payload = DraggedPayload {
            text: Some("hello drag".into()),
            html: Some("<b>hello</b>".into()),
            url: Some("https://example.org/test".into()),
            file_paths: vec![r"C:\tmp\demo.txt".into()],
            file_contents: DraggedFileContents::bounded(
                Some("sample.png"),
                b"\x89PNG\r\n\x1A\npayload".to_vec(),
            ),
            image: None,
        };

        unsafe {
            let hr = OleInitialize(ptr::null_mut());
            assert!(hr >= 0);

            let data_obj = CefDataObject::new(payload);
            let extracted =
                extract_inbound_drag_payload(data_obj).expect("should extract inbound formats");
            assert_eq!(extracted.text.as_deref(), Some("hello drag"));
            assert_eq!(extracted.html.as_deref(), Some("<b>hello</b>"));
            assert_eq!(extracted.url.as_deref(), Some("https://example.org/test"));
            assert_eq!(
                extracted.file_paths_or_files(),
                vec![std::path::PathBuf::from(r"C:\tmp\demo.txt")]
            );

            // Also verify CFSTR_FILEDESCRIPTORW + CFSTR_FILECONTENTS (TYMED_ISTREAM).
            let fd_fmt = FormatEtc {
                cf_format: cf_file_descriptor_w(),
                ptd: ptr::null_mut(),
                dw_aspect: DVASPECT_CONTENT,
                lindex: -1,
                tymed: TYMED_HGLOBAL,
            };
            let vtbl = *(data_obj as *const *const IDataObjectVtbl);
            assert_eq!(((*vtbl).query_get_data)(data_obj, &fd_fmt), S_OK);

            let fc_fmt = FormatEtc {
                cf_format: cf_file_contents(),
                ptd: ptr::null_mut(),
                dw_aspect: DVASPECT_CONTENT,
                lindex: 0,
                tymed: TYMED_ISTREAM,
            };
            let mut med = StgMedium::default();
            assert_eq!(((*vtbl).get_data)(data_obj, &fc_fmt, &mut med), S_OK);
            assert_eq!(med.tymed, TYMED_ISTREAM);
            assert_ne!(med.data, 0);
            ReleaseStgMedium(&mut med);

            // Verify SetData + GetData round-trip (used by IDragSourceHelper).
            let custom_fmt_id = register_format("CefRsRuneTestFormat");
            let set_fmt = FormatEtc {
                cf_format: custom_fmt_id,
                ptd: ptr::null_mut(),
                dw_aspect: DVASPECT_CONTENT,
                lindex: -1,
                tymed: TYMED_HGLOBAL,
            };
            let set_med = make_hglobal_medium(b"abc123").unwrap();
            assert_eq!(((*vtbl).set_data)(data_obj, &set_fmt, &set_med, 1), S_OK);
            let mut got_med = StgMedium::default();
            assert_eq!(((*vtbl).get_data)(data_obj, &set_fmt, &mut got_med), S_OK);
            assert_eq!(
                read_hglobal_bytes(got_med.data as *mut c_void, 64).as_deref(),
                Some(b"abc123".as_slice())
            );
            ReleaseStgMedium(&mut got_med);

            // Verify EnumFormatEtc works without leaking.
            let mut enum_ptr: *mut c_void = ptr::null_mut();
            assert_eq!(
                ((*vtbl).enum_format_etc)(data_obj, DATADIR_GET, &mut enum_ptr),
                S_OK
            );
            assert!(!enum_ptr.is_null());
            let enum_vtbl = *(enum_ptr as *const *const IEnumFormatEtcVtbl);
            let mut slot = [FormatEtc::default(); 16];
            let mut fetched = 0u32;
            let next_hr = ((*enum_vtbl).next)(enum_ptr, 16, slot.as_mut_ptr(), &mut fetched);
            assert!(next_hr == S_OK || next_hr == S_FALSE);
            assert!(fetched >= 6);
            com_release(enum_ptr);

            com_release(data_obj);
            OleUninitialize();
        }
    }

    trait ExtractedFilesExt {
        fn file_paths_or_files(&self) -> Vec<std::path::PathBuf>;
    }
    impl ExtractedFilesExt for InboundDragPayload {
        fn file_paths_or_files(&self) -> Vec<std::path::PathBuf> {
            self.files.clone()
        }
    }
}
