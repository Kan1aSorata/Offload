<script lang="ts">
  import { onMount } from "svelte";
  import {
    api,
    on,
    fmtBytes,
    fmtSpeed,
    fmtDuration,
    fmtWhen,
    shortPath,
    percent,
    type Snapshot,
    type CloudProviderId,
    type CloudSnapshot,
    type MultiCloudSnapshot,
    type Config,
    type TargetStatus,
    type JobRow,
    type Locale,
    type UpdateSnapshot,
  } from "./lib/api";
  import { applyHtmlLang, detectBrowserLocale, messages, resolveLocale } from "./lib/i18n";
  import Icon from "./lib/Icon.svelte";
  import Ring from "./lib/Ring.svelte";

  let snap = $state<Snapshot | null>(null);
  let multiCloud = $state<MultiCloudSnapshot | null>(null);
  let updateSnap = $state<UpdateSnapshot | null>(null);
  let updateError = $state("");
  let cfg = $state<Config | null>(null);
  let systemLocale = $state<Locale>(detectBrowserLocale());
  let target = $state<TargetStatus | null>(null);
  let lastJob = $state<JobRow | null>(null);
  let visible = $state(!("__TAURI_INTERNALS__" in window));
  let prevState = "";
  let panel: HTMLDivElement;

  let locale = $derived(resolveLocale(cfg?.language, systemLocale));
  let m = $derived(messages(locale));

  $effect(() => {
    applyHtmlLang(locale);
  });

  async function refresh() {
    const [s, c, t, jobs, sys, mcs, upd] = await Promise.all([
      api.getState(),
      api.getSettings(),
      api.targetStatus(),
      api.recentJobs(1),
      api.getSystemLocale(),
      api.getMultiCloudState(),
      api.getUpdateState(),
    ]);
    snap = s;
    prevState = s.state;
    cfg = c;
    target = t;
    lastJob = jobs[0] ?? null;
    multiCloud = mcs;
    updateSnap = upd;
    if (sys) systemLocale = sys;
  }

  onMount(() => {
    refresh();
    let lastHeight = 0;
    const syncHeight = () => {
      const h = Math.ceil(panel.getBoundingClientRect().height);
      if (h > 0 && h !== lastHeight) {
        lastHeight = h;
        api.fitPopover(h);
      }
    };
    const subs = [
      on<Snapshot>("backup-progress", (s) => {
        snap = s;
        // 状态切换时刷新目标盘状态和最近记录
        if (s.state !== prevState) {
          prevState = s.state;
          api.targetStatus().then((t) => (target = t));
          if (s.state === "idle") api.recentJobs(1).then((j) => (lastJob = j[0] ?? null));
        }
      }),
      on<MultiCloudSnapshot>("multi-cloud-progress", (mcs) => {
        multiCloud = mcs;
      }),
      on<UpdateSnapshot>("update-state", (u) => {
        updateSnap = u;
        if (u.phase !== "error") updateError = "";
      }),
      on<Config>("settings-changed", (c) => {
        cfg = c;
        if (visible) api.targetStatus().then((t) => (target = t));
      }),
      on("volumes-changed", () => {
        api.targetStatus().then((t) => (target = t));
      }),
      on("popover-shown", () => {
        visible = true;
        refresh().then(syncHeight);
      }),
      on("popover-hidden", () => {
        visible = false;
      }),
    ];
    // 窗口高度跟随内容（缓存去重，避免重复调用 set_size）
    const ro = new ResizeObserver(syncHeight);
    ro.observe(panel);
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") api.hidePopover();
    };
    window.addEventListener("keydown", onKey);
    return () => {
      ro.disconnect();
      window.removeEventListener("keydown", onKey);
      subs.forEach((p) => p.then((u) => u()));
    };
  });

  let phase = $derived(snap?.state ?? "idle");
  let density = $derived(cfg?.popover_density ?? "standard");
  let pct = $derived(snap ? percent(snap.bytes_done, snap.bytes_total) : 0);
  let speed = $derived(fmtSpeed(snap?.speed_bps ?? 0));
  // 当前文件已写完、正在刷盘或回读校验：总进度此时不动，单独显示
  let checking = $derived(phase === "copying" && !!snap?.file_stage && snap.file_stage !== "copying");
  let filePct = $derived(snap ? percent(snap.file_bytes_done, snap.file_bytes_total) : 0);
  let stageLabel = $derived(m.popover.stageLabel(snap?.file_stage));
  // 小文件一闪而过，只给大文件显示单文件进度条
  let showFileBar = $derived(phase === "copying" && (snap?.file_bytes_total ?? 0) >= 100e6);
  let card = $derived(snap?.card_name ?? m.common.cardDefault);
  let cap = $derived(snap && snap.card_capacity > 0 ? ` · ${fmtBytes(snap.card_capacity).replace(".0 ", " ")}` : "");
  let targetName = $derived(snap?.target_name ?? target?.name ?? m.common.targetDefault);

  let subtitle = $derived.by(() => {
    if (!snap) return "";
    if (snap.paused) return m.popover.subtitlePaused;
    switch (phase) {
      case "detected":
      case "scanning":
        return m.popover.subtitleScanning;
      case "copying":
        return checking ? m.popover.subtitleVerifying : m.popover.subtitleCopying;
      case "verifying":
        return m.popover.subtitleVerifying;
      case "ejecting":
        return m.popover.subtitleEjecting;
      default:
        return "";
    }
  });

  let failTitle = $derived.by(() => {
    const f = snap?.fail;
    if (!f) return snap?.last_error ?? m.popover.defaultFailTitle;
    return m.popover.failTitle(f);
  });

  let failSub = $derived.by(() => {
    const f = snap?.fail;
    if (!f) return "";
    return m.popover.failSub(f);
  });

  async function chooseOtherTarget() {
    const c = await api.pickTargetFolder();
    if (c && phase === "failed") await api.retry();
  }

  let backupBusy = $derived(
    phase === "detected" || phase === "scanning" || phase === "copying" || phase === "verifying" || phase === "ejecting",
  );
  let updatePct = $derived(
    updateSnap?.total_bytes ? percent(updateSnap.downloaded_bytes, updateSnap.total_bytes) : null,
  );
  let showUpdateBar = $derived.by(() => {
    if (!updateSnap) return false;
    if (updateSnap.phase === "downloading" || updateSnap.phase === "installing") return true;
    if (
      updateSnap.phase === "available" &&
      updateSnap.available_version &&
      cfg?.skipped_update_version !== updateSnap.available_version &&
      !backupBusy
    ) {
      return true;
    }
    return false;
  });

  async function startUpdate() {
    updateError = "";
    try {
      await api.installUpdate();
    } catch (e) {
      updateError = String(e);
    }
  }

  async function skipUpdate() {
    const v = updateSnap?.available_version;
    if (!v) return;
    updateError = "";
    cfg = await api.skipUpdateVersion(v);
  }

  const PROVIDER_NAMES: Record<CloudProviderId, Record<Locale, string>> = {
    google_drive: { zh: "Google Drive", ja: "Google ドライブ", en: "Google Drive" },
    webdav: { zh: "WebDAV", ja: "WebDAV", en: "WebDAV" },
    s3: { zh: "S3 对象存储", ja: "S3 ストレージ", en: "S3 Storage" },
    onedrive: { zh: "OneDrive", ja: "OneDrive", en: "OneDrive" },
    baidu_pan: { zh: "百度网盘", ja: "Baidu Pan", en: "Baidu Pan" },
    aliyun_drive: { zh: "阿里云盘", ja: "Aliyun Drive", en: "Aliyun Drive" },
    dropbox: { zh: "Dropbox", ja: "Dropbox", en: "Dropbox" },
  };

  function cloudTitleFor(c: CloudSnapshot): string {
    if (!c.provider) return m.popover.cloudTitle;
    return PROVIDER_NAMES[c.provider]?.[locale] ?? c.provider;
  }

  function cloudSubtitleFor(c: CloudSnapshot): string {
    switch (c.state) {
      case "uploading":
        return m.popover.cloudUploading(c.pending_count);
      case "paused":
        return m.popover.cloudPaused(c.pending_count);
      case "waiting_schedule":
        return m.popover.cloudWaitingSchedule(c.pending_count);
      case "waiting_local":
        return m.popover.cloudWaitingLocal(c.pending_count);
      case "auth_required":
        return m.popover.cloudAuthRequired;
      case "error":
        return m.popover.cloudError(c.failed_count || 1);
      default:
        return m.popover.cloudSynced(c.done_count);
    }
  }

  let visibleClouds = $derived.by(() => {
    if (!multiCloud) return [] as CloudSnapshot[];
    return multiCloud.providers.filter(
      (c) =>
        c.enabled &&
        (c.state === "uploading" ||
          c.state === "paused" ||
          c.state === "waiting_schedule" ||
          c.state === "waiting_local" ||
          c.state === "auth_required" ||
          c.state === "error" ||
          (phase === "idle" && c.connected && c.done_count > 0)),
    );
  });
