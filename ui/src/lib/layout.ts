// 归档模板：与 crates/core/src/layout.rs 的规则一致，用于设置页的即时预览与校验（保存时后端会再校验一次）
import type { FolderLayout, Locale } from "./api";
import { messages } from "./i18n";

export const VARIABLE_NAMES = ["year", "month", "day", "date", "camera", "card"] as const;
export type VariableName = (typeof VARIABLE_NAMES)[number];

export function variablesFor(locale: Locale): { name: VariableName; label: string; hint: string }[] {
  const m = messages(locale).layout.vars;
  return VARIABLE_NAMES.map((name) => ({ name, label: m[name].label, hint: m[name].hint }));
}

export const PRESETS: Record<Exclude<FolderLayout, "custom">, string> = {
  date: "{year}/{month}/{day}",
  camera: "{camera}/{year}/{month}/{day}",
  card: "{card}/{year}/{month}/{day}",
  date_camera: "{year}/{month}/{day}/{camera}",
  date_card: "{year}/{month}/{day}/{card}",
};

const SAMPLE: Record<string, string> = {
  year: "2026",
  month: "10",
  day: "20",
  date: "2026-10-20",
  camera: "Canon EOS R5",
  card: "EOS_DIGITAL",
};

function sanitize(s: string, fallback: string): string {
  const t = s
    .replace(/[/:\\\p{Cc}]/gu, "-")
    .trim()
    .replace(/^\.+/, "")
    .trim();
  return t || fallback;
}

/** 用示例值渲染模板，返回相对路径；模板无效时返回错误说明 */
export function renderTemplate(
  template: string,
  locale: Locale = "zh",
  file = "IMG_4821.CR3",
): { path: string } | { error: string } {
  const lm = messages(locale).layout;
  const levels: string[] = [];
  for (const level of template.split("/")) {
    let out = "";
    let blank = true;
    for (let i = 0; i < level.length; i++) {
      const c = level[i];
      if (c === "{") {
        const end = level.indexOf("}", i);
        if (end < 0) return { error: lm.errUnclosed };
        const name = level.slice(i + 1, end).trim().toLowerCase();
        if (!(name in SAMPLE)) {
          const available = VARIABLE_NAMES.map((v) => `{${v}}`).join(" ");
          return { error: lm.errUnknownVar(name, available) };
        }
        out += SAMPLE[name];
        blank = false;
        i = end;
      } else if (c === "}") {
        return { error: lm.errStrayClose };
      } else {
        out += c;
        if (c.trim()) blank = false;
      }
    }
    if (!blank) levels.push(sanitize(out, lm.untitled));
  }
  levels.push(file);
  return { path: levels.join("/") };
}

export function templateOf(layout: FolderLayout, custom: string): string {
  return layout === "custom" ? custom : PRESETS[layout];
}
