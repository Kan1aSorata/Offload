<script lang="ts">
  import { onMount } from "svelte";
  import {
    api,
    on,
    fmtBytes,
    isWindows,
    isUnderMount,
    isMountSubpath,
    type VolumeInfo,
    type Config,
    type Language,
    type Locale,
  } from "./lib/api";
  import { applyHtmlLang, detectBrowserLocale, languageOptions, messages, resolveLocale } from "./lib/i18n";
  import Icon from "./lib/Icon.svelte";

  const totalSteps = isWindows ? 2 : 3;
  const stepNumbers = isWindows ? [1, 2] : [1, 2, 3];

  let step = $state(1);
  let volumes = $state<VolumeInfo[]>([]);
  let cfg = $state<Config | null>(null);
  let systemLocale = $state<Locale>(detectBrowserLocale());
  /** 选中的外置盘挂载点；选了自定义文件夹时为 null */
  let selected = $state<string | null>(null);
  let busy = $state(false);
  let error = $state("");

  let locale = $derived(resolveLocale(cfg?.language, systemLocale));
  let m = $derived(messages(locale));
  let langOpts = $derived(languageOptions(locale));

  $effect(() => {
    applyHtmlLang(locale);
  });

  async function loadVolumes() {
    const [vols, c, sys] = await Promise.all([api.listVolumes(), api.getSettings(), api.getSystemLocale()]);
    volumes = vols;
    cfg = c;
    if (sys) systemLocale = sys;
    if (selected && !volumes.some((v) => v.mount_point === selected)) selected = null;
    // 默认选中当前目标所在盘，否则选空间最大的那块
    if (!selected && !customFolder) {
      const current = volumes.find((v) => isUnderMount(cfg?.target_path, v.mount_point));
      selected = (current ?? [...volumes].sort((a, b) => b.free_bytes - a.free_bytes)[0])?.mount_point ?? null;
    }
  }

  let customFolder = $derived(
    cfg?.target_path && !volumes.some((v) => isMountSubpath(cfg!.target_path, v.mount_point, "Cards")) && selected === null
      ? cfg.target_path
      : null,
  );

  onMount(() => {
    loadVolumes();
    // 引导期间由系统磁盘事件驱动刷新，无需后台定时器轮询
    const subs = [
      on("volumes-changed", () => {
        if (step === 2) loadVolumes();
      }),
      on<Config>("settings-changed", (c) => {
        cfg = c;
      }),
      on("window-shown", () => {
        step = 1;
        loadVolumes();
      }),
    ];
    return () => {
      subs.forEach((p) => p.then((u) => u()));
    };
  });

  async function changeLanguage(lang: Language) {
    if (!cfg) return;
    error = "";
    try {
      cfg = await api.setSettings({ ...cfg, language: lang });
    } catch (e) {
      error = String(e);
    }
  }

  async function pickFolder() {
    error = "";
    const c = await api.pickTargetFolder();
    if (c) {
      cfg = c;
      selected = null;
    }
  }

  let canContinue = $derived(step !== 2 || selected !== null || customFolder !== null);

  async function next() {
    error = "";
    if (step === 2 && selected) {
      busy = true;
      try {
        cfg = await api.useVolume(selected);
      } catch (e) {
        error = String(e);
        busy = false;
        return;
      }
      busy = false;
    }
    if (step < totalSteps) {
      step++;
      return;
    }
    busy = true;
    try {
      await api.completeOnboarding();
    } catch (e) {
      error = String(e);
    } finally {
      busy = false;
    }
  }
</script>

