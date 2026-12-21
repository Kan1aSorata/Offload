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
    type CloudProviderId,
    type MultiCloudSnapshot,
    type UpdateSnapshot,
  } from "./lib/api";
  import { applyHtmlLang, detectBrowserLocale, languageOptions, messages, resolveLocale } from "./lib/i18n";
  import Switch from "./lib/Switch.svelte";
  import Segmented from "./lib/Segmented.svelte";
  import Icon from "./lib/Icon.svelte";
  import CloudSettings from "./lib/CloudSettings.svelte";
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
  let cloudStatuses = $state<Record<CloudProviderId, CloudAccountStatus>>({} as Record<CloudProviderId, CloudAccountStatus>);
  let multiCloudSnap = $state<MultiCloudSnapshot | null>(null);
  let jobs = $state<JobRow[]>([]);
  let info = $state<AppInfo | null>(null);
  let updateSnap = $state<UpdateSnapshot | null>(null);
  let backupSnap = $state<Snapshot | null>(null);
  let error = $state("");

  let locale = $derived(resolveLocale(cfg?.language, systemLocale));
  let m = $derived(messages(locale));
  let pages = $derived(pageIds.map((id) => ({ id, label: m.settings.pages[id] })));
  let langOpts = $derived(languageOptions(locale));
  let variables = $derived(variablesFor(locale));

  $effect(() => {
    applyHtmlLang(locale);
  });

  async function refresh() {
    const [c, t, sys, mcs, s, upd] = await Promise.all([
      api.getSettings(),
      api.targetStatus(),
      api.getSystemLocale(),
      api.getMultiCloudState(),
      api.getState(),
      api.getUpdateState(),
    ]);
    cfg = c;
    target = t;
    multiCloudSnap = mcs;
    backupSnap = s;
    updateSnap = upd;
    if (sys) systemLocale = sys;
    if (page === "about") loadAbout();
    if (page === "cloud") loadCloud();
  }

  async function loadCloud() {
    const [list, mcs] = await Promise.all([api.cloudStatuses(true), api.getMultiCloudState()]);
    const map = {} as Record<CloudProviderId, CloudAccountStatus>;
    for (const item of list) map[item.provider] = item;
    cloudStatuses = map;
    multiCloudSnap = mcs;
  }

  async function loadAbout() {
    [jobs, info, updateSnap] = await Promise.all([api.recentJobs(20), api.appInfo(), api.getUpdateState()]);
  }

  onMount(() => {
    refresh();
    let prevState = "";
    const subs = [
      on<Config>("settings-changed", (c) => {
        cfg = c;
        api.targetStatus().then((t) => (target = t));
      }),
      on<MultiCloudSnapshot>("multi-cloud-progress", (s) => {
        multiCloudSnap = s;
      }),
      on<UpdateSnapshot>("update-state", (u) => {
        updateSnap = u;
      }),
      on("window-shown", refresh),
      on<string>("settings-page", (p) => selectPage(p as Page)),
      on("volumes-changed", () => {
        // 外置盘插拔时刷新目标盘连接状态与可用空间
        api.targetStatus().then((t) => (target = t));
      }),
      on<Snapshot>("backup-progress", (s) => {
        backupSnap = s;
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
  });

  let backupBusy = $derived(
    !!backupSnap &&
      (backupSnap.state === "detected" ||
        backupSnap.state === "scanning" ||
        backupSnap.state === "copying" ||
        backupSnap.state === "verifying" ||
        backupSnap.state === "ejecting"),
  );
  let updatePct = $derived(
    updateSnap?.total_bytes ? percent(updateSnap.downloaded_bytes, updateSnap.total_bytes) : null,
  );
  let hasAvailableUpdate = $derived(updateSnap?.phase === "available" && !!updateSnap.available_version);

  async function checkUpdates() {
    error = "";
    try {
      updateSnap = await api.checkForUpdates();
    } catch (e) {
      error = String(e);
    }
  }

  async function installUpdateNow() {
    error = "";
    try {
      await api.installUpdate();
    } catch (e) {
      error = String(e);
    }
  }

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
        <span class="nav-label">{p.label}</span>
        {#if p.id === "about" && hasAvailableUpdate}
          <span class="nav-dot" aria-hidden="true"></span>
        {/if}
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
      <CloudSettings
        {cfg}
        {locale}
        {target}
        multiCloud={multiCloudSnap}
        statuses={cloudStatuses}
        onConfigChange={(next) => (cfg = next)}
        onRefreshStatuses={loadCloud}
        onError={(msg) => (error = msg)}
      />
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
        <h2>{m.settings.general.updatesSection}</h2>
        <div class="group">
          <div class="row">
            <div class="col">
              <span>{m.settings.general.autoCheckUpdates}</span>
              <span class="small muted">{m.settings.general.autoCheckUpdatesSub}</span>
            </div>
            <Switch
              label={m.settings.general.autoCheckUpdates}
              checked={cfg.auto_check_updates}
              onchange={(v) => update("auto_check_updates", v)}
            />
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
        <h2>{m.settings.about.updateSection}</h2>
        <div class="group">
          <div class="row">
            <div class="col">
              {#if updateSnap?.phase === "checking"}
                <span>{m.settings.about.updateChecking}</span>
              {:else if updateSnap?.phase === "available" && updateSnap.available_version}
                <span class="h" style="color: var(--acink)">{m.settings.about.updateAvailable(updateSnap.available_version)}</span>
                <span class="small muted">{m.settings.about.updateCurrentVersion(info?.version ?? updateSnap.current_version)}</span>
              {:else if updateSnap?.phase === "downloading"}
                <span class="num">
                  {m.settings.about.updateDownloading(
                    fmtBytes(updateSnap.downloaded_bytes),
                    updateSnap.total_bytes ? fmtBytes(updateSnap.total_bytes) : null,
                    updatePct,
                  )}
                </span>
              {:else if updateSnap?.phase === "installing"}
                <span>{m.settings.about.updateInstalling}</span>
              {:else if updateSnap?.phase === "up_to_date"}
                <span style="color: var(--ok)">{m.settings.about.updateUpToDate}</span>
                {#if updateSnap.last_checked_at}
                  <span class="small muted num">{m.settings.about.updateLastChecked(fmtWhen(updateSnap.last_checked_at, locale))}</span>
                {/if}
              {:else if updateSnap?.phase === "error"}
                <span style="color: var(--dg)">{updateSnap.error ?? m.settings.about.updateCurrentVersion(info?.version ?? updateSnap.current_version)}</span>
                {#if updateSnap.last_checked_at}
                  <span class="small muted num">{m.settings.about.updateLastChecked(fmtWhen(updateSnap.last_checked_at, locale))}</span>
                {/if}
              {:else}
                <span>{m.settings.about.updateCurrentVersion(info?.version ?? updateSnap?.current_version ?? "")}</span>
                {#if updateSnap?.last_checked_at}
                  <span class="small muted num">{m.settings.about.updateLastChecked(fmtWhen(updateSnap.last_checked_at, locale))}</span>
                {/if}
              {/if}
              {#if backupBusy && (updateSnap?.phase === "available" || (updateSnap?.phase === "error" && updateSnap.available_version))}
                <span class="small" style="color: var(--wn)">{m.settings.about.updateBackupBusy}</span>
              {/if}
            </div>
            <div class="btn-row">
              {#if updateSnap?.phase === "available"}
                <button class="btn sm primary" disabled={backupBusy} onclick={installUpdateNow}>
                  {m.settings.about.updateInstallBtn}
                </button>
                <button class="btn sm" onclick={checkUpdates}>{m.settings.about.updateCheckBtn}</button>
              {:else if updateSnap?.phase === "checking"}
                <button class="btn sm" disabled>{m.settings.about.updateCheckingBtn}</button>
              {:else if updateSnap?.phase === "downloading" || updateSnap?.phase === "installing"}
                <!-- 下载/安装进行中不提供重复点击 -->
              {:else if updateSnap?.phase === "error" && updateSnap.available_version}
                <button class="btn sm primary" disabled={backupBusy} onclick={installUpdateNow}>
                  {m.settings.about.updateRetryBtn}
                </button>
                <button class="btn sm" onclick={checkUpdates}>{m.settings.about.updateCheckBtn}</button>
              {:else if updateSnap?.phase === "error"}
                <button class="btn sm" onclick={checkUpdates}>{m.settings.about.updateRetryBtn}</button>
              {:else}
                <button class="btn sm" onclick={checkUpdates}>{m.settings.about.updateCheckBtn}</button>
              {/if}
            </div>
          </div>
          {#if updateSnap?.phase === "downloading" || updateSnap?.phase === "installing"}
            <div class="row stack">
              <div class="bar" class:indeterminate={updateSnap.phase === "installing" || updatePct == null}>
                <div style:width="{updateSnap.phase === 'installing' ? 35 : (updatePct ?? 30)}%"></div>
              </div>
            </div>
          {/if}
          {#if updateSnap?.notes && (updateSnap.phase === "available" || updateSnap.phase === "downloading" || updateSnap.phase === "installing")}
            <div class="row stack">
              <span class="caption muted">{m.settings.about.updateNotesTitle}</span>
              <pre class="release-notes selectable">{updateSnap.notes}</pre>
            </div>
          {/if}
        </div>
      </section>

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
    justify-content: space-between;
    gap: 8px;
    padding: 0 12px;
    border: 0;
    border-radius: var(--r-md);
    background: transparent;
    color: var(--mut);
    text-align: left;
  }
  .nav-label {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .nav-dot {
    width: 7px;
    height: 7px;
    border-radius: 50%;
    background: var(--ac);
    flex-shrink: 0;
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
  .bar.indeterminate > div {
    animation: bar-slide 1.2s ease-in-out infinite;
  }
  @keyframes bar-slide {
    from {
      transform: translateX(-100%);
    }
    to {
      transform: translateX(340%);
    }
  }
  .release-notes {
    margin: 0;
    padding: 8px 10px;
    border-radius: var(--r-md);
    background: var(--s1);
    color: var(--ink);
    font-family: var(--sans);
    font-size: 12px;
    line-height: 17px;
    white-space: pre-wrap;
    word-break: break-word;
    max-height: 160px;
    overflow-y: auto;
  }
</style>