</script>

<div class="panel" bind:this={panel}>
  {#if !snap}
    <div class="header">
      <div class="plate tone-ac"><Icon name="card-up" /></div>
      <div class="grow"><div class="h">Offload</div></div>
    </div>
  {:else if phase === "idle"}
    <!-- 空闲：等待插卡 -->
    <div class="header">
      <div class="plate tone-ac"><Icon name="card-up" /></div>
      <div class="grow">
        <div class="h">Offload</div>
        <div class="caption muted">{m.popover.idleSubtitle}</div>
      </div>
      <button class="icon-btn" aria-label={m.common.settings} onclick={() => api.openSettings()}><Icon name="gear" /></button>
    </div>

    {#if target && !target.configured}
      <div class="callout tone-wn">
        <Icon name="alert-circle" color="var(--wn)" />
        <div class="body">
          <div class="h">{m.popover.noTargetTitle}</div>
          <div class="small">{m.popover.noTargetSub}</div>
        </div>
      </div>
      <button class="btn primary" onclick={() => api.pickTargetFolder()}>{m.popover.chooseTarget}</button>
    {:else}
      <div class="empty">
        <div class="h">{m.popover.insertCardTitle}</div>
        <div class="small muted">{m.popover.insertCardSub}</div>
      </div>

      <div class="card">
        <div class="kv">
          <span>{m.popover.backupTo}</span>
          <span class="status">
            <span class="dot" class:off={!target?.connected}></span>{targetName}
          </span>
        </div>
        {#if target?.connected && target.free_bytes != null}
          <div class="kv"><span>{m.popover.availableSpace}</span><span class="num">{fmtBytes(target.free_bytes)}</span></div>
        {:else if target && !target.connected}
          <div class="kv"><span>{m.popover.status}</span><span style="color: var(--wn)">{m.popover.disconnected}</span></div>
        {/if}
        {#if density !== "compact" && lastJob}
          <div class="divider"></div>
          <div class="kv">
            <span>{m.popover.lastBackup}</span>
            <span class="num">{lastJob.card_name ?? m.common.cardDefault} · {fmtWhen(lastJob.finished_at ?? lastJob.started_at, locale)}</span>
          </div>
          {#if density === "detailed"}
            <div class="kv">
              <span>{m.popover.result}</span>
              <span class="num">
                {lastJob.status === "done"
                  ? m.popover.lastJobDone(lastJob.copied, fmtBytes(lastJob.bytes))
                  : lastJob.status === "no_new_files"
                    ? m.popover.noNewFiles
                    : (lastJob.error ?? m.popover.incomplete)}
              </span>
            </div>
          {/if}
        {/if}
      </div>

      <div class="actions">
        <button class="btn grow" onclick={() => api.openBackupDir()}>{m.popover.openBackupDir}</button>
        <button class="btn text" onclick={() => api.openSettings()}>{m.common.settingsEllipsis}</button>
      </div>
    {/if}
    <div class="footer caption muted">{m.popover.footerIdle}</div>
  {:else if phase === "detected" || phase === "scanning"}
    <div class="header">
      <div class="plate tone-ac"><Icon name="card-scan" /></div>
      <div class="grow">
        <div class="h">{card}{cap}</div>
        <div class="caption muted">{subtitle}</div>
      </div>
    </div>
    <div class="hero">
      <Ring indeterminate={visible} label={m.popover.scanningAria} />
      <div class="hero-text">
        <div class="h">{m.popover.readingListTitle}</div>
        <div class="small muted">{m.popover.readingListSub}</div>
      </div>
    </div>
    <div class="footer caption muted">{m.popover.footerKeepCard}</div>
  {:else if phase === "copying" || phase === "verifying" || phase === "ejecting"}
    <!-- 备份中 -->
    <div class="header">
      <div class="plate tone-ac"><Icon name="card-up" /></div>
      <div class="grow">
        <div class="h">{card}{cap}</div>
        <div class="caption muted">{subtitle}</div>
      </div>
      {#if phase === "copying"}
        {#if snap.paused}
          <button class="icon-btn" aria-label={m.popover.resumeBackupAria} onclick={() => api.resume()}><Icon name="play" /></button>
        {:else}
          <button class="icon-btn" aria-label={m.popover.pauseBackupAria} onclick={() => api.pause()}><Icon name="pause" /></button>
        {/if}
      {/if}
    </div>

    <div class="hero">
      <Ring {pct} indeterminate={visible && phase === "ejecting"} label={m.popover.backupProgressAria} />
      <div class="hero-text">
        {#if checking}
          <div class="h">{snap.file_stage === "syncing" ? m.popover.writingDisk : m.popover.verifyingPct(filePct)}</div>
        {:else if phase === "copying"}
          <div class="num speed">
            <span class="display">{snap.paused ? "0" : speed.value}</span>
            <span class="muted">{speed.unit}</span>
          </div>
        {:else}
          <div class="h">{phase === "verifying" ? m.popover.checkingFiles : m.popover.ejectingCard}</div>
        {/if}
        <div class="small muted num">{fmtBytes(snap.bytes_done)} / {fmtBytes(snap.bytes_total)}</div>
        {#if phase === "copying" && !snap.paused && snap.eta_secs != null}
          <div class="small muted">{m.popover.etaRemaining(fmtDuration(snap.eta_secs, locale))}</div>
        {:else if snap.paused}
          <div class="small muted">{m.popover.pausedHint}</div>
        {/if}
      </div>
    </div>

    {#if density !== "compact"}
      <div class="card">
        {#if snap.current_file && phase === "copying"}
          <div class="current">
            <div class="caption muted">{stageLabel}</div>
            <div class="mono ellipsis">{snap.current_file}</div>
            {#if showFileBar}
              <div
                class="file-bar"
                class:indeterminate={visible && snap.file_stage === "syncing"}
                role="progressbar"
                aria-label={m.popover.stageProgressAria(stageLabel)}
                aria-valuemin="0"
                aria-valuemax="100"
                aria-valuenow={snap.file_stage === "syncing" ? undefined : filePct}
              >
                <div style:width="{snap.file_stage === 'syncing' ? 30 : filePct}%"></div>
              </div>
            {/if}
          </div>
          <div class="divider"></div>
        {/if}
        <div class="kv"><span>{m.popover.copied}</span><span class="num">{m.popover.copiedCount(snap.files_done, snap.files_total)}</span></div>
        <div class="kv"><span>{m.popover.backupTo}</span><span>{targetName}</span></div>
        <div class="kv">
          <span>{m.popover.verify}</span>
          <span>{cfg?.verify ? (cfg.paranoid_verify ? m.popover.verifyParanoid : m.popover.verifyStandard) : m.popover.verifyOff}</span>
        </div>
        {#if density === "detailed"}
          <div class="kv"><span>{m.popover.skipped}</span><span class="num">{m.popover.skippedBackedUp(snap.files_skipped)}</span></div>
          <div class="kv"><span>{m.popover.elapsed}</span><span class="num">{fmtDuration(snap.elapsed_secs, locale)}</span></div>
          {#if snap.queued > 0}
            <div class="kv"><span>{m.popover.queued}</span><span class="num">{m.popover.queuedCards(snap.queued)}</span></div>
          {/if}
        {/if}
      </div>
    {/if}

    <div class="actions">
      {#if phase === "copying"}
        {#if snap.paused}
          <button class="btn primary grow" onclick={() => api.resume()}>{m.popover.resume}</button>
        {:else}
          <button class="btn grow" onclick={() => api.pause()}>{m.popover.pause}</button>
        {/if}
      {/if}
      <button class="btn text" class:grow={phase !== "copying"} onclick={() => api.openSettings()}>{m.common.settingsEllipsis}</button>
    </div>
    <div class="footer caption muted">{m.popover.footerKeepCard}</div>
  {:else if phase === "done"}
    <!-- 已完成 -->
    {@const noNew = snap.files_total === 0}
    <div class="header">
      <div class="plate tone-ok"><Icon name="card-check" /></div>
      <div class="grow">
        <div class="h">{card}{cap}</div>
        <div class="caption" style="color: var(--ok)">{m.popover.doneSubtitle}</div>
      </div>
    </div>

    <div class="callout tone-ok">
      <Icon name="check-circle" color="var(--ok)" />
      <div class="body">
        {#if noNew}
          <div class="h">{m.popover.noNewTitle(snap.ejected)}</div>
          <div class="small">{m.popover.noNewSub(snap.files_skipped)}</div>
        {:else}
          <div class="h">{m.popover.doneTitle(snap.files_done, snap.ejected)}</div>
          <div class="small">{m.popover.doneSub(snap.ejected)}</div>
        {/if}
      </div>
    </div>

    {#if snap.eject_error}
      <div class="callout tone-wn">
        <Icon name="alert-circle" color="var(--wn)" />
        <div class="body">
          <div class="h">{m.popover.ejectFailedTitle}</div>
          <div class="small">{m.popover.ejectFailedSub(snap.eject_error)}</div>
        </div>
      </div>
    {/if}

    {#if density !== "compact" && !noNew}
      <div class="card">
        <div class="kv"><span>{m.popover.filesLabel}</span><span class="num">{m.popover.filesCount(snap.files_done)}</span></div>
        <div class="kv"><span>{m.popover.sizeLabel}</span><span class="num">{fmtBytes(snap.bytes_done)}</span></div>
        <div class="kv"><span>{m.popover.elapsed}</span><span class="num">{fmtDuration(snap.elapsed_secs, locale)}</span></div>
        <div class="kv"><span>{m.popover.avgSpeedLabel}</span><span class="num">{fmtSpeed(snap.avg_speed_bps).value} {fmtSpeed(snap.avg_speed_bps).unit}</span></div>
        <div class="kv">
          <span>{m.popover.verify}</span>
          {#if cfg?.verify === false}
            <span>{m.popover.writtenUnverified}</span>
          {:else}
            <span class="pass"><Icon name="check" size={16} />{m.popover.allPassed}</span>
          {/if}
        </div>
        {#if density === "detailed" && snap.files_skipped > 0}
          <div class="kv"><span>{m.popover.skipped}</span><span class="num">{m.popover.skippedCount(snap.files_skipped)}</span></div>
        {/if}
        <div class="divider"></div>
        <div class="kv"><span>{m.popover.backupLocation}</span><span class="mono" title={snap.dest_dir ?? ""}>{shortPath(snap.dest_dir)}</span></div>
      </div>
    {/if}

    <div class="actions">
      <button class="btn primary grow" onclick={() => api.revealDest()}>{m.popover.revealInFinder}</button>
      <button class="btn" onclick={() => api.dismiss()}>{m.common.done}</button>
    </div>
    <div class="footer caption muted">{m.popover.footerCompleted(fmtWhen(snap.finished_at, locale))}</div>
  {:else if phase === "failed"}
    <!-- 出错 -->
    {@const f = snap.fail}
    <div class="header">
      <div class="plate tone-dg"><Icon name="card-alert" /></div>
      <div class="grow">
        <div class="h">{card}{cap}</div>
        <div class="caption" style="color: var(--dg)">{m.popover.stoppedSubtitle}</div>
      </div>
    </div>

    <div class="callout tone-dg">
      <Icon name="alert-circle" color="var(--dg)" />
      <div class="body">
        <div class="h">{failTitle}</div>
        {#if failSub}<div class="small">{failSub}</div>{/if}
      </div>
    </div>

    {#if snap.files_done > 0}
      <div class="callout card-like">
        <Icon name="check" size={16} color="var(--ok)" />
        <div class="body">
          <div class="h" style="color: var(--ok)">{m.popover.partialSafeTitle(snap.files_done)}</div>
          <div class="small muted">{m.popover.partialSafeSub}</div>
        </div>
      </div>
    {/if}

    {#if density !== "compact" && snap.files_total > 0}
      <div class="card">
        <div class="kv"><span>{m.popover.copied}</span><span class="num">{m.popover.copiedCount(snap.files_done, snap.files_total)}</span></div>
        {#if f?.kind === "no_space"}
          <div class="kv"><span>{m.popover.pendingLabel}</span><span class="num">{fmtBytes(f.pending_bytes)}</span></div>
          <div class="kv"><span>{m.popover.targetFreeLabel(targetName)}</span><span class="num">{fmtBytes(f.available_bytes)}</span></div>
        {:else}
          <div class="kv"><span>{m.popover.pendingLabel}</span><span class="num">{fmtBytes(Math.max(0, snap.bytes_total - snap.bytes_done))}</span></div>
        {/if}
      </div>
    {/if}

    <div class="actions">
      {#if f?.kind === "no_space" || f?.kind === "target_lost"}
        <button class="btn primary grow" onclick={chooseOtherTarget}>{m.popover.chooseOtherTarget}</button>
        <button class="btn" onclick={() => api.retry()}>{m.common.retry}</button>
      {:else if f?.kind === "no_target"}
        <button class="btn primary grow" onclick={chooseOtherTarget}>{m.popover.chooseTarget}</button>
        <button class="btn" onclick={() => api.dismiss()}>{m.common.cancel}</button>
      {:else if f?.kind === "card_removed"}
        <button class="btn primary grow" onclick={() => api.dismiss()}>{m.common.done}</button>
      {:else}
        <button class="btn primary grow" onclick={() => api.retry()}>{m.common.retry}</button>
        <button class="btn" onclick={() => api.dismiss()}>{m.common.done}</button>
      {/if}
    </div>
    <div class="footer caption muted">
      {f?.kind === "card_removed" ? m.popover.footerReinsert : m.popover.footerOriginalsSafe}
    </div>
  {:else if phase === "waiting_for_target"}
    <div class="header">
      <div class="plate tone-wn"><Icon name="card-clock" /></div>
      <div class="grow">
        <div class="h">{card}{cap}</div>
        <div class="caption" style="color: var(--wn)">{m.popover.waitingSubtitle}</div>
      </div>
    </div>
    <div class="callout tone-wn">
      <Icon name="disk" color="var(--wn)" />
      <div class="body">
        <div class="h">{m.popover.waitingTitle(targetName)}</div>
        <div class="small">{m.popover.waitingSub}</div>
      </div>
    </div>
    <div class="actions">
      <button class="btn primary grow" onclick={chooseOtherTarget}>{m.popover.chooseOtherTarget}</button>
      <button class="btn" onclick={() => api.dismiss()}>{m.common.cancel}</button>
    </div>
    <div class="footer caption muted">{m.popover.footerOriginalsSafe}</div>
  {/if}

  {#if showUpdateBar && updateSnap}
    <div class="update-card">
      <div class="cloud-head">
        <div class="cloud-icon tone-ac">
          <Icon name="download" size={16} />
        </div>
        <div class="grow">
          <div class="small h ellipsis">
            {#if updateSnap.phase === "downloading"}
              {m.popover.updateDownloading(updatePct)}
            {:else if updateSnap.phase === "installing"}
              {m.popover.updateInstalling}
            {:else}
              {m.popover.updateAvailableTitle(updateSnap.available_version ?? "")}
            {/if}
          </div>
          <div class="caption muted ellipsis">
            {#if updateError}
              <span style="color: var(--dg)">{updateError}</span>
            {:else if updateSnap.phase === "downloading"}
              {updateSnap.total_bytes
                ? `${fmtBytes(updateSnap.downloaded_bytes)} / ${fmtBytes(updateSnap.total_bytes)}`
                : fmtBytes(updateSnap.downloaded_bytes)}
            {:else if updateSnap.phase === "installing"}
              Offload v{updateSnap.available_version ?? ""}
            {:else if backupBusy}
              {m.popover.updateBackupBusy}
            {:else}
              {m.popover.updateAvailableSub}
            {/if}
          </div>
        </div>
        {#if updateSnap.phase === "available"}
          <button class="cloud-btn" aria-label={m.popover.updateSkipAria} onclick={skipUpdate}>
            <Icon name="close" size={14} />
          </button>
        {/if}
      </div>
      {#if updateSnap.phase === "available"}
        <div class="update-actions">
          <button class="btn sm primary grow" disabled={backupBusy} onclick={startUpdate}>{m.popover.updateInstallNow}</button>
          <button class="btn sm text" onclick={() => api.openSettings("about")}>{m.popover.updateDetails}</button>
        </div>
      {:else if updateSnap.phase === "downloading"}
        <div class="file-bar" class:indeterminate={visible && updatePct == null}>
          <div style:width="{updatePct ?? 30}%"></div>
        </div>
      {:else if updateSnap.phase === "installing"}
        <div class="file-bar" class:indeterminate={visible}>
          <div style:width="35%"></div>
        </div>
      {/if}
    </div>
  {/if}

  {#each visibleClouds as cloud (cloud.provider ?? "google_drive")}
    {@const cPct = percent(cloud.file_bytes_done, cloud.file_bytes_total)}
    {@const cSpeed = fmtSpeed(cloud.speed_bps)}
    <div class="cloud-card">
      <div class="cloud-head">
        <div
          class="cloud-icon"
          class:tone-ok={cloud.state === "idle"}
          class:tone-ac={cloud.state === "uploading" || cloud.state === "paused"}
          class:tone-wn={cloud.state === "waiting_local" || cloud.state === "waiting_schedule"}
          class:tone-dg={cloud.state === "error" || cloud.state === "auth_required"}
        >
          <Icon
            name={cloud.state === "idle" ? "cloud-check" : cloud.state === "error" || cloud.state === "auth_required" ? "cloud-alert" : "cloud"}
            size={16}
          />
        </div>
        <div class="grow">
          <div class="small h">{cloudTitleFor(cloud)}</div>
          <div class="caption muted ellipsis">{cloudSubtitleFor(cloud)}</div>
        </div>
        {#if cloud.state === "uploading"}
          <button class="cloud-btn" aria-label={m.settings.cloud.pause} onclick={() => api.cloudPause(cloud.provider)}>
            <Icon name="pause" size={14} />
          </button>
        {:else if cloud.state === "paused"}
          <button class="cloud-btn" aria-label={m.settings.cloud.resume} onclick={() => api.cloudResume(cloud.provider)}>
            <Icon name="play" size={14} />
          </button>
        {:else if cloud.state === "waiting_schedule"}
          <button class="cloud-btn" aria-label={m.settings.cloud.uploadNow} title={m.settings.cloud.uploadNow} onclick={() => api.cloudUploadNow(cloud.provider)}>
            <Icon name="play" size={14} />
          </button>
        {:else if cloud.state === "error"}
          <button class="cloud-btn" aria-label={m.common.retry} onclick={() => api.cloudRetry(cloud.provider)}>
            <Icon name="refresh" size={14} />
          </button>
        {:else if cloud.state === "auth_required"}
          <button class="btn sm text" onclick={() => api.openSettings("cloud")}>{m.popover.cloudOpenSettings}</button>
        {/if}
      </div>
      {#if cloud.state === "uploading" && cloud.current_file}
        <div class="cloud-meta">
          <span class="mono caption muted ellipsis">
            {cloud.current_file}{#if (cloud.active_uploads ?? 0) > 1} (+{(cloud.active_uploads ?? 0) - 1}){/if}
          </span>
          <span class="caption muted num">
            {cPct}%{#if cloud.speed_bps > 0} · {cSpeed.value} {cSpeed.unit}{/if}
          </span>
        </div>
        <div class="file-bar"><div style:width="{cPct}%"></div></div>
      {/if}
    </div>
  {/each}
</div>

<style>
  .panel {
    width: 360px;
    background: var(--s1);
    border-radius: var(--r-xl);
    padding: 16px;
    display: flex;
    flex-direction: column;
    gap: 12px;
    overflow: hidden;
  }
  .header {
    display: flex;
    align-items: center;
    gap: 12px;
    min-height: 44px;
  }
  .grow {
    flex-grow: 1;
    min-width: 0;
  }
  .h {
    font-weight: 600;
  }
  .header .h {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .hero {
    display: flex;
    align-items: center;
    gap: 16px;
    padding: 4px 4px 4px 0;
  }
  .hero-text {
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-width: 0;
  }
  .speed {
    display: flex;
    align-items: baseline;
    gap: 4px;
  }
  .display {
    font-size: 28px;
    line-height: 34px;
    font-weight: 600;
    letter-spacing: -0.2px;
  }
  .current {
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-width: 0;
  }
  .file-bar {
    height: 4px;
    margin-top: 4px;
    border-radius: 2px;
    background: var(--s3);
    overflow: hidden;
  }
  .file-bar > div {
    height: 100%;
    border-radius: 2px;
    background: var(--ac);
    transition: width 0.15s linear;
  }
  .file-bar.indeterminate > div {
    animation: slide 1.2s ease-in-out infinite;
  }
  @keyframes slide {
    from {
      transform: translateX(-100%);
    }
    to {
      transform: translateX(340%);
    }
  }
  @media (prefers-reduced-motion: reduce) {
    .file-bar.indeterminate > div {
      animation: none;
      width: 100% !important;
      opacity: 0.4;
    }
  }
  .ellipsis {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .actions {
    display: flex;
    align-items: center;
    gap: 8px;
  }
  .footer {
    text-align: center;
  }
  .pass {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    color: var(--ok);
    font-weight: 600;
  }
  .card-like {
    background: var(--s2);
    align-items: flex-start;
    gap: 8px;
  }
  .card-like :global(svg) {
    margin-top: 1px;
  }
  .empty {
    background: var(--s2);
    border-radius: var(--r-lg);
    padding: 20px 12px;
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 4px;
    text-align: center;
  }
  .status {
    display: inline-flex;
    align-items: center;
    gap: 6px;
  }
  .dot {
    width: 8px;
    height: 8px;
    border-radius: 50%;
    background: var(--ok);
    flex-shrink: 0;
  }
  .dot.off {
    background: transparent;
    border: 1.5px solid var(--wn);
  }
  .cloud-card {
    background: var(--s2);
    border-radius: var(--r-lg);
    padding: 10px 12px;
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .cloud-head {
    display: flex;
    align-items: center;
    gap: 8px;
    min-width: 0;
  }
  .cloud-icon {
    width: 28px;
    height: 28px;
    border-radius: var(--r-sm);
    display: flex;
    align-items: center;
    justify-content: center;
    flex-shrink: 0;
  }
  .cloud-btn {
    width: 28px;
    height: 28px;
    border: 0;
    border-radius: var(--r-sm);
    background: transparent;
    color: var(--ink);
    display: flex;
    align-items: center;
    justify-content: center;
    flex-shrink: 0;
  }
  .cloud-btn:hover {
    background: var(--s3);
  }
  .cloud-meta {
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: 8px;
  }
  .update-card {
    background: var(--s2);
    border: 1px solid var(--acsoft);
    border-radius: var(--r-lg);
    padding: 10px 12px;
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .update-actions {
    display: flex;
    align-items: center;
    gap: 6px;
  }
</style>
