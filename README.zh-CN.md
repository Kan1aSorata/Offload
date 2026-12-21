# Offload

[English](README.md) · 简体中文 · [日本語](README.ja.md)

插入相机存储卡，照片和视频自动备份到你的 SSD，校验通过后自动弹出卡。

## 特点

- **全自动**：常驻菜单栏（macOS）或系统托盘（Windows），插卡后全程不用点
- **只拷新文件**：同一张卡再插一次，只备份上次之后新拍的
- **逐个校验**：每个文件写完都从 SSD 读回来比对，全部通过才弹卡
- **按日期归档**：自动整理成 `年/月/日` 文件夹，也可以加上相机型号或卡名（放在日期前或后），或自定义文件夹结构
- **不动原卡**：只读存储卡，绝不修改或删除卡上的文件
- **可选 Google Drive 云备份**：本地校验与弹卡完成后，可在后台异步将照片自动上传到你的 Google Drive（严格仅申请 `drive.file` 最小权限）
- **中日英三语**：内置简体中文、日语、英语界面与通知，默认跟随系统语言，也可在设置中随时切换

## 安装

### macOS

1. 下载最新版 **[Offload.dmg](https://github.com/Kan1aSorata/Offload/releases/latest/download/Offload.dmg)**（历史版本见 [Releases](https://github.com/Kan1aSorata/Offload/releases)）
2. 打开后把 **Offload** 拖进「应用程序」
3. 需要 macOS 12 或更高版本，支持 Apple Silicon 与 Intel 芯片
4. 卸载时退出 Offload，将其从「应用程序」移到废纸篓即可

### Windows

1. 下载最新版 **[Offload-Setup.exe](https://github.com/Kan1aSorata/Offload/releases/latest/download/Offload-Setup.exe)**（历史版本见 [Releases](https://github.com/Kan1aSorata/Offload/releases)）
2. 运行安装程序（Windows 10 / 11 x64，当前用户安装，无需管理员权限）
3. 卸载时在「设置 › 应用 › 已安装的应用 › Offload」中点击卸载

## 使用

1. 首次打开时，选择用来存放备份的 SSD 和文件夹
2. 插入相机存储卡，菜单栏 / 系统托盘图标会显示备份进度
3. 完成后会收到通知，卡已自动弹出，可以直接拔下

备份后的目录长这样：

```text
Cards/
└── 2026/
    └── 10/
        └── 20/
            ├── DSC01234.ARW
            ├── DSC01234.JPG
            └── C0070.MP4
```

## 常见问题

**插卡后「照片」App 也弹出来了？（macOS）**  
打开「图像捕捉」，选中相机卡，把「连接此设备时打开」设为「无」。

**第一次插卡时系统询问是否允许访问「可移除宗卷」？（macOS）**  
请点「允许」，Offload 需要读取存储卡。默认仅在本机复制，除非你在设置中主动开启 Google Drive 同步，否则不会上传任何文件。

**插卡时 Windows 弹出自动播放窗口怎么办？（Windows）**  
在「设置 › 蓝牙和其他设备 › 自动播放」中，把可移动驱动器和存储卡设为「不执行操作」。

**备份中途拔卡或 SSD 断开会怎样？**  
已经校验完成的文件不受影响，没拷完的临时文件会被清理。重新插上后会从断点继续，不会重复拷贝。

**SSD 空间不够？**  
Offload 会在开始前检查空间，不够时不会动手，并提示还差多少。

## Code signing policy（代码签名策略）

- **Windows**：Free code signing provided by [SignPath.io](https://about.signpath.io), certificate by [SignPath Foundation](https://signpath.org).
- **macOS**：使用 Apple Developer ID 签名并通过 Apple 公证。
- **团队角色**：
  - 提交与审查者（Committers and reviewers）：[Kan1aSorata](https://github.com/Kan1aSorata)
  - 签名审批者（Approvers）：[Kan1aSorata](https://github.com/Kan1aSorata)
- **隐私政策**：除非用户或安装/操作者明确要求，本程序不会向任何其他网络系统传输任何信息。默认情况下所有文件读写仅在本机完成，不含任何遥测或开发者服务器；仅当用户在设置中主动连接并开启 Google Drive 同步时，本程序才会以 `drive.file` 最小权限直接与 Google Drive API 通信，将所选备份文件上传至用户自己的 Google Drive 账号（适用 [Google 隐私权政策](https://policies.google.com/privacy)）。

## 开发

构建、调试与实现细节见 [开发文档](docs/DEVELOPMENT.zh-CN.md)。

## 开源协议

[MIT](LICENSE)