<div class="wrap">
  <div class="top">
    <span class="caption muted">{m.onboarding.stepOf(step, totalSteps)}</span>
    <div class="dots" aria-hidden="true">
      {#each stepNumbers as i (i)}
        <span class="dot" class:on={i === step}></span>
      {/each}
    </div>
  </div>

  {#if step === 1}
    <div class="stack">
      <div class="hero tone-ac"><Icon name="card-check" size={64} width={1} /></div>
      <div class="text">
        <h1 class="title">{m.onboarding.step1Title}</h1>
        <p class="muted">{m.onboarding.step1Body}</p>
      </div>
    </div>
  {:else if step === 2}
    <div class="stack">
      <div class="text">
        <h1 class="title">{m.onboarding.step2Title}</h1>
        <p class="muted">{m.onboarding.step2Body}</p>
      </div>
      <div class="list" role="radiogroup" aria-label={m.onboarding.targetGroupAria}>
        {#each volumes as v (v.mount_point)}
          <label class="opt" class:sel={selected === v.mount_point}>
            <input type="radio" name="target" value={v.mount_point} bind:group={selected} />
            <Icon name={selected === v.mount_point ? "check-circle" : "circle"} color={selected === v.mount_point ? "var(--acink)" : "var(--bs)"} />
            <span class="col">
              <span class:h={selected === v.mount_point}>{v.name}</span>
              <span class="small muted num">{m.onboarding.volumeFree(fmtBytes(v.total_bytes), fmtBytes(v.free_bytes))}</span>
            </span>
            {#if selected === v.mount_point}<span class="caption picked">{m.onboarding.picked}</span>{/if}
          </label>
        {:else}
          <div class="opt empty">
            <Icon name="disk" color="var(--mut)" />
            <span class="col">
              <span>{m.onboarding.noExternalDrives}</span>
              <span class="small muted">{m.onboarding.noExternalDrivesSub}</span>
            </span>
          </div>
        {/each}
        {#if customFolder}
          <div class="opt sel">
            <Icon name="check-circle" color="var(--acink)" />
            <span class="col">
              <span class="h">{m.onboarding.customFolder}</span>
              <span class="mono muted path">{customFolder}</span>
            </span>
            <span class="caption picked">{m.onboarding.picked}</span>
          </div>
        {/if}
      </div>
      <div>
        <button class="btn text" style="padding: 0" onclick={pickFolder}>{m.onboarding.chooseOtherFolder}</button>
      </div>
    </div>
  {:else}
    <div class="stack">
      <div class="text">
        <h1 class="title">{m.onboarding.step3Title}</h1>
        <p class="muted">{m.onboarding.step3Body}</p>
      </div>
      <div class="callout tone-ac">
        <Icon name="lock" color="var(--acink)" />
        <div class="body">
          <span class="h">{m.onboarding.localOnlyTitle}</span>
          <span class="small">{m.onboarding.localOnlyBody}</span>
        </div>
      </div>
      <p class="small muted">{m.onboarding.photosTip}</p>
    </div>
  {/if}

  {#if error}
    <p class="small" style="color: var(--dg)" role="alert">{error}</p>
  {/if}

  <div class="nav">
    {#if step > 1}
      <button class="btn" onclick={() => (step = Math.max(1, step - 1))}>{m.common.back}</button>
    {:else if cfg}
      <select
        class="lang-select"
        aria-label={m.onboarding.languageAria}
        value={cfg.language}
        onchange={(e) => changeLanguage(e.currentTarget.value as Language)}
      >
        {#each langOpts as o (o.value)}
          <option value={o.value}>{o.label}</option>
        {/each}
      </select>
    {/if}
    <span class="spacer"></span>
    <button class="btn primary" style="padding: 0 20px" disabled={!canContinue || busy} onclick={next}>
      {step === totalSteps ? (isWindows ? m.onboarding.startUsing : m.onboarding.allowAndStart) : m.common.continue}
    </button>
  </div>
</div>

<style>
  .wrap {
    min-height: 100vh;
    padding: 24px;
    display: flex;
    flex-direction: column;
    gap: 20px;
    background: var(--s1);
  }
  .top {
    display: flex;
    align-items: center;
    justify-content: space-between;
  }
  .dots {
    display: flex;
    gap: 6px;
  }
  .dot {
    width: 6px;
    height: 6px;
    border-radius: 999px;
    background: var(--hair);
    transition: width 0.2s ease;
  }
  .dot.on {
    width: 18px;
    background: var(--ac);
  }
  .stack {
    display: flex;
    flex-direction: column;
    gap: 16px;
    flex-grow: 1;
  }
  .hero {
    height: 132px;
    border-radius: var(--r-lg);
    display: flex;
    align-items: center;
    justify-content: center;
  }
  .text {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  h1,
  p {
    margin: 0;
  }
  .list {
    background: var(--s2);
    border-radius: var(--r-lg);
    display: flex;
    flex-direction: column;
    overflow: hidden;
  }
  .opt {
    display: flex;
    align-items: center;
    gap: 12px;
    padding: 12px;
  }
  .opt + .opt {
    border-top: 1px solid var(--hair);
  }
  .opt.sel {
    background: var(--acsoft);
  }
  .opt input {
    position: absolute;
    opacity: 0;
    pointer-events: none;
  }
  .opt:has(input:focus-visible) {
    outline: 2px solid var(--acink);
    outline-offset: -2px;
  }
  .col {
    flex-grow: 1;
    display: flex;
    flex-direction: column;
    min-width: 0;
  }
  .path {
    overflow-wrap: anywhere;
  }
  .h {
    font-weight: 600;
  }
  .picked {
    color: var(--acink);
    font-weight: 600;
  }
  .nav {
    display: flex;
    align-items: center;
    gap: 8px;
  }
  .lang-select {
    height: 32px;
    padding: 0 8px;
    border: 1px solid var(--bs);
    border-radius: var(--r-md);
    background: var(--s2);
    color: var(--ink);
    font: inherit;
  }
  .spacer {
    flex-grow: 1;
  }
</style>
