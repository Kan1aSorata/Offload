//! 平台层：所有与操作系统相关的差异都收敛在这里。
//!
//! 其余模块只依赖 [`VolumeWatcher`]、[`Ejector`]、[`SleepGuard`] 和本模块导出的卷/IO 函数，
//! 移植到新平台时只需实现本目录下的一个文件。

use std::io::{self, Read};
use std::path::{Path, PathBuf};

use crossbeam_channel::Sender;
use serde::Serialize;

use crate::i18n::Locale;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::{
    free_space, is_external_mount, is_internal_bsd, is_system_root, list_external_volumes, read_file_nocache,
    set_nocache, system_idle_seconds, volume_info, volume_uuid_for_bsd, MacEjector as PlatformEjector,
    MacWatcher as PlatformWatcher, SleepGuard,
};

#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "windows")]
pub use windows::{
    free_space, is_external_mount, is_system_root, list_external_volumes, read_file_nocache, set_nocache,
    system_idle_seconds, volume_info, SleepGuard, WinEjector as PlatformEjector, WinWatcher as PlatformWatcher,
};

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
mod fallback {
    use std::io;
    use std::path::Path;

    use crossbeam_channel::Sender;

    use super::{EjectError, Ejector, VolumeEvent, VolumeInfo, VolumeWatcher};

    pub struct PlatformWatcher;
    impl VolumeWatcher for PlatformWatcher {
        fn spawn(&self, _tx: Sender<VolumeEvent>) -> anyhow::Result<()> {
            anyhow::bail!("当前平台尚未实现磁盘监听")
        }
    }

    pub struct PlatformEjector;
    impl Ejector for PlatformEjector {
        fn eject(&self, _mount: &Path, _bsd: &str) -> Result<(), EjectError> {
            Err(EjectError::Other("当前平台尚未实现弹出".into()))
        }
    }

    pub struct SleepGuard;
    impl SleepGuard {
        pub fn acquire(_reason: &str) -> Option<Self> {
            None
        }
    }

    pub fn volume_info(_path: &Path) -> Option<VolumeInfo> {
        None
    }

    pub fn list_external_volumes() -> Vec<VolumeInfo> {
        Vec::new()
    }

    pub fn free_space(_path: &Path) -> Option<u64> {
        None
    }

    pub fn system_idle_seconds() -> Option<u64> {
        None
    }

    pub fn is_system_root(path: &Path) -> bool {
        path == Path::new("/")
    }

    pub fn is_external_mount(path: &Path) -> bool {
        !is_system_root(path)
    }

    pub fn set_nocache(_f: &std::fs::File) -> io::Result<()> {
        Ok(())
    }

    pub fn read_file_nocache(
        path: &Path,
        chunk_size: usize,
        mut on_chunk: impl FnMut(&[u8]) -> io::Result<()>,
    ) -> io::Result<()> {
        let mut f = std::fs::File::open(path)?;
        let mut buf = vec![0u8; chunk_size];
        loop {
            let n = super::read_full(&mut f, &mut buf)?;
            if n == 0 {
                break;
            }
            on_chunk(&buf[..n])?;
        }
        Ok(())
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub use fallback::{
    free_space, is_external_mount, is_system_root, list_external_volumes, read_file_nocache, set_nocache,
    system_idle_seconds, volume_info, PlatformEjector, PlatformWatcher, SleepGuard,
};

/// 卷挂载事件。回调线程只负责发出它，不做任何文件 I/O。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VolumeEvent {
    Mounted {
        bsd: String,
        uuid: Option<String>,
        path: PathBuf,
        name: String,
        size: u64,
    },
    Unmounted {
        bsd: String,
        uuid: Option<String>,
    },
}

/// 监听系统磁盘事件。注册时会对已存在的卷补发一次 `Mounted`。
pub trait VolumeWatcher: Send + Sync {
    fn spawn(&self, tx: Sender<VolumeEvent>) -> anyhow::Result<()>;
}

#[derive(Debug, thiserror::Error)]
pub enum EjectError {
    #[error("卷正被占用{}", .holder.as_deref().map(|h| format!("（{h}）")).unwrap_or_default())]
    Busy { holder: Option<String> },
    #[error("{0}")]
    Other(String),
}

impl EjectError {
    pub fn message(&self, locale: Locale) -> String {
        match self {
            Self::Busy { holder } => match locale {
                Locale::Zh => format!("卷正被占用{}", holder.as_deref().map(|h| format!("（{h}）")).unwrap_or_default()),
                Locale::Ja => format!("ボリュームが使用中です{}", holder.as_deref().map(|h| format!("（{h}）")).unwrap_or_default()),
                Locale::En => format!("Volume is in use{}", holder.as_deref().map(|h| format!(" ({h})")).unwrap_or_default()),
            },
            Self::Other(msg) if msg.is_empty() => match locale {
                Locale::Zh => "未知错误".into(),
                Locale::Ja => "不明なエラー".into(),
                Locale::En => "Unknown error".into(),
            },
            Self::Other(msg) => msg.clone(),
        }
    }
}

/// 卸载整盘并弹出。
pub trait Ejector: Send + Sync {
    fn eject(&self, mount: &Path, bsd: &str) -> Result<(), EjectError>;
}

/// 某个路径所在卷的信息。
#[derive(Debug, Clone, Serialize)]
pub struct VolumeInfo {
    pub mount_point: PathBuf,
    pub name: String,
    pub uuid: Option<String>,
    pub bsd: Option<String>,
    pub total_bytes: u64,
    pub free_bytes: u64,
    /// 卷根目录下有 DCIM，大概率是相机卡
    pub is_card: bool,
    pub is_root: bool,
}

/// 同 [`volume_info`]，但路径不存在时使用最近的已存在上级目录（目标目录可能尚未创建）
pub fn volume_info_nearest(path: &Path) -> Option<VolumeInfo> {
    path.ancestors().find(|a| a.exists()).and_then(volume_info)
}

/// 按卷 UUID 反查当前已挂载的外置卷路径（用于 Windows 盘符漂移或 macOS 挂载点改名时定位目标盘）
pub fn mount_point_for_uuid(uuid: &str) -> Option<PathBuf> {
    list_external_volumes()
        .into_iter()
        .find(|v| v.uuid.as_deref() == Some(uuid))
        .map(|v| v.mount_point)
}

/// 跨平台判断 I/O 错误是否为目标磁盘空间不足
pub fn is_disk_full(err: &io::Error) -> bool {
    if err.kind() == io::ErrorKind::StorageFull {
        return true;
    }
    #[cfg(unix)]
    if err.raw_os_error() == Some(libc::ENOSPC) {
        return true;
    }
    #[cfg(windows)]
    if matches!(err.raw_os_error(), Some(112 | 39)) {
        // ERROR_DISK_FULL (112) | ERROR_HANDLE_DISK_FULL (39)
        return true;
    }
    false
}

/// 循环读取直到填满 `buf` 或到达 EOF（忽略 EINTR）
pub(crate) fn read_full(r: &mut impl Read, buf: &mut [u8]) -> io::Result<usize> {
    let mut filled = 0;
    while filled < buf.len() {
        match r.read(&mut buf[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(filled)
}
