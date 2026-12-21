// 与 Rust 侧对应的类型与命令封装。状态以 Rust 为唯一可信源。
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

export type JobState =
  | "idle"
  | "detected"
  | "scanning"
  | "copying"
  | "verifying"
  | "ejecting"
  | "done"
  | "failed"
  | "waiting_for_target";

/** 单个文件内部的阶段：大文件写完后的刷盘与回读校验可能持续几十秒 */
export type FileStage = "copying" | "syncing" | "verifying" | "verifying_source";

export type FailReason =
  | { kind: "no_target" }
  | { kind: "no_space"; need_bytes: number; available_bytes: number; pending_bytes: number }
  | { kind: "card_removed" }
  | { kind: "target_lost" }
  | { kind: "verify_failed"; count: number; first: string }
  | { kind: "io"; message: string };

export interface Snapshot {
  state: JobState;
  paused: boolean;
  card_name: string | null;
  card_capacity: number;
  target_name: string | null;
  dest_dir: string | null;
  current_file: string | null;
  file_stage: FileStage | null;
  file_bytes_done: number;
  file_bytes_total: number;
  files_done: number;
  files_total: number;
  files_skipped: number;
  bytes_done: number;
  bytes_total: number;
  speed_bps: number;
  avg_speed_bps: number;
  eta_secs: number | null;
  elapsed_secs: number;
  started_at: number | null;
  finished_at: number | null;
  verified_ok: boolean;
  ejected: boolean;
  eject_error: string | null;
  fail: FailReason | null;
  last_error: string | null;
  queued: number;
}

export type FolderLayout = "date" | "camera" | "card" | "date_camera" | "date_card" | "custom";
export type PopoverDensity = "compact" | "standard" | "detailed";
export type Locale = "zh" | "ja" | "en";
export type Language = "auto" | Locale;
export type CloudUploadFilter = "photos_only" | "photos_and_raw" | "all_media";
export type CloudProviderId =
  | "google_drive"
  | "webdav"
  | "s3"
  | "onedrive"
  | "baidu_pan"
  | "aliyun_drive"
  | "dropbox";
export type AuthKind = "oauth2" | "credentials";
export type WebDavPreset = "custom" | "open_list" | "synology" | "fn_os" | "z_space" | "ugreen" | "jianguoyun" | "nextcloud";
export type S3Preset = "cloudflare_r2" | "backblaze_b2" | "aliyun_oss" | "tencent_cos" | "qiniu" | "aws_s3" | "minio" | "custom";
export type AliyunDriveSpace = "backup" | "resource";

export interface GoogleDriveConfig {
  enabled: boolean;
  root_folder_name: string;
  root_folder_id: string | null;
  filter: CloudUploadFilter;
  upload_concurrency: number;
  client_id: string | null;
  client_secret: string | null;
  account_email: string | null;
  account_name: string | null;
}

export interface WebDavConfig {
  enabled: boolean;
  preset: WebDavPreset;
  endpoint_url: string;
  username: string;
  password: string | null;
  bearer_token: string | null;
  root_path: string;
  filter: CloudUploadFilter;
}

export interface S3Config {
  enabled: boolean;
  preset: S3Preset;
  endpoint: string;
  region: string;
  bucket: string;
  prefix: string;
  access_key_id: string;
  secret_access_key: string | null;
  path_style: boolean;
  filter: CloudUploadFilter;
}

export interface OneDriveConfig {
  enabled: boolean;
  use_app_folder: boolean;
  root_folder: string;
  filter: CloudUploadFilter;
  client_id: string | null;
  tenant: string;
  account_email: string | null;
  account_name: string | null;
}

export interface BaiduPanConfig {
  enabled: boolean;
  app_name: string;
  root_folder: string;
  filter: CloudUploadFilter;
  client_id: string | null;
  client_secret: string | null;
  account_name: string | null;
  vip_type: number | null;
}

export interface AliyunDriveConfig {
  enabled: boolean;
  drive_space: AliyunDriveSpace;
  root_folder: string;
  drive_id: string | null;
  root_folder_id: string | null;
  filter: CloudUploadFilter;
  client_id: string | null;
  client_secret: string | null;
  account_name: string | null;
}

export interface DropboxConfig {
  enabled: boolean;
  root_folder: string;
  filter: CloudUploadFilter;
  client_id: string | null;
  client_secret: string | null;
  account_email: string | null;
  account_name: string | null;
}

