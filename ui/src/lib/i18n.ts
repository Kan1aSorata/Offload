// 应用内三语（简体中文 / 日本語 / English）词典与语言解析
import type { CloudUploadFilter, FailReason, FileStage, FolderLayout, Language, Locale, PopoverDensity } from "./api";
import { fmtBytes, isWindows } from "./api";

export function parseLocaleTag(tag: string | null | undefined): Locale | null {
  if (!tag) return null;
  const primary = tag.trim().toLowerCase().split(/[-_.@]/)[0];
  if (primary === "zh") return "zh";
  if (primary === "ja" || primary === "jp") return "ja";
  if (primary === "en") return "en";
  return null;
}

export function detectBrowserLocale(): Locale {
  const list = navigator.languages?.length ? navigator.languages : [navigator.language];
  for (const tag of list) {
    const l = parseLocaleTag(tag);
    if (l) return l;
  }
  return "en";
}

export function resolveLocale(lang: Language | undefined, systemLocale: Locale): Locale {
  if (!lang || lang === "auto") return systemLocale;
  return lang;
}

export function applyHtmlLang(locale: Locale) {
  const htmlLang = locale === "zh" ? "zh-CN" : locale;
  if (document.documentElement.lang !== htmlLang) {
    document.documentElement.lang = htmlLang;
  }
}

export function languageOptions(locale: Locale): { value: Language; label: string }[] {
  const autoLabel = locale === "zh" ? "跟随系统" : locale === "ja" ? "システムに従う" : "Follow System";
  return [
    { value: "auto", label: autoLabel },
    { value: "zh", label: "简体中文" },
    { value: "ja", label: "日本語" },
    { value: "en", label: "English" },
  ];
}

export interface Messages {
  common: {
    cardDefault: string;
    targetDefault: string;
    settings: string;
    settingsEllipsis: string;
    done: string;
    cancel: string;
    retry: string;
    back: string;
    continue: string;
    loading: string;
    changeEllipsis: string;
    chooseEllipsis: string;
    quitApp: string;
  };
  popover: {
    idleSubtitle: string;
    noTargetTitle: string;
    noTargetSub: string;
    chooseTarget: string;
    insertCardTitle: string;
    insertCardSub: string;
    backupTo: string;
    availableSpace: string;
    status: string;
    disconnected: string;
    lastBackup: string;
    result: string;
    lastJobDone: (copied: number, bytes: string) => string;
    noNewFiles: string;
    incomplete: string;
    openBackupDir: string;
    footerIdle: string;
    subtitlePaused: string;
    subtitleScanning: string;
    subtitleVerifying: string;
    subtitleCopying: string;
    subtitleEjecting: string;
    scanningAria: string;
    readingListTitle: string;
    readingListSub: string;
    footerKeepCard: string;
    resumeBackupAria: string;
    pauseBackupAria: string;
    backupProgressAria: string;
    writingDisk: string;
    verifyingPct: (pct: number) => string;
    checkingFiles: string;
    ejectingCard: string;
    etaRemaining: (duration: string) => string;
    pausedHint: string;
    stageLabel: (stage: FileStage | null | undefined) => string;
    stageProgressAria: (stageLabel: string) => string;
    copied: string;
    copiedCount: (done: number, total: number) => string;
    verify: string;
    verifyParanoid: string;
    verifyStandard: string;
    verifyOff: string;
    skipped: string;
    skippedBackedUp: (n: number) => string;
    elapsed: string;
    queued: string;
    queuedCards: (n: number) => string;
    resume: string;
    pause: string;
    doneSubtitle: string;
    noNewTitle: (ejected: boolean) => string;
    noNewSub: (skipped: number) => string;
    doneTitle: (files: number, ejected: boolean) => string;
    doneSub: (ejected: boolean) => string;
    ejectFailedTitle: string;
    ejectFailedSub: (err: string) => string;
    filesLabel: string;
    filesCount: (n: number) => string;
    sizeLabel: string;
    avgSpeedLabel: string;
    writtenUnverified: string;
    allPassed: string;
    skippedCount: (n: number) => string;
    backupLocation: string;
    revealInFinder: string;
    footerCompleted: (when: string) => string;
    stoppedSubtitle: string;
    defaultFailTitle: string;
    failTitle: (f: FailReason) => string;
    failSub: (f: FailReason) => string;
    partialSafeTitle: (done: number) => string;
    partialSafeSub: string;
    pendingLabel: string;
    targetFreeLabel: (name: string) => string;
    chooseOtherTarget: string;
    footerReinsert: string;
    footerOriginalsSafe: string;
    waitingSubtitle: string;
    waitingTitle: (target: string) => string;
    waitingSub: string;
    cloudTitle: string;
    cloudUploading: (pending: number) => string;
    cloudPaused: (pending: number) => string;
    cloudWaitingSchedule: (pending: number) => string;
    cloudWaitingLocal: (pending: number) => string;
    cloudAuthRequired: string;
    cloudError: (failed: number) => string;
    cloudSynced: (done: number) => string;
    cloudOpenSettings: string;
    updateAvailableTitle: (version: string) => string;
    updateAvailableSub: string;
    updateDownloading: (pct: number | null) => string;
    updateInstalling: string;
    updateInstallNow: string;
    updateDetails: string;
    updateSkipAria: string;
    updateBackupBusy: string;
  };
  settings: {
    navAria: string;
    pages: { general: string; backup: string; cloud: string; notifications: string; about: string };
    cloud: {
      accountSection: string;
      notConnected: string;
      notConnectedSub: string;
      connectedAs: (nameOrEmail: string) => string;
      connect: string;
      connecting: string;
      disconnect: string;
      quotaLabel: (used: string, total: string) => string;
      scopeTitle: string;
      scopeBody: string;
      credentialsSection: string;
      credentialsHint: string;
      credentialsToggle: string;
      importJson: string;
      clientIdLabel: string;
      clientSecretLabel: string;
      clientSecretPlaceholder: string;
      syncSection: string;
      enableAutoUpload: string;
      enableAutoUploadSub: string;
      filterLabel: string;
      filterSub: string;
      filters: Record<CloudUploadFilter, string>;
      concurrencyLabel: string;
      concurrencySub: string;
      concurrencyOption: (n: number) => string;
      rootFolderLabel: string;
      rootFolderSub: string;
      queueSection: string;
      queueStats: (pending: number, done: number, failed: number) => string;
      uploadingNow: (file: string, active: number, pct: number) => string;
      waitingScheduleHint: (windowText: string | null, idleMins: number | null) => string;
      waitingLocalHint: string;
      authRequiredHint: string;
      idleHint: string;
      pause: string;
      resume: string;
      uploadNow: string;
      retryFailed: string;
      scanExisting: string;
      scanExistingSub: string;
      scanExistingBtn: string;
      scheduleSection: string;
      scheduleEnable: string;
      scheduleEnableSub: string;
      scheduleTimeWindow: string;
      scheduleTimeWindowSub: string;
      scheduleTimeTo: string;
      scheduleSystemIdle: string;
      scheduleSystemIdleSub: string;
      scheduleIdleOption: (mins: number) => string;
      schedulePauseCardBackup: string;
      schedulePauseCardBackupSub: string;
    };
    backup: {
      destinationSection: string;
      backupTo: string;
      notSelected: string;
      connected: (freeBytes: string | null) => string;
      disconnectedHint: string;
      folderNaming: string;
      customTemplateAria: string;
      insertVarAria: string;
      templateHelp: string;
      backupProxies: string;
      backupProxiesSub: string;
      afterBackupSection: string;
      verifyEach: string;
      verifyEachSub: string;
      paranoidVerify: string;
      paranoidVerifySub: string;
      autoEject: string;
      autoEjectSub: string;
      displaySection: string;
      popoverDensity: string;
    };
    general: {
      languageSection: string;
      languageLabel: string;
      languageSub: string;
      startupSection: string;
      launchAtLogin: string;
      launchAtLoginSub: string;
      onboardingLabel: string;
      showOnboarding: string;
      updatesSection: string;
      autoCheckUpdates: string;
      autoCheckUpdatesSub: string;
      tipsSection: string;
      photosTipTitle: string;
      photosTipBody: string;
    };
    notifications: {
      onStart: string;
      onStartPreview: string;
      onStartAria: string;
      onFinish: string;
      onFinishPreview: string;
      onFinishAria: string;
      systemHint: string;
    };
    about: {
      tagline: string;
      recentSection: string;
      noHistory: string;
      jobSummary: (when: string, copied: number, skipped: number, bytes: string | null) => string;
      status: {
        done: string;
        no_new_files: string;
        failed: string;
        running: string;
        waiting: string;
        interrupted: string;
      };
      manifestSection: string;
      filesRecorded: (n: number) => string;
      updateSection: string;
      updateCurrentVersion: (version: string) => string;
      updateChecking: string;
      updateUpToDate: string;
      updateAvailable: (version: string) => string;
      updateDownloading: (downloaded: string, total: string | null, pct: number | null) => string;
      updateInstalling: string;
      updateLastChecked: (when: string) => string;
      updateCheckBtn: string;
      updateCheckingBtn: string;
      updateInstallBtn: string;
      updateRetryBtn: string;
      updateBackupBusy: string;
      updateNotesTitle: string;
    };
    layouts: Record<FolderLayout, string>;
    densities: Record<PopoverDensity, string>;
  };
  onboarding: {
    stepOf: (step: number, total: number) => string;
    languageAria: string;
    step1Title: string;
    step1Body: string;
    step2Title: string;
    step2Body: string;
    targetGroupAria: string;
    volumeFree: (total: string, free: string) => string;
    picked: string;
    noExternalDrives: string;
    noExternalDrivesSub: string;
    customFolder: string;
    chooseOtherFolder: string;
    step3Title: string;
    step3Body: string;
    localOnlyTitle: string;
    localOnlyBody: string;
    photosTip: string;
    allowAndStart: string;
    startUsing: string;
  };
  layout: {
    untitled: string;
    vars: Record<"year" | "month" | "day" | "date" | "camera" | "card", { label: string; hint: string }>;
    errUnclosed: string;
    errStrayClose: string;
    errUnknownVar: (name: string, available: string) => string;
  };
}

