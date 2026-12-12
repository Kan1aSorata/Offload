<script lang="ts">
  import { onMount } from "svelte";
  import {
    api,
    on,
    fmtBytes,
    fmtSpeed,
    fmtWhen,
    percent,
    type Config,
    type TargetStatus,
    type JobRow,
    type AppInfo,
    type FolderLayout,
    type PopoverDensity,
    type Snapshot,
    type Language,
    type Locale,
    type CloudAccountStatus,
    type CloudSnapshot,
    type CloudUploadFilter,
    type GoogleDriveConfig,
  } from "./lib/api";
  import { applyHtmlLang, detectBrowserLocale, languageOptions, messages, resolveLocale } from "./lib/i18n";
  import Switch from "./lib/Switch.svelte";
  import Segmented from "./lib/Segmented.svelte";
  import Icon from "./lib/Icon.svelte";
  import { PRESETS, renderTemplate, templateOf, variablesFor } from "./lib/layout";

  type Page = "general" | "backup" | "cloud" | "notifications" | "about";
  const pageIds: Page[] = ["general", "backup", "cloud", "notifications", "about"];

  const hashQuery = location.hash.split("?")[1] ?? "";
  const initialPage = new URLSearchParams(hashQuery).get("page");
  let page = $state<Page>(
    initialPage && pageIds.includes(initialPage as Page) ? (initialPage as Page) : "backup",
  );
  let cfg = $state<Config | null>(null);
  let systemLocale = $state<Locale>(detectBrowserLocale());
  let target = $state<TargetStatus | null>(null);
  let cloudStatus = $state<CloudAccountStatus | null>(null);
  let cloudSnap = $state<CloudSnapshot | null>(null);
  let connectingCloud = $state(false);
  let showCustomCreds = $state(false);
  let jobs = $state<JobRow[]>([]);
  let info = $state<AppInfo | null>(null);
  let error = $state("");

  // Google Drive 文本输入草稿
  let rootFolderDraft = $state("Offload");
  let clientIdDraft = $state("");
  let clientSecretDraft = $state("");
  let rootFolderInput = $state<HTMLInputElement | null>(null);
  let clientIdInput = $state<HTMLInputElement | null>(null);
  let clientSecretInput = $state<HTMLInputElement | null>(null);
  let cloudSaveTimer: ReturnType<typeof setTimeout> | undefined;

  let locale = $derived(resolveLocale(cfg?.language, systemLocale));
  let m = $derived(messages(locale));
  let pages = $derived(pageIds.map((id) => ({ id, label: m.settings.pages[id] })));
  let langOpts = $derived(languageOptions(locale));
  let variables = $derived(variablesFor(locale));

  $effect(() => {
    applyHtmlLang(locale);
  });

  async function refresh() {
    const [c, t, sys, cs] = await Promise.all([
      api.getSettings(),
      api.targetStatus(),
      api.getSystemLocale(),
      api.getCloudState(),
    ]);
    cfg = c;
    target = t;
    cloudSnap = cs;
    if (sys) systemLocale = sys;
    if (page === "about") loadAbout();
    if (page === "cloud") loadCloud();
  }

  async function loadCloud() {
    const [st, cs] = await Promise.all([api.gdriveStatus(), api.getCloudState()]);
    cloudStatus = st;
    cloudSnap = cs;
  }

  async function loadAbout() {
    [jobs, info] = await Promise.all([api.recentJobs(20), api.appInfo()]);
  }

  onMount(() => {
    refresh();
    let prevState = "";
    const subs = [
      on<Config>("settings-changed", (c) => {
        cfg = c;
        api.targetStatus().then((t) => (target = t));
      }),
      on<CloudSnapshot>("cloud-progress", (s) => {
        cloudSnap = s;
      }),
      on("window-shown", refresh),
      on<string>("settings-page", (p) => selectPage(p as Page)),
      on("volumes-changed", () => {
        // 外置盘插拔时刷新目标盘连接状态与可用空间
        api.targetStatus().then((t) => (target = t));
      }),
      on<Snapshot>("backup-progress", (s) => {
        // 仅状态切换时刷新，避免备份期间按 10 Hz 反复查盘
        if (s.state !== prevState) {
          prevState = s.state;
          api.targetStatus().then((t) => (target = t));
          if (page === "about" && (s.state === "done" || s.state === "failed" || s.state === "idle")) {
            loadAbout();
          }
        }
      }),
    ];
    return () => {
      clearTimeout(saveTimer);
      clearTimeout(cloudSaveTimer);
      subs.forEach((p) => p.then((u) => u()));
    };
  });

  function selectPage(p: Page) {
    page = p;
    error = "";
    if (p === "about") loadAbout();
    if (p === "cloud") loadCloud();
  }

  async function update<K extends keyof Config>(key: K, value: Config[K]) {
    if (!cfg) return;
    error = "";
    try {
      cfg = await api.setSettings({ ...cfg, [key]: value });
    } catch (e) {
      error = String(e);
    }
  }

  async function updateGdrive(patch: Partial<GoogleDriveConfig>) {
    if (!cfg) return;
    error = "";
    try {
      cfg = await api.setSettings({ ...cfg, gdrive: { ...cfg.gdrive, ...patch } });
      cloudStatus = await api.gdriveStatus();
    } catch (e) {
      error = String(e);
    }
  }

  function scheduleCloudDraftSave() {
    clearTimeout(cloudSaveTimer);
    cloudSaveTimer = setTimeout(() => {
      updateGdrive({
        root_folder_name: rootFolderDraft.trim() || "Offload",
        client_id: clientIdDraft.trim() || null,
        client_secret: clientSecretDraft.trim() || null,
      });
    }, 450);
  }

  async function connectGoogleDrive() {
    error = "";
    connectingCloud = true;
    try {
      // 先把尚未落盘的输入框草稿保存
      if (cfg) {
        const nextId = clientIdDraft.trim() || null;
        const nextSec = clientSecretDraft.trim() || null;
        if (nextId !== cfg.gdrive.client_id || nextSec !== cfg.gdrive.client_secret) {
          cfg = await api.setSettings({
            ...cfg,
            gdrive: { ...cfg.gdrive, client_id: nextId, client_secret: nextSec },
          });
        }
      }
      const res = await api.gdriveConnect();
      cfg = res.config;
      cloudStatus = res.status;
      cloudSnap = await api.getCloudState();
    } catch (e) {
      error = String(e);
    } finally {
      connectingCloud = false;
    }
  }

  async function disconnectGoogleDrive() {
    error = "";
    try {
      cfg = await api.gdriveDisconnect();
      await loadCloud();
    } catch (e) {
      error = String(e);
    }
  }

  async function importCredentials() {
    error = "";
    try {
      const c = await api.gdriveImportCredentials();
      if (c) {
        cfg = c;
        clientIdDraft = c.gdrive.client_id ?? "";
        clientSecretDraft = c.gdrive.client_secret ?? "";
        cloudStatus = await api.gdriveStatus();
      }
    } catch (e) {
      error = String(e);
    }
  }

  async function changeTarget() {
    error = "";
    try {
      const c = await api.pickTargetFolder();
      if (c) cfg = c;
      target = await api.targetStatus();
    } catch (e) {
      error = String(e);
    }
  }

  const layoutKeys: FolderLayout[] = ["date", "camera", "card", "date_camera", "date_card", "custom"];
  const densityKeys: PopoverDensity[] = ["compact", "standard", "detailed"];
  let layoutOptions = $derived(layoutKeys.map((value) => ({ value, label: m.settings.layouts[value] })));
  let densityOptions = $derived(densityKeys.map((value) => ({ value, label: m.settings.densities[value] })));

  // 自定义模板的输入草稿：有效时稍后自动保存，无效时只提示不保存
  let draft = $state("");
  let draftInput = $state<HTMLInputElement | null>(null);
  let saveTimer: ReturnType<typeof setTimeout> | undefined;

  let preview = $derived(
    cfg ? renderTemplate(cfg.folder_layout === "custom" ? draft : templateOf(cfg.folder_layout, ""), locale) : null,
  );

  function selectLayout(v: FolderLayout) {
    if (!cfg) return;
    if (v === "custom") {
      // 从当前的预设开始改，而不是从空白开始
      const start = cfg.folder_layout === "custom" ? cfg.folder_template : PRESETS[cfg.folder_layout];
      draft = start;
      cfg = { ...cfg, folder_layout: "custom", folder_template: start };
      update("folder_template", start);
    } else {
      update("folder_layout", v);
    }
  }

  function onDraftInput() {
    clearTimeout(saveTimer);
    if ("error" in renderTemplate(draft, locale)) return;
    saveTimer = setTimeout(() => update("folder_template", draft), 400);
  }

  function insertVariable(name: string) {
    const token = `{${name}}`;
    const el = draftInput;
    const start = el?.selectionStart ?? draft.length;
    const end = el?.selectionEnd ?? draft.length;
    draft = draft.slice(0, start) + token + draft.slice(end);
    onDraftInput();
    requestAnimationFrame(() => {
      el?.focus();
      el?.setSelectionRange(start + token.length, start + token.length);
    });
  }

  $effect(() => {
    // 进入页面或设置被外部改动时同步草稿（正在输入时不覆盖）
    if (cfg && document.activeElement !== draftInput) draft = cfg.folder_template;
    if (cfg && document.activeElement !== rootFolderInput) rootFolderDraft = cfg.gdrive.root_folder_name || "Offload";
    if (cfg && document.activeElement !== clientIdInput) clientIdDraft = cfg.gdrive.client_id ?? "";
    if (cfg && document.activeElement !== clientSecretInput) clientSecretDraft = cfg.gdrive.client_secret ?? "";
  });

  const filterKeys: CloudUploadFilter[] = ["photos_only", "photos_and_raw", "all_media"];
  let filterOptions = $derived(filterKeys.map((value) => ({ value, label: m.settings.cloud.filters[value] })));
  let cloudQuotaPct = $derived(
    cloudStatus?.quota_limit && cloudStatus.quota_usage != null
      ? percent(cloudStatus.quota_usage, cloudStatus.quota_limit)
      : null,
  );
  let cloudFilePct = $derived(
    cloudSnap ? percent(cloudSnap.file_bytes_done, cloudSnap.file_bytes_total) : 0,
  );
  let cloudSpeed = $derived(fmtSpeed(cloudSnap?.speed_bps ?? 0));
  let hasCredsReady = $derived(
    !!(cloudStatus?.has_builtin_credentials || clientIdDraft.trim() || cfg?.gdrive.client_id),
  );

  function statusLabel(j: JobRow): { text: string; tone: string } {
    const st = m.settings.about.status;
    switch (j.status) {
      case "done":
        return { text: st.done, tone: "tone-ok" };
      case "no_new_files":
        return { text: st.no_new_files, tone: "tone-ac" };
      case "failed":
        return { text: st.failed, tone: "tone-dg" };
      case "running":
        return { text: st.running, tone: "tone-ac" };
      case "waiting":
        return { text: st.waiting, tone: "tone-wn" };
      default:
        return { text: st.interrupted, tone: "tone-wn" };
    }
  }