export interface CloudScheduleConfig {
  enabled: boolean;
  time_window_enabled: boolean;
  /** 距当日 00:00 的分钟数（0..=1439），默认 1380 (23:00) */
  start_minute: number;
  /** 距当日 00:00 的分钟数（0..=1439），默认 420 (07:00) */
  end_minute: number;
  only_when_system_idle: boolean;
  idle_minutes: number;
  pause_during_card_backup: boolean;
}

export interface CloudProvidersConfig {
  schedule: CloudScheduleConfig;
  webdav: WebDavConfig;
  s3: S3Config;
  onedrive: OneDriveConfig;
  baidu_pan: BaiduPanConfig;
  aliyun_drive: AliyunDriveConfig;
  dropbox: DropboxConfig;
}

export interface Config {
  target_path: string | null;
  target_volume_uuid: string | null;
  target_rel_path?: string | null;
  auto_eject: boolean;
  verify: boolean;
  paranoid_verify: boolean;
  launch_at_login: boolean;
  folder_layout: FolderLayout;
  /** 自定义归档模板，仅在 folder_layout 为 custom 时生效 */
  folder_template: string;
  backup_proxies: boolean;
  popover_density: PopoverDensity;
  notify_start: boolean;
  notify_finish: boolean;
  onboarded: boolean;
  language: Language;
  auto_check_updates: boolean;
  skipped_update_version: string | null;
  gdrive: GoogleDriveConfig;
  cloud: CloudProvidersConfig;
}

export type CloudState =
  | "disabled"
  | "idle"
  | "uploading"
  | "paused"
  | "waiting_schedule"
  | "waiting_local"
  | "auth_required"
  | "error";

export interface CloudSnapshot {
  provider?: CloudProviderId;
  state: CloudState;
  enabled: boolean;
  connected: boolean;
  paused: boolean;
  account_email: string | null;
  account_name: string | null;
  current_file: string | null;
  active_uploads?: number;
  file_bytes_done: number;
  file_bytes_total: number;
  pending_count: number;
  done_count: number;
  failed_count: number;
  pending_bytes: number;
  speed_bps: number;
  last_error: string | null;
}

export interface MultiCloudSnapshot {
  providers: CloudSnapshot[];
  any_enabled: boolean;
  active_count: number;
  total_pending: number;
  total_done: number;
  total_failed: number;
  total_speed_bps: number;
}

export interface CloudAccountStatus {
  provider: CloudProviderId;
  auth_kind: AuthKind;
  connected: boolean;
  has_builtin_credentials: boolean;
  has_credentials: boolean;
  scope: string;
  email: string | null;
  display_name: string | null;
  quota_limit: number | null;
  quota_usage: number | null;
}

export interface CloudConnectResult {
  config: Config;
  status: CloudAccountStatus;
}

export interface CloudUploadRow {
  id: number;
  provider: string;
  local_path: string;
  remote_path: string;
  size: number;
  status: string;
  remote_id: string | null;
  remote_md5: string | null;
  error: string | null;
  attempts: number;
  created_at: number;
  updated_at: number;
}

export interface TargetStatus {
  configured: boolean;
  connected: boolean;
  path: string | null;
  name: string | null;
  free_bytes: number | null;
  total_bytes: number | null;
}

export interface VolumeInfo {
  mount_point: string;
  name: string;
  uuid: string | null;
  bsd: string | null;
  total_bytes: number;
  free_bytes: number;
  is_card: boolean;
  is_root: boolean;
}

export interface JobRow {
  id: number;
  volume_uuid: string;
  card_name: string | null;
  started_at: number;
  finished_at: number | null;
  status: string;
  copied: number;
  skipped: number;
  bytes: number;
  error: string | null;
  dest_dir: string | null;
}

export interface AppInfo {
  version: string;
  platform: string;
  manifest_path: string;
  files_recorded: number;
}

export type UpdatePhase =
  | "idle"
  | "checking"
  | "up_to_date"
  | "available"
  | "downloading"
  | "installing"
  | "error";

export interface UpdateSnapshot {
  phase: UpdatePhase;
  current_version: string;
  available_version: string | null;
  notes: string | null;
  pub_date: number | null;
  downloaded_bytes: number;
  total_bytes: number | null;
  error: string | null;
  last_checked_at: number | null;
}

/** 当前是否运行在 Windows（开发浏览器预览支持 ?platform=windows 覆盖） */
export const isWindows: boolean = (() => {
  if (typeof window === "undefined") return false;
  const override = new URLSearchParams(window.location.search).get("platform");
  if (override === "windows") return true;
  if (override === "macos") return false;
  return /Windows/i.test(navigator.userAgent);
})();

