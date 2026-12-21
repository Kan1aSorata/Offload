<script lang="ts">
  import {
    api,
    fmtBytes,
    fmtSpeed,
    percent,
    type AliyunDriveConfig,
    type AliyunDriveSpace,
    type BaiduPanConfig,
    type CloudAccountStatus,
    type CloudProviderId,
    type CloudScheduleConfig,
    type CloudSnapshot,
    type CloudUploadFilter,
    type Config,
    type DropboxConfig,
    type GoogleDriveConfig,
    type Locale,
    type MultiCloudSnapshot,
    type OneDriveConfig,
    type S3Config,
    type S3Preset,
    type TargetStatus,
    type WebDavConfig,
    type WebDavPreset,
  } from "./api";
  import { messages } from "./i18n";
  import Icon from "./Icon.svelte";
  import Switch from "./Switch.svelte";

  interface Props {
    cfg: Config;
    locale: Locale;
    target: TargetStatus | null;
    multiCloud: MultiCloudSnapshot | null;
    statuses: Record<CloudProviderId, CloudAccountStatus>;
    onConfigChange: (next: Config) => void;
    onRefreshStatuses: () => Promise<void>;
    onError: (msg: string) => void;
  }

  let {
    cfg,
    locale,
    target,
    multiCloud,
    statuses,
    onConfigChange,
    onRefreshStatuses,
    onError,
  }: Props = $props();

  let m = $derived(messages(locale));
  let selected = $state<CloudProviderId>("google_drive");
  let connecting = $state(false);
  let showCustomOAuth = $state<Record<string, boolean>>({});
  let saveTimer: ReturnType<typeof setTimeout> | undefined;

  const PROVIDERS: { id: CloudProviderId; group: "protocol" | "official"; label: Record<Locale, string>; badge: Record<Locale, string> }[] = [
    { id: "webdav", group: "protocol", label: { zh: "WebDAV", ja: "WebDAV", en: "WebDAV" }, badge: { zh: "NAS / OpenList(夸克·115)", ja: "NAS / OpenList", en: "NAS / OpenList" } },
    { id: "s3", group: "protocol", label: { zh: "S3 对象存储", ja: "S3 互換ストレージ", en: "S3 Storage" }, badge: { zh: "R2 / B2 / OSS / COS", ja: "R2 / B2 / OSS / S3", en: "R2 / B2 / OSS / S3" } },
    { id: "google_drive", group: "official", label: { zh: "Google Drive", ja: "Google ドライブ", en: "Google Drive" }, badge: { zh: "drive.file 沙箱", ja: "drive.file 限定", en: "drive.file scope" } },
    { id: "onedrive", group: "official", label: { zh: "OneDrive", ja: "OneDrive", en: "OneDrive" }, badge: { zh: "Microsoft 365 / 1TB", ja: "Microsoft Graph", en: "Microsoft Graph" } },
    { id: "baidu_pan", group: "official", label: { zh: "百度网盘", ja: "Baidu Pan", en: "Baidu Pan" }, badge: { zh: "/apps/ 沙箱 · 秒传", ja: "/apps/ サンドボックス", en: "/apps/ sandbox" } },
    { id: "aliyun_drive", group: "official", label: { zh: "阿里云盘", ja: "Aliyun Drive", en: "Aliyun Drive" }, badge: { zh: "OpenAPI · SHA1 秒传", ja: "OpenAPI · 秒速転送", en: "OpenAPI · Rapid Upload" } },
    { id: "dropbox", group: "official", label: { zh: "Dropbox", ja: "Dropbox", en: "Dropbox" }, badge: { zh: "PKCE 免密钥", ja: "PKCE 対応", en: "PKCE OAuth" } },
  ];

  const WEBDAV_PRESETS: { value: WebDavPreset; label: Record<Locale, string>; hintUrl: string; hintRoot: string }[] = [
    { value: "open_list", label: { zh: "OpenList / AList（夸克·115·天翼等）", ja: "OpenList / AList", en: "OpenList / AList (Quark, 115, etc.)" }, hintUrl: "http://127.0.0.1:5244/dav", hintRoot: "Quark/Offload" },
    { value: "synology", label: { zh: "群晖 Synology NAS", ja: "Synology NAS", en: "Synology NAS" }, hintUrl: "https://nas.local:5006", hintRoot: "Photos/Offload" },
    { value: "fn_os", label: { zh: "飞牛 fnOS", ja: "fnOS NAS", en: "fnOS NAS" }, hintUrl: "http://192.168.1.10:5005", hintRoot: "Photos/Offload" },
    { value: "z_space", label: { zh: "极空间", ja: "ZSpace NAS", en: "ZSpace NAS" }, hintUrl: "http://192.168.1.10:5055", hintRoot: "Offload" },
    { value: "ugreen", label: { zh: "绿联 NAS", ja: "UGREEN NAS", en: "UGREEN NAS" }, hintUrl: "http://192.168.1.10:5005", hintRoot: "Offload" },
    { value: "jianguoyun", label: { zh: "坚果云", ja: "Jianguoyun", en: "Jianguoyun" }, hintUrl: "https://dav.jianguoyun.com/dav", hintRoot: "Offload" },
    { value: "nextcloud", label: { zh: "Nextcloud", ja: "Nextcloud", en: "Nextcloud" }, hintUrl: "https://cloud.example.com/remote.php/dav/files/user", hintRoot: "Offload" },
    { value: "custom", label: { zh: "自定义 WebDAV", ja: "カスタム WebDAV", en: "Custom WebDAV" }, hintUrl: "https://dav.example.com", hintRoot: "Offload" },
  ];

  const S3_PRESETS: { value: S3Preset; label: string; endpoint: string; region: string; pathStyle: boolean }[] = [
    { value: "cloudflare_r2", label: "Cloudflare R2", endpoint: "https://<account_id>.r2.cloudflarestorage.com", region: "auto", pathStyle: true },
    { value: "backblaze_b2", label: "Backblaze B2", endpoint: "https://s3.us-west-004.backblazeb2.com", region: "us-west-004", pathStyle: false },
    { value: "aliyun_oss", label: "阿里云 OSS", endpoint: "https://oss-cn-hangzhou.aliyuncs.com", region: "cn-hangzhou", pathStyle: false },
    { value: "tencent_cos", label: "腾讯云 COS", endpoint: "https://cos.ap-shanghai.myqcloud.com", region: "ap-shanghai", pathStyle: false },
    { value: "qiniu", label: "七牛云 Kodo", endpoint: "https://s3.cn-east-1.qiniucs.com", region: "cn-east-1", pathStyle: true },
    { value: "aws_s3", label: "AWS S3", endpoint: "https://s3.us-east-1.amazonaws.com", region: "us-east-1", pathStyle: false },
    { value: "minio", label: "MinIO / 自建 S3", endpoint: "http://127.0.0.1:9000", region: "us-east-1", pathStyle: true },
    { value: "custom", label: "Custom S3", endpoint: "", region: "us-east-1", pathStyle: true },
  ];

  let filterOptions = $derived<{ value: CloudUploadFilter; label: string }[]>([
    { value: "photos_only", label: m.settings.cloud.filters.photos_only },
    { value: "photos_and_raw", label: m.settings.cloud.filters.photos_and_raw },
    { value: "all_media", label: m.settings.cloud.filters.all_media },
  ]);

  let currentMeta = $derived(PROVIDERS.find((p) => p.id === selected) ?? PROVIDERS[0]);
  let currentStatus = $derived(statuses[selected]);
  let currentSnap = $derived<CloudSnapshot | undefined>(
    multiCloud?.providers.find((p) => p.provider === selected),
  );
  let currentQuotaPct = $derived(
    currentStatus?.quota_limit && currentStatus.quota_usage != null
      ? percent(currentStatus.quota_usage, currentStatus.quota_limit)
      : null,
  );
  let filePct = $derived(currentSnap ? percent(currentSnap.file_bytes_done, currentSnap.file_bytes_total) : 0);
  let speed = $derived(fmtSpeed(currentSnap?.speed_bps ?? 0));

  function isEnabled(id: CloudProviderId): boolean {
    if (id === "google_drive") return cfg.gdrive.enabled;
    return cfg.cloud[id].enabled;
  }

  function snapOf(id: CloudProviderId): CloudSnapshot | undefined {
    return multiCloud?.providers.find((p) => p.provider === id);
  }

  function providerTitle(id: CloudProviderId): string {
    return PROVIDERS.find((p) => p.id === id)?.label[locale] ?? id;
  }

  function txt(zh: string, ja: string, en: string): string {
    return locale === "ja" ? ja : locale === "en" ? en : zh;
  }

  async function saveConfig(next: Config) {
    onError("");
    try {
      const saved = await api.setSettings(next);
      onConfigChange(saved);
    } catch (e) {
      onError(String(e));
    }
  }

  function saveDebounced(next: Config) {
    onConfigChange(next);
    clearTimeout(saveTimer);
    saveTimer = setTimeout(() => {
      saveConfig(next);
    }, 450);
  }

  function updateGdrive(patch: Partial<GoogleDriveConfig>, debounce = false) {
    const next: Config = { ...cfg, gdrive: { ...cfg.gdrive, ...patch } };
    debounce ? saveDebounced(next) : saveConfig(next);
  }

  function updateWebdav(patch: Partial<WebDavConfig>, debounce = false) {
    const next: Config = { ...cfg, cloud: { ...cfg.cloud, webdav: { ...cfg.cloud.webdav, ...patch } } };
    debounce ? saveDebounced(next) : saveConfig(next);
  }

  function updateS3(patch: Partial<S3Config>, debounce = false) {
    const next: Config = { ...cfg, cloud: { ...cfg.cloud, s3: { ...cfg.cloud.s3, ...patch } } };
    debounce ? saveDebounced(next) : saveConfig(next);
  }

  function updateOneDrive(patch: Partial<OneDriveConfig>, debounce = false) {
    const next: Config = { ...cfg, cloud: { ...cfg.cloud, onedrive: { ...cfg.cloud.onedrive, ...patch } } };
    debounce ? saveDebounced(next) : saveConfig(next);
  }

  function updateBaidu(patch: Partial<BaiduPanConfig>, debounce = false) {
    const next: Config = { ...cfg, cloud: { ...cfg.cloud, baidu_pan: { ...cfg.cloud.baidu_pan, ...patch } } };
    debounce ? saveDebounced(next) : saveConfig(next);
  }

  function updateAliyun(patch: Partial<AliyunDriveConfig>, debounce = false) {
    const next: Config = { ...cfg, cloud: { ...cfg.cloud, aliyun_drive: { ...cfg.cloud.aliyun_drive, ...patch } } };
    debounce ? saveDebounced(next) : saveConfig(next);
  }

  function updateDropbox(patch: Partial<DropboxConfig>, debounce = false) {
    const next: Config = { ...cfg, cloud: { ...cfg.cloud, dropbox: { ...cfg.cloud.dropbox, ...patch } } };
    debounce ? saveDebounced(next) : saveConfig(next);
  }

  function currentSchedule(): CloudScheduleConfig {
    return (
      cfg.cloud.schedule ?? {
        enabled: false,
        time_window_enabled: true,
        start_minute: 23 * 60,
        end_minute: 7 * 60,
        only_when_system_idle: false,
        idle_minutes: 10,
        pause_during_card_backup: true,
      }
    );
  }

  function updateSchedule(patch: Partial<CloudScheduleConfig>) {
    const next: Config = { ...cfg, cloud: { ...cfg.cloud, schedule: { ...currentSchedule(), ...patch } } };
    saveConfig(next);
  }

  function fmtMinute(total: number): string {
    const mNorm = ((Math.floor(total) % 1440) + 1440) % 1440;
    const hh = String(Math.floor(mNorm / 60)).padStart(2, "0");
    const mm = String(mNorm % 60).padStart(2, "0");
    return `${hh}:${mm}`;
  }

  function parseTimeToMinute(val: string, fallback: number): number {
    const parts = val.split(":");
    if (parts.length !== 2) return fallback;
    const h = Number(parts[0]);
    const min = Number(parts[1]);
    if (!Number.isFinite(h) || !Number.isFinite(min)) return fallback;
    return Math.min(23, Math.max(0, h)) * 60 + Math.min(59, Math.max(0, min));
  }

  let schedule = $derived(currentSchedule());
  let scheduleWindowText = $derived(
    schedule.time_window_enabled ? `${fmtMinute(schedule.start_minute)}–${fmtMinute(schedule.end_minute)}` : null,
  );

  function selectWebdavPreset(preset: WebDavPreset) {
    const p = WEBDAV_PRESETS.find((x) => x.value === preset);
    const patch: Partial<WebDavConfig> = { preset };
    if (p && !cfg.cloud.webdav.endpoint_url.trim()) {
      patch.endpoint_url = p.hintUrl;
    }
    if (p && (!cfg.cloud.webdav.root_path.trim() || cfg.cloud.webdav.root_path === "Offload")) {
      patch.root_path = p.hintRoot;
    }
    updateWebdav(patch);
  }

  function selectS3Preset(preset: S3Preset) {
    const p = S3_PRESETS.find((x) => x.value === preset);
    if (!p) return;
    updateS3({
      preset,
      region: p.region,
      path_style: p.pathStyle,
      endpoint: cfg.cloud.s3.endpoint.trim() ? cfg.cloud.s3.endpoint : p.endpoint,
    });
  }

  async function handleConnect() {
    onError("");
    connecting = true;
    try {
      clearTimeout(saveTimer);
      await api.setSettings(cfg);
      const res = await api.cloudConnect(selected);
      onConfigChange(res.config);
      await onRefreshStatuses();
    } catch (e) {
      onError(String(e));
    } finally {
      connecting = false;
    }
  }

  async function handleDisconnect() {
    onError("");
    try {
      const saved = await api.cloudDisconnect(selected);
      onConfigChange(saved);
      await onRefreshStatuses();
    } catch (e) {
      onError(String(e));
    }
  }

  async function handleImportGoogleJson() {
    onError("");
    try {
      const saved = await api.gdriveImportCredentials();
      if (saved) {
        onConfigChange(saved);
        await onRefreshStatuses();
      }
    } catch (e) {
      onError(String(e));
    }
  }

  let canConnect = $derived.by(() => {
    if (connecting) return false;
    switch (selected) {
      case "google_drive":
        return !!(currentStatus?.has_builtin_credentials || cfg.gdrive.client_id?.trim());
      case "webdav":
        return !!cfg.cloud.webdav.endpoint_url.trim();
      case "s3":
        return !!(
          cfg.cloud.s3.endpoint.trim() &&
          cfg.cloud.s3.bucket.trim() &&
          cfg.cloud.s3.access_key_id.trim() &&
          (cfg.cloud.s3.secret_access_key?.trim() || currentStatus?.connected)
        );
      case "onedrive":
        return !!(currentStatus?.has_builtin_credentials || cfg.cloud.onedrive.client_id?.trim());
      case "baidu_pan":
        return !!(
          currentStatus?.has_builtin_credentials ||
          (cfg.cloud.baidu_pan.client_id?.trim() && cfg.cloud.baidu_pan.client_secret?.trim())
        );
      case "aliyun_drive":
        return !!(currentStatus?.has_builtin_credentials || cfg.cloud.aliyun_drive.client_id?.trim());
      case "dropbox":
        return !!(currentStatus?.has_builtin_credentials || cfg.cloud.dropbox.client_id?.trim());
    }
  });

  let scopeBanner = $derived.by(() => {
    switch (selected) {
      case "webdav":
        return {
          title: txt("通用协议 · 一键覆盖 NAS 与夸克/115 等网盘", "汎用プロトコル · NAS や OpenList に対応", "Universal Protocol · NAS & OpenList"),
          body: txt(
            "直接连接群晖 / 飞牛 / 极空间 / 绿联 / 坚果云 / Nextcloud；若需备份至夸克网盘、115 或天翼云，只需配合 OpenList（原 AList）开启 WebDAV 并填入本地地址即可。",
            "Synology / Nextcloud / OpenList の WebDAV に対応。OpenList 経由で Quark 等にも保存できます。",
            "Works directly with Synology, Nextcloud, Jianguoyun, or OpenList (AList) to bridge Quark, 115, and other drives.",
          ),
        };
      case "s3":
        return {
          title: txt("AWS SigV4 · 无单文件限制与高速分片", "AWS SigV4 · 容量制限なしのマルチパート転送", "AWS SigV4 · Unlimited Multipart Upload"),
          body: txt(
            "原生兼容 Cloudflare R2、Backblaze B2、阿里云 OSS、腾讯云 COS、七牛云、AWS S3 与 MinIO，大文件自动 16 MB 分片上传，适合海量 RAW 与 4K 视频长期冷备。",
            "Cloudflare R2・Backblaze B2・OSS・COS・AWS S3・MinIO に対応。16 MB マルチパート転送で RAW や動画も安定保存。",
            "Compatible with Cloudflare R2, Backblaze B2, Aliyun OSS, Tencent COS, AWS S3, and MinIO with 16 MB multipart uploads.",
          ),
        };
      case "google_drive":
        return { title: m.settings.cloud.scopeTitle, body: m.settings.cloud.scopeBody };
      case "onedrive":
        return {
          title: txt("Microsoft Graph · PKCE 桌面授权", "Microsoft Graph · PKCE デスクトップ認証", "Microsoft Graph · PKCE Desktop OAuth"),
          body: txt(
            "无需 Client Secret；默认仅申请应用沙箱（AppFolder）权限，分片上传最高支持 250 GB，非常适合 Microsoft 365 的 1TB 空间归档原片。",
            "Client Secret 不要。既定で AppFolder 権限のみを要求し、最大 250 GB の分割アップロードに対応します。",
            "No client secret needed. Defaults to AppFolder sandbox scope with resumable upload sessions up to 250 GB.",
          ),
        };
      case "baidu_pan":
        return {
          title: txt("百度网盘开放平台 · /apps/ 沙箱目录与秒传", "Baidu Pan OpenAPI · /apps/ サンドボックス", "Baidu Pan OpenAPI · /apps/ Sandbox"),
          body: txt(
            "严格使用官方 OAuth 2.0，仅写入 /apps/<应用名>/ 目录；内置 4 MB 分片 MD5 秒传与断点续传（普通用户单文件上限 4 GB，会员 10 GB，SVIP 20 GB）。",
            "公式 OAuth 2.0 で /apps/<アプリ名>/ 配下のみへ保存。4 MB チャンク MD5 秒速転送に対応します。",
            "Official OAuth 2.0 writing strictly under /apps/<app_name>/ with 4 MB block MD5 rapid upload and chunking.",
          ),
        };
      case "aliyun_drive":
        return {
          title: txt("阿里云盘 OpenAPI · SHA-1 秒传与多片直传", "Aliyun Drive OpenAPI · SHA-1 秒速転送", "Aliyun Drive OpenAPI · SHA-1 Rapid Upload"),
          body: txt(
            "基于阿里云盘官方开放平台 OAuth 2.0，支持选择「备份盘」或「资源库」，上传前自动计算 SHA-1 探测秒传，大文件走 10 MB 预签名直传。",
            "公式 OpenAPI OAuth 2.0 に対応。バックアップ盤・リソース庫を選択でき、SHA-1 秒速転送をサポートします。",
            "Official OpenAPI OAuth 2.0 supporting Backup/Resource drives, SHA-1 rapid upload detection, and 10 MB multipart uploads.",
          ),
        };
      case "dropbox":
        return {
          title: txt("Dropbox API v2 · PKCE 与 content_hash 去重", "Dropbox API v2 · PKCE とハッシュ重複排除", "Dropbox API v2 · PKCE & Deduplication"),
          body: txt(
            "支持纯桌面端 PKCE 授权，上传前按 4 MB 块校验 content_hash 自动跳过重复文件，大文件采用 upload_session 分片上传（最高 350 GB）。",
            "PKCE 認証に対応。4 MB ブロックの content_hash で重複をスキップし、最大 350 GB の分割転送に対応します。",
            "Desktop PKCE OAuth with 4 MB content_hash deduplication and chunked upload sessions up to 350 GB.",
          ),
        };
    }
  });