const zh: Messages = {
  common: {
    cardDefault: "存储卡",
    targetDefault: "目标盘",
    settings: "设置",
    settingsEllipsis: "设置…",
    done: "完成",
    cancel: "取消",
    retry: "重试",
    back: "返回",
    continue: "继续",
    loading: "正在载入…",
    changeEllipsis: "更改…",
    chooseEllipsis: "选择…",
    quitApp: "退出 Offload",
  },
  popover: {
    idleSubtitle: "等待插卡",
    noTargetTitle: "尚未设置备份目标",
    noTargetSub: "请先选择用于存放备份的 SSD 或文件夹。",
    chooseTarget: "选择备份目标…",
    insertCardTitle: "插入相机卡，自动开始备份",
    insertCardSub: "复制后逐个校验，完成后自动弹出",
    backupTo: "备份到",
    availableSpace: "可用空间",
    status: "状态",
    disconnected: "未连接",
    lastBackup: "上次备份",
    result: "结果",
    lastJobDone: (copied, bytes) => `${copied} 个文件，${bytes}`,
    noNewFiles: "没有新文件",
    incomplete: "未完成",
    openBackupDir: "打开备份目录",
    footerIdle: "插卡后全程无需操作",
    subtitlePaused: "已暂停",
    subtitleScanning: "正在扫描",
    subtitleVerifying: "正在校验",
    subtitleCopying: "正在备份",
    subtitleEjecting: "正在弹出",
    scanningAria: "正在扫描",
    readingListTitle: "正在读取文件列表…",
    readingListSub: "读取拍摄日期、比对已备份的文件",
    footerKeepCard: "完成前请勿拔出卡",
    resumeBackupAria: "继续备份",
    pauseBackupAria: "暂停备份",
    backupProgressAria: "备份进度",
    writingDisk: "正在写入磁盘…",
    verifyingPct: (pct) => `正在校验 ${pct}%`,
    checkingFiles: "正在核对文件…",
    ejectingCard: "正在弹出存储卡…",
    etaRemaining: (d) => `约剩 ${d}`,
    pausedHint: "已暂停，随时可继续",
    stageLabel: (stage) => {
      switch (stage) {
        case "syncing":
          return "正在写入磁盘";
        case "verifying":
          return "正在回读校验";
        case "verifying_source":
          return "正在回读源卡";
        default:
          return "正在复制";
      }
    },
    stageProgressAria: (label) => `${label}进度`,
    copied: "已复制",
    copiedCount: (done, total) => `${done} / ${total} 个文件`,
    verify: "校验",
    verifyParanoid: "回读目标盘与源卡",
    verifyStandard: "复制后逐个校验",
    verifyOff: "仅写入，不回读",
    skipped: "已跳过",
    skippedBackedUp: (n) => `${n} 个已备份文件`,
    elapsed: "用时",
    queued: "排队中",
    queuedCards: (n) => `${n} 张卡`,
    resume: "继续",
    pause: "暂停",
    doneSubtitle: "已完成",
    noNewTitle: (ejected) => (ejected ? "没有新文件，卡已弹出" : "没有新文件"),
    noNewSub: (skipped) => `${skipped} 个文件此前已备份，本次无需复制。`,
    doneTitle: (files, ejected) =>
      ejected ? `已备份 ${files} 个文件并全部校验，卡已弹出` : `已备份 ${files} 个文件并全部校验`,
    doneSub: (ejected) => (ejected ? "所有文件已通过校验，现在可以安全拔出卡。" : "所有文件已通过校验，现在可以拔出卡。"),
    ejectFailedTitle: "卡未能弹出",
    ejectFailedSub: (err) =>
      isWindows
        ? `${err}。文件已安全备份，可在任务栏「安全删除硬件」中手动弹出。`
        : `${err}。文件已安全备份，可在访达中手动推出。`,
    filesLabel: "文件",
    filesCount: (n) => `${n} 个`,
    sizeLabel: "容量",
    avgSpeedLabel: "平均速度",
    writtenUnverified: "已写入（未回读）",
    allPassed: "全部通过",
    skippedCount: (n) => `${n} 个`,
    backupLocation: "备份位置",
    revealInFinder: isWindows ? "在资源管理器中显示" : "在访达中显示",
    footerCompleted: (when) => `${when} 完成`,
    stoppedSubtitle: "已停止",
    defaultFailTitle: "备份已停止",
    failTitle: (f) => {
      switch (f.kind) {
        case "no_space":
          return `目标盘空间不足（还需 ${fmtBytes(f.need_bytes)}），卡未弹出`;
        case "no_target":
          return "尚未设置备份目标，卡未弹出";
        case "card_removed":
          return "存储卡在备份中被拔出";
        case "target_lost":
          return "目标盘已断开，卡未弹出";
        case "verify_failed":
          return f.count === 1
            ? `${f.first} 校验未通过，卡未弹出`
            : `${f.first} 等 ${f.count} 个文件校验未通过，卡未弹出`;
        case "io":
          return "读写出错，卡未弹出";
      }
    },
    failSub: (f) => {
      switch (f.kind) {
        case "no_space":
          return "请清理目标盘空间或更换目标盘后重试。";
        case "no_target":
          return "请先选择备份保存位置。";
        case "card_removed":
          return "重新插卡即可从断点续传，已完成的文件会保留。";
        case "target_lost":
          return "重新连接目标盘后将自动继续。";
        case "verify_failed":
          return "请点击重试重新复制，原文件仍在卡上。";
        case "io":
          return f.message;
      }
    },
    partialSafeTitle: (done) => `已完成的 ${done} 个文件已校验，可放心使用`,
    partialSafeSub: "未完成的文件会在下次重试时继续复制。",
    pendingLabel: "待复制",
    targetFreeLabel: (name) => `${name} 可用`,
    chooseOtherTarget: "选择其他目标盘…",
    footerReinsert: "重新插卡即可自动续传",
    footerOriginalsSafe: "原文件仍在卡上",
    waitingSubtitle: "等待目标盘",
    waitingTitle: (target) => `未找到 ${target}，接入后将自动继续，卡未弹出`,
    waitingSub: "接入已设置的目标盘，或选择其他目标盘立即开始。",
    cloudTitle: "Google Drive 同步",
    cloudUploading: (pending) => `后台上传中 · 剩余 ${pending} 个`,
    cloudPaused: (pending) => `已暂停 · 剩余 ${pending} 个`,
    cloudWaitingSchedule: (pending) => `等待闲时上传 · 待传 ${pending} 个`,
    cloudWaitingLocal: (pending) => `等待连接本地备份盘（待传 ${pending} 个）`,
    cloudAuthRequired: "Google Drive 授权已失效，请重新连接",
    cloudError: (failed) => `${failed} 个文件上传失败`,
    cloudSynced: (done) => `已同步 ${done} 个文件`,
    cloudOpenSettings: "云备份设置",
    updateAvailableTitle: (version) => `发现新版本 v${version}`,
    updateAvailableSub: "可应用内直接下载并更新",
    updateDownloading: (pct) => (pct != null ? `正在下载更新 · ${pct}%` : "正在下载更新…"),
    updateInstalling: "正在安装并重启…",
    updateInstallNow: "立即更新",
    updateDetails: "查看详情",
    updateSkipAria: "忽略此版本",
    updateBackupBusy: "备份进行中，完成后可更新",
  },
  settings: {
    navAria: "设置分区",
    pages: { general: "通用", backup: "备份", cloud: "Google Drive", notifications: "通知", about: "关于" },
    cloud: {
      accountSection: "Google 账号",
      notConnected: "尚未连接 Google Drive",
      notConnectedSub: "连接后可在本地备份校验完成时，于后台自动上传到云端",
      connectedAs: (who) => `已连接：${who}`,
      connect: "连接 Google Drive",
      connecting: "等待浏览器授权…",
      disconnect: "断开连接",
      quotaLabel: (used, total) => `已用 ${used} / 共 ${total}`,
      scopeTitle: "最小权限原则（仅 drive.file）",
      scopeBody: "Offload 仅申请 drive.file 权限，只能访问本应用自己创建的云端目录和已上传照片，无法查看、修改或删除您 Google Drive 中的其他文件。",
      credentialsSection: "OAuth 客户端凭据",
      credentialsHint: "在 Google Cloud Console 创建「桌面应用」OAuth 凭据并启用 Google Drive API，导入下载的 credentials.json 或手动填入 Client ID / Secret。",
      credentialsToggle: "自定义 OAuth 凭据（高级）",
      importJson: "导入 credentials.json…",
      clientIdLabel: "Client ID",
      clientSecretLabel: "Client Secret",
      clientSecretPlaceholder: "Google 桌面应用 OAuth Secret",
      syncSection: "自动同步规则",
      enableAutoUpload: "本地备份后自动上传到 Google Drive",
      enableAutoUploadSub: "本地烤卡与弹卡仍全速完成，照片随后在后台异步上传",
      filterLabel: "上传文件范围",
      filterSub: "默认只上传常规图片，可节省云端空间与上行带宽",
      filters: {
        photos_only: "仅常规图片（JPG / PNG / HEIC / TIFF）",
        photos_and_raw: "所有照片（含 RAW 原片）",
        all_media: "全部已备份文件（含视频）",
      },
      concurrencyLabel: "并发上传线程数",
      concurrencySub: "同时上传多个文件以提升照片吞吐量（默认 3，过高易触发 Google 限流）",
      concurrencyOption: (n) => (n === 1 ? "1（单线程）" : n === 3 ? "3（推荐）" : `${n}`),
      rootFolderLabel: "云端根目录路径",
      rootFolderSub: "在「我的云端硬盘」中自动创建，支持 / 多层路径（如 Photos/Offload），并沿用本地日期归档结构",
      queueSection: "同步队列",
      queueStats: (pending, done, failed) => `待上传 ${pending} · 已完成 ${done} · 失败 ${failed}`,
      uploadingNow: (file, active, pct) =>
        active > 1 ? `正在并发上传 ${file} 等 ${active} 个文件（${pct}%）` : `正在上传 ${file}（${pct}%）`,
      waitingScheduleHint: (win, idleMins) => {
        const parts: string[] = [];
        if (win) parts.push(`时段 ${win}`);
        if (idleMins != null) parts.push(`无人操作 ${idleMins} 分钟`);
        return parts.length > 0
          ? `等待闲时条件（${parts.join("，")}），满足后将自动开始上传。`
          : "正在等待本地备份完成或闲时条件满足后自动上传。";
      },
      waitingLocalHint: "部分待上传文件位于当前未连接的外置盘上，接入目标盘后将自动继续。",
      authRequiredHint: "授权已失效或未登录，请重新连接 Google Drive。",
      idleHint: "所有队列文件已同步完成。",
      pause: "暂停上传",
      resume: "继续上传",
      uploadNow: "立即上传",
      retryFailed: "重试失败项",
      scanExisting: "补传本地已有备份",
      scanExistingSub: "扫描当前备份目录，将符合规则且尚未同步的文件加入队列（云端同名同 MD5 文件会自动秒传跳过）",
      scanExistingBtn: "立即扫描并同步",
      scheduleSection: "闲时上传（全部云盘共用）",
      scheduleEnable: "开启闲时上传",
      scheduleEnableSub: "本地烤卡与弹卡不受影响，云端上传仅在空闲时段执行，避免白天抢占网络与磁盘带宽",
      scheduleTimeWindow: "仅在指定时段上传",
      scheduleTimeWindowSub: "支持跨午夜设置（如 23:00 至次日 07:00）；超出时段会自动暂停并保留队列",
      scheduleTimeTo: "至",
      scheduleSystemIdle: "仅在电脑无人操作时上传",
      scheduleSystemIdleSub: "连续无键鼠操作达到设定时长后自动上传，回来操作电脑时自动让出带宽",
      scheduleIdleOption: (mins) => `${mins} 分钟`,
      schedulePauseCardBackup: "备份存储卡时暂停云上传",
      schedulePauseCardBackupSub: "插卡高速拷贝期间优先把 SSD 读写留给本地备份，完成后自动继续",
    },
    backup: {
      destinationSection: "目标",
      backupTo: "备份到",
      notSelected: "尚未选择",
      connected: (free) => `已连接${free ? ` · ${free} 可用` : ""}`,
      disconnectedHint: "未连接 · 插卡后会等待它接入",
      folderNaming: "文件夹命名",
      customTemplateAria: "自定义文件夹模板",
      insertVarAria: "插入变量",
      templateHelp: "用 / 分隔每一层文件夹，变量可以和文字混写，例如 {date} {camera}",
      backupProxies: "备份代理文件",
      backupProxiesSub: "DJI .LRF、GoPro / Insta360 .LRV、Sony SUB 目录里的低码率预览，可由原片重新生成",
      afterBackupSection: "完成后",
      verifyEach: "复制后逐个校验",
      verifyEachSub: "从 SSD 回读，确认每个文件与卡上一致",
      paranoidVerify: "同时回读存储卡",
      paranoidVerifySub: "偏执模式：再读一遍卡上的原文件，耗时约翻倍",
      autoEject: "校验通过后弹出卡",
      autoEjectSub: "失败时不会弹出",
      displaySection: "显示",
      popoverDensity: "弹窗信息量",
    },
    general: {
      languageSection: "语言",
      languageLabel: "显示语言",
      languageSub: "应用于界面、菜单栏与系统通知",
      startupSection: "启动",
      launchAtLogin: "登录时打开 Offload",
      launchAtLoginSub: isWindows ? "常驻系统托盘，插卡即备份" : "常驻菜单栏，插卡即备份",
      onboardingLabel: "首次引导",
      showOnboarding: "重新查看…",
      updatesSection: "更新",
      autoCheckUpdates: "自动检查更新",
      autoCheckUpdatesSub: "启动后及后台定时静默检查新版本，发现更新时在应用内提示",
      tipsSection: "建议",
      photosTipTitle: isWindows ? "避免 Windows 自动播放弹窗" : "避免「照片」App 抢占存储卡",
      photosTipBody: isWindows
        ? "打开「系统设置 › 蓝牙和其他设备 › 自动播放」，把可移动驱动器与存储卡设为「不执行操作」。"
        : "打开「图像捕捉」，选中相机卡，把“连接此设备时打开”设为“无”。",
    },
    notifications: {
      onStart: "开始备份时",
      onStartPreview: "正在备份「EOS_DIGITAL」：312 个新文件，48.2 GB",
      onStartAria: "开始备份时通知",
      onFinish: "完成、出错或等待目标盘时",
      onFinishPreview: "已备份 312 个文件并全部校验，卡已弹出",
      onFinishAria: "完成或出错时通知",
      systemHint: isWindows
        ? "通知的样式和声音可在“设置 › 系统 › 通知 › Offload”中调整。"
        : "通知的样式和声音可在“系统设置 › 通知 › Offload”中调整。",
    },
    about: {
      tagline: "插入相机卡，自动备份到 SSD。只读源卡，校验通过前绝不弹出。",
      recentSection: "最近备份",
      noHistory: "还没有备份记录",
      jobSummary: (when, copied, skipped, bytes) =>
        `${when} · ${copied} 个新文件${skipped ? `，跳过 ${skipped} 个` : ""}${bytes ? ` · ${bytes}` : ""}`,
      status: {
        done: "完成",
        no_new_files: "无新文件",
        failed: "失败",
        running: "进行中",
        waiting: "等待目标盘",
        interrupted: "已中断",
      },
      manifestSection: "增量记录",
      filesRecorded: (n) => `已记录 ${n} 个文件`,
      updateSection: "软件更新",
      updateCurrentVersion: (version) => `当前版本 v${version}`,
      updateChecking: "正在检查更新…",
      updateUpToDate: "当前已是最新版本",
      updateAvailable: (version) => `发现新版本 v${version}`,
      updateDownloading: (downloaded, total, pct) =>
        total && pct != null ? `正在下载更新（${downloaded} / ${total} · ${pct}%）` : `正在下载更新（${downloaded}）`,
      updateInstalling: "正在安装更新并重启 Offload…",
      updateLastChecked: (when) => `上次检查：${when}`,
      updateCheckBtn: "检查更新",
      updateCheckingBtn: "检查中…",
      updateInstallBtn: "下载并更新",
      updateRetryBtn: "重试",
      updateBackupBusy: "当前正在备份相机卡，请等待完成后再更新",
      updateNotesTitle: "更新内容",
    },
    layouts: {
      date: "年 / 月 / 日",
      camera: "相机 / 年 / 月 / 日",
      card: "卡名 / 年 / 月 / 日",
      date_camera: "年 / 月 / 日 / 相机",
      date_card: "年 / 月 / 日 / 卡名",
      custom: "自定义…",
    },
    densities: {
      compact: "精简",
      standard: "标准",
      detailed: "详细",
    },
  },
  onboarding: {
    stepOf: (step, total) => `第 ${step} 步，共 ${total} 步`,
    languageAria: "界面语言",
    step1Title: "插入相机卡，自动备份",
    step1Body: isWindows
      ? "Offload 在系统托盘安静等待。插入卡后立即复制并逐个校验，完成时自动弹出卡。"
      : "Offload 在菜单栏安静等待。插入卡后立即复制并逐个校验，完成时自动弹出卡。",
    step2Title: "选择备份目标",
    step2Body: "备份将保存到这块外置 SSD 的 Cards 文件夹。之后可在设置中更改。",
    targetGroupAria: "备份目标",
    volumeFree: (total, free) => `${total} · ${free} 可用`,
    picked: "已选择",
    noExternalDrives: "没有发现外置磁盘",
    noExternalDrivesSub: "接入 SSD 后会自动出现在这里",
    customFolder: "自定义文件夹",
    chooseOtherFolder: "选择其他文件夹…",
    step3Title: "允许访问可移除宗卷",
    step3Body: "请在系统弹窗中选择“允许”，Offload 才能读取相机卡并写入 SSD。",
    localOnlyTitle: "文件只在本机复制",
    localOnlyBody: "不会上传，也不会读取卡以外的内容。",
    photosTip: "提示：在「图像捕捉」中把相机卡的“连接此设备时打开”设为“无”，可避免「照片」App 抢卡。",
    allowAndStart: "允许并开始",
    startUsing: "开始使用",
  },
  layout: {
    untitled: "未命名",
    vars: {
      year: { label: "年", hint: "{year}，如 2026" },
      month: { label: "月", hint: "{month}，如 10" },
      day: { label: "日", hint: "{day}，如 20" },
      date: { label: "日期", hint: "{date}，如 2026-10-20" },
      camera: { label: "相机", hint: "{camera}，取自照片 EXIF 的相机型号" },
      card: { label: "卡名", hint: "{card}，存储卡的卷名" },
    },
    errUnclosed: "有一个「{」没有闭合",
    errStrayClose: "多了一个「}」",
    errUnknownVar: (name, available) => `不认识的变量 {${name}}，可用：${available}`,
  },
};

