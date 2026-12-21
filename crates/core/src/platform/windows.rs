//! Windows 平台层：
//! - 隐藏顶层窗口接收 `WM_DEVICECHANGE`（`DBT_DEVICEARRIVAL` / `DBT_DEVICEREMOVECOMPLETE`）监听卷变化
//! - `IOCTL_STORAGE_QUERY_PROPERTY` 区分外置 USB/SD 存储与内置硬盘（USB SSD 在 Windows 上常为 `DRIVE_FIXED`）
//! - `FILE_FLAG_NO_BUFFERING` + 4 KB 对齐缓冲实现绕过系统页缓存的真回读校验
//! - `CM_Request_Device_EjectW`（多槽读卡器防误弹）+ `FSCTL_LOCK_VOLUME`/`FSCTL_DISMOUNT_VOLUME`/`IOCTL_STORAGE_EJECT_MEDIA` 兜底弹出
//! - `SetThreadExecutionState` 备份期间阻止系统空闲睡眠

use std::alloc::{self, Layout};
use std::ffi::c_void;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::OnceLock;
use std::time::Duration;

use crossbeam_channel::{bounded, unbounded, Sender};

use super::{EjectError, Ejector, VolumeEvent, VolumeInfo, VolumeWatcher};

// ── Win32 常量 ────────────────────────────────────────────────────────────────

type HANDLE = isize;
type HWND = isize;
type HINSTANCE = isize;
type HDEVINFO = isize;

const INVALID_HANDLE_VALUE: HANDLE = -1;

const SEM_FAILCRITICALERRORS: u32 = 0x0001;

const DRIVE_REMOVABLE: u32 = 2;
const DRIVE_FIXED: u32 = 3;

const GENERIC_READ: u32 = 0x8000_0000;
const GENERIC_WRITE: u32 = 0x4000_0000;
const FILE_SHARE_READ: u32 = 0x0000_0001;
const FILE_SHARE_WRITE: u32 = 0x0000_0002;
const FILE_SHARE_DELETE: u32 = 0x0000_0004;
const OPEN_EXISTING: u32 = 3;
const FILE_FLAG_NO_BUFFERING: u32 = 0x2000_0000;
const FILE_FLAG_SEQUENTIAL_SCAN: u32 = 0x0800_0000;

const ERROR_ACCESS_DENIED: u32 = 5;
const ERROR_SHARING_VIOLATION: u32 = 32;
const ERROR_HANDLE_EOF: u32 = 38;
const ERROR_NO_MORE_ITEMS: u32 = 259;

// CTL_CODE(DeviceType, Function, Method, Access)
const IOCTL_STORAGE_QUERY_PROPERTY: u32 = 0x002D_1400;
const IOCTL_STORAGE_GET_DEVICE_NUMBER: u32 = 0x002D_1080;
const IOCTL_STORAGE_MEDIA_REMOVAL: u32 = 0x002D_4804;
const IOCTL_STORAGE_EJECT_MEDIA: u32 = 0x002D_4808;
const FSCTL_LOCK_VOLUME: u32 = 0x0009_0018;
const FSCTL_DISMOUNT_VOLUME: u32 = 0x0009_0020;

const BUS_TYPE_1394: u32 = 4;
const BUS_TYPE_USB: u32 = 7;
const BUS_TYPE_SD: u32 = 12;
const BUS_TYPE_MMC: u32 = 13;

const ES_SYSTEM_REQUIRED: u32 = 0x0000_0001;
const ES_CONTINUOUS: u32 = 0x8000_0000;

const WS_OVERLAPPED: u32 = 0x0000_0000;
const WM_DEVICECHANGE: u32 = 0x0219;
const DBT_DEVICEARRIVAL: usize = 0x8000;
const DBT_DEVICEREMOVECOMPLETE: usize = 0x8004;
const DBT_DEVTYP_VOLUME: u32 = 0x0000_0002;
const DBTF_NET: u16 = 0x0002;

const DIGCF_PRESENT: u32 = 0x0000_0002;
const DIGCF_DEVICEINTERFACE: u32 = 0x0000_0010;

const CR_SUCCESS: u32 = 0x0000_0000;
const CR_REMOVE_VETOED: u32 = 0x0000_0017;
const CM_DRP_CAPABILITIES: u32 = 0x0000_0010;
const CM_DEVCAP_REMOVABLE: u32 = 0x0000_0004;

/// `SP_DEVICE_INTERFACE_DETAIL_DATA_W.cbSize`（Windows SDK 在 64 位 8 字节对齐，32 位 1 字节对齐）
#[cfg(target_pointer_width = "64")]
const DETAIL_CB_SIZE: u32 = 8;
#[cfg(target_pointer_width = "32")]
const DETAIL_CB_SIZE: u32 = 6;

// ── Win32 结构体 ──────────────────────────────────────────────────────────────

#[repr(C)]
#[derive(Clone, Copy)]
struct Guid {
    data1: u32,
    data2: u16,
    data3: u16,
    data4: [u8; 8],
}

const GUID_DEVINTERFACE_DISK: Guid = Guid {
    data1: 0x53F5_6307,
    data2: 0xB6BF,
    data3: 0x11D0,
    data4: [0x94, 0xF2, 0x00, 0xA0, 0xC9, 0x1E, 0xFB, 0x8B],
};