export const api = {
  getState: () => invoke<Snapshot>("get_state"),
  getSettings: () => invoke<Config>("get_settings"),
  getSystemLocale: () => invoke<Locale>("get_system_locale"),
  setSettings: (cfg: Config) => invoke<Config>("set_settings", { cfg }),
  targetStatus: () => invoke<TargetStatus>("target_status"),
  listVolumes: () => invoke<VolumeInfo[]>("list_volumes"),
  pickTargetFolder: () => invoke<Config | null>("pick_target_folder"),
  useVolume: (mount: string) => invoke<Config>("use_volume", { mount }),
  pause: () => invoke<void>("pause"),
  resume: () => invoke<void>("resume"),
  retry: () => invoke<void>("retry"),
  dismiss: () => invoke<void>("dismiss"),
  revealDest: () => invoke<void>("reveal_dest"),
  openBackupDir: () => invoke<void>("open_backup_dir"),
  openSettings: (page?: string) => invoke<void>("open_settings", { page: page ?? null }),
  showOnboarding: () => invoke<void>("show_onboarding"),
  completeOnboarding: () => invoke<Config>("complete_onboarding"),
  recentJobs: (limit = 20) => invoke<JobRow[]>("recent_jobs", { limit }),
  fitPopover: (height: number) => invoke<void>("fit_popover", { height }),
  hidePopover: () => invoke<void>("hide_popover"),
  appInfo: () => invoke<AppInfo>("app_info"),
  quit: () => invoke<void>("quit"),
  getCloudState: () => invoke<CloudSnapshot>("get_cloud_state"),
  getMultiCloudState: () => invoke<MultiCloudSnapshot>("get_multi_cloud_state"),
  cloudStatuses: (fetchRemote = false) => invoke<CloudAccountStatus[]>("cloud_statuses", { fetchRemote }),
  cloudProviderStatus: (provider: CloudProviderId) => invoke<CloudAccountStatus>("cloud_provider_status", { provider }),
  cloudConnect: (provider: CloudProviderId) => invoke<CloudConnectResult>("cloud_connect", { provider }),
  cloudDisconnect: (provider: CloudProviderId) => invoke<Config>("cloud_disconnect", { provider }),
  gdriveStatus: () => invoke<CloudAccountStatus>("gdrive_status"),
  gdriveConnect: () => invoke<CloudConnectResult>("gdrive_connect"),
  gdriveDisconnect: () => invoke<Config>("gdrive_disconnect"),
  gdriveImportCredentials: () => invoke<Config | null>("gdrive_import_credentials"),
  cloudPause: (provider?: CloudProviderId) => invoke<void>("cloud_pause", { provider: provider ?? null }),
  cloudResume: (provider?: CloudProviderId) => invoke<void>("cloud_resume", { provider: provider ?? null }),
  cloudRetry: (provider?: CloudProviderId) => invoke<void>("cloud_retry", { provider: provider ?? null }),
  cloudScanLocal: (provider?: CloudProviderId) => invoke<void>("cloud_scan_local", { provider: provider ?? null }),
  cloudUploadNow: (provider?: CloudProviderId) => invoke<void>("cloud_upload_now", { provider: provider ?? null }),
  recentCloudUploads: (limit = 20, provider?: CloudProviderId) =>
    invoke<CloudUploadRow[]>("recent_cloud_uploads", { limit, provider: provider ?? null }),
  getUpdateState: () => invoke<UpdateSnapshot>("get_update_state"),
  checkForUpdates: () => invoke<UpdateSnapshot>("check_for_updates"),
  installUpdate: () => invoke<void>("install_update"),
  skipUpdateVersion: (version: string) => invoke<Config>("skip_update_version", { version }),
};

export function on<T>(event: string, cb: (payload: T) => void): Promise<UnlistenFn> {
  return listen<T>(event, (e) => cb(e.payload));
}

// —— 格式化 ——

/** 十进制单位，与访达一致：48.2 GB */
export function fmtBytes(n: number | null | undefined): string {
  if (n == null) return "—";
  const u = ["B", "KB", "MB", "GB", "TB"];
  let v = n;
  let i = 0;
  while (v >= 1000 && i < u.length - 1) {
    v /= 1000;
    i++;
  }
  return i === 0 ? `${n} B` : `${v.toFixed(1)} ${u[i]}`;
}

