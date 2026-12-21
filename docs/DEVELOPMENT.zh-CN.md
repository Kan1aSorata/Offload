# Offload 开发文档

[English](DEVELOPMENT.md) · 简体中文 · [日本語](DEVELOPMENT.ja.md)

常驻菜单栏的 macOS 小工具：插入含 DCIM 的存储卡后，自动把照片和视频增量备份到指定 SSD，按 `年/月/日` 归档，逐文件 xxh3-128 校验，全部通过后自动弹出卡。

- 轻量：常驻内存约 50 MB 以内（调试构建实测 48 MB），无 Dock 图标
- 无感：插卡后全程无需点击
- 极速：读写流水线 + 8 MB 分块，总耗时约等于 max(读, 写)
- 安全：只读源卡；`F_NOCACHE` 回读目标盘校验；`.offload-part` + 原子重命名；校验通过前绝不弹卡
- 三语：界面、托盘菜单、系统通知与 macOS 权限文案内置简体中文、日语、英语支持

## 工程结构

```text
Offload/
├── crates/core/              # 纯 Rust 库，无 Tauri 依赖
│   ├── platform/mod.rs       # trait VolumeWatcher / Ejector、卷信息、F_NOCACHE
│   ├── platform/macos.rs     # DiskArbitration 监听、diskutil 弹出、IOPMAssertion
│   ├── platform/windows.rs   # 预留
│   ├── i18n.rs               # 语言与区域解析（CFLocaleCopyPreferredLanguages + 环境变量）
│   ├── detector.rs           # 卡识别：DCIM、非 /、非目标盘；去抖；UUID / 兜底标识
│   ├── planner.rs            # 扫描、EXIF 日期、附属文件归组、跳过/重命名、空间检查
│   ├── layout.rs             # 归档目录模板解析、校验与渲染
│   ├── copier.rs             # 边拷贝边哈希、回读校验、原子重命名
│   ├── manifest.rs           # SQLite 增量记录与任务历史
│   ├── job.rs                # 任务队列与状态机、多语言系统通知文案
│   ├── progress.rs           # 状态快照、3 秒滑动平均速度、暂停/取消
│   └── service.rs            # watcher → detector → runner 串联
├── crates/cli/               # 调试工具：offload-cli watch | plan | copy | backup | volumes
├── src-tauri/                # 托盘、窗口、通知、命令、10 Hz 事件桥接、.lproj 本地化文件
├── ui/                       # 菜单栏弹窗、设置窗口、首次引导（Svelte 5 + i18n.ts）
└── scripts/gen_icons.py      # 生成应用图标与菜单栏模板图标
```

状态机：`Detected → Scanning → Copying → Verifying → Ejecting → Done`；任一步出错进入 `Failed(reason)`；目标盘未连接时进入 `WaitingForTarget`，目标盘挂载后自动继续。

## 开发

需要 Rust（stable）、Node 与 pnpm、Xcode 命令行工具。

```bash
pnpm install
```

```bash
pnpm tauri dev
```

只调界面时可以在浏览器里预览（注入了模拟数据，不连 Rust）：

```bash
pnpm dev
```

然后打开 `http://localhost:1420/?state=copying#/popover`。`state` 可选 `idle`、`scanning`、`copying`、`checking`、`syncing`、`paused`、`done`、`nonew`、`nospace`、`verify`、`removed`、`waiting`、`notarget`；把 `#/popover` 换成 `#/settings` 或 `#/onboarding` 查看其他窗口，加 `&density=compact|standard|detailed` 查看弹窗信息量，加 `&lang=zh|ja|en` 预览任意语言。

测试与检查：

```bash
cargo test --workspace
```

```bash
pnpm check
```

## 发布

不上 Mac App Store：自动读卡与 `diskutil` 弹出在 App Sandbox 下无法实现，改用 Developer ID 签名 + 公证，发布到 GitHub Releases。需要钥匙串里有 `Developer ID Application` 证书（只有账号持有人能创建），以及已登录的 App Store Connect 命令行工具 `asc`（`brew install asc`）。

