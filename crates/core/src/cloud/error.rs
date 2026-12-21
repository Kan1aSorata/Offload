//! 云端同步统一错误类型与上传过程控制信号。

#[derive(Debug, thiserror::Error)]
pub enum CloudError {
    #[error("未登录或授权已失效：{0}")]
    AuthRequired(String),
    #[error("云端存储空间不足")]
    QuotaExceeded,
    #[error("文件超过网盘单文件大小上限：{0}")]
    FileTooLarge(String),
    #[error("本地文件不存在或目标盘未连接")]
    LocalMissing,
    #[error("已暂停")]
    Paused,
    #[error("已取消")]
    Cancelled,
    #[error("网络或服务暂时不可用：{0}")]
    Transient(String),
    #[error("{0}")]
    Other(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlSignal {
    Continue,
    Pause,
    Cancel,
}
