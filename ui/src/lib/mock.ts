// 仅开发模式：在普通浏览器里预览界面（pnpm dev 后打开 http://localhost:1420/?state=copying#/popover）。
// 模拟 Tauri 的 IPC，状态可选 idle | scanning | copying | checking | syncing | paused | done | nonew | nospace | verify | removed | waiting | notarget
import {
  isWindows,
  type CloudAccountStatus,
  type CloudProviderId,
  type CloudSnapshot,
  type Config,
  type JobRow,
  type Language,
  type Locale,
  type MultiCloudSnapshot,
  type Snapshot,
  type TargetStatus,
  type UpdateSnapshot,
  type VolumeInfo,
} from "./api";
import { detectBrowserLocale, parseLocaleTag } from "./i18n";

type Cb = (e: { event: string; id: number; payload: unknown }) => void;

export function installMock() {
  const params = new URLSearchParams(location.search);
  const scenario = params.get("state") ?? "copying";
  const langParam = params.get("lang");
  const initialLang: Language = langParam === "auto" ? "auto" : (parseLocaleTag(langParam) ?? "auto");
  const systemLocale: Locale = parseLocaleTag(langParam) ?? detectBrowserLocale();
  const callbacks = new Map<number, Cb>();
  const listeners = new Map<string, number[]>();
  let nextId = 1;

  const now = Math.floor(Date.now() / 1000);
  const GB = 1e9;
  let config: Config = {
    target_path: scenario === "notarget" ? null : "/Volumes/Photos SSD/Cards",
    target_volume_uuid: "8D1E0066",
    auto_eject: true,
    verify: true,
    paranoid_verify: false,
    launch_at_login: false,
    folder_layout: "date",
    folder_template: "{year}/{month}/{day}",
    backup_proxies: false,
    popover_density: (params.get("density") as Config["popover_density"]) ?? "standard",
    notify_start: true,
    notify_finish: true,
    onboarded: true,
    language: initialLang,
    auto_check_updates: true,
    skipped_update_version: null,
    gdrive: {
      enabled: params.get("cloud") === "uploading",
      root_folder_name: "Offload",
      root_folder_id: null,
      filter: "photos_only",
      upload_concurrency: 3,
      client_id: null,
      client_secret: null,
      account_email: params.get("cloud") === "uploading" ? "photographer@gmail.com" : null,
      account_name: params.get("cloud") === "uploading" ? "Demo User" : null,
    },
    cloud: {
      schedule: {
        enabled: false,
        time_window_enabled: true,
        start_minute: 23 * 60,
        end_minute: 7 * 60,
        only_when_system_idle: false,
        idle_minutes: 10,
        pause_during_card_backup: true,
      },
      webdav: {
        enabled: false,
        preset: "open_list",
        endpoint_url: "",
        username: "",
        password: null,
        bearer_token: null,
        root_path: "Offload",
        filter: "photos_only",
      },
      s3: {
        enabled: false,
        preset: "cloudflare_r2",
        endpoint: "",
        region: "auto",
        bucket: "",
        prefix: "Offload",
        access_key_id: "",
        secret_access_key: null,
        path_style: true,
        filter: "photos_only",
      },
      onedrive: {
        enabled: false,
        use_app_folder: true,
        root_folder: "Offload",
        filter: "photos_only",
        client_id: null,
        tenant: "common",
        account_email: null,
        account_name: null,
      },
      baidu_pan: {
        enabled: false,
        app_name: "Offload",
        root_folder: "",
        filter: "photos_only",
        client_id: null,
        client_secret: null,
        account_name: null,
        vip_type: null,
      },
      aliyun_drive: {
        enabled: false,
        drive_space: "backup",
        root_folder: "Offload",
        drive_id: null,
        root_folder_id: null,
        filter: "photos_only",
        client_id: null,
        client_secret: null,
        account_name: null,
      },
      dropbox: {
        enabled: false,
        root_folder: "Offload",
        filter: "photos_only",
        client_id: null,
        client_secret: null,
        account_email: null,
        account_name: null,
      },
    },
  };

  const ALL_PROVIDERS: CloudProviderId[] = [
    "google_drive",
    "webdav",
    "s3",
    "onedrive",
    "baidu_pan",
    "aliyun_drive",
    "dropbox",
  ];
  let cloudConnected = params.get("cloud") === "uploading";
  const connectedMap: Record<CloudProviderId, boolean> = {
    google_drive: cloudConnected,
    webdav: false,
    s3: false,
    onedrive: false,
    baidu_pan: false,
    aliyun_drive: false,
    dropbox: false,
  };
  let cloudSnap: CloudSnapshot = {
    provider: "google_drive",
    state: cloudConnected ? "uploading" : "disabled",
    enabled: cloudConnected,
    connected: cloudConnected,
    paused: false,
    account_email: config.gdrive.account_email,
    account_name: config.gdrive.account_name,
    current_file: cloudConnected ? "IMG_4821.JPG" : null,
    active_uploads: cloudConnected ? 3 : 0,
    file_bytes_done: cloudConnected ? 4.2e6 : 0,
    file_bytes_total: cloudConnected ? 8.5e6 : 0,
    pending_count: cloudConnected ? 12 : 0,
    done_count: cloudConnected ? 48 : 0,
    failed_count: 0,
    pending_bytes: cloudConnected ? 96e6 : 0,
    speed_bps: cloudConnected ? 3.2e6 : 0,
    last_error: null,
  };

  function buildMultiCloud(): MultiCloudSnapshot {
    const providers: CloudSnapshot[] = ALL_PROVIDERS.map((p) =>
      p === "google_drive"
        ? cloudSnap
        : {
            provider: p,
            state: connectedMap[p] ? "idle" : "disabled",
            enabled: connectedMap[p],
            connected: connectedMap[p],
            paused: false,
            account_email: null,
            account_name: connectedMap[p] ? `Demo ${p}` : null,
            current_file: null,
            file_bytes_done: 0,
            file_bytes_total: 0,
            pending_count: 0,
            done_count: 0,
            failed_count: 0,
            pending_bytes: 0,
            speed_bps: 0,
            last_error: null,
          },
    );
    const active = providers.filter((x) => x.state === "uploading" && !x.paused);
    return {
      providers,
      any_enabled: providers.some((x) => x.enabled),
      active_count: active.length,
      total_pending: providers.reduce((a, b) => a + (b.enabled ? b.pending_count : 0), 0),
      total_done: providers.reduce((a, b) => a + (b.enabled ? b.done_count : 0), 0),
      total_failed: providers.reduce((a, b) => a + (b.enabled ? b.failed_count : 0), 0),
      total_speed_bps: active.reduce((a, b) => a + b.speed_bps, 0),
    };
  }

  function mockStatusOf(provider: CloudProviderId): CloudAccountStatus {
    if (provider === "google_drive") {
      return {
        provider,
        auth_kind: "oauth2",
        connected: connectedMap.google_drive,
        has_builtin_credentials: false,
        has_credentials: !!config.gdrive.client_id,
        scope: "https://www.googleapis.com/auth/drive.file",
        email: config.gdrive.account_email,
        display_name: config.gdrive.account_name,
        quota_limit: connectedMap.google_drive ? 15e9 : null,
        quota_usage: connectedMap.google_drive ? 4.2e9 : null,
      };
    }
    const isCreds = provider === "webdav" || provider === "s3";
    return {
      provider,
      auth_kind: isCreds ? "credentials" : "oauth2",
      connected: connectedMap[provider],
      has_builtin_credentials: false,
      has_credentials:
        provider === "webdav"
          ? !!config.cloud.webdav.endpoint_url
          : provider === "s3"
            ? !!(config.cloud.s3.endpoint && config.cloud.s3.bucket && config.cloud.s3.access_key_id)
            : true,
      scope: provider,
      email: null,
      display_name: connectedMap[provider] ? `Demo ${provider}` : null,
      quota_limit: null,
      quota_usage: null,
    };
  }

  const updateParam = params.get("update");
  let updateSnap: UpdateSnapshot = {
    phase:
      updateParam === "available"
        ? "available"
        : updateParam === "downloading"
          ? "downloading"
          : updateParam === "up_to_date"
            ? "up_to_date"
            : updateParam === "error"
              ? "error"
              : "idle",
    current_version: "0.4.0",
    available_version: updateParam === "available" || updateParam === "downloading" ? "0.4.0" : null,
    notes:
      updateParam === "available" || updateParam === "downloading"
        ? "- Added in-app auto-updater\n- Improved card ejection reliability"
        : null,
    pub_date: updateParam === "available" || updateParam === "downloading" ? now - 7200 : null,
    downloaded_bytes: updateParam === "downloading" ? 7.4e6 : 0,
    total_bytes: updateParam === "downloading" ? 18.2e6 : null,
    error: updateParam === "error" ? "Could not reach update server" : null,
    last_checked_at: updateParam ? now - 120 : null,
  };

  const base: Snapshot = {
    state: "idle",
    paused: false,
    card_name: "EOS_R5",
    card_capacity: 128 * GB,
    target_name: "Photos SSD",
    dest_dir: "/Volumes/Photos SSD/Cards/2026/10/20",
    current_file: "IMG_4821.CR3",
    file_stage: "copying",
    file_bytes_done: 18e6,
    file_bytes_total: 45e6,
    files_done: 212,
    files_total: 312,
    files_skipped: 0,
    bytes_done: 48.2 * GB,
    bytes_total: 71.0 * GB,
    speed_bps: 236e6,
    avg_speed_bps: 236e6,
    eta_secs: 98,
    elapsed_secs: 302,
    started_at: now - 302,
    finished_at: null,
    verified_ok: false,
    ejected: false,
    eject_error: null,
    fail: null,
    last_error: null,
    queued: 0,
  };

  const scenarios: Record<string, Partial<Snapshot>> = {
    idle: { state: "idle", card_name: null },
    scanning: { state: "scanning" },
    copying: { state: "copying" },
    checking: { state: "copying", current_file: "C0070.MP4", file_stage: "verifying", file_bytes_done: 5.1 * GB, file_bytes_total: 8.05 * GB, speed_bps: 0 },
    syncing: { state: "copying", current_file: "C0070.MP4", file_stage: "syncing", file_bytes_done: 0, file_bytes_total: 8.05 * GB, speed_bps: 0 },
    paused: { state: "copying", paused: true },
    done: { state: "done", files_done: 312, bytes_done: 71 * GB, finished_at: now, ejected: true, verified_ok: true },
    nonew: { state: "done", files_total: 0, files_done: 0, files_skipped: 312, ejected: true, finished_at: now },
    nospace: {
      state: "failed",
      files_done: 140,
      fail: { kind: "no_space", need_bytes: 12.4 * GB, available_bytes: 18.6 * GB, pending_bytes: 31 * GB },
    },
    verify: { state: "failed", files_done: 310, fail: { kind: "verify_failed", count: 2, first: "IMG_4833.CR3" } },
    removed: { state: "failed", files_done: 58, fail: { kind: "card_removed" } },
    waiting: { state: "waiting_for_target", files_done: 0 },
    notarget: { state: "idle", card_name: null },
  };
  let snap: Snapshot = { ...base, ...(scenarios[scenario] ?? {}) };

  const volumes: VolumeInfo[] = [
    { mount_point: "/Volumes/Photos SSD", name: "Photos SSD", uuid: "8D1E0066", bsd: "disk4s1", total_bytes: 2e12, free_bytes: 1.4e12, is_card: false, is_root: false },
    { mount_point: "/Volumes/Samsung T7", name: "Samsung T7", uuid: "AA", bsd: "disk5s1", total_bytes: 1e12, free_bytes: 212e9, is_card: false, is_root: false },
  ];
  const mockNoSpaceErr =
    systemLocale === "ja"
      ? "保存先ドライブの空き容量が不足しています（あと 12.4 GB 必要）"
      : systemLocale === "en"
        ? "Not enough space on destination (12.4 GB more needed)"
        : "目标盘空间不足（还需 12.4 GB）";
  const jobs: JobRow[] = [
    { id: 3, volume_uuid: "x", card_name: "EOS_R5", started_at: now - 3600, finished_at: now - 3300, status: "done", copied: 312, skipped: 0, bytes: 71e9, error: null, dest_dir: null },
    { id: 2, volume_uuid: "y", card_name: "A7IV", started_at: now - 90000, finished_at: now - 89000, status: "failed", copied: 140, skipped: 0, bytes: 31e9, error: mockNoSpaceErr, dest_dir: null },
    { id: 1, volume_uuid: "x", card_name: "EOS_R5", started_at: now - 200000, finished_at: now - 199000, status: "no_new_files", copied: 0, skipped: 280, bytes: 0, error: null, dest_dir: null },
  ];

  function emit(event: string, payload: unknown) {
    for (const id of listeners.get(event) ?? []) callbacks.get(id)?.({ event, id, payload });
  }

  // 备份中：模拟进度推进
  setInterval(() => {
    if (snap.state === "copying" && !snap.paused && snap.file_stage === "verifying") {
      // 回读校验：只推进单文件进度，总进度不动
      snap = { ...snap, file_bytes_done: Math.min(snap.file_bytes_total, snap.file_bytes_done + 400e6 * 0.5) };
      emit("backup-progress", snap);
    } else if (snap.state === "copying" && !snap.paused && snap.file_stage !== "syncing") {
      const step = 236e6 * 0.5;
      snap = {
        ...snap,
        bytes_done: Math.min(snap.bytes_total, snap.bytes_done + step),
        files_done: Math.min(snap.files_total, snap.files_done + 1),
        eta_secs: Math.max(0, Math.round((snap.bytes_total - snap.bytes_done) / 236e6)),
        speed_bps: 220e6 + Math.round(Math.random() * 30e6),
      };
      emit("backup-progress", snap);
    }
  }, 500);

  const target = (): TargetStatus => ({
    configured: !!config.target_path,
    connected: scenario !== "waiting" && !!config.target_path,
    path: config.target_path,
    name: config.target_path ? "Photos SSD" : null,
    free_bytes: 1.4e12,
    total_bytes: 2e12,
  });

  const handlers: Record<string, (args: Record<string, unknown>) => unknown> = {
    get_state: () => snap,
    get_settings: () => config,
    get_system_locale: () => systemLocale,
    set_settings: (a) => {
      config = a.cfg as Config;
      emit("settings-changed", config);
      return config;
    },
    target_status: target,
    list_volumes: () => volumes,
    pick_target_folder: () => null,
    use_volume: (a) => (config = { ...config, target_path: `${a.mount}/Cards` }),
    pause: () => emit("backup-progress", (snap = { ...snap, paused: true })),
    resume: () => emit("backup-progress", (snap = { ...snap, paused: false })),
    retry: () => emit("backup-progress", (snap = { ...base, state: "copying" })),
    dismiss: () => emit("backup-progress", (snap = { ...base, state: "idle", card_name: null })),
    recent_jobs: () => jobs,
    app_info: () => ({
      version: "0.4.0",
      platform: isWindows ? "windows" : "macos",
      manifest_path: isWindows
        ? "C:\\Users\\demo\\AppData\\Local\\Offload\\manifest.db"
        : "~/Library/Application Support/Offload/manifest.db",
      files_recorded: 1284,
    }),
    complete_onboarding: () => config,
    get_cloud_state: () => cloudSnap,
    get_multi_cloud_state: () => buildMultiCloud(),
    cloud_statuses: () => ALL_PROVIDERS.map(mockStatusOf),
    cloud_provider_status: (a) => mockStatusOf(a.provider as CloudProviderId),
    cloud_connect: (a) => {
      const p = a.provider as CloudProviderId;
      connectedMap[p] = true;
      if (p === "google_drive") {
        cloudConnected = true;
        config = {
          ...config,
          gdrive: { ...config.gdrive, enabled: true, account_email: "photographer@gmail.com", account_name: "Demo User" },
        };
        cloudSnap = { ...cloudSnap, state: "idle", enabled: true, connected: true, account_email: "photographer@gmail.com", account_name: "Demo User" };
      } else {
        config = {
          ...config,
          cloud: {
            ...config.cloud,
            [p]: { ...config.cloud[p], enabled: true },
          },
        };
      }
      emit("settings-changed", config);
      emit("cloud-progress", cloudSnap);
      emit("multi-cloud-progress", buildMultiCloud());
      return { config, status: mockStatusOf(p) };
    },
    cloud_disconnect: (a) => {
      const p = a.provider as CloudProviderId;
      connectedMap[p] = false;
      if (p === "google_drive") {
        cloudConnected = false;
        config = {
          ...config,
          gdrive: { ...config.gdrive, enabled: false, account_email: null, account_name: null, root_folder_id: null },
        };
        cloudSnap = { ...cloudSnap, state: "disabled", enabled: false, connected: false, account_email: null, account_name: null };
      } else {
        config = {
          ...config,
          cloud: {
            ...config.cloud,
            [p]: { ...config.cloud[p], enabled: false },
          },
        };
      }
      emit("settings-changed", config);
      emit("cloud-progress", cloudSnap);
      emit("multi-cloud-progress", buildMultiCloud());
      return config;
    },
    gdrive_status: () => mockStatusOf("google_drive"),
    gdrive_connect: () => handlers.cloud_connect({ provider: "google_drive" }),
    gdrive_disconnect: () => handlers.cloud_disconnect({ provider: "google_drive" }),
    gdrive_import_credentials: () => null,
    cloud_pause: () => {
      cloudSnap = { ...cloudSnap, paused: true, state: "paused" };
      emit("cloud-progress", cloudSnap);
      emit("multi-cloud-progress", buildMultiCloud());
    },
    cloud_resume: () => {
      cloudSnap = { ...cloudSnap, paused: false, state: cloudSnap.pending_count > 0 ? "uploading" : "idle" };
      emit("cloud-progress", cloudSnap);
      emit("multi-cloud-progress", buildMultiCloud());
    },
    cloud_retry: () => {
      cloudSnap = { ...cloudSnap, failed_count: 0, state: "idle", last_error: null };
      emit("cloud-progress", cloudSnap);
      emit("multi-cloud-progress", buildMultiCloud());
    },
    cloud_scan_local: () => {
      cloudSnap = { ...cloudSnap, pending_count: cloudSnap.pending_count + 5, state: "uploading" };
      emit("cloud-progress", cloudSnap);
      emit("multi-cloud-progress", buildMultiCloud());
    },
    cloud_upload_now: () => {
      cloudSnap = { ...cloudSnap, paused: false, state: cloudSnap.pending_count > 0 ? "uploading" : "idle" };
      emit("cloud-progress", cloudSnap);
      emit("multi-cloud-progress", buildMultiCloud());
    },
    recent_cloud_uploads: () => [],
    get_update_state: () => updateSnap,
    check_for_updates: () => {
      updateSnap = {
        ...updateSnap,
        phase: "available",
        available_version: "0.4.0",
        notes: "- Added in-app auto-updater\n- Improved card ejection reliability",
        pub_date: now - 3600,
        downloaded_bytes: 0,
        total_bytes: null,
        error: null,
        last_checked_at: Math.floor(Date.now() / 1000),
      };
      emit("update-state", updateSnap);
      return updateSnap;
    },
    install_update: () => {
      updateSnap = { ...updateSnap, phase: "downloading", downloaded_bytes: 8.4e6, total_bytes: 18.2e6, error: null };
      emit("update-state", updateSnap);
      setTimeout(() => {
        updateSnap = { ...updateSnap, phase: "installing", downloaded_bytes: 18.2e6, total_bytes: 18.2e6 };
        emit("update-state", updateSnap);
      }, 900);
    },
    skip_update_version: (a) => {
      config = { ...config, skipped_update_version: String(a.version ?? "") || null };
      emit("settings-changed", config);
      return config;
    },
    "plugin:event|listen": (a) => {
      const ev = a.event as string;
      listeners.set(ev, [...(listeners.get(ev) ?? []), a.handler as number]);
      return a.handler;
    },
    "plugin:event|unlisten": () => null,
  };

  (window as unknown as { __TAURI_INTERNALS__: unknown }).__TAURI_INTERNALS__ = {
    invoke: async (cmd: string, args: Record<string, unknown> = {}) => {
      const h = handlers[cmd];
      return h ? h(args) : null;
    },
    transformCallback: (cb: Cb) => {
      const id = nextId++;
      callbacks.set(id, cb);
      return id;
    },
    unregisterCallback: (id: number) => callbacks.delete(id),
    metadata: { currentWindow: { label: location.hash.replace(/^#\/?/, "") || "popover" }, currentWebview: { label: "main" } },
  };
  (window as unknown as { __TAURI_EVENT_PLUGIN_INTERNALS__: unknown }).__TAURI_EVENT_PLUGIN_INTERNALS__ = {
    unregisterListener: () => {},
  };

  // 预览弹窗时给一个桌面底色，模拟菜单栏下的效果
  if ((location.hash.replace(/^#\/?/, "") || "popover") === "popover") {
    document.documentElement.style.background = "var(--s3)";
    document.body.style.cssText = "background: var(--s3); padding: 40px; overflow: auto";
  }
}