const ja: Messages = {
  common: {
    cardDefault: "メモリーカード",
    targetDefault: "保存先ドライブ",
    settings: "設定",
    settingsEllipsis: "設定…",
    done: "完了",
    cancel: "キャンセル",
    retry: "再試行",
    back: "戻る",
    continue: "続ける",
    loading: "読み込み中…",
    changeEllipsis: "変更…",
    chooseEllipsis: "選択…",
    quitApp: "Offload を終了",
  },
  popover: {
    idleSubtitle: "カード待ち",
    noTargetTitle: "バックアップ先が未設定です",
    noTargetSub: "バックアップを保存する SSD またはフォルダを選択してください。",
    chooseTarget: "バックアップ先を選択…",
    insertCardTitle: "カードを挿入すると自動でバックアップ",
    insertCardSub: "コピー後に全件検証し、完了後に自動で取り出します",
    backupTo: "保存先",
    availableSpace: "空き容量",
    status: "状態",
    disconnected: "未接続",
    lastBackup: "前回のバックアップ",
    result: "結果",
    lastJobDone: (copied, bytes) => `${copied} 件、${bytes}`,
    noNewFiles: "新しいファイルなし",
    incomplete: "未完了",
    openBackupDir: "バックアップ先を開く",
    footerIdle: "カードを挿すだけで操作不要",
    subtitlePaused: "一時停止中",
    subtitleScanning: "スキャン中",
    subtitleVerifying: "検証中",
    subtitleCopying: "バックアップ中",
    subtitleEjecting: "取り出し中",
    scanningAria: "スキャン中",
    readingListTitle: "ファイル一覧を読み込み中…",
    readingListSub: "撮影日を取得し、バックアップ済みファイルと照合しています",
    footerKeepCard: "完了までカードを抜かないでください",
    resumeBackupAria: "バックアップを再開",
    pauseBackupAria: "バックアップを一時停止",
    backupProgressAria: "バックアップの進行状況",
    writingDisk: "ディスクに書き込み中…",
    verifyingPct: (pct) => `検証中 ${pct}%`,
    checkingFiles: "ファイルを確認中…",
    ejectingCard: "カードを取り出し中…",
    etaRemaining: (d) => `残り約 ${d}`,
    pausedHint: "一時停止中・いつでも再開できます",
    stageLabel: (stage) => {
      switch (stage) {
        case "syncing":
          return "ディスクに書き込み中";
        case "verifying":
          return "読み戻して検証中";
        case "verifying_source":
          return "元カードを再読み込み中";
        default:
          return "コピー中";
      }
    },
    stageProgressAria: (label) => `${label}の進行状況`,
    copied: "コピー済み",
    copiedCount: (done, total) => `${done} / ${total} 件`,
    verify: "検証",
    verifyParanoid: "保存先と元カードの両方を検証",
    verifyStandard: "コピー後に1件ずつ検証",
    verifyOff: "書き込みのみ（検証なし）",
    skipped: "スキップ",
    skippedBackedUp: (n) => `バックアップ済み ${n} 件`,
    elapsed: "経過時間",
    queued: "待機中",
    queuedCards: (n) => `${n} 枚`,
    resume: "再開",
    pause: "一時停止",
    doneSubtitle: "完了",
    noNewTitle: (ejected) => (ejected ? "新しいファイルはありません（取り出し済み）" : "新しいファイルはありません"),
    noNewSub: (skipped) => `${skipped} 件のファイルはバックアップ済みです。`,
    doneTitle: (files, ejected) =>
      ejected
        ? `${files} 件を検証・バックアップし、取り出しました`
        : `${files} 件を検証・バックアップしました`,
    doneSub: (ejected) =>
      ejected ? "すべての検証が完了しました。カードを安全に取り外せます。" : "すべての検証が完了しました。カードを取り外せます。",
    ejectFailedTitle: "カードを取り出せませんでした",
    ejectFailedSub: (err) =>
      isWindows
        ? `${err}。ファイルは安全に保存されています。タスクバーの「ハードウェアを安全に取り外す」から手動で取り出してください。`
        : `${err}。ファイルは安全に保存されています。Finder から手動で取り出してください。`,
    filesLabel: "ファイル",
    filesCount: (n) => `${n} 件`,
    sizeLabel: "サイズ",
    avgSpeedLabel: "平均速度",
    writtenUnverified: "書き込み済み（未検証）",
    allPassed: "すべて一致",
    skippedCount: (n) => `${n} 件`,
    backupLocation: "保存場所",
    revealInFinder: isWindows ? "エクスプローラーで表示" : "Finder で表示",
    footerCompleted: (when) => `${when} 完了`,
    stoppedSubtitle: "停止",
    defaultFailTitle: "バックアップが停止しました",
    failTitle: (f) => {
      switch (f.kind) {
        case "no_space":
          return `保存先の空き容量不足（あと ${fmtBytes(f.need_bytes)} 必要・未取り出し）`;
        case "no_target":
          return "バックアップ先が未設定です（未取り出し）";
        case "card_removed":
          return "バックアップ中にカードが取り外されました";
        case "target_lost":
          return "保存先ドライブの接続が切れました（未取り出し）";
        case "verify_failed":
          return f.count === 1
            ? `${f.first} の検証に失敗しました（未取り出し）`
            : `${f.first} など ${f.count} 件の検証に失敗しました（未取り出し）`;
        case "io":
          return "読み書きエラーが発生しました（未取り出し）";
      }
    },
    failSub: (f) => {
      switch (f.kind) {
        case "no_space":
          return "空き容量を確保するか、別のドライブを選んで再試行してください。";
        case "no_target":
          return "先にバックアップ先フォルダを設定してください。";
        case "card_removed":
          return "カードを挿し直すと続きから再開します。完了済みファイルは保持されます。";
        case "target_lost":
          return "保存先ドライブを再接続すると自動で再開します。";
        case "verify_failed":
          return "再試行すると再コピーします。元ファイルはカードに残っています。";
        case "io":
          return f.message;
      }
    },
    partialSafeTitle: (done) => `完了した ${done} 件は検証済みで安全です`,
    partialSafeSub: "未完了のファイルは次回再試行時にコピーされます。",
    pendingLabel: "残りサイズ",
    targetFreeLabel: (name) => `${name} 空き`,
    chooseOtherTarget: "別の保存先を選択…",
    footerReinsert: "カードを挿し直すと自動で再開します",
    footerOriginalsSafe: "元ファイルはカードに残っています",
    waitingSubtitle: "保存先を待機中",
    waitingTitle: (target) => `${target} が見つかりません（接続後に自動再開・未取り出し）`,
    waitingSub: "設定済みのドライブを接続するか、別の保存先を選択してください。",
    cloudTitle: "Google ドライブ同期",
    cloudUploading: (pending) => `バックグラウンド送信中 · 残り ${pending} 件`,
    cloudPaused: (pending) => `一時停止中 · 残り ${pending} 件`,
    cloudWaitingSchedule: (pending) => `待機中（オフピーク待ち · 残り ${pending} 件）`,
    cloudWaitingLocal: (pending) => `保存先ドライブの接続待ち（残り ${pending} 件）`,
    cloudAuthRequired: "Google ドライブの認証が期限切れです",
    cloudError: (failed) => `${failed} 件のアップロードに失敗`,
    cloudSynced: (done) => `${done} 件を同期済み`,
    cloudOpenSettings: "クラウド設定",
    updateAvailableTitle: (version) => `新しいバージョン v${version}`,
    updateAvailableSub: "アプリ内でそのまま更新できます",
    updateDownloading: (pct) => (pct != null ? `アップデートをダウンロード中 · ${pct}%` : "アップデートをダウンロード中…"),
    updateInstalling: "インストールして再起動中…",
    updateInstallNow: "今すぐ更新",
    updateDetails: "詳細",
    updateSkipAria: "このバージョンをスキップ",
    updateBackupBusy: "バックアップ完了後に更新できます",
  },
  settings: {
    navAria: "設定メニュー",
    pages: { general: "一般", backup: "バックアップ", cloud: "Google ドライブ", notifications: "通知", about: "概要" },
    cloud: {
      accountSection: "Google アカウント",
      notConnected: "Google ドライブ未接続",
      notConnectedSub: "接続するとローカル検証完了後にバックグラウンドで自動アップロードします",
      connectedAs: (who) => `接続済み：${who}`,
      connect: "Google ドライブに接続",
      connecting: "ブラウザでの認証を待機中…",
      disconnect: "接続を解除",
      quotaLabel: (used, total) => `${used} / ${total} 使用中`,
      scopeTitle: "最小権限（drive.file のみ）",
      scopeBody: "Offload は drive.file 権限のみを要求します。Offload 自身が作成したフォルダと写真にのみアクセスでき、Google ドライブ内の他のファイルは閲覧・変更できません。",
      credentialsSection: "OAuth クライアント認証情報",
      credentialsHint: "Google Cloud Console でデスクトップアプリ用 OAuth 認証情報を作成し Google Drive API を有効にして、credentials.json を読み込むか手動で入力してください。",
      credentialsToggle: "カスタム OAuth 認証情報（詳細）",
      importJson: "credentials.json を読み込む…",
      clientIdLabel: "Client ID",
      clientSecretLabel: "Client Secret",
      clientSecretPlaceholder: "Google デスクトップ OAuth シークレット",
      syncSection: "自動同期ルール",
      enableAutoUpload: "バックアップ後に Google ドライブへ自動アップロード",
      enableAutoUploadSub: "カードのコピーと取り出しはこれまで通り高速に完了し、その後バックグラウンドで同期します",
      filterLabel: "アップロード対象",
      filterSub: "既定では通常画像のみを同期し、容量と帯域を節約します",
      filters: {
        photos_only: "通常の画像のみ（JPG / PNG / HEIC / TIFF）",
        photos_and_raw: "すべての写真（RAW を含む）",
        all_media: "すべてのバックアップファイル（動画を含む）",
      },
      concurrencyLabel: "同時アップロード数",
      concurrencySub: "複数ファイルを並行送信して高速化します（既定 3、高すぎるとレート制限の対象になります）",
      concurrencyOption: (n) => (n === 1 ? "1（順次）" : n === 3 ? "3（推奨）" : `${n}`),
      rootFolderLabel: "クラウド上のルートパス",
      rootFolderSub: "マイドライブ内に自動作成（Photos/Offload のような複数階層に対応）し、ローカルと同じ日付構成を保ちます",
      queueSection: "同期キュー",
      queueStats: (pending, done, failed) => `待機中 ${pending} · 完了 ${done} · 失敗 ${failed}`,
      uploadingNow: (file, active, pct) =>
        active > 1 ? `${file} など ${active} 件を並行アップロード中（${pct}%）` : `${file} をアップロード中（${pct}%）`,
      waitingScheduleHint: (win, idleMins) => {
        const parts: string[] = [];
        if (win) parts.push(`時間帯 ${win}`);
        if (idleMins != null) parts.push(`無操作 ${idleMins} 分`);
        return parts.length > 0
          ? `オフピーク条件（${parts.join("・")}）を満たすと自動でアップロードを開始します。`
          : "ローカルバックアップ完了またはオフピーク条件の達成を待機しています。";
      },
      waitingLocalHint: "一部の待機ファイルがある外付けドライブが未接続です。接続すると自動で再開します。",
      authRequiredHint: "認証が切れているか未接続です。Google ドライブに再接続してください。",
      idleHint: "キュー内のファイルはすべて同期済みです。",
      pause: "一時停止",
      resume: "再開",
      uploadNow: "今すぐ送信",
      retryFailed: "失敗を再試行",
      scanExisting: "既存のローカルバックアップを補完同期",
      scanExistingSub: "現在の保存先フォルダを走査し、未同期の対象ファイルをキューに追加します（同一 MD5 のファイルは重複送信しません）",
      scanExistingBtn: "今すぐ走査して同期",
      scheduleSection: "オフピーク送信（すべてのクラウド共通）",
      scheduleEnable: "オフピーク時のみアップロード",
      scheduleEnableSub: "カードからのローカルコピーは通常通り実行し、クラウド送信だけを夜間や空き時間に回します",
      scheduleTimeWindow: "指定時間帯のみ送信",
      scheduleTimeWindowSub: "日付をまたぐ指定（例：23:00〜07:00）に対応。時間外は自動で一時停止します",
      scheduleTimeTo: "〜",
      scheduleSystemIdle: "PC 無操作時のみ送信",
      scheduleSystemIdleSub: "キーボード・マウス操作がない状態が続いたときだけ送信し、操作を再開すると自動で譲ります",
      scheduleIdleOption: (mins) => `${mins} 分`,
      schedulePauseCardBackup: "カードバックアップ中はクラウド送信を一時停止",
      schedulePauseCardBackupSub: "カードのコピー中は SSD の帯域を優先し、完了後に自動で再開します",
    },
    backup: {
      destinationSection: "保存先",
      backupTo: "バックアップ先",
      notSelected: "未選択",
      connected: (free) => `接続済み${free ? ` · 空き ${free}` : ""}`,
      disconnectedHint: "未接続 · カード挿入後は接続を待機します",
      folderNaming: "フォルダ構成",
      customTemplateAria: "カスタムフォルダテンプレート",
      insertVarAria: "変数を挿入",
      templateHelp: "/ で階層を区切ります。変数と文字を組み合わせられます（例：{date} {camera}）",
      backupProxies: "プロキシファイルもバックアップ",
      backupProxiesSub: "DJI .LRF、GoPro / Insta360 .LRV、Sony SUB 内の低ビットレートプレビュー（元データから再生成可能）",
      afterBackupSection: "バックアップ後",
      verifyEach: "コピー後に1件ずつ検証",
      verifyEachSub: "SSD から読み戻し、カード上の元ファイルと一致することを確認します",
      paranoidVerify: "メモリーカード側も再読み込み",
      paranoidVerifySub: "厳密モード：カードの元ファイルも再度検証します（所要時間は約2倍）",
      autoEject: "検証通過後にカードを取り出す",
      autoEjectSub: "エラー時は取り出しません",
      displaySection: "表示",
      popoverDensity: "ポップオーバーの情報量",
    },
    general: {
      languageSection: "言語",
      languageLabel: "表示言語",
      languageSub: "ウィンドウ、メニューバー、システム通知に適用されます",
      startupSection: "起動",
      launchAtLogin: "ログイン時に Offload を開く",
      launchAtLoginSub: isWindows
        ? "システムトレイに常駐し、カードを挿すだけでバックアップします"
        : "メニューバーに常駐し、カードを挿すだけでバックアップします",
      onboardingLabel: "初期設定ガイド",
      showOnboarding: "もう一度見る…",
      updatesSection: "アップデート",
      autoCheckUpdates: "アップデートを自動的に確認",
      autoCheckUpdatesSub: "起動時とバックグラウンドで新しいバージョンを確認し、アプリ内で通知します",
      tipsSection: "ヒント",
      photosTipTitle: isWindows ? "Windows の自動再生ポップアップを防ぐ" : "「写真」アプリの自動起動を防ぐ",
      photosTipBody: isWindows
        ? "「設定 › Bluetooth とデバイス › 自動再生」で、リムーバブルドライブとメモリカードの既定値を「何もしない」にしてください。"
        : "「イメージキャプチャ」でカードを選び、「このカメラを接続時に開くアプリケーション」を「割り当てなし」にしてください。",
    },
    notifications: {
      onStart: "バックアップ開始時",
      onStartPreview: "「EOS_DIGITAL」をバックアップ中：新規 312 件、48.2 GB",
      onStartAria: "バックアップ開始時に通知",
      onFinish: "完了・エラー・保存先待機時",
      onFinishPreview: "312 件のファイルを検証・バックアップし、カードを取り出しました",
      onFinishAria: "完了またはエラー時に通知",
      systemHint: isWindows
        ? "通知のスタイルやサウンドは「設定 › システム › 通知 › Offload」で変更できます。"
        : "通知のスタイルやサウンドは「システム設定 › 通知 › Offload」で変更できます。",
    },
    about: {
      tagline: "カメラカードを挿すだけで SSD へ自動バックアップ。元カードは読み取り専用で、全件検証まで取り出しません。",
      recentSection: "最近のバックアップ",
      noHistory: "バックアップ履歴はまだありません",
      jobSummary: (when, copied, skipped, bytes) =>
        `${when} · 新規 ${copied} 件${skipped ? `、スキップ ${skipped} 件` : ""}${bytes ? ` · ${bytes}` : ""}`,
      status: {
        done: "完了",
        no_new_files: "新規なし",
        failed: "失敗",
        running: "実行中",
        waiting: "保存先待ち",
        interrupted: "中断",
      },
      manifestSection: "差分データベース",
      filesRecorded: (n) => `${n} 件のファイルを記録済み`,
      updateSection: "ソフトウェアアップデート",
      updateCurrentVersion: (version) => `現在のバージョン v${version}`,
      updateChecking: "アップデートを確認中…",
      updateUpToDate: "お使いのバージョンは最新です",
      updateAvailable: (version) => `新しいバージョン v${version} が利用可能です`,
      updateDownloading: (downloaded, total, pct) =>
        total && pct != null
          ? `ダウンロード中（${downloaded} / ${total} · ${pct}%）`
          : `ダウンロード中（${downloaded}）`,
      updateInstalling: "インストールして Offload を再起動中…",
      updateLastChecked: (when) => `最終確認：${when}`,
      updateCheckBtn: "アップデートを確認",
      updateCheckingBtn: "確認中…",
      updateInstallBtn: "ダウンロードして更新",
      updateRetryBtn: "再試行",
      updateBackupBusy: "バックアップ実行中です。完了してから更新してください",
      updateNotesTitle: "変更内容",
    },
    layouts: {
      date: "年 / 月 / 日",
      camera: "カメラ / 年 / 月 / 日",
      card: "カード名 / 年 / 月 / 日",
      date_camera: "年 / 月 / 日 / カメラ",
      date_card: "年 / 月 / 日 / カード名",
      custom: "カスタム…",
    },
    densities: {
      compact: "コンパクト",
      standard: "標準",
      detailed: "詳細",
    },
  },
  onboarding: {
    stepOf: (step, total) => `ステップ ${step} / ${total}`,
    languageAria: "表示言語",
    step1Title: "カードを挿すだけで自動バックアップ",
    step1Body: isWindows
      ? "Offload はシステムトレイで待機します。カードを挿入すると即座にコピー・全件検証し、完了後に自動で取り出します。"
      : "Offload はメニューバーで待機します。カードを挿入すると即座にコピー・全件検証し、完了後に自動で取り出します。",
    step2Title: "バックアップ先を選択",
    step2Body: "選んだ外付け SSD の Cards フォルダに保存されます。後から設定で変更できます。",
    targetGroupAria: "バックアップ先",
    volumeFree: (total, free) => `${total} · 空き ${free}`,
    picked: "選択中",
    noExternalDrives: "外付けドライブが見つかりません",
    noExternalDrivesSub: "SSD を接続するとここに自動で表示されます",
    customFolder: "カスタムフォルダ",
    chooseOtherFolder: "別のフォルダを選択…",
    step3Title: "リムーバブルボリュームへのアクセスを許可",
    step3Body: "システムのダイアログで「許可」を選ぶと、カードの読み込みと SSD への書き込みができるようになります。",
    localOnlyTitle: "ファイルはローカルでのみコピー",
    localOnlyBody: "外部へのアップロードや、カード以外の読み込みは行いません。",
    photosTip: "ヒント：「イメージキャプチャ」でカードの接続時動作を「割り当てなし」にすると、「写真」アプリの自動起動を防げます。",
    allowAndStart: "許可して開始",
    startUsing: "はじめる",
  },
  layout: {
    untitled: "名称未設定",
    vars: {
      year: { label: "年", hint: "{year}（例：2026）" },
      month: { label: "月", hint: "{month}（例：10）" },
      day: { label: "日", hint: "{day}（例：20）" },
      date: { label: "日付", hint: "{date}（例：2026-10-20）" },
      camera: { label: "カメラ", hint: "{camera}（写真の EXIF モデル名）" },
      card: { label: "カード名", hint: "{card}（メモリーカードのボリューム名）" },
    },
    errUnclosed: "閉じられていない「{」があります",
    errStrayClose: "対応する「{」のない「}」があります",
    errUnknownVar: (name, available) => `不明な変数 {${name}} です。使用可能：${available}`,
  },
};