1. 构建签名的通用版 `.app`（Hardened Runtime 由 Tauri 默认开启）：

```bash
APPLE_SIGNING_IDENTITY="Developer ID Application: FENGYU HE (6HBNF3C945)" pnpm tauri build --target universal-apple-darwin --bundles app
```

2. 打 zip 提交公证，通过后装订到 `.app`：

```bash
ditto -c -k --keepParent target/universal-apple-darwin/release/bundle/macos/Offload.app Offload-app.zip
```

```bash
asc notarization submit --file Offload-app.zip --wait --timeout 2h
```

```bash
asc notarization staple --file target/universal-apple-darwin/release/bundle/macos/Offload.app --confirm
```

3. 用装订后的 `.app` 加 `/Applications` 快捷方式做 dmg（`hdiutil create -format UDZO`），`codesign --timestamp` 签名后同样提交公证并装订。这样直接打开 dmg、拖进「应用程序」后离线启动都能通过 Gatekeeper。

团队首次公证可能要一个小时以上，超时后用 `asc notarization status --id <ID>` 继续查，不要重复提交。

### 自动发布（GitHub Actions）

推送 `v*` 标签后，`.github/workflows/release.yml` 会并行构建双平台产物并统一发布到 GitHub Releases：

- **macOS**：编译通用版、签名并公证，产出 `Offload.dmg`
- **Windows**：编译 x64 NSIS 安装包，通过 **SignPath Foundation** 签名（配置后生效），产出 `Offload-Setup.exe`
- **应用内自动更新**：为公证后的 `Offload.app.tar.gz` 与签名后的 `Offload-Setup.exe` 生成 Tauri 更新签名并发布 `latest.json`

平时每次推送和 PR 由 `.github/workflows/ci.yml` 在 `macos-latest` 与 `windows-latest` 上跑测试与类型检查。

**一次性配置（macOS）**：在 GitHub 仓库 Settings › Secrets and variables › Actions 添加以下 5 个 Repository secrets。

| 名称 | 内容 |
| --- | --- |
| `APPLE_CERTIFICATE` | `Developer ID Application` 证书导出的 `.p12`，转成 base64 |
| `APPLE_CERTIFICATE_PASSWORD` | 导出 `.p12` 时设的密码 |
| `APPLE_API_KEY_ID` | App Store Connect API 密钥的 Key ID |
| `APPLE_API_ISSUER` | App Store Connect API 的 Issuer ID |
| `APPLE_API_KEY` | 下载的 `AuthKey_<KeyID>.p8` 文件的全部文本内容 |

1. 证书：打开「钥匙串访问」，在「我的证书」里右键 `Developer ID Application: …` → 导出为 `.p12` 并设密码；然后 `base64 -i 证书.p12 | pbcopy`，粘贴为 `APPLE_CERTIFICATE`
2. 公证密钥：App Store Connect › 用户和访问 › 集成 › App Store Connect API，生成一个密钥（角色选「开发者」即可），记下 Key ID 与页面上方的 Issuer ID，下载 `.p8`（只能下载一次）；`pbcopy < AuthKey_XXXX.p8` 后粘贴为 `APPLE_API_KEY`。若 `asc` 已在用某个 API 密钥且 `.p8` 还在，也可直接复用

**一次性配置（Windows — SignPath Foundation）**：在 GitHub 仓库 Settings › Secrets and variables › Actions 添加以下配置：

| 名称 | 类型 | 内容 |
| --- | --- | --- |
| `SIGNPATH_API_TOKEN` | Secret | SignPath 中具备 `Submitter` 权限的 CI 用户 API Token |
| `SIGNPATH_ORGANIZATION_ID` | Variable（或 Secret） | SignPath Organization ID |
| `SIGNPATH_PROJECT_SLUG` | Variable（可选） | SignPath Project slug（默认 `offload`） |
| `SIGNPATH_SIGNING_POLICY_SLUG` | Variable（可选） | Signing Policy slug（默认 `release-signing`） |
| `SIGNPATH_ARTIFACT_CONFIGURATION_SLUG` | Variable（可选） | Artifact Configuration slug（默认使用项目默认配置） |