</script>

<div class="multi-cloud">
  <!-- 顶部多云盘选择栏：可同时开启多个云端目标 -->
  <section>
    <h2>{txt("云端目标（支持同时备份到多个目标）", "クラウド保存先（複数同時バックアップ対応）", "Cloud Destinations (Multi-Target Sync)")}</h2>
    <div class="provider-grid">
      {#each PROVIDERS as p (p.id)}
        {@const st = statuses[p.id]}
        {@const sn = snapOf(p.id)}
        {@const enabled = isEnabled(p.id)}
        <button
          type="button"
          class="provider-chip"
          class:active={selected === p.id}
          onclick={() => (selected = p.id)}
        >
          <div class="chip-top">
            <span class="chip-name">{p.label[locale]}</span>
            <span
              class="chip-dot"
              class:on={enabled && st?.connected && sn?.state !== "error" && sn?.state !== "auth_required"}
              class:busy={sn?.state === "uploading"}
              class:err={enabled && (sn?.state === "error" || sn?.state === "auth_required")}
            ></span>
          </div>
          <span class="chip-sub">{p.badge[locale]}</span>
        </button>
      {/each}
    </div>
  </section>

  <!-- 1. 账号 / 连接状态 -->
  <section>
    <h2>{currentMeta.label[locale]} · {m.settings.cloud.accountSection}</h2>
    <div class="group">
      <div class="row">
        <div class="col">
          {#if currentStatus?.connected}
            <span class="h">
              {m.settings.cloud.connectedAs(
                currentStatus.email ?? currentStatus.display_name ?? currentMeta.label[locale],
              )}
            </span>
            {#if currentStatus.quota_limit != null && currentStatus.quota_usage != null}
              <span class="small muted num">
                {m.settings.cloud.quotaLabel(
                  fmtBytes(currentStatus.quota_usage),
                  fmtBytes(currentStatus.quota_limit),
                )}
              </span>
            {:else if currentStatus.display_name && currentStatus.email && currentStatus.display_name !== currentStatus.email}
              <span class="small muted mono">{currentStatus.display_name}</span>
            {/if}
          {:else}
            <span>{m.settings.cloud.notConnected}</span>
            <span class="small muted">
              {currentMeta.group === "protocol"
                ? txt("填写下方服务器信息后点击「测试并连接」即可启用。", "下の接続情報を入力して「接続テスト」を押してください。", "Enter server details below and click Test & Connect.")
                : m.settings.cloud.notConnectedSub}
            </span>
          {/if}
        </div>
        <div class="btn-row">
          {#if currentStatus?.connected}
            {#if currentMeta.group === "protocol"}
              <button class="btn sm" disabled={connecting || !canConnect} onclick={handleConnect}>
                {connecting ? m.settings.cloud.connecting : txt("重新测试", "再テスト", "Test")}
              </button>
            {/if}
            <button class="btn sm" onclick={handleDisconnect}>{m.settings.cloud.disconnect}</button>
          {:else}
            <button class="btn sm primary" disabled={!canConnect} onclick={handleConnect}>
              {connecting
                ? m.settings.cloud.connecting
                : currentMeta.group === "protocol"
                  ? txt("测试并连接", "接続テスト", "Test & Connect")
                  : m.settings.cloud.connect}
            </button>
          {/if}
        </div>
      </div>
      {#if currentStatus?.connected && currentQuotaPct != null}
        <div class="row stack">
          <div class="bar"><div style:width="{currentQuotaPct}%"></div></div>
        </div>
      {/if}
    </div>

    <div class="callout tone-ac">
      <Icon name="lock" color="var(--acink)" />
      <div class="body">
        <span class="h">{scopeBanner.title}</span>
        <span class="small">{scopeBanner.body}</span>
      </div>
    </div>
  </section>

  <!-- 2. 各 Provider 专属连接参数 / 凭据配置 -->
  <section>
    <h2>{currentMeta.group === "protocol" ? txt("服务器与认证配置", "サーバーと認証設定", "Server & Credentials") : m.settings.cloud.credentialsSection}</h2>
    <div class="group">
      {#if selected === "webdav"}
        <div class="row">
          <div class="col">
            <span>{txt("服务预设", "プリセット", "Service Preset")}</span>
            <span class="small muted">{txt("选择常见 NAS 或 OpenList 快速填充路径", "代表的な NAS / OpenList を選択", "Quick-fill common NAS or OpenList templates")}</span>
          </div>
          <select
            class="select"
            value={cfg.cloud.webdav.preset}
            onchange={(e) => selectWebdavPreset(e.currentTarget.value as WebDavPreset)}
          >
            {#each WEBDAV_PRESETS as p (p.value)}
              <option value={p.value}>{p.label[locale]}</option>
            {/each}
          </select>
        </div>
        <div class="row stack">
          <label class="col field-group">
            <span class="caption muted">{txt("WebDAV 地址（URL）", "WebDAV URL", "WebDAV Endpoint URL")}</span>
            <input
              class="field mono"
              spellcheck="false"
              autocomplete="off"
              placeholder="http://127.0.0.1:5244/dav"
              value={cfg.cloud.webdav.endpoint_url}
              oninput={(e) => updateWebdav({ endpoint_url: e.currentTarget.value }, true)}
            />
          </label>
          <div class="two-col">
            <label class="col field-group">
              <span class="caption muted">{txt("用户名", "ユーザー名", "Username")}</span>
              <input
                class="field mono"
                spellcheck="false"
                autocomplete="off"
                placeholder="admin"
                value={cfg.cloud.webdav.username}
                oninput={(e) => updateWebdav({ username: e.currentTarget.value }, true)}
              />
            </label>
            <label class="col field-group">
              <span class="caption muted">{txt("密码 / 应用专用密码", "パスワード", "Password / App Password")}</span>
              <input
                class="field mono"
                type="password"
                spellcheck="false"
                autocomplete="off"
                placeholder="••••••••"
                value={cfg.cloud.webdav.password ?? ""}
                oninput={(e) => updateWebdav({ password: e.currentTarget.value || null }, true)}
              />
            </label>
          </div>
          <label class="col field-group">
            <span class="caption muted">{txt("Bearer Token（可选，优先于用户名密码）", "Bearer Token（任意）", "Bearer Token (optional)")}</span>
            <input
              class="field mono"
              type="password"
              spellcheck="false"
              autocomplete="off"
              placeholder={txt("留空则使用 Basic 鉴权", "空欄の場合は Basic 認証", "Leave empty for Basic Auth")}
              value={cfg.cloud.webdav.bearer_token ?? ""}
              oninput={(e) => updateWebdav({ bearer_token: e.currentTarget.value.trim() || null }, true)}
            />
          </label>
        </div>
      {:else if selected === "s3"}
        <div class="row">
          <div class="col">
            <span>{txt("对象存储服务商", "プロバイダー", "S3 Provider Preset")}</span>
            <span class="small muted">{txt("自动匹配 Region 与路径风格", "リージョンとパス形式を自動設定", "Auto-fills region and path-style defaults")}</span>
          </div>
          <select
            class="select"
            value={cfg.cloud.s3.preset}
            onchange={(e) => selectS3Preset(e.currentTarget.value as S3Preset)}
          >
            {#each S3_PRESETS as p (p.value)}
              <option value={p.value}>{p.label}</option>
            {/each}
          </select>
        </div>
        <div class="row stack">
          <label class="col field-group">
            <span class="caption muted">Endpoint URL</span>
            <input
              class="field mono"
              spellcheck="false"
              autocomplete="off"
              placeholder="https://<account_id>.r2.cloudflarestorage.com"
              value={cfg.cloud.s3.endpoint}
              oninput={(e) => updateS3({ endpoint: e.currentTarget.value }, true)}
            />
          </label>
          <div class="two-col">
            <label class="col field-group">
              <span class="caption muted">Bucket</span>
              <input
                class="field mono"
                spellcheck="false"
                autocomplete="off"
                placeholder="my-photos"
                value={cfg.cloud.s3.bucket}
                oninput={(e) => updateS3({ bucket: e.currentTarget.value }, true)}
              />
            </label>
            <label class="col field-group">
              <span class="caption muted">Region</span>
              <input
                class="field mono"
                spellcheck="false"
                autocomplete="off"
                placeholder="auto / us-east-1 / cn-hangzhou"
                value={cfg.cloud.s3.region}
                oninput={(e) => updateS3({ region: e.currentTarget.value }, true)}
              />
            </label>
          </div>
          <div class="two-col">
            <label class="col field-group">
              <span class="caption muted">Access Key ID</span>
              <input
                class="field mono"
                spellcheck="false"
                autocomplete="off"
                value={cfg.cloud.s3.access_key_id}
                oninput={(e) => updateS3({ access_key_id: e.currentTarget.value }, true)}
              />
            </label>
            <label class="col field-group">
              <span class="caption muted">Secret Access Key</span>
              <input
                class="field mono"
                type="password"
                spellcheck="false"
                autocomplete="off"
                value={cfg.cloud.s3.secret_access_key ?? ""}
                oninput={(e) => updateS3({ secret_access_key: e.currentTarget.value || null }, true)}
              />
            </label>
          </div>
        </div>
        <div class="row">
          <div class="col">
            <span>{txt("使用 Path-Style 寻址", "Path-Style URL を使用", "Use Path-Style Addressing")}</span>
            <span class="small muted">{txt("R2 / MinIO / 七牛推荐开启；OSS / COS / AWS 通常关闭", "R2・MinIO はオン推奨、OSS・AWS は通常オフ", "Recommended for R2 & MinIO; usually off for OSS/AWS")}</span>
          </div>
          <Switch
            label="Path-Style"
            checked={cfg.cloud.s3.path_style}
            onchange={(v) => updateS3({ path_style: v })}
          />
        </div>
      {:else if selected === "google_drive"}
        {#if currentStatus?.has_builtin_credentials && !showCustomOAuth[selected]}
          <div class="row">
            <span class="small muted">{m.settings.cloud.credentialsToggle}</span>
            <button class="btn sm" onclick={() => (showCustomOAuth[selected] = true)}>{m.common.changeEllipsis}</button>
          </div>
        {:else}
          <div class="row stack">
            <div class="row-inline">
              <span class="small muted">{m.settings.cloud.credentialsHint}</span>
              <button class="btn sm" onclick={handleImportGoogleJson}>{m.settings.cloud.importJson}</button>
            </div>
            <label class="col field-group">
              <span class="caption muted">{m.settings.cloud.clientIdLabel}</span>
              <input
                class="field mono"
                spellcheck="false"
                autocomplete="off"
                placeholder="xxxx.apps.googleusercontent.com"
                value={cfg.gdrive.client_id ?? ""}
                oninput={(e) => updateGdrive({ client_id: e.currentTarget.value.trim() || null }, true)}
              />
            </label>
            <label class="col field-group">
              <span class="caption muted">{m.settings.cloud.clientSecretLabel}</span>
              <input
                class="field mono"
                type="password"
                spellcheck="false"
                autocomplete="off"
                placeholder={m.settings.cloud.clientSecretPlaceholder}
                value={cfg.gdrive.client_secret ?? ""}
                oninput={(e) => updateGdrive({ client_secret: e.currentTarget.value.trim() || null }, true)}
              />
            </label>
          </div>
        {/if}
      {:else if selected === "onedrive"}
        <div class="row stack">
          <span class="small muted">
            {txt(
              "在 Azure / Microsoft Entra 注册「移动和桌面应用」（重定向 URI 添加 http://localhost），无需 Client Secret。",
              "Microsoft Entra でデスクトップアプリを登録し（リダイレクト URI に http://localhost）、クライアント ID を入力します。",
              "Register a Public Client / Desktop app in Microsoft Entra (redirect URI http://localhost). No Client Secret required.",
            )}
          </span>
          <div class="two-col">
            <label class="col field-group">
              <span class="caption muted">Application (Client) ID</span>
              <input
                class="field mono"
                spellcheck="false"
                autocomplete="off"
                placeholder="00000000-0000-0000-0000-000000000000"
                value={cfg.cloud.onedrive.client_id ?? ""}
                oninput={(e) => updateOneDrive({ client_id: e.currentTarget.value.trim() || null }, true)}
              />
            </label>
            <label class="col field-group">
              <span class="caption muted">{txt("Tenant（默认 common）", "テナント（既定 common）", "Tenant (default common)")}</span>
              <input
                class="field mono"
                spellcheck="false"
                autocomplete="off"
                placeholder="common / consumers"
                value={cfg.cloud.onedrive.tenant}
                oninput={(e) => updateOneDrive({ tenant: e.currentTarget.value.trim() || "common" }, true)}
              />
            </label>
          </div>
        </div>
        <div class="row">
          <div class="col">
            <span>{txt("仅访问应用沙箱目录（AppFolder）", "アプリ専用フォルダ（AppFolder）のみ", "Use AppFolder Sandbox")}</span>
            <span class="small muted">{txt("开启后仅申请最小权限并写入「应用/Offload」目录", "最小権限でアプリ専用フォルダに保存します", "Requests minimal AppFolder scope only")}</span>
          </div>
          <Switch
            label="AppFolder"
            checked={cfg.cloud.onedrive.use_app_folder}
            onchange={(v) => updateOneDrive({ use_app_folder: v })}
          />
        </div>
      {:else if selected === "baidu_pan"}
        <div class="row stack">
          <span class="small muted">
            {txt(
              "在百度网盘开放平台创建应用后填入 AppKey 与 SecretKey，文件将自动备份至 /apps/<应用目录名>/。",
              "Baidu Pan オープンプラットフォームの AppKey と SecretKey を入力してください。",
              "Enter your Baidu Pan Open Platform AppKey & SecretKey. Files are stored under /apps/<app_name>/.",
            )}
          </span>
          <div class="two-col">
            <label class="col field-group">
              <span class="caption muted">AppKey (Client ID)</span>
              <input
                class="field mono"
                spellcheck="false"
                autocomplete="off"
                value={cfg.cloud.baidu_pan.client_id ?? ""}
                oninput={(e) => updateBaidu({ client_id: e.currentTarget.value.trim() || null }, true)}
              />
            </label>
            <label class="col field-group">
              <span class="caption muted">SecretKey (Client Secret)</span>
              <input
                class="field mono"
                type="password"
                spellcheck="false"
                autocomplete="off"
                value={cfg.cloud.baidu_pan.client_secret ?? ""}
                oninput={(e) => updateBaidu({ client_secret: e.currentTarget.value.trim() || null }, true)}
              />
            </label>
          </div>
          <label class="col field-group">
            <span class="caption muted">{txt("开放平台应用目录名（对应 /apps/<目录名>/）", "アプリディレクトリ名（/apps/<名前>/）", "App Folder Name (/apps/<name>/)")}</span>
            <input
              class="field mono"
              spellcheck="false"
              autocomplete="off"
              placeholder="Offload"
              value={cfg.cloud.baidu_pan.app_name}
              oninput={(e) => updateBaidu({ app_name: e.currentTarget.value }, true)}
            />
          </label>
        </div>
      {:else if selected === "aliyun_drive"}
        <div class="row stack">
          <span class="small muted">
            {txt(
              "在阿里云盘开放平台创建应用后填入 App ID（PKCE 模式可不填 Secret，或一并填写 App Secret）。",
              "Aliyun Drive OpenAPI の App ID（必要に応じて App Secret）を入力してください。",
              "Enter your Aliyun Drive OpenAPI App ID (and optional App Secret).",
            )}
          </span>
          <div class="two-col">
            <label class="col field-group">
              <span class="caption muted">App ID (Client ID)</span>
              <input
                class="field mono"
                spellcheck="false"
                autocomplete="off"
                value={cfg.cloud.aliyun_drive.client_id ?? ""}
                oninput={(e) => updateAliyun({ client_id: e.currentTarget.value.trim() || null }, true)}
              />
            </label>
            <label class="col field-group">
              <span class="caption muted">App Secret ({txt("可选", "任意", "optional")})</span>
              <input
                class="field mono"
                type="password"
                spellcheck="false"
                autocomplete="off"
                value={cfg.cloud.aliyun_drive.client_secret ?? ""}
                oninput={(e) => updateAliyun({ client_secret: e.currentTarget.value.trim() || null }, true)}
              />
            </label>
          </div>
        </div>
        <div class="row">
          <div class="col">
            <span>{txt("目标空间", "保存先スペース", "Target Space")}</span>
            <span class="small muted">{txt("选择写入「备份盘」或「资源库」", "バックアップ盤またはリソース庫を選択", "Choose Backup drive or Resource drive")}</span>
          </div>
          <select
            class="select"
            value={cfg.cloud.aliyun_drive.drive_space}
            onchange={(e) => updateAliyun({ drive_space: e.currentTarget.value as AliyunDriveSpace })}
          >
            <option value="backup">{txt("备份盘", "バックアップ盤", "Backup Drive")}</option>
            <option value="resource">{txt("资源库", "リソース庫", "Resource Drive")}</option>
          </select>
        </div>
      {:else if selected === "dropbox"}
        <div class="row stack">
          <span class="small muted">
            {txt(
              "在 Dropbox App Console 创建应用（推荐使用 App folder 沙箱权限），填入 App key 即可通过 PKCE 授权。",
              "Dropbox App Console でアプリを作成し（App folder 推奨）、App key を入力してください。",
              "Create an app in Dropbox App Console (App folder scope recommended) and enter its App key for PKCE OAuth.",
            )}
          </span>
          <div class="two-col">
            <label class="col field-group">
              <span class="caption muted">App Key (Client ID)</span>
              <input
                class="field mono"
                spellcheck="false"
                autocomplete="off"
                value={cfg.cloud.dropbox.client_id ?? ""}
                oninput={(e) => updateDropbox({ client_id: e.currentTarget.value.trim() || null }, true)}
              />
            </label>
            <label class="col field-group">
              <span class="caption muted">App Secret ({txt("可选", "任意", "optional")})</span>
              <input
                class="field mono"
                type="password"
                spellcheck="false"
                autocomplete="off"
                placeholder={txt("PKCE 模式下可留空", "PKCE では空欄可", "Optional with PKCE")}
                value={cfg.cloud.dropbox.client_secret ?? ""}
                oninput={(e) => updateDropbox({ client_secret: e.currentTarget.value.trim() || null }, true)}
              />
            </label>
          </div>
        </div>
      {/if}
    </div>
  </section>

  <!-- 3. 同步策略（每个 Provider 独立开关、文件过滤范围与远端目录） -->
  <section>
    <h2>{m.settings.cloud.syncSection}</h2>
    <div class="group">
      <div class="row">
        <div class="col">
          <span>{m.settings.cloud.enableAutoUpload}</span>
          <span class="small muted">{m.settings.cloud.enableAutoUploadSub}</span>
        </div>
        {#if selected === "google_drive"}
          <Switch label={m.settings.cloud.enableAutoUpload} checked={cfg.gdrive.enabled} onchange={(v) => updateGdrive({ enabled: v })} />
        {:else if selected === "webdav"}
          <Switch label={m.settings.cloud.enableAutoUpload} checked={cfg.cloud.webdav.enabled} onchange={(v) => updateWebdav({ enabled: v })} />
        {:else if selected === "s3"}
          <Switch label={m.settings.cloud.enableAutoUpload} checked={cfg.cloud.s3.enabled} onchange={(v) => updateS3({ enabled: v })} />
        {:else if selected === "onedrive"}
          <Switch label={m.settings.cloud.enableAutoUpload} checked={cfg.cloud.onedrive.enabled} onchange={(v) => updateOneDrive({ enabled: v })} />
        {:else if selected === "baidu_pan"}
          <Switch label={m.settings.cloud.enableAutoUpload} checked={cfg.cloud.baidu_pan.enabled} onchange={(v) => updateBaidu({ enabled: v })} />
        {:else if selected === "aliyun_drive"}
          <Switch label={m.settings.cloud.enableAutoUpload} checked={cfg.cloud.aliyun_drive.enabled} onchange={(v) => updateAliyun({ enabled: v })} />
        {:else if selected === "dropbox"}
          <Switch label={m.settings.cloud.enableAutoUpload} checked={cfg.cloud.dropbox.enabled} onchange={(v) => updateDropbox({ enabled: v })} />
        {/if}
      </div>

      <div class="row">
        <div class="col">
          <span>{m.settings.cloud.filterLabel}</span>
          <span class="small muted">{m.settings.cloud.filterSub}</span>
        </div>
        <select
          class="select"
          aria-label={m.settings.cloud.filterLabel}
          value={selected === "google_drive" ? cfg.gdrive.filter : cfg.cloud[selected].filter}
          onchange={(e) => {
            const filter = e.currentTarget.value as CloudUploadFilter;
            if (selected === "google_drive") updateGdrive({ filter });
            else if (selected === "webdav") updateWebdav({ filter });
            else if (selected === "s3") updateS3({ filter });
            else if (selected === "onedrive") updateOneDrive({ filter });
            else if (selected === "baidu_pan") updateBaidu({ filter });
            else if (selected === "aliyun_drive") updateAliyun({ filter });
            else if (selected === "dropbox") updateDropbox({ filter });
          }}
        >
          {#each filterOptions as o (o.value)}
            <option value={o.value}>{o.label}</option>
          {/each}
        </select>
      </div>

      {#if selected === "google_drive"}
        <div class="row">
          <div class="col">
            <span>{m.settings.cloud.concurrencyLabel}</span>
            <span class="small muted">{m.settings.cloud.concurrencySub}</span>
          </div>
          <select
            class="select"
            aria-label={m.settings.cloud.concurrencyLabel}
            value={String(cfg.gdrive.upload_concurrency ?? 3)}
            onchange={(e) => updateGdrive({ upload_concurrency: Number(e.currentTarget.value) })}
          >
            {#each [1, 2, 3, 4] as n (n)}
              <option value={String(n)}>{m.settings.cloud.concurrencyOption(n)}</option>
            {/each}
          </select>
        </div>
      {/if}

      <div class="row stack">
        <div class="col">
          <span>{selected === "s3" ? txt("对象键前缀（Prefix）", "オブジェクトプレフィックス", "Key Prefix") : m.settings.cloud.rootFolderLabel}</span>
          <span class="small muted">{m.settings.cloud.rootFolderSub}</span>
        </div>
        {#if selected === "google_drive"}
          <input
            class="field mono"
            spellcheck="false"
            placeholder="Offload"
            value={cfg.gdrive.root_folder_name}
            oninput={(e) => updateGdrive({ root_folder_name: e.currentTarget.value || "Offload" }, true)}
          />
        {:else if selected === "webdav"}
          <input
            class="field mono"
            spellcheck="false"
            placeholder="Offload"
            value={cfg.cloud.webdav.root_path}
            oninput={(e) => updateWebdav({ root_path: e.currentTarget.value }, true)}
          />
        {:else if selected === "s3"}
          <input
            class="field mono"
            spellcheck="false"
            placeholder="Offload"
            value={cfg.cloud.s3.prefix}
            oninput={(e) => updateS3({ prefix: e.currentTarget.value }, true)}
          />
        {:else if selected === "onedrive"}
          <input
            class="field mono"
            spellcheck="false"
            placeholder="Offload"
            value={cfg.cloud.onedrive.root_folder}
            oninput={(e) => updateOneDrive({ root_folder: e.currentTarget.value }, true)}
          />
        {:else if selected === "baidu_pan"}
          <input
            class="field mono"
            spellcheck="false"
            placeholder={txt("可选子目录（如 Camera）", "任意サブフォルダ", "Optional subfolder (e.g. Camera)")}
            value={cfg.cloud.baidu_pan.root_folder}
            oninput={(e) => updateBaidu({ root_folder: e.currentTarget.value }, true)}
          />
        {:else if selected === "aliyun_drive"}
          <input
            class="field mono"
            spellcheck="false"
            placeholder="Offload"
            value={cfg.cloud.aliyun_drive.root_folder}
            oninput={(e) => updateAliyun({ root_folder: e.currentTarget.value || "Offload" }, true)}
          />
        {:else if selected === "dropbox"}
          <input
            class="field mono"
            spellcheck="false"
            placeholder="Offload"
            value={cfg.cloud.dropbox.root_folder}
            oninput={(e) => updateDropbox({ root_folder: e.currentTarget.value }, true)}
          />
        {/if}
      </div>
    </div>
  </section>

  <!-- 4. 当前 Provider 的同步队列与操作 -->
  <section>
    <h2>{providerTitle(selected)} · {m.settings.cloud.queueSection}</h2>
    <div class="group">
      <div class="row">
        <div class="col">
          <span class="num">
            {m.settings.cloud.queueStats(
              currentSnap?.pending_count ?? 0,
              currentSnap?.done_count ?? 0,
              currentSnap?.failed_count ?? 0,
            )}
          </span>
          {#if currentSnap?.state === "uploading" && currentSnap.current_file}
            <span class="small muted mono">
              {m.settings.cloud.uploadingNow(currentSnap.current_file, currentSnap.active_uploads ?? 1, filePct)}
              {#if currentSnap.speed_bps > 0} · {speed.value} {speed.unit}{/if}
            </span>
          {:else if currentSnap?.state === "waiting_local"}
            <span class="small" style="color: var(--wn)">{m.settings.cloud.waitingLocalHint}</span>
          {:else if currentSnap?.state === "waiting_schedule"}
            <span class="small" style="color: var(--wn)">
              {m.settings.cloud.waitingScheduleHint(
                scheduleWindowText,
                schedule.only_when_system_idle ? schedule.idle_minutes : null,
              )}
            </span>
          {:else if currentSnap?.state === "auth_required"}
            <span class="small" style="color: var(--dg)">{currentSnap.last_error ?? m.settings.cloud.authRequiredHint}</span>
          {:else if currentSnap?.last_error}
            <span class="small" style="color: var(--dg)">{currentSnap.last_error}</span>
          {:else if currentStatus?.connected && isEnabled(selected)}
            <span class="small muted">{m.settings.cloud.idleHint}</span>
          {/if}
        </div>
        <div class="btn-row">
          {#if currentSnap?.state === "waiting_schedule"}
            <button class="btn sm primary" onclick={() => api.cloudUploadNow(selected)}>{m.settings.cloud.uploadNow}</button>
          {/if}
          {#if currentSnap?.state === "uploading" || currentSnap?.state === "paused"}
            {#if currentSnap.paused}
              <button class="btn sm primary" onclick={() => api.cloudResume(selected)}>{m.settings.cloud.resume}</button>
            {:else}
              <button class="btn sm" onclick={() => api.cloudPause(selected)}>{m.settings.cloud.pause}</button>
            {/if}
          {/if}
          {#if (currentSnap?.failed_count ?? 0) > 0}
            <button class="btn sm" onclick={() => api.cloudRetry(selected)}>{m.settings.cloud.retryFailed}</button>
          {/if}
        </div>
      </div>
      {#if currentSnap?.state === "uploading"}
        <div class="row stack">
          <div class="bar"><div style:width="{filePct}%"></div></div>
        </div>
      {/if}
      <div class="row">
        <div class="col">
          <span>{m.settings.cloud.scanExisting}</span>
          <span class="small muted">{m.settings.cloud.scanExistingSub}</span>
        </div>
        <button
          class="btn sm"
          disabled={!currentStatus?.connected || !isEnabled(selected) || !target?.connected}
          onclick={() => api.cloudScanLocal(selected)}
        >
          {m.settings.cloud.scanExistingBtn}
        </button>
      </div>
    </div>
  </section>

  <!-- 5. 闲时上传（全部云盘共用） -->
  <section>
    <h2>{m.settings.cloud.scheduleSection}</h2>
    <div class="group">
      <div class="row">
        <div class="col">
          <span>{m.settings.cloud.scheduleEnable}</span>
          <span class="small muted">{m.settings.cloud.scheduleEnableSub}</span>
        </div>
        <Switch
          label={m.settings.cloud.scheduleEnable}
          checked={schedule.enabled}
          onchange={(v) => updateSchedule({ enabled: v })}
        />
      </div>

      {#if schedule.enabled}
        <div class="row">
          <div class="col">
            <span>{m.settings.cloud.scheduleTimeWindow}</span>
            <span class="small muted">{m.settings.cloud.scheduleTimeWindowSub}</span>
          </div>
          <Switch
            label={m.settings.cloud.scheduleTimeWindow}
            checked={schedule.time_window_enabled}
            onchange={(v) => updateSchedule({ time_window_enabled: v })}
          />
        </div>
        {#if schedule.time_window_enabled}
          <div class="row">
            <span class="small muted">{fmtMinute(schedule.start_minute)} – {fmtMinute(schedule.end_minute)}</span>
            <div class="time-range">
              <input
                class="time-input mono"
                type="time"
                aria-label={m.settings.cloud.scheduleTimeWindow}
                value={fmtMinute(schedule.start_minute)}
                onchange={(e) =>
                  updateSchedule({ start_minute: parseTimeToMinute(e.currentTarget.value, schedule.start_minute) })}
              />
              <span class="small muted">{m.settings.cloud.scheduleTimeTo}</span>
              <input
                class="time-input mono"
                type="time"
                aria-label={m.settings.cloud.scheduleTimeWindow}
                value={fmtMinute(schedule.end_minute)}
                onchange={(e) =>
                  updateSchedule({ end_minute: parseTimeToMinute(e.currentTarget.value, schedule.end_minute) })}
              />
            </div>
          </div>
        {/if}

        <div class="row">
          <div class="col">
            <span>{m.settings.cloud.scheduleSystemIdle}</span>
            <span class="small muted">{m.settings.cloud.scheduleSystemIdleSub}</span>
          </div>
          <Switch
            label={m.settings.cloud.scheduleSystemIdle}
            checked={schedule.only_when_system_idle}
            onchange={(v) => updateSchedule({ only_when_system_idle: v })}
          />
        </div>
        {#if schedule.only_when_system_idle}
          <div class="row">
            <span class="small muted">{m.settings.cloud.scheduleSystemIdle}</span>
            <select
              class="select"
              aria-label={m.settings.cloud.scheduleSystemIdle}
              value={String(schedule.idle_minutes)}
              onchange={(e) => updateSchedule({ idle_minutes: Number(e.currentTarget.value) })}
            >
              {#each [5, 10, 15, 30, 60] as mins (mins)}
                <option value={String(mins)}>{m.settings.cloud.scheduleIdleOption(mins)}</option>
              {/each}
            </select>
          </div>
        {/if}

        <div class="row">
          <div class="col">
            <span>{m.settings.cloud.schedulePauseCardBackup}</span>
            <span class="small muted">{m.settings.cloud.schedulePauseCardBackupSub}</span>
          </div>
          <Switch
            label={m.settings.cloud.schedulePauseCardBackup}
            checked={schedule.pause_during_card_backup}
            onchange={(v) => updateSchedule({ pause_during_card_backup: v })}
          />
        </div>
      {/if}
    </div>
  </section>
</div>

<style>
  .multi-cloud {
    display: flex;
    flex-direction: column;
    gap: 18px;
  }
  .multi-cloud section {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .provider-grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(156px, 1fr));
    gap: 8px;
  }
  .provider-chip {
    display: flex;
    flex-direction: column;
    gap: 3px;
    padding: 9px 11px;
    border-radius: var(--r-md);
    border: 1px solid var(--bd);
    background: var(--s2);
    text-align: left;
    cursor: pointer;
    transition: border-color 0.15s ease, background 0.15s ease;
  }
  .provider-chip:hover {
    background: var(--s3);
  }
  .provider-chip.active {
    border-color: var(--ac);
    background: var(--acbg);
  }
  .chip-top {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 6px;
  }
  .chip-name {
    font-size: 13px;
    font-weight: 600;
    color: var(--t1);
  }
  .chip-sub {
    font-size: 11px;
    color: var(--t3);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .chip-dot {
    width: 7px;
    height: 7px;
    border-radius: 50%;
    background: var(--t4);
    flex-shrink: 0;
  }
  .chip-dot.on {
    background: var(--ok);
  }
  .chip-dot.busy {
    background: var(--ac);
    box-shadow: 0 0 0 3px var(--acbg);
  }
  .chip-dot.err {
    background: var(--dg);
  }
  .two-col {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 8px;
    width: 100%;
  }
  .row-inline {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    width: 100%;
  }
  .field-group {
    width: 100%;
    gap: 4px;
  }
  .field {
    width: 100%;
    padding: 6px 9px;
    border-radius: var(--r-sm);
    border: 1px solid var(--bd);
    background: var(--s1);
    color: var(--t1);
    font-size: 12.5px;
    outline: none;
  }
  .field:focus {
    border-color: var(--ac);
  }
  .time-range {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-shrink: 0;
  }
  .time-input {
    height: 28px;
    padding: 0 8px;
    border-radius: var(--r-md);
    border: 1px solid var(--bs);
    background: var(--s2);
    color: var(--ink);
    font-size: 12.5px;
    outline: none;
  }
  .time-input:focus {
    border-color: var(--ac);
  }
  .btn-row {
    display: flex;
    align-items: center;
    gap: 6px;
    flex-shrink: 0;
  }
</style>