const en: Messages = {
  common: {
    cardDefault: "Memory Card",
    targetDefault: "Destination",
    settings: "Settings",
    settingsEllipsis: "Settings…",
    done: "Done",
    cancel: "Cancel",
    retry: "Retry",
    back: "Back",
    continue: "Continue",
    loading: "Loading…",
    changeEllipsis: "Change…",
    chooseEllipsis: "Choose…",
    quitApp: "Quit Offload",
  },
  popover: {
    idleSubtitle: "Idle",
    noTargetTitle: "No backup destination set",
    noTargetSub: "Choose an SSD or folder to back up to.",
    chooseTarget: "Choose Destination…",
    insertCardTitle: "Insert a camera card to back up",
    insertCardSub: "Every file is verified, then the card is ejected automatically",
    backupTo: "Destination",
    availableSpace: "Available",
    status: "Status",
    disconnected: "Not connected",
    lastBackup: "Last backup",
    result: "Result",
    lastJobDone: (copied, bytes) => `${copied} ${copied === 1 ? "file" : "files"}, ${bytes}`,
    noNewFiles: "No new files",
    incomplete: "Incomplete",
    openBackupDir: "Open Backup Folder",
    footerIdle: "Just insert a card — no clicks needed",
    subtitlePaused: "Paused",
    subtitleScanning: "Scanning",
    subtitleVerifying: "Verifying",
    subtitleCopying: "Backing up",
    subtitleEjecting: "Ejecting",
    scanningAria: "Scanning",
    readingListTitle: "Reading file list…",
    readingListSub: "Checking capture dates and previously backed-up files",
    footerKeepCard: "Keep the card inserted until done",
    resumeBackupAria: "Resume backup",
    pauseBackupAria: "Pause backup",
    backupProgressAria: "Backup progress",
    writingDisk: "Flushing to disk…",
    verifyingPct: (pct) => `Verifying ${pct}%`,
    checkingFiles: "Checking files…",
    ejectingCard: "Ejecting card…",
    etaRemaining: (d) => `${d} remaining`,
    pausedHint: "Paused — resume anytime",
    stageLabel: (stage) => {
      switch (stage) {
        case "syncing":
          return "Flushing to disk";
        case "verifying":
          return "Verifying from SSD";
        case "verifying_source":
          return "Re-reading source card";
        default:
          return "Copying";
      }
    },
    stageProgressAria: (label) => `${label} progress`,
    copied: "Copied",
    copiedCount: (done, total) => `${done} / ${total} ${total === 1 ? "file" : "files"}`,
    verify: "Verify",
    verifyParanoid: "Read back SSD & card",
    verifyStandard: "Verify every file",
    verifyOff: "Write only (no read-back)",
    skipped: "Skipped",
    skippedBackedUp: (n) => `${n} already backed up`,
    elapsed: "Elapsed",
    queued: "Queued",
    queuedCards: (n) => `${n} ${n === 1 ? "card" : "cards"}`,
    resume: "Resume",
    pause: "Pause",
    doneSubtitle: "Done",
    noNewTitle: (ejected) => (ejected ? "No new files — card ejected" : "No new files"),
    noNewSub: (skipped) => `${skipped} ${skipped === 1 ? "file was" : "files were"} already backed up.`,
    doneTitle: (files, ejected) => {
      const f = `${files} ${files === 1 ? "file" : "files"}`;
      return ejected ? `${f} verified — card ejected` : `${f} backed up and verified`;
    },
    doneSub: (ejected) => (ejected ? "Safe to remove the card." : "You can safely remove the card."),
    ejectFailedTitle: "Could not eject card",
    ejectFailedSub: (err) =>
      isWindows
        ? `${err}. Your files are safely backed up; eject manually via Safely Remove Hardware in the taskbar.`
        : `${err}. Your files are safely backed up; eject manually in Finder.`,
    filesLabel: "Files",
    filesCount: (n) => `${n}`,
    sizeLabel: "Size",
    avgSpeedLabel: "Avg. speed",
    writtenUnverified: "Written (unverified)",
    allPassed: "All passed",
    skippedCount: (n) => `${n}`,
    backupLocation: "Saved to",
    revealInFinder: isWindows ? "Show in Explorer" : "Reveal in Finder",
    footerCompleted: (when) => `Completed ${when}`,
    stoppedSubtitle: "Stopped",
    defaultFailTitle: "Backup stopped",
    failTitle: (f) => {
      switch (f.kind) {
        case "no_space":
          return `Not enough space (${fmtBytes(f.need_bytes)} more needed)`;
        case "no_target":
          return "No backup destination set";
        case "card_removed":
          return "Card was removed during backup";
        case "target_lost":
          return "Destination drive disconnected";
        case "verify_failed":
          return f.count === 1
            ? `${f.first} failed verification`
            : `${f.count} files failed verification`;
        case "io":
          return "Read/write error — card not ejected";
      }
    },
    failSub: (f) => {
      switch (f.kind) {
        case "no_space":
          return "Free up space or choose another drive, then retry. Card not ejected.";
        case "no_target":
          return "Choose where to back up first. Card not ejected.";
        case "card_removed":
          return "Reinsert the card to resume. Finished files are kept.";
        case "target_lost":
          return "Reconnect the SSD to resume. Card not ejected.";
        case "verify_failed":
          return "Retry to copy them again. Originals remain on the card (not ejected).";
        case "io":
          return f.message;
      }
    },
    partialSafeTitle: (done) => `${done} finished ${done === 1 ? "file is" : "files are"} verified and safe`,
    partialSafeSub: "Remaining files will resume when you retry.",
    pendingLabel: "Remaining",
    targetFreeLabel: (name) => `${name} free`,
    chooseOtherTarget: "Choose Another Drive…",
    footerReinsert: "Reinsert the card to resume automatically",
    footerOriginalsSafe: "Originals remain on the card",
    waitingSubtitle: "Waiting",
    waitingTitle: (target) => `${target} is not connected`,
    waitingSub: "Backup will resume automatically when connected. Card not ejected.",
    cloudTitle: "Google Drive Sync",
    cloudUploading: (pending) => `Uploading in background · ${pending} left`,
    cloudPaused: (pending) => `Paused · ${pending} left`,
    cloudWaitingSchedule: (pending) => `Waiting for off-peak · ${pending} queued`,
    cloudWaitingLocal: (pending) => `Waiting for backup drive (${pending} queued)`,
    cloudAuthRequired: "Google Drive sign-in expired",
    cloudError: (failed) => `${failed} upload${failed === 1 ? "" : "s"} failed`,
    cloudSynced: (done) => `${done} file${done === 1 ? "" : "s"} synced`,
    cloudOpenSettings: "Cloud settings",
    updateAvailableTitle: (version) => `Update v${version} available`,
    updateAvailableSub: "Download and install right inside Offload",
    updateDownloading: (pct) => (pct != null ? `Downloading update · ${pct}%` : "Downloading update…"),
    updateInstalling: "Installing and restarting…",
    updateInstallNow: "Update",
    updateDetails: "Details",
    updateSkipAria: "Skip this version",
    updateBackupBusy: "Wait for backup to finish before updating",
  },
  settings: {
    navAria: "Settings sections",
    pages: { general: "General", backup: "Backup", cloud: "Google Drive", notifications: "Notifications", about: "About" },
    cloud: {
      accountSection: "Google Account",
      notConnected: "Not connected to Google Drive",
      notConnectedSub: "Connect to upload backed-up photos in the background after local verification",
      connectedAs: (who) => `Connected: ${who}`,
      connect: "Connect Google Drive",
      connecting: "Waiting for browser authorization…",
      disconnect: "Disconnect",
      quotaLabel: (used, total) => `${used} of ${total} used`,
      scopeTitle: "Least-privilege access (drive.file only)",
      scopeBody: "Offload only requests the drive.file scope. It can only access folders and files it creates itself and cannot read, modify, or delete any other files in your Google Drive.",
      credentialsSection: "OAuth Client Credentials",
      credentialsHint: "Create a Desktop App OAuth client in Google Cloud Console with Google Drive API enabled, then import credentials.json or enter the Client ID & Secret below.",
      credentialsToggle: "Custom OAuth credentials (Advanced)",
      importJson: "Import credentials.json…",
      clientIdLabel: "Client ID",
      clientSecretLabel: "Client Secret",
      clientSecretPlaceholder: "Google Desktop OAuth client secret",
      syncSection: "Automatic Sync",
      enableAutoUpload: "Automatically upload to Google Drive after backup",
      enableAutoUploadSub: "Card offload and ejection stay full-speed; files upload asynchronously afterward",
      filterLabel: "Files to upload",
      filterSub: "Defaults to standard photos to save Drive storage and upload bandwidth",
      filters: {
        photos_only: "Standard photos only (JPG / PNG / HEIC / TIFF)",
        photos_and_raw: "All photos (including RAW)",
        all_media: "All backed-up files (including videos)",
      },
      concurrencyLabel: "Concurrent uploads",
      concurrencySub: "Upload multiple files in parallel for faster throughput (default 3; higher values may hit Drive rate limits)",
      concurrencyOption: (n) => (n === 1 ? "1 (Sequential)" : n === 3 ? "3 (Recommended)" : `${n}`),
      rootFolderLabel: "Drive root folder path",
      rootFolderSub: "Created automatically in My Drive (supports nested paths like Photos/Offload), mirroring your local folder layout",
      queueSection: "Sync Queue",
      queueStats: (pending, done, failed) => `${pending} pending · ${done} done · ${failed} failed`,
      uploadingNow: (file, active, pct) =>
        active > 1 ? `Uploading ${file} + ${active - 1} more (${pct}%)` : `Uploading ${file} (${pct}%)`,
      waitingScheduleHint: (win, idleMins) => {
        const parts: string[] = [];
        if (win) parts.push(`window ${win}`);
        if (idleMins != null) parts.push(`${idleMins} min idle`);
        return parts.length > 0
          ? `Waiting for off-peak schedule (${parts.join(", ")}). Uploads will start automatically.`
          : "Waiting for local backup or off-peak conditions before uploading.";
      },
      waitingLocalHint: "Some queued files are on a disconnected drive. Upload will resume when reconnected.",
      authRequiredHint: "Authorization expired or missing. Please reconnect Google Drive.",
      idleHint: "All queued files are synced.",
      pause: "Pause",
      resume: "Resume",
      uploadNow: "Upload Now",
      retryFailed: "Retry Failed",
      scanExisting: "Backfill existing local backups",
      scanExistingSub: "Scan the backup destination and enqueue matching files not yet uploaded (identical MD5 files are skipped automatically)",
      scanExistingBtn: "Scan & Sync Now",
      scheduleSection: "Off-Peak Upload (All Clouds)",
      scheduleEnable: "Only upload during idle / off-peak hours",
      scheduleEnableSub: "Local card backups stay full-speed; cloud uploads wait until off-peak so daytime bandwidth stays free",
      scheduleTimeWindow: "Restrict to time window",
      scheduleTimeWindowSub: "Supports overnight ranges (e.g. 23:00 to 07:00); pauses cleanly outside the window",
      scheduleTimeTo: "to",
      scheduleSystemIdle: "Only upload when computer is idle",
      scheduleSystemIdleSub: "Starts after no keyboard/mouse input for the chosen duration and yields when you return",
      scheduleIdleOption: (mins) => `${mins} min`,
      schedulePauseCardBackup: "Pause cloud uploads during card offload",
      schedulePauseCardBackupSub: "Reserves SSD throughput for local card copies and resumes automatically afterward",
    },
    backup: {
      destinationSection: "Destination",
      backupTo: "Back up to",
      notSelected: "Not selected",
      connected: (free) => `Connected${free ? ` · ${free} available` : ""}`,
      disconnectedHint: "Not connected · Will wait for it when a card is inserted",
      folderNaming: "Folder structure",
      customTemplateAria: "Custom folder template",
      insertVarAria: "Insert variable",
      templateHelp: "Separate folder levels with /. Mix variables with text, e.g. {date} {camera}",
      backupProxies: "Include proxy files",
      backupProxiesSub: "Low-bitrate previews (DJI .LRF, GoPro/Insta360 .LRV, Sony SUB) that can be regenerated from originals",
      afterBackupSection: "After Copy",
      verifyEach: "Verify every file after copying",
      verifyEachSub: "Read back from the SSD to confirm each file matches the card",
      paranoidVerify: "Also re-read the source card",
      paranoidVerifySub: "Paranoid mode: re-reads originals on the card (roughly doubles total time)",
      autoEject: "Eject card after verification",
      autoEjectSub: "Never ejects if any error occurs",
      displaySection: "Display",
      popoverDensity: "Popover detail",
    },
    general: {
      languageSection: "Language",
      languageLabel: "Display language",
      languageSub: "Applies to windows, menu bar, and notifications",
      startupSection: "Startup",
      launchAtLogin: "Open Offload at login",
      launchAtLoginSub: isWindows
        ? "Stay in the system tray and back up cards automatically"
        : "Stay in the menu bar and back up cards automatically",
      onboardingLabel: "Welcome guide",
      showOnboarding: "View Again…",
      updatesSection: "Updates",
      autoCheckUpdates: "Check for updates automatically",
      autoCheckUpdatesSub: "Silently check on launch and in the background, and notify in-app when a release is available",
      tipsSection: "Tip",
      photosTipTitle: isWindows
        ? "Stop Windows AutoPlay from popping up"
        : "Stop Photos from opening when a card is inserted",
      photosTipBody: isWindows
        ? "Open Settings › Bluetooth & devices › AutoPlay, and set Removable drive and Memory card to \"Take no action\"."
        : "Open Image Capture, select your card, and set \"Connecting this camera opens\" to \"No application\".",
    },
    notifications: {
      onStart: "When backup starts",
      onStartPreview: "Backing up \"EOS_DIGITAL\": 312 new files, 48.2 GB",
      onStartAria: "Notify when backup starts",
      onFinish: "When finished, stopped, or waiting",
      onFinishPreview: "312 files backed up and verified. Card ejected.",
      onFinishAria: "Notify when finished or stopped",
      systemHint: isWindows
        ? "Customize notification style and sound in Settings › System › Notifications › Offload."
        : "Customize notification style and sound in System Settings › Notifications › Offload.",
    },
    about: {
      tagline: "Insert a camera card to back it up to your SSD automatically. Read-only on the card, never ejected before verification.",
      recentSection: "Recent Backups",
      noHistory: "No backups yet",
      jobSummary: (when, copied, skipped, bytes) =>
        `${when} · ${copied} new${skipped ? `, ${skipped} skipped` : ""}${bytes ? ` · ${bytes}` : ""}`,
      status: {
        done: "Done",
        no_new_files: "No new",
        failed: "Failed",
        running: "Running",
        waiting: "Waiting",
        interrupted: "Interrupted",
      },
      manifestSection: "Incremental Index",
      filesRecorded: (n) => `${n} ${n === 1 ? "file" : "files"} recorded`,
      updateSection: "Software Update",
      updateCurrentVersion: (version) => `Current version v${version}`,
      updateChecking: "Checking for updates…",
      updateUpToDate: "You’re up to date",
      updateAvailable: (version) => `Version v${version} is available`,
      updateDownloading: (downloaded, total, pct) =>
        total && pct != null ? `Downloading update (${downloaded} / ${total} · ${pct}%)` : `Downloading update (${downloaded})`,
      updateInstalling: "Installing update and restarting Offload…",
      updateLastChecked: (when) => `Last checked: ${when}`,
      updateCheckBtn: "Check for Updates",
      updateCheckingBtn: "Checking…",
      updateInstallBtn: "Download & Update",
      updateRetryBtn: "Retry",
      updateBackupBusy: "A card backup is in progress — wait until it finishes before updating",
      updateNotesTitle: "Release Notes",
    },
    layouts: {
      date: "Year / Month / Day",
      camera: "Camera / Year / Month / Day",
      card: "Card / Year / Month / Day",
      date_camera: "Year / Month / Day / Camera",
      date_card: "Year / Month / Day / Card",
      custom: "Custom…",
    },
    densities: {
      compact: "Compact",
      standard: "Standard",
      detailed: "Detailed",
    },
  },
  onboarding: {
    stepOf: (step, total) => `Step ${step} of ${total}`,
    languageAria: "Language",
    step1Title: "Insert a card, back up automatically",
    step1Body: isWindows
      ? "Offload waits quietly in your system tray. Insert a camera card to copy, verify every file, and eject automatically."
      : "Offload waits quietly in your menu bar. Insert a camera card to copy, verify every file, and eject automatically.",
    step2Title: "Choose backup destination",
    step2Body: "Backups will be saved to the Cards folder on this SSD. You can change this anytime in Settings.",
    targetGroupAria: "Backup destination",
    volumeFree: (total, free) => `${total} · ${free} available`,
    picked: "Selected",
    noExternalDrives: "No external drives found",
    noExternalDrivesSub: "Connect an SSD and it will appear here automatically",
    customFolder: "Custom folder",
    chooseOtherFolder: "Choose Another Folder…",
    step3Title: "Allow access to removable volumes",
    step3Body: "Click \"Allow\" in the system prompt so Offload can read your camera cards and write to your SSD.",
    localOnlyTitle: "Files stay strictly local",
    localOnlyBody: "Nothing is ever uploaded, and Offload never reads anything outside your cards.",
    photosTip: "Tip: In Image Capture, set \"Connecting this camera opens\" to \"No application\" so Photos won't claim your card.",
    allowAndStart: "Allow & Get Started",
    startUsing: "Get Started",
  },
  layout: {
    untitled: "Untitled",
    vars: {
      year: { label: "Year", hint: "{year}, e.g. 2026" },
      month: { label: "Month", hint: "{month}, e.g. 10" },
      day: { label: "Day", hint: "{day}, e.g. 20" },
      date: { label: "Date", hint: "{date}, e.g. 2026-10-20" },
      camera: { label: "Camera", hint: "{camera}, camera model from photo EXIF" },
      card: { label: "Card", hint: "{card}, memory card volume name" },
    },
    errUnclosed: "Unclosed \"{\"",
    errStrayClose: "Unexpected \"}\"",
    errUnknownVar: (name, available) => `Unknown variable {${name}}. Available: ${available}`,
  },
};

const DICT: Record<Locale, Messages> = { zh, ja, en };

export function messages(locale: Locale): Messages {
  return DICT[locale];
}