1. 在 [signpath.org/apply](https://signpath.org/apply) 提交开源项目免费签名申请（需有 MIT 等 OSI 协议 `LICENSE`、已发布过安装包、开启 GitHub MFA，并在 `README.md` 写明 **Code signing policy**）。
2. 获批后安装 [SignPath GitHub App](https://github.com/apps/signpath) 并在 SignPath 后台关联 `GitHub.com` 为 Trusted Build System。
3. 在 SignPath 的 Artifact Configuration 中配置对上传 ZIP 包内 `Offload-Setup.exe` 的 Authenticode 签名（并限制 `ProductName = Offload`）。
4. `release.yml` 检测到 `SIGNPATH_API_TOKEN` 与 `SIGNPATH_ORGANIZATION_ID` 均已配置时，会自动提交签名并等待最多 30 分钟的人工 Approve，完成后通过 `signtool verify /pa /v` 校验；两者均未配置时自动降级构建未签名包；只配了一半则会直接报错中止。

**一次性配置（应用内自动更新）**：在 GitHub 仓库 Settings › Secrets and variables › Actions 添加以下 Repository secrets（对应的公钥已写入 `src-tauri/tauri.conf.json`）：

| 名称 | 内容 |
| --- | --- |
| `TAURI_SIGNING_PRIVATE_KEY` | Tauri 更新签名私钥文件的内容（通过 `pnpm tauri signer generate` 生成） |
| `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` | 私钥密码（若生成时未设密码可留空） |

配置 `TAURI_SIGNING_PRIVATE_KEY` 后，`release.yml` 会在 macOS 公证完成与 Windows SignPath 签名完成后，分别使用 `--app-version` 对更新产物签名并生成上传 `latest.json`，客户端即可在软件内收到提示并一键更新。

**发布新版本**：

1. 把 `Cargo.toml`（`[workspace.package]`）、`package.json`、`src-tauri/tauri.conf.json` 里的版本号改成新版本，合并到 main（同时执行一次 `cargo update -w` 更新 `Cargo.lock`）
2. 在 main 上打标签并推送，标签必须与版本号一致：

```bash
git checkout main && git pull
git tag v0.3.0 && git push origin v0.3.0
```

3. 在仓库的 Actions 页面查看进度，完成后 Release 自动出现。更新说明按合并过的 PR 自动生成，可事后在 Release 页面编辑

标签与版本号不一致、测试失败或公证未通过时不会发布；公证失败会在日志里打印 Apple 返回的原因。

## 命令行调试工具

```bash
cargo run -p offload-cli -- watch
```

打印每个磁盘事件的 UUID、路径、BSD 名、是否有 DCIM，用于验证扩展坞插拔、睡眠唤醒、多卡同插。

```bash
cargo run -p offload-cli -- plan /Volumes/EOS_DIGITAL "/Volumes/Photos SSD/Cards" -v
```

只打印计划：每组文件的日期来源（EXIF / mtime）、目标路径、跳过与重命名。加 `--proxies` 同时计入代理文件。

```bash
cargo run --release -p offload-cli -- copy <源文件> <目标文件>
```

单文件拷贝并回读校验，显示吞吐；Ctrl-C 只会留下被清理的 `.offload-part`。

```bash
cargo run -p offload-cli -- backup /Volumes/EOS_DIGITAL "/Volumes/Photos SSD/Cards" --eject
```

对一张卡执行完整流程（默认使用应用的 manifest，可用 `--manifest` 指定测试库）。

## 归档与增量规则

- 目标路径默认 `<目标根>/YYYY/MM/DD/<原文件名>`；设置里可选 `相机/年/月/日`、`卡名/年/月/日`、`年/月/日/相机`、`年/月/日/卡名`，或自定义模板（`crates/core/src/layout.rs`）
  - 模板用 `/` 分层，可用变量 `{year}` `{month}` `{day}` `{date}`（2026-10-20）`{camera}`（EXIF 型号）`{card}`（卷名），可与文字混写，如 `{year}/{date} {camera}`
  - 没有 EXIF 型号的文件（如视频）用这张卡上最常见的型号，都没有时按当前语言使用兜底目录名（如「未知相机」）
  - 更改归档方式后，已备份的文件按 manifest 记录跳过，不会按新结构重复拷贝；只有新文件进入新结构
  - CLI：`--layout date|camera|card|date-camera|date-card`，或 `--template "{year}/{month}/{day}/{camera}"`
- 照片取 EXIF DateTimeOriginal（含 CR3/HEIF），视频与无 EXIF 的文件取 mtime
- 附属文件（XMP、THM、XML、LRF）跟随同名主文件，包括 Sony `C0001.MP4` ↔ `C0001M01.XML`
- manifest 有记录且目标仍在 → 跳过；目标存在、大小相同且头尾各 64 KB 一致 → 跳过并补记；否则整组加后缀 `_1`、`_2`（两台同型号机身拍出的同名、同大小无压缩 RAW 不会被误判为已备份）
- 扫描 DCIM 下全部文件，以及其他目录中的已知媒体（如 `PRIVATE/M4ROOT/CLIP`）；忽略 `._*`、`.Spotlight-V100`、`.Trashes`、`.fseventsd`
- 不备份卡索引与缩略图：Canon `DCIM/CANONMSC`、Sony `THMBNL`、`MEDIAPRO.XML`、`CUEUP.XML`
- 代理文件（DJI `.LRF`、GoPro / Insta360 `.LRV`、Sony `PRIVATE/M4ROOT/SUB`）默认不备份，可在设置中打开
- 多张卡依次排队；目标盘未连接时所有卡一起等待，接入后按插入顺序继续；「重试」会重新排队所有失败的卡

## 数据位置

| 内容 | 路径 |
| --- | --- |
| 配置 | `~/Library/Application Support/app.offload.desktop/settings.json` |
| 增量记录与云端上传队列 | `~/Library/Application Support/Offload/manifest.db` |
| Google Drive OAuth Token | macOS 钥匙串（`app.offload.desktop.gdrive`），不可用时回退至 `~/Library/Application Support/Offload/gdrive-token.json`（`0600`） |

## Google Drive 联动配置

Offload 原生集成了 Google Drive API v3（`crates/core/src/gdrive/`），**严格仅申请 `https://www.googleapis.com/auth/drive.file` 单一权限**（无需 CASA 审计），只能访问本应用创建的云端目录和照片。

1. 在 Google Cloud Console 创建项目并启用 **Google Drive API**
2. 配置 OAuth 同意屏幕，添加 Scope `https://www.googleapis.com/auth/drive.file`
3. 在「凭据」中创建一个 **桌面应用（Desktop app）** OAuth 2.0 客户端 ID，下载 `credentials.json`
4. 使用方式（二选一）：
   - **运行时导入**：打开 Offload「设置 › Google Drive」，点击「导入 credentials.json…」或手动填入 Client ID / Client Secret，再点「连接 Google Drive」即可通过浏览器完成授权
   - **编译期内嵌（适合打包发布）**：构建时设置环境变量 `OFFLOAD_GDRIVE_CLIENT_ID` 与 `OFFLOAD_GDRIVE_CLIENT_SECRET`

## 权限与已知事项

- 首次读取存储卡时系统会请求「可移除宗卷」权限（`NSRemovableVolumesUsageDescription`，三语文案位于 `src-tauri/lproj/*.lproj/InfoPlist.strings`）；开发阶段该权限归属终端 App，属正常现象
- 建议在「图像捕捉」中把相机卡的“连接此设备时打开”设为“无”，避免「照片」App 抢卡
- 弹出暂用 `diskutil eject`，被占用时按 1、2、4 秒退避重试，并在通知中写明占用进程
- Windows 版只预留了 `VolumeWatcher` / `Ejector` 接口，尚未实现