/** 速度拆成数字和单位，便于大号数字排版：236 / MB/s */
export function fmtSpeed(bps: number): { value: string; unit: string } {
  if (bps >= 1e9) return { value: (bps / 1e9).toFixed(2), unit: "GB/s" };
  if (bps >= 1e6) return { value: Math.round(bps / 1e6).toString(), unit: "MB/s" };
  if (bps >= 1e3) return { value: Math.round(bps / 1e3).toString(), unit: "KB/s" };
  return { value: bps.toString(), unit: "B/s" };
}

/** 按语言格式化时长：5 分 02 秒 / 5分02秒 / 5m 02s */
export function fmtDuration(secs: number, locale: Locale = "zh"): string {
  const s = Math.max(0, Math.round(secs));
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  const r = s % 60;
  const r2 = String(r).padStart(2, "0");
  if (locale === "ja") {
    if (h > 0) return `${h}時間${m}分`;
    if (m > 0) return `${m}分${r2}秒`;
    return `${r}秒`;
  }
  if (locale === "en") {
    if (h > 0) return `${h}h ${m}m`;
    if (m > 0) return `${m}m ${r2}s`;
    return `${r}s`;
  }
  if (h > 0) return `${h} 小时 ${m} 分`;
  if (m > 0) return `${m} 分 ${r2} 秒`;
  return `${r} 秒`;
}

const EN_MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/** 按语言格式化时间：今天 14:32 / 今日 14:32 / Today 14:32 */
export function fmtWhen(unix: number | null | undefined, locale: Locale = "zh"): string {
  if (!unix) return "—";
  const d = new Date(unix * 1000);
  const now = new Date();
  const hm = `${String(d.getHours()).padStart(2, "0")}:${String(d.getMinutes()).padStart(2, "0")}`;
  const day = (x: Date) => new Date(x.getFullYear(), x.getMonth(), x.getDate()).getTime();
  const diff = Math.round((day(now) - day(d)) / 86400000);
  if (locale === "ja") {
    if (diff === 0) return `今日 ${hm}`;
    if (diff === 1) return `昨日 ${hm}`;
    if (d.getFullYear() === now.getFullYear()) return `${d.getMonth() + 1}月${d.getDate()}日 ${hm}`;
    return `${d.getFullYear()}年${d.getMonth() + 1}月${d.getDate()}日`;
  }
  if (locale === "en") {
    if (diff === 0) return `Today ${hm}`;
    if (diff === 1) return `Yesterday ${hm}`;
    const mon = EN_MONTHS[d.getMonth()];
    if (d.getFullYear() === now.getFullYear()) return `${mon} ${d.getDate()}, ${hm}`;
    return `${mon} ${d.getDate()}, ${d.getFullYear()}`;
  }
  if (diff === 0) return `今天 ${hm}`;
  if (diff === 1) return `昨天 ${hm}`;
  if (d.getFullYear() === now.getFullYear()) return `${d.getMonth() + 1}月${d.getDate()}日 ${hm}`;
  return `${d.getFullYear()}年${d.getMonth() + 1}月${d.getDate()}日`;
}

/** 去掉路径末尾多余的分隔符（兼容 E:\ 和 /Volumes/SSD/） */
function normPath(p: string): string {
  return p.replace(/[\\/]+/g, "/").replace(/\/+$/, "");
}

/** 规范化判断 `path` 是否位于 `mount` 之下（兼容 Windows 盘符与大小写） */
export function isUnderMount(path: string | null | undefined, mount: string): boolean {
  if (!path) return false;
  const p = normPath(path);
  const m = normPath(mount);
  if (isWindows) {
    const pl = p.toLowerCase();
    const ml = m.toLowerCase();
    return pl === ml || pl.startsWith(ml + "/");
  }
  return p === m || p.startsWith(m + "/");
}

/** 判断 `path` 是否等于 `<mount>/<sub>`（兼容 Windows `E:\Cards` 与 macOS `/Volumes/SSD/Cards`） */
export function isMountSubpath(path: string | null | undefined, mount: string, sub: string): boolean {
  if (!path) return false;
  const expected = `${normPath(mount)}/${sub}`;
  const actual = normPath(path);
  return isWindows ? actual.toLowerCase() === expected.toLowerCase() : actual === expected;
}

/** /Volumes/Photos SSD/Cards/2026/10/20 → Photos SSD/Cards/2026/10/20；Windows 路径原样展示 */
export function shortPath(p: string | null | undefined): string {
  if (!p) return "—";
  return p.replace(/^\/Volumes\//, "");
}

export function percent(done: number, total: number): number {
  if (total <= 0) return 0;
  return Math.min(100, Math.floor((done * 100) / total));
}