</script>

<div class="window">
  <nav class="sidebar" aria-label={m.settings.navAria}>
    {#each pages as p (p.id)}
      <button class="nav" class:active={page === p.id} aria-current={page === p.id ? "page" : undefined} onclick={() => selectPage(p.id)}>
        {p.label}
      </button>
    {/each}
  </nav>

  <main class="content">
    {#if !cfg}
      <div class="muted">{m.common.loading}</div>
    {:else if page === "backup"}
      <h1 class="title">{m.settings.pages.backup}</h1>

      <section>
        <h2>{m.settings.backup.destinationSection}</h2>
        <div class="group">
          <div class="row">
            <div class="col">
              <span>{m.settings.backup.backupTo}</span>
              <span class="mono muted selectable path">{cfg.target_path ?? m.settings.backup.notSelected}</span>
              {#if target?.configured}
                <span class="small" style="color: {target.connected ? 'var(--ok)' : 'var(--wn)'}">
                  {target.connected
                    ? m.settings.backup.connected(target.free_bytes != null ? fmtBytes(target.free_bytes) : null)
                    : m.settings.backup.disconnectedHint}
                </span>
              {/if}
            </div>
            <button class="btn sm" onclick={changeTarget}>{cfg.target_path ? m.common.changeEllipsis : m.common.chooseEllipsis}</button>
          </div>
          <div class="row">
            <div class="col">
              <span>{m.settings.backup.folderNaming}</span>
              {#if preview && "path" in preview}
                <span class="mono muted small path">{preview.path}</span>
              {/if}
            </div>
            <select
              class="select"
              aria-label={m.settings.backup.folderNaming}
              value={cfg.folder_layout}
              onchange={(e) => selectLayout(e.currentTarget.value as FolderLayout)}
            >
              {#each layoutOptions as o (o.value)}
                <option value={o.value}>{o.label}</option>
              {/each}
            </select>
          </div>
          {#if cfg.folder_layout === "custom"}
            <div class="row stack">
              <input
                class="field mono"
                class:invalid={preview && "error" in preview}
                aria-label={m.settings.backup.customTemplateAria}
                spellcheck="false"
                autocomplete="off"
                placeholder={PRESETS.date}
                bind:this={draftInput}
                bind:value={draft}
                oninput={onDraftInput}
              />
              <div class="vars" role="group" aria-label={m.settings.backup.insertVarAria}>
                {#each variables as v (v.name)}
                  <button class="btn sm" title={v.hint} onclick={() => insertVariable(v.name)}>{v.label}</button>
                {/each}
              </div>
              {#if preview && "error" in preview}
                <span class="small" style="color: var(--dg)">{preview.error}</span>
              {:else}
                <span class="small muted">{m.settings.backup.templateHelp}</span>
              {/if}
            </div>
          {/if}
          <div class="row">
            <div class="col">
              <span>{m.settings.backup.backupProxies}</span>
              <span class="small muted">{m.settings.backup.backupProxiesSub}</span>
            </div>
            <Switch label={m.settings.backup.backupProxies} checked={cfg.backup_proxies} onchange={(v) => update("backup_proxies", v)} />
          </div>
        </div>
      </section>

      <section>
        <h2>{m.settings.backup.afterBackupSection}</h2>
        <div class="group">
          <div class="row">
            <div class="col">
              <span>{m.settings.backup.verifyEach}</span>
              <span class="small muted">{m.settings.backup.verifyEachSub}</span>
            </div>
            <Switch label={m.settings.backup.verifyEach} checked={cfg.verify} onchange={(v) => update("verify", v)} />
          </div>
          <div class="row">
            <div class="col">
              <span>{m.settings.backup.paranoidVerify}</span>
              <span class="small muted">{m.settings.backup.paranoidVerifySub}</span>
            </div>
            <Switch label={m.settings.backup.paranoidVerify} checked={cfg.paranoid_verify} onchange={(v) => update("paranoid_verify", v)} />
          </div>
          <div class="row">
            <div class="col">
              <span>{m.settings.backup.autoEject}</span>
              <span class="small muted">{m.settings.backup.autoEjectSub}</span>
            </div>
            <Switch label={m.settings.backup.autoEject} checked={cfg.auto_eject} onchange={(v) => update("auto_eject", v)} />
          </div>
        </div>
      </section>

      <section>
        <h2>{m.settings.backup.displaySection}</h2>
        <div class="group">
          <div class="row">
            <span>{m.settings.backup.popoverDensity}</span>
            <Segmented label={m.settings.backup.popoverDensity} value={cfg.popover_density} options={densityOptions} onchange={(v) => update("popover_density", v)} />
          </div>
        </div>
      </section>
    {:else if page === "cloud"}
      <h1 class="title">{m.settings.pages.cloud}</h1>

      <section>
        <h2>{m.settings.cloud.accountSection}</h2>
        <div class="group">
          <div class="row">
            <div class="col">
              {#if cloudStatus?.connected}
                <span class="h">{m.settings.cloud.connectedAs(cloudStatus.email ?? cloudStatus.display_name ?? "Google Drive")}</span>
                {#if cloudStatus.quota_limit != null && cloudStatus.quota_usage != null}
                  <span class="small muted num">
                    {m.settings.cloud.quotaLabel(fmtBytes(cloudStatus.quota_usage), fmtBytes(cloudStatus.quota_limit))}
                  </span>
                {/if}
              {:else}
                <span>{m.settings.cloud.notConnected}</span>
                <span class="small muted">{m.settings.cloud.notConnectedSub}</span>
              {/if}
            </div>
            {#if cloudStatus?.connected}
              <button class="btn sm" onclick={disconnectGoogleDrive}>{m.settings.cloud.disconnect}</button>
            {:else}
              <button
                class="btn sm primary"
                disabled={connectingCloud || !hasCredsReady}
                onclick={connectGoogleDrive}
              >
                {connectingCloud ? m.settings.cloud.connecting : m.settings.cloud.connect}
              </button>
            {/if}
          </div>
          {#if cloudStatus?.connected && cloudQuotaPct != null}
            <div class="row stack">
              <div class="bar"><div style:width="{cloudQuotaPct}%"></div></div>
            </div>
          {/if}
        </div>
        <div class="callout tone-ac">
          <Icon name="lock" color="var(--acink)" />
          <div class="body">
            <span class="h">{m.settings.cloud.scopeTitle}</span>
            <span class="small">{m.settings.cloud.scopeBody}</span>
          </div>
        </div>
      </section>

      <section>
        <h2>{m.settings.cloud.credentialsSection}</h2>
        <div class="group">
          {#if cloudStatus?.has_builtin_credentials && !showCustomCreds}
            <div class="row">
              <span class="small muted">{m.settings.cloud.credentialsToggle}</span>
              <button class="btn sm" onclick={() => (showCustomCreds = true)}>{m.common.changeEllipsis}</button>
            </div>
          {:else}
            <div class="row stack">
              <div class="row-inline">
                <span class="small muted">{m.settings.cloud.credentialsHint}</span>
                <button class="btn sm" onclick={importCredentials}>{m.settings.cloud.importJson}</button>
              </div>
              <label class="col field-group">
                <span class="caption muted">{m.settings.cloud.clientIdLabel}</span>
                <input
                  class="field mono"
                  spellcheck="false"
                  autocomplete="off"
                  placeholder="xxxx.apps.googleusercontent.com"
                  bind:this={clientIdInput}
                  bind:value={clientIdDraft}
                  oninput={scheduleCloudDraftSave}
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
                  bind:this={clientSecretInput}
                  bind:value={clientSecretDraft}
                  oninput={scheduleCloudDraftSave}
                />
              </label>
            </div>
          {/if}
        </div>
      </section>

      <section>
        <h2>{m.settings.cloud.syncSection}</h2>
        <div class="group">
          <div class="row">
            <div class="col">
              <span>{m.settings.cloud.enableAutoUpload}</span>
              <span class="small muted">{m.settings.cloud.enableAutoUploadSub}</span>
            </div>
            <Switch
              label={m.settings.cloud.enableAutoUpload}
              checked={cfg.gdrive.enabled}
              onchange={(v) => updateGdrive({ enabled: v })}
            />
          </div>
          <div class="row">
            <div class="col">
              <span>{m.settings.cloud.filterLabel}</span>
              <span class="small muted">{m.settings.cloud.filterSub}</span>
            </div>
            <select
              class="select"
              aria-label={m.settings.cloud.filterLabel}
              value={cfg.gdrive.filter}
              onchange={(e) => updateGdrive({ filter: e.currentTarget.value as CloudUploadFilter })}
            >
              {#each filterOptions as o (o.value)}
                <option value={o.value}>{o.label}</option>
              {/each}
            </select>
          </div>
          <div class="row stack">
            <div class="col">
              <span>{m.settings.cloud.rootFolderLabel}</span>
              <span class="small muted">{m.settings.cloud.rootFolderSub}</span>
            </div>
            <input
              class="field mono"
              spellcheck="false"
              autocomplete="off"
              placeholder="Offload"
              bind:this={rootFolderInput}
              bind:value={rootFolderDraft}
              oninput={scheduleCloudDraftSave}
            />
          </div>
        </div>
      </section>

      <section>
        <h2>{m.settings.cloud.queueSection}</h2>
        <div class="group">
          <div class="row">
            <div class="col">
              <span class="num">
                {m.settings.cloud.queueStats(
                  cloudSnap?.pending_count ?? 0,
                  cloudSnap?.done_count ?? 0,
                  cloudSnap?.failed_count ?? 0,
                )}
              </span>
              {#if cloudSnap?.state === "uploading" && cloudSnap.current_file}
                <span class="small muted mono">
                  {m.settings.cloud.uploadingNow(cloudSnap.current_file, cloudFilePct)}
                  {#if cloudSnap.speed_bps > 0} · {cloudSpeed.value} {cloudSpeed.unit}{/if}
                </span>
              {:else if cloudSnap?.state === "waiting_local"}
                <span class="small" style="color: var(--wn)">{m.settings.cloud.waitingLocalHint}</span>
              {:else if cloudSnap?.state === "auth_required"}
                <span class="small" style="color: var(--dg)">{cloudSnap.last_error ?? m.settings.cloud.authRequiredHint}</span>
              {:else if cloudSnap?.last_error}
                <span class="small" style="color: var(--dg)">{cloudSnap.last_error}</span>
              {:else if cloudStatus?.connected && cfg.gdrive.enabled}
                <span class="small muted">{m.settings.cloud.idleHint}</span>
              {/if}
            </div>
            <div class="btn-row">
              {#if cloudSnap?.state === "uploading" || cloudSnap?.state === "paused"}
                {#if cloudSnap.paused}
                  <button class="btn sm primary" onclick={() => api.cloudResume()}>{m.settings.cloud.resume}</button>
                {:else}
                  <button class="btn sm" onclick={() => api.cloudPause()}>{m.settings.cloud.pause}</button>
                {/if}
              {/if}
              {#if (cloudSnap?.failed_count ?? 0) > 0}
                <button class="btn sm" onclick={() => api.cloudRetry()}>{m.settings.cloud.retryFailed}</button>
              {/if}
            </div>
          </div>
          {#if cloudSnap?.state === "uploading"}
            <div class="row stack">
              <div class="bar"><div style:width="{cloudFilePct}%"></div></div>
            </div>
          {/if}
          <div class="row">
            <div class="col">
              <span>{m.settings.cloud.scanExisting}</span>
              <span class="small muted">{m.settings.cloud.scanExistingSub}</span>
            </div>
            <button
              class="btn sm"
              disabled={!cloudStatus?.connected || !cfg.gdrive.enabled || !target?.connected}
              onclick={() => api.cloudScanLocal()}
            >
              {m.settings.cloud.scanExistingBtn}
            </button>
          </div>
        </div>
      </section>
    {:else if page === "general"}
      <h1 class="title">{m.settings.pages.general}</h1>
      <section>
        <h2>{m.settings.general.languageSection}</h2>
        <div class="group">
          <div class="row">
            <div class="col">
              <span>{m.settings.general.languageLabel}</span>
              <span class="small muted">{m.settings.general.languageSub}</span>
            </div>
            <select
              class="select"
              aria-label={m.settings.general.languageLabel}
              value={cfg.language}
              onchange={(e) => update("language", e.currentTarget.value as Language)}
            >
              {#each langOpts as o (o.value)}
                <option value={o.value}>{o.label}</option>
              {/each}
            </select>
          </div>
        </div>
      </section>
      <section>
        <h2>{m.settings.general.startupSection}</h2>
        <div class="group">
          <div class="row">
            <div class="col">
              <span>{m.settings.general.launchAtLogin}</span>
              <span class="small muted">{m.settings.general.launchAtLoginSub}</span>
            </div>
            <Switch label={m.settings.general.launchAtLogin} checked={cfg.launch_at_login} onchange={(v) => update("launch_at_login", v)} />
          </div>
          <div class="row">
            <span>{m.settings.general.onboardingLabel}</span>
            <button class="btn sm" onclick={() => api.showOnboarding()}>{m.settings.general.showOnboarding}</button>
          </div>
        </div>
      </section>
      <section>
        <h2>{m.settings.general.tipsSection}</h2>
        <div class="callout tone-ac">
          <Icon name="info" color="var(--acink)" />
          <div class="body">
            <span class="h">{m.settings.general.photosTipTitle}</span>
            <span class="small">{m.settings.general.photosTipBody}</span>
          </div>
        </div>
      </section>
    {:else if page === "notifications"}
      <h1 class="title">{m.settings.pages.notifications}</h1>
      <section>
        <div class="group">
          <div class="row">
            <div class="col">
              <span>{m.settings.notifications.onStart}</span>
              <span class="small muted">{m.settings.notifications.onStartPreview}</span>
            </div>
            <Switch label={m.settings.notifications.onStartAria} checked={cfg.notify_start} onchange={(v) => update("notify_start", v)} />
          </div>
          <div class="row">
            <div class="col">
              <span>{m.settings.notifications.onFinish}</span>
              <span class="small muted">{m.settings.notifications.onFinishPreview}</span>
            </div>
            <Switch label={m.settings.notifications.onFinishAria} checked={cfg.notify_finish} onchange={(v) => update("notify_finish", v)} />
          </div>
        </div>
        <p class="small muted">{m.settings.notifications.systemHint}</p>
      </section>
    {:else if page === "about"}
      <h1 class="title">{m.settings.pages.about}</h1>
      <div class="about">
        <div class="plate tone-ac big"><Icon name="card-up" size={28} /></div>
        <div class="col">
          <span class="h">Offload {info?.version ?? ""}</span>
          <span class="small muted">{m.settings.about.tagline}</span>
        </div>
      </div>

      <section>
        <h2>{m.settings.about.recentSection}</h2>
        {#if jobs.length === 0}
          <div class="group"><div class="row muted">{m.settings.about.noHistory}</div></div>
        {:else}
          <div class="group">
            {#each jobs as j (j.id)}
              {@const s = statusLabel(j)}
              <div class="row">
                <div class="col">
                  <span>{j.card_name ?? m.common.cardDefault}</span>
                  <span class="small muted num">
                    {m.settings.about.jobSummary(fmtWhen(j.started_at, locale), j.copied, j.skipped, j.bytes ? fmtBytes(j.bytes) : null)}
                  </span>
                  {#if j.error}<span class="small" style="color: var(--dg)">{j.error}</span>{/if}
                </div>
                <span class="chip {s.tone}">{s.text}</span>
              </div>
            {/each}
          </div>
        {/if}
      </section>

      {#if info}
        <section>
          <h2>{m.settings.about.manifestSection}</h2>
          <div class="group">
            <div class="row">
              <div class="col">
                <span>{m.settings.about.filesRecorded(info.files_recorded)}</span>
                <span class="mono muted small selectable path">{info.manifest_path}</span>
              </div>
            </div>
          </div>
        </section>
      {/if}
      <div>
        <button class="btn sm" onclick={() => api.quit()}>{m.common.quitApp}</button>
      </div>
    {/if}

    {#if error}
      <div class="callout tone-dg" role="alert">
        <Icon name="alert-circle" color="var(--dg)" />
        <div class="body"><span class="small">{error}</span></div>
      </div>
    {/if}
  </main>
</div>

<style>
  .window {
    display: flex;
    min-height: 100vh;
    background: var(--s1);
  }
  .sidebar {
    width: 168px;
    flex-shrink: 0;
    padding: 16px 12px;
    display: flex;
    flex-direction: column;
    gap: 4px;
    border-right: 1px solid var(--hair);
  }
  .nav {
    height: 36px;
    display: flex;
    align-items: center;
    padding: 0 12px;
    border: 0;
    border-radius: var(--r-md);
    background: transparent;
    color: var(--mut);
    text-align: left;
  }
  .nav:hover {
    background: var(--s3);
  }
  .nav.active {
    background: var(--acsoft);
    color: var(--acink);
    font-weight: 600;
  }
  .content {
    flex-grow: 1;
    min-width: 0;
    padding: 20px 24px 24px;
    display: flex;
    flex-direction: column;
    gap: 20px;
    overflow-y: auto;
    max-height: 100vh;
  }
  h1 {
    margin: 0;
  }
  section {
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  h2 {
    margin: 0;
    font-size: 13px;
    line-height: 18px;
    font-weight: 600;
  }
  .group {
    background: var(--s2);
    border-radius: var(--r-lg);
    display: flex;
    flex-direction: column;
  }
  .row {
    min-height: 48px;
    padding: 8px 12px;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
  }
  .row + .row {
    border-top: 1px solid var(--hair);
  }
  .col {
    display: flex;
    flex-direction: column;
    min-width: 0;
  }
  .path {
    overflow-wrap: anywhere;
  }
  .row.stack {
    flex-direction: column;
    align-items: stretch;
    gap: 8px;
    padding-top: 12px;
    padding-bottom: 12px;
  }
  .select,
  .field {
    height: 28px;
    border: 1px solid var(--bs);
    border-radius: var(--r-md);
    background: var(--s2);
    color: var(--ink);
    font: inherit;
  }
  .select {
    padding: 0 8px;
    flex-shrink: 0;
  }
  .field {
    width: 100%;
    padding: 0 10px;
    font-family: var(--mono);
  }
  .field.invalid {
    border-color: var(--dg);
  }
  .vars {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
  }
  .h {
    font-weight: 600;
  }
  p {
    margin: 0;
  }
  .about {
    display: flex;
    align-items: center;
    gap: 12px;
  }
  .big {
    width: 52px;
    height: 52px;
    border-radius: var(--r-lg);
  }
  .chip {
    font-size: 11px;
    line-height: 14px;
    padding: 3px 8px;
    border-radius: 999px;
    font-weight: 600;
    flex-shrink: 0;
  }
  .row-inline {
    display: flex;
    align-items: flex-start;
    justify-content: space-between;
    gap: 12px;
  }
  .field-group {
    gap: 4px;
  }
  .btn-row {
    display: flex;
    align-items: center;
    gap: 6px;
    flex-shrink: 0;
  }
  .bar {
    height: 4px;
    border-radius: 2px;
    background: var(--s3);
    overflow: hidden;
  }
  .bar > div {
    height: 100%;
    border-radius: 2px;
    background: var(--ac);
    transition: width 0.2s linear;
  }
</style>