#[repr(C)]
struct StoragePropertyQuery {
    property_id: u32,
    query_type: u32,
    additional_parameters: [u8; 1],
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct StorageDeviceNumber {
    device_type: u32,
    device_number: u32,
    partition_number: u32,
}

#[repr(C)]
struct WndClassW {
    style: u32,
    lpfn_wnd_proc: unsafe extern "system" fn(HWND, u32, usize, isize) -> isize,
    cb_cls_extra: i32,
    cb_wnd_extra: i32,
    h_instance: HINSTANCE,
    h_icon: isize,
    h_cursor: isize,
    hbr_background: isize,
    lpsz_menu_name: *const u16,
    lpsz_class_name: *const u16,
}

#[repr(C)]
#[derive(Default)]
struct Point {
    x: i32,
    y: i32,
}

#[repr(C)]
#[derive(Default)]
struct Msg {
    hwnd: HWND,
    message: u32,
    w_param: usize,
    l_param: isize,
    time: u32,
    pt: Point,
}

#[repr(C)]
struct DevBroadcastHdr {
    dbch_size: u32,
    dbch_devicetype: u32,
    dbch_reserved: u32,
}

#[repr(C)]
struct DevBroadcastVolume {
    dbcv_size: u32,
    dbcv_devicetype: u32,
    dbcv_reserved: u32,
    dbcv_unitmask: u32,
    dbcv_flags: u16,
}

#[repr(C)]
struct SpDevinfoData {
    cb_size: u32,
    class_guid: Guid,
    dev_inst: u32,
    reserved: usize,
}

#[repr(C)]
struct SpDeviceInterfaceData {
    cb_size: u32,
    interface_class_guid: Guid,
    flags: u32,
    reserved: usize,
}

// ── Win32 FFI 声明 ────────────────────────────────────────────────────────────

#[link(name = "kernel32")]
extern "system" {
    fn SetThreadErrorMode(dw_new_mode: u32, lp_old_mode: *mut u32) -> i32;
    fn GetLogicalDrives() -> u32;
    fn GetDriveTypeW(lp_root_path_name: *const u16) -> u32;
    fn GetVolumeInformationW(
        lp_root_path_name: *const u16,
        lp_volume_name_buffer: *mut u16,
        n_volume_name_size: u32,
        lp_volume_serial_number: *mut u32,
        lp_maximum_component_length: *mut u32,
        lp_file_system_flags: *mut u32,
        lp_file_system_name_buffer: *mut u16,
        n_file_system_name_size: u32,
    ) -> i32;
    fn GetVolumeNameForVolumeMountPointW(
        lpsz_volume_mount_point: *const u16,
        lpsz_volume_name: *mut u16,
        cch_buffer_length: u32,
    ) -> i32;
    fn GetVolumePathNameW(
        lpsz_file_name: *const u16,
        lpsz_volume_path_name: *mut u16,
        cch_buffer_length: u32,
    ) -> i32;
    fn GetDiskFreeSpaceExW(
        lp_directory_name: *const u16,
        lp_free_bytes_available_to_caller: *mut u64,
        lp_total_number_of_bytes: *mut u64,
        lp_total_number_of_free_bytes: *mut u64,
    ) -> i32;
    fn GetSystemWindowsDirectoryW(lp_buffer: *mut u16, u_size: u32) -> u32;
    fn CreateFileW(
        lp_file_name: *const u16,
        dw_desired_access: u32,
        dw_share_mode: u32,
        lp_security_attributes: *const c_void,
        dw_creation_disposition: u32,
        dw_flags_and_attributes: u32,
        h_template_file: HANDLE,
    ) -> HANDLE;
    fn ReadFile(
        h_file: HANDLE,
        lp_buffer: *mut c_void,
        n_number_of_bytes_to_read: u32,
        lp_number_of_bytes_read: *mut u32,
        lp_overlapped: *mut c_void,
    ) -> i32;
    fn DeviceIoControl(
        h_device: HANDLE,
        dw_io_control_code: u32,
        lp_in_buffer: *const c_void,
        n_in_buffer_size: u32,
        lp_out_buffer: *mut c_void,
        n_out_buffer_size: u32,
        lp_bytes_returned: *mut u32,
        lp_overlapped: *mut c_void,
    ) -> i32;
    fn CloseHandle(h_object: HANDLE) -> i32;
    fn GetLastError() -> u32;
    fn SetThreadExecutionState(es_flags: u32) -> u32;
    fn GetModuleHandleW(lp_module_name: *const u16) -> HINSTANCE;
}

#[link(name = "user32")]
extern "system" {
    fn RegisterClassW(lp_wnd_class: *const WndClassW) -> u16;
    fn CreateWindowExW(
        dw_ex_style: u32,
        lp_class_name: *const u16,
        lp_window_name: *const u16,
        dw_style: u32,
        x: i32,
        y: i32,
        n_width: i32,
        n_height: i32,
        h_wnd_parent: HWND,
        h_menu: isize,
        h_instance: HINSTANCE,
        lp_param: *const c_void,
    ) -> HWND;
    fn DefWindowProcW(h_wnd: HWND, msg: u32, w_param: usize, l_param: isize) -> isize;
    fn GetMessageW(lp_msg: *mut Msg, h_wnd: HWND, w_msg_filter_min: u32, w_msg_filter_max: u32) -> i32;
    fn TranslateMessage(lp_msg: *const Msg) -> i32;
    fn DispatchMessageW(lp_msg: *const Msg) -> isize;
}

#[link(name = "setupapi")]
extern "system" {
    fn SetupDiGetClassDevsW(
        class_guid: *const Guid,
        enumerator: *const u16,
        hwnd_parent: HWND,
        flags: u32,
    ) -> HDEVINFO;
    fn SetupDiEnumDeviceInterfaces(
        device_info_set: HDEVINFO,
        device_info_data: *const SpDevinfoData,
        interface_class_guid: *const Guid,
        member_index: u32,
        device_interface_data: *mut SpDeviceInterfaceData,
    ) -> i32;
    fn SetupDiGetDeviceInterfaceDetailW(
        device_info_set: HDEVINFO,
        device_interface_data: *const SpDeviceInterfaceData,
        device_interface_detail_data: *mut c_void,
        device_interface_detail_data_size: u32,
        required_size: *mut u32,
        device_info_data: *mut SpDevinfoData,
    ) -> i32;
    fn SetupDiDestroyDeviceInfoList(device_info_set: HDEVINFO) -> i32;
}

#[link(name = "cfgmgr32")]
extern "system" {
    fn CM_Get_Parent(pdn_dev_inst: *mut u32, dn_dev_inst: u32, ul_flags: u32) -> u32;
    fn CM_Get_Child(pdn_dev_inst: *mut u32, dn_dev_inst: u32, ul_flags: u32) -> u32;
    fn CM_Get_Sibling(pdn_dev_inst: *mut u32, dn_dev_inst: u32, ul_flags: u32) -> u32;
    fn CM_Get_DevNode_Registry_PropertyW(
        dn_dev_inst: u32,
        ul_property: u32,
        pul_reg_data_type: *mut u32,
        buffer: *mut c_void,
        pul_length: *mut u32,
        ul_flags: u32,
    ) -> u32;
    fn CM_Request_Device_EjectW(
        dn_dev_inst: u32,
        p_veto_type: *mut u32,
        psz_veto_name: *mut u16,
        ul_name_length: u32,
        ul_flags: u32,
    ) -> u32;
}

// ── RAII 辅助类型 ─────────────────────────────────────────────────────────────

/// 屏蔽扫描空读卡器盘符时 Windows 弹出的「请将磁盘插入驱动器」模态错误框
struct ErrorModeGuard {
    old: u32,
    active: bool,
}

impl ErrorModeGuard {
    fn new() -> Self {
        let mut old = 0u32;
        let ok = unsafe { SetThreadErrorMode(SEM_FAILCRITICALERRORS, &mut old) } != 0;
        Self { old, active: ok }
    }
}

impl Drop for ErrorModeGuard {
    fn drop(&mut self) {
        if self.active {
            unsafe {
                SetThreadErrorMode(self.old, ptr::null_mut());
            }
        }
    }
}

struct HandleGuard(HANDLE);

impl HandleGuard {
    fn is_valid(&self) -> bool {
        self.0 != 0 && self.0 != INVALID_HANDLE_VALUE
    }
}

impl Drop for HandleGuard {
    fn drop(&mut self) {
        if self.is_valid() {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

struct DevInfoGuard(HDEVINFO);

impl Drop for DevInfoGuard {
    fn drop(&mut self) {
        if self.0 != 0 && self.0 != INVALID_HANDLE_VALUE {
            unsafe {
                SetupDiDestroyDeviceInfoList(self.0);
            }
        }
    }
}

/// 4096 字节对齐堆缓冲区，供 `FILE_FLAG_NO_BUFFERING` 顺序读取使用
struct AlignedBuf {
    ptr: *mut u8,
    layout: Layout,
}

impl AlignedBuf {
    fn new(size: usize) -> Self {
        let aligned = ((size.max(4096) + 4095) / 4096) * 4096;
        let layout = Layout::from_size_align(aligned, 4096).expect("valid 4096-aligned layout");
        let ptr = unsafe { alloc::alloc(layout) };
        if ptr.is_null() {
            alloc::handle_alloc_error(layout);
        }
        Self { ptr, layout }
    }

    fn len(&self) -> usize {
        self.layout.size()
    }

    fn as_mut_ptr(&mut self) -> *mut u8 {
        self.ptr
    }

    fn as_slice(&self, len: usize) -> &[u8] {
        debug_assert!(len <= self.len());
        unsafe { std::slice::from_raw_parts(self.ptr, len) }
    }
}

impl Drop for AlignedBuf {
    fn drop(&mut self) {
        unsafe { alloc::dealloc(self.ptr, self.layout) };
    }
}

// ── 字符串与路径工具 ──────────────────────────────────────────────────────────

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn path_to_wide(p: &Path) -> Vec<u16> {
    p.as_os_str().encode_wide().chain(std::iter::once(0)).collect()
}

fn from_wide_nul(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

fn root_for_letter(letter: u8) -> String {
    format!("{}:\\", letter as char)
}

fn device_path_for_letter(letter: u8) -> String {
    format!("\\\\.\\{}:", letter as char)
}

/// 从路径或 `bsd` 字段（如 `E:\Cards`、`E:`、`\\?\E:\`）提取大写 ASCII 盘符
fn drive_letter_of(path: &Path) -> Option<u8> {
    let s = path.to_string_lossy();
    let s = s.strip_prefix("\\\\?\\").unwrap_or(&s);
    let b = s.as_bytes();
    if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
        Some(b[0].to_ascii_uppercase())
    } else {
        None
    }
}

/// 把 `\\?\Volume{xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx}\` 规范为大写 GUID
fn normalize_volume_uuid(raw: &str) -> Option<String> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    let inner = s
        .strip_prefix("\\\\?\\Volume{")
        .or_else(|| s.strip_prefix("\\\\.\\Volume{"))
        .and_then(|r| r.strip_suffix("}\\").or_else(|| r.strip_suffix('}')));
    Some(inner.unwrap_or(s).to_ascii_uppercase())
}

fn system_drive_letter() -> Option<u8> {
    static SYS: OnceLock<Option<u8>> = OnceLock::new();
    *SYS.get_or_init(|| {
        let mut buf = [0u16; 260];
        let n = unsafe { GetSystemWindowsDirectoryW(buf.as_mut_ptr(), buf.len() as u32) };
        if n == 0 {
            return Some(b'C');
        }
        let s = from_wide_nul(&buf[..n as usize]);
        drive_letter_of(Path::new(&s)).or(Some(b'C'))
    })
}

fn volume_uuid_for_root(root_w: &[u16]) -> Option<String> {
    let mut buf = [0u16; 128];
    let ok = unsafe { GetVolumeNameForVolumeMountPointW(root_w.as_ptr(), buf.as_mut_ptr(), buf.len() as u32) };
    if ok == 0 {
        return None;
    }
    normalize_volume_uuid(&from_wide_nul(&buf))
}

/// 查询设备总线类型：外置 USB / SD / MMC / FireWire 设备即使在 Windows 上报为 `DRIVE_FIXED`（如 USB SSD），
/// 也应识别为外置卷而非内置盘。
fn is_internal_drive(letter: u8) -> bool {
    let root_w = to_wide(&root_for_letter(letter));
    let drive_type = unsafe { GetDriveTypeW(root_w.as_ptr()) };
    if drive_type == DRIVE_REMOVABLE {
        return false;
    }
    let dev_w = to_wide(&device_path_for_letter(letter));
    // desired_access = 0 只需查询元数据权限，无需管理员且不阻塞弹出
    let handle = HandleGuard(unsafe {
        CreateFileW(
            dev_w.as_ptr(),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            ptr::null(),
            OPEN_EXISTING,
            0,
            0,
        )
    });
    if !handle.is_valid() {
        return drive_type != DRIVE_REMOVABLE;
    }

    let query = StoragePropertyQuery { property_id: 0, query_type: 0, additional_parameters: [0] };
    let mut out = [0u8; 1024];
    let mut returned = 0u32;
    let ok = unsafe {
        DeviceIoControl(
            handle.0,
            IOCTL_STORAGE_QUERY_PROPERTY,
            (&query as *const StoragePropertyQuery).cast::<c_void>(),
            std::mem::size_of::<StoragePropertyQuery>() as u32,
            out.as_mut_ptr().cast::<c_void>(),
            out.len() as u32,
            &mut returned,
            ptr::null_mut(),
        )
    };
    if ok != 0 && returned >= 32 {
        let bus_type = u32::from_le_bytes([out[28], out[29], out[30], out[31]]);
        if matches!(bus_type, BUS_TYPE_USB | BUS_TYPE_SD | BUS_TYPE_MMC | BUS_TYPE_1394) {
            return false;
        }
        // STORAGE_DEVICE_DESCRIPTOR.RemovableMedia 位于 offset 10
        if out[10] != 0 {
            return false;
        }
    }
    true
}

// ── 卷信息与空间查询 ──────────────────────────────────────────────────────────

fn resolve_mount_point(path: &Path) -> Option<String> {
    let w = path_to_wide(path);
    let mut out = [0u16; 520];
    let ok = unsafe { GetVolumePathNameW(w.as_ptr(), out.as_mut_ptr(), out.len() as u32) };
    if ok != 0 {
        let s = from_wide_nul(&out);
        if !s.is_empty() {
            return Some(s);
        }
    }
    drive_letter_of(path).map(root_for_letter)
}

pub fn volume_info(path: &Path) -> Option<VolumeInfo> {
    let _guard = ErrorModeGuard::new();
    let mount_str = resolve_mount_point(path)?;
    let mount_w = to_wide(&mount_str);
    let drive_type = unsafe { GetDriveTypeW(mount_w.as_ptr()) };
    if !matches!(drive_type, DRIVE_REMOVABLE | DRIVE_FIXED) {
        return None;
    }

    let mut avail = 0u64;
    let mut total = 0u64;
    let mut total_free = 0u64;
    let space_ok = unsafe { GetDiskFreeSpaceExW(mount_w.as_ptr(), &mut avail, &mut total, &mut total_free) };
    if space_ok == 0 {
        // 空读卡器盘符等未就绪设备直接忽略
        return None;
    }

    let mut label_buf = [0u16; 260];
    let label_ok = unsafe {
        GetVolumeInformationW(
            mount_w.as_ptr(),
            label_buf.as_mut_ptr(),
            label_buf.len() as u32,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            0,
        )
    };
    let label = if label_ok != 0 { from_wide_nul(&label_buf) } else { String::new() };
    let letter = drive_letter_of(Path::new(&mount_str));
    let bsd = letter.map(|l| format!("{}:", l as char));
    let name = if !label.is_empty() {
        label
    } else if let Some(ref b) = bsd {
        b.clone()
    } else {
        mount_str.trim_end_matches('\\').to_string()
    };
    let uuid = volume_uuid_for_root(&mount_w);
    let mount_point = PathBuf::from(&mount_str);
    let is_root = letter.is_some() && letter == system_drive_letter();

    Some(VolumeInfo {
        is_card: mount_point.join("DCIM").is_dir(),
        is_root,
        mount_point,
        name,
        uuid,
        bsd,
        total_bytes: total,
        free_bytes: avail,
    })
}

pub fn list_external_volumes() -> Vec<VolumeInfo> {
    let _guard = ErrorModeGuard::new();
    let mask = unsafe { GetLogicalDrives() };
    let sys = system_drive_letter();
    let mut out = Vec::new();
    for bit in 0..26u8 {
        if (mask & (1u32 << bit)) == 0 {
            continue;
        }
        let letter = b'A' + bit;
        if Some(letter) == sys {
            continue;
        }
        let root = PathBuf::from(root_for_letter(letter));
        let Some(info) = volume_info(&root) else {
            continue;
        };
        if info.is_root {
            continue;
        }
        if !info.is_card && is_internal_drive(letter) {
            continue;
        }
        out.push(info);
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

pub fn free_space(path: &Path) -> Option<u64> {
    let _guard = ErrorModeGuard::new();
    let mount = resolve_mount_point(path)?;
    let w = to_wide(&mount);
    let mut avail = 0u64;
    let mut total = 0u64;
    let mut total_free = 0u64;
    if unsafe { GetDiskFreeSpaceExW(w.as_ptr(), &mut avail, &mut total, &mut total_free) } != 0 {
        Some(avail)
    } else {
        None
    }
}

pub fn is_system_root(path: &Path) -> bool {
    if path == Path::new("/") {
        return true;
    }
    let Some(letter) = drive_letter_of(path) else {
        return false;
    };
    if Some(letter) != system_drive_letter() {
        return false;
    }
    // 只有系统盘根本身（如 C:\ 或 C:）返回 true，子目录不算系统盘根
    let s = path.to_string_lossy();
    let rest = s.strip_prefix("\\\\?\\").unwrap_or(&s);
    rest.len() <= 3
}

pub fn is_external_mount(path: &Path) -> bool {
    !is_system_root(path) && drive_letter_of(path).is_some()
}

// ── 无缓冲回读校验 ────────────────────────────────────────────────────────────

/// 写阶段走普通缓冲 + `sync_all()`（`FlushFileBuffers`），不强开 `FILE_FLAG_NO_BUFFERING`
/// 以免任意长度文件尾块对齐复杂度；真正的无缓存保障在 [`read_file_nocache`] 实现。
pub fn set_nocache(_f: &std::fs::File) -> io::Result<()> {
    Ok(())
}

/// 以 `FILE_FLAG_NO_BUFFERING` + 4 KB 对齐缓冲顺序读取整个文件，绕过 Windows 页缓存。
pub fn read_file_nocache(
    path: &Path,
    chunk_size: usize,
    mut on_chunk: impl FnMut(&[u8]) -> io::Result<()>,
) -> io::Result<()> {
    let w = path_to_wide(path);
    let handle = HandleGuard(unsafe {
        CreateFileW(
            w.as_ptr(),
            GENERIC_READ,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_NO_BUFFERING | FILE_FLAG_SEQUENTIAL_SCAN,
            0,
        )
    });

    if !handle.is_valid() {
        let err = io::Error::last_os_error();
        // 文件不存在或权限拒绝直接报错；其他非常规文件系统（如某些虚拟盘不支持 NO_BUFFERING）降级普通读
        if matches!(err.kind(), io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied) {
            return Err(err);
        }
        tracing::warn!(path = %path.display(), error = %err, "FILE_FLAG_NO_BUFFERING failed, falling back to buffered read");
        let mut f = std::fs::File::open(path)?;
        let mut buf = vec![0u8; chunk_size.max(4096)];
        loop {
            let n = super::read_full(&mut f, &mut buf)?;
            if n == 0 {
                break;
            }
            on_chunk(&buf[..n])?;
        }
        return Ok(());
    }

    let mut buf = AlignedBuf::new(chunk_size);
    let cap = buf.len().min(u32::MAX as usize) as u32;
    loop {
        let mut read = 0u32;
        let ok = unsafe { ReadFile(handle.0, buf.as_mut_ptr().cast::<c_void>(), cap, &mut read, ptr::null_mut()) };
        if ok == 0 {
            let code = unsafe { GetLastError() };
            if code == ERROR_HANDLE_EOF {
                break;
            }
            return Err(io::Error::from_raw_os_error(code as i32));
        }
        if read == 0 {
            break;
        }
        on_chunk(buf.as_slice(read as usize))?;
    }
    Ok(())
}

// ── 卷监听（WM_DEVICECHANGE） ─────────────────────────────────────────────────

enum RawDeviceChange {
    InitialScan,
    Arrival(u32),
    Removal(u32),
}

static RAW_TX: OnceLock<Sender<RawDeviceChange>> = OnceLock::new();

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, w_param: usize, l_param: isize) -> isize {
    if msg == WM_DEVICECHANGE && l_param != 0 && (w_param == DBT_DEVICEARRIVAL || w_param == DBT_DEVICEREMOVECOMPLETE) {
        let hdr = &*(l_param as *const DevBroadcastHdr);
        if hdr.dbch_devicetype == DBT_DEVTYP_VOLUME && (hdr.dbch_size as usize) >= std::mem::size_of::<DevBroadcastVolume>() {
            let vol = &*(l_param as *const DevBroadcastVolume);
            if (vol.dbcv_flags & DBTF_NET) == 0 && vol.dbcv_unitmask != 0 {
                if let Some(tx) = RAW_TX.get() {
                    let ev = if w_param == DBT_DEVICEARRIVAL {
                        RawDeviceChange::Arrival(vol.dbcv_unitmask)
                    } else {
                        RawDeviceChange::Removal(vol.dbcv_unitmask)
                    };
                    let _ = tx.send(ev);
                }
            }
        }
    }
    DefWindowProcW(hwnd, msg, w_param, l_param)
}

fn emit_mounted_for_mask(mask: u32, tx: &Sender<VolumeEvent>) {
    let _guard = ErrorModeGuard::new();
    let sys = system_drive_letter();
    for bit in 0..26u8 {
        if (mask & (1u32 << bit)) == 0 {
            continue;
        }
        let letter = b'A' + bit;
        if Some(letter) == sys {
            continue;
        }
        let root = PathBuf::from(root_for_letter(letter));
        let Some(info) = volume_info(&root) else {
            continue;
        };
        if !info.is_card && is_internal_drive(letter) {
            continue;
        }
        let _ = tx.send(VolumeEvent::Mounted {
            bsd: info.bsd.unwrap_or_else(|| format!("{}:", letter as char)),
            uuid: info.uuid,
            path: info.mount_point,
            name: info.name,
            size: info.total_bytes,
        });
    }
}

fn emit_unmounted_for_mask(mask: u32, tx: &Sender<VolumeEvent>) {
    for bit in 0..26u8 {
        if (mask & (1u32 << bit)) == 0 {
            continue;
        }
        let letter = b'A' + bit;
        let _ = tx.send(VolumeEvent::Unmounted { bsd: format!("{}:", letter as char), uuid: None });
    }
}

pub struct WinWatcher;

impl VolumeWatcher for WinWatcher {
    fn spawn(&self, tx: Sender<VolumeEvent>) -> anyhow::Result<()> {
        let (raw_tx, raw_rx) = unbounded::<RawDeviceChange>();
        let _ = RAW_TX.set(raw_tx.clone());

        // 独立工作线程把盘符掩码转成 VolumeEvent，避免 WndProc 做磁盘 I/O 阻塞系统广播
        std::thread::Builder::new().name("win-disk-worker".into()).spawn(move || {
            for ev in raw_rx {
                match ev {
                    RawDeviceChange::InitialScan => {
                        let mask = unsafe { GetLogicalDrives() };
                        emit_mounted_for_mask(mask, &tx);
                    }
                    RawDeviceChange::Arrival(mask) => emit_mounted_for_mask(mask, &tx),
                    RawDeviceChange::Removal(mask) => emit_unmounted_for_mask(mask, &tx),
                }
            }
        })?;

        let (ready_tx, ready_rx) = bounded::<anyhow::Result<()>>(1);
        std::thread::Builder::new().name("win-disk-watch".into()).spawn(move || unsafe {
            let _guard = ErrorModeGuard::new();
            let hinst = GetModuleHandleW(ptr::null());
            let class_name = to_wide("OffloadVolumeWatcher");
            let wc = WndClassW {
                style: 0,
                lpfn_wnd_proc: wnd_proc,
                cb_cls_extra: 0,
                cb_wnd_extra: 0,
                h_instance: hinst,
                h_icon: 0,
                h_cursor: 0,
                hbr_background: 0,
                lpsz_menu_name: ptr::null(),
                lpsz_class_name: class_name.as_ptr(),
            };
            RegisterClassW(&wc);
            // 注意：必须创建不可见的普通顶层窗口（hwndParent = 0），HWND_MESSAGE 收不到 WM_DEVICECHANGE 广播
            let hwnd = CreateWindowExW(
                0,
                class_name.as_ptr(),
                class_name.as_ptr(),
                WS_OVERLAPPED,
                0,
                0,
                0,
                0,
                0,
                0,
                hinst,
                ptr::null(),
            );
            if hwnd == 0 {
                let err = io::Error::last_os_error();
                let _ = ready_tx.send(Err(anyhow::anyhow!("创建磁盘监听窗口失败：{err}")));
                return;
            }
            let _ = ready_tx.send(Ok(()));
            let _ = raw_tx.send(RawDeviceChange::InitialScan);

            let mut msg = Msg::default();
            while GetMessageW(&mut msg, 0, 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        })?;

        ready_rx.recv().map_err(|_| anyhow::anyhow!("磁盘监听线程意外退出"))??;
        Ok(())
    }
}

// ── 安全弹出（CfgMgr32 + 卷级 IOCTL 兜底） ────────────────────────────────────

fn storage_device_number_for_handle(h: HANDLE) -> Option<StorageDeviceNumber> {
    let mut num = StorageDeviceNumber::default();
    let mut returned = 0u32;
    let ok = unsafe {
        DeviceIoControl(
            h,
            IOCTL_STORAGE_GET_DEVICE_NUMBER,
            ptr::null(),
            0,
            (&mut num as *mut StorageDeviceNumber).cast::<c_void>(),
            std::mem::size_of::<StorageDeviceNumber>() as u32,
            &mut returned,
            ptr::null_mut(),
        )
    };
    (ok != 0).then_some(num)
}

fn storage_device_number(letter: u8) -> Option<StorageDeviceNumber> {
    let w = to_wide(&device_path_for_letter(letter));
    let h = HandleGuard(unsafe {
        CreateFileW(w.as_ptr(), 0, FILE_SHARE_READ | FILE_SHARE_WRITE, ptr::null(), OPEN_EXISTING, 0, 0)
    });
    if !h.is_valid() {
        return None;
    }
    storage_device_number_for_handle(h.0)
}

fn find_disk_devinst(target: StorageDeviceNumber) -> Option<u32> {
    let hdev = DevInfoGuard(unsafe {
        SetupDiGetClassDevsW(&GUID_DEVINTERFACE_DISK, ptr::null(), 0, DIGCF_PRESENT | DIGCF_DEVICEINTERFACE)
    });
    if hdev.0 == 0 || hdev.0 == INVALID_HANDLE_VALUE {
        return None;
    }

    let mut idx = 0u32;
    loop {
        let mut iface = SpDeviceInterfaceData {
            cb_size: std::mem::size_of::<SpDeviceInterfaceData>() as u32,
            interface_class_guid: Guid { data1: 0, data2: 0, data3: 0, data4: [0; 8] },
            flags: 0,
            reserved: 0,
        };
        if unsafe { SetupDiEnumDeviceInterfaces(hdev.0, ptr::null(), &GUID_DEVINTERFACE_DISK, idx, &mut iface) } == 0 {
            if unsafe { GetLastError() } == ERROR_NO_MORE_ITEMS {
                break;
            }
            break;
        }
        idx += 1;

        let mut required = 0u32;
        unsafe {
            SetupDiGetDeviceInterfaceDetailW(hdev.0, &iface, ptr::null_mut(), 0, &mut required, ptr::null_mut());
        }
        if required < 8 {
            continue;
        }

        let mut buf = vec![0u8; required as usize];
        buf[..4].copy_from_slice(&DETAIL_CB_SIZE.to_ne_bytes());
        let mut devinfo = SpDevinfoData {
            cb_size: std::mem::size_of::<SpDevinfoData>() as u32,
            class_guid: Guid { data1: 0, data2: 0, data3: 0, data4: [0; 8] },
            dev_inst: 0,
            reserved: 0,
        };
        let ok = unsafe {
            SetupDiGetDeviceInterfaceDetailW(
                hdev.0,
                &iface,
                buf.as_mut_ptr().cast::<c_void>(),
                required,
                ptr::null_mut(),
                &mut devinfo,
            )
        };
        if ok == 0 {
            continue;
        }

        // DevicePath 宽字符串紧跟在 cbSize (4 字节) 之后
        let path_ptr = unsafe { buf.as_ptr().add(4).cast::<u16>() };
        let h = HandleGuard(unsafe {
            CreateFileW(path_ptr, 0, FILE_SHARE_READ | FILE_SHARE_WRITE, ptr::null(), OPEN_EXISTING, 0, 0)
        });
        if !h.is_valid() {
            continue;
        }
        if let Some(num) = storage_device_number_for_handle(h.0) {
            if num.device_type == target.device_type && num.device_number == target.device_number {
                return Some(devinfo.dev_inst);
            }
        }
    }
    None
}

fn devinst_is_removable(dev_inst: u32) -> bool {
    let mut caps = 0u32;
    let mut len = std::mem::size_of::<u32>() as u32;
    let mut reg_type = 0u32;
    let cr = unsafe {
        CM_Get_DevNode_Registry_PropertyW(
            dev_inst,
            CM_DRP_CAPABILITIES,
            &mut reg_type,
            (&mut caps as *mut u32).cast::<c_void>(),
            &mut len,
            0,
        )
    };
    cr == CR_SUCCESS && (caps & CM_DEVCAP_REMOVABLE) != 0
}

fn child_count(dev_inst: u32) -> usize {
    let mut child = 0u32;
    if unsafe { CM_Get_Child(&mut child, dev_inst, 0) } != CR_SUCCESS {
        return 0;
    }
    let mut count = 1;
    let mut cur = child;
    let mut next = 0u32;
    while unsafe { CM_Get_Sibling(&mut next, cur, 0) } == CR_SUCCESS {
        count += 1;
        cur = next;
    }
    count
}

/// 选择要弹出的设备节点：优先盘符对应磁盘本身；若需弹父节点，仅在父节点只有 1 个子设备时弹出，
/// 防止多槽读卡器上弹出 A 卡时误断 B 卡。
fn choose_eject_devinst(disk_inst: u32) -> Option<u32> {
    if devinst_is_removable(disk_inst) {
        return Some(disk_inst);
    }
    let mut parent = 0u32;
    if unsafe { CM_Get_Parent(&mut parent, disk_inst, 0) } == CR_SUCCESS
        && devinst_is_removable(parent)
        && child_count(parent) <= 1
    {
        return Some(parent);
    }
    None
}

enum CfgMgrOutcome {
    Ejected,
    Vetoed(Option<String>),
    Unsupported,
}

fn eject_via_cfgmgr(letter: u8) -> CfgMgrOutcome {
    let Some(num) = storage_device_number(letter) else {
        return CfgMgrOutcome::Unsupported;
    };
    let Some(disk_inst) = find_disk_devinst(num) else {
        return CfgMgrOutcome::Unsupported;
    };
    let Some(target_inst) = choose_eject_devinst(disk_inst) else {
        return CfgMgrOutcome::Unsupported;
    };

    let mut veto_type = 0u32;
    let mut veto_buf = [0u16; 260];
    let cr = unsafe {
        CM_Request_Device_EjectW(target_inst, &mut veto_type, veto_buf.as_mut_ptr(), veto_buf.len() as u32, 0)
    };
    match cr {
        CR_SUCCESS => CfgMgrOutcome::Ejected,
        CR_REMOVE_VETOED => {
            let raw = from_wide_nul(&veto_buf);
            let holder = (!raw.is_empty()).then(|| raw.rsplit('\\').next().unwrap_or(&raw).to_string());
            CfgMgrOutcome::Vetoed(holder)
        }
        _ => CfgMgrOutcome::Unsupported,
    }
}

/// 卷级锁定 + 卸载 + 脱媒体（适用多槽读卡器单槽或内置卡槽）
fn eject_via_ioctl(letter: u8) -> Result<(), EjectError> {
    let w = to_wide(&device_path_for_letter(letter));
    let h = HandleGuard(unsafe {
        CreateFileW(
            w.as_ptr(),
            GENERIC_READ | GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            ptr::null(),
            OPEN_EXISTING,
            0,
            0,
        )
    });
    if !h.is_valid() {
        let code = unsafe { GetLastError() };
        return if matches!(code, ERROR_ACCESS_DENIED | ERROR_SHARING_VIOLATION) {
            Err(EjectError::Busy { holder: None })
        } else {
            Err(EjectError::Other(io::Error::from_raw_os_error(code as i32).to_string()))
        };
    }

    let mut returned = 0u32;
    let locked = unsafe { DeviceIoControl(h.0, FSCTL_LOCK_VOLUME, ptr::null(), 0, ptr::null_mut(), 0, &mut returned, ptr::null_mut()) };
    if locked == 0 {
        let code = unsafe { GetLastError() };
        return if matches!(code, ERROR_ACCESS_DENIED | ERROR_SHARING_VIOLATION) {
            Err(EjectError::Busy { holder: None })
        } else {
            Err(EjectError::Other(io::Error::from_raw_os_error(code as i32).to_string()))
        };
    }

    let dismounted =
        unsafe { DeviceIoControl(h.0, FSCTL_DISMOUNT_VOLUME, ptr::null(), 0, ptr::null_mut(), 0, &mut returned, ptr::null_mut()) };
    if dismounted == 0 {
        let err = io::Error::last_os_error();
        return Err(EjectError::Other(err.to_string()));
    }

    let allow = [0u8; 1];
    unsafe {
        DeviceIoControl(
            h.0,
            IOCTL_STORAGE_MEDIA_REMOVAL,
            allow.as_ptr().cast::<c_void>(),
            1,
            ptr::null_mut(),
            0,
            &mut returned,
            ptr::null_mut(),
        );
        DeviceIoControl(h.0, IOCTL_STORAGE_EJECT_MEDIA, ptr::null(), 0, ptr::null_mut(), 0, &mut returned, ptr::null_mut());
    }
    Ok(())
}

fn is_drive_mounted(letter: u8) -> bool {
    let bit = letter.saturating_sub(b'A');
    if bit >= 26 {
        return false;
    }
    (unsafe { GetLogicalDrives() } & (1u32 << bit)) != 0
}

pub struct WinEjector;

impl Ejector for WinEjector {
    fn eject(&self, mount: &Path, bsd: &str) -> Result<(), EjectError> {
        let _guard = ErrorModeGuard::new();
        let letter = drive_letter_of(Path::new(bsd))
            .or_else(|| drive_letter_of(mount))
            .ok_or_else(|| EjectError::Other(format!("无法识别盘符：{}", mount.display())))?;

        let mut last = EjectError::Other(String::new());
        for (i, wait) in [0u64, 1, 2, 4].into_iter().enumerate() {
            if i > 0 {
                std::thread::sleep(Duration::from_secs(wait));
            }
            if !is_drive_mounted(letter) || !mount.exists() {
                return Ok(());
            }
            match eject_via_cfgmgr(letter) {
                CfgMgrOutcome::Ejected => return Ok(()),
                CfgMgrOutcome::Vetoed(holder) => {
                    tracing::warn!(attempt = i, letter = %((letter as char)), ?holder, "CM_Request_Device_EjectW vetoed");
                    last = EjectError::Busy { holder };
                }
                CfgMgrOutcome::Unsupported => match eject_via_ioctl(letter) {
                    Ok(()) => return Ok(()),
                    Err(e) => {
                        tracing::warn!(attempt = i, letter = %((letter as char)), error = %e, "ioctl eject failed");
                        last = e;
                    }
                },
            }
        }
        Err(last)
    }
}

// ── 防休眠（SetThreadExecutionState） ─────────────────────────────────────────

/// 备份期间阻止系统空闲睡眠（线程级断言，在 `job-runner` 线程获取并在同一线程 drop）。
pub struct SleepGuard;

impl SleepGuard {
    pub fn acquire(_reason: &str) -> Option<Self> {
        let prev = unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED) };
        (prev != 0).then_some(SleepGuard)
    }
}

impl Drop for SleepGuard {
    fn drop(&mut self) {
        unsafe {
            SetThreadExecutionState(ES_CONTINUOUS);
        }
    }
}

#[repr(C)]
struct LASTINPUTINFO {
    cb_size: u32,
    dw_time: u32,
}

#[link(name = "user32")]
extern "system" {
    fn GetLastInputInfo(plii: *mut LASTINPUTINFO) -> i32;
}

#[link(name = "kernel32")]
extern "system" {
    fn GetTickCount() -> u32;
}

/// 返回距离上次键盘/鼠标操作的空闲秒数（无需额外权限）。
pub fn system_idle_seconds() -> Option<u64> {
    let mut lii = LASTINPUTINFO { cb_size: std::mem::size_of::<LASTINPUTINFO>() as u32, dw_time: 0 };
    let ok = unsafe { GetLastInputInfo(&mut lii) };
    if ok == 0 {
        return None;
    }
    let now = unsafe { GetTickCount() };
    let elapsed_ms = now.wrapping_sub(lii.dw_time);
    Some((elapsed_ms / 1000) as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_drive_letters() {
        assert_eq!(drive_letter_of(Path::new("e:\\Cards")), Some(b'E'));
        assert_eq!(drive_letter_of(Path::new("E:")), Some(b'E'));
        assert_eq!(drive_letter_of(Path::new("\\\\?\\F:\\DCIM")), Some(b'F'));
        assert_eq!(drive_letter_of(Path::new("/Volumes/EOS")), None);
    }

    #[test]
    fn normalizes_volume_guids() {
        assert_eq!(
            normalize_volume_uuid("\\\\?\\Volume{a1b2c3d4-1111-2222-3333-444455556666}\\").as_deref(),
            Some("A1B2C3D4-1111-2222-3333-444455556666")
        );
        assert_eq!(normalize_volume_uuid(""), None);
    }

    #[test]
    fn nocache_reads_non_aligned_and_empty_files() {
        let dir = tempfile::tempdir().unwrap();
        let empty = dir.path().join("empty.xmp");
        std::fs::write(&empty, b"").unwrap();
        let mut collected = Vec::new();
        read_file_nocache(&empty, 4096, |chunk| {
            collected.extend_from_slice(chunk);
            Ok(())
        })
        .unwrap();
        assert!(collected.is_empty());

        let unaligned = dir.path().join("sample.jpg");
        let payload: Vec<u8> = (0..12345u32).map(|i| (i % 251) as u8).collect();
        std::fs::write(&unaligned, &payload).unwrap();
        read_file_nocache(&unaligned, 4096, |chunk| {
            collected.extend_from_slice(chunk);
            Ok(())
        })
        .unwrap();
        assert_eq!(collected, payload);
    }
}
