import type { TFunction } from "i18next";
import type { AppError } from "@/bindings";
import i18n from "@/i18n";

/** One rule broken by a request (`params.violations` of a `Validation` error). */
export interface Violation {
  /** Where the faulty field is in the document (`characters[1].name`, `branding.intro.audio.outS`). */
  path: string;
  /** Stable code, translated under `violations.<code>` (`name.empty`, `outS.exceedsFile`). */
  code: string;
  /** Values for the message (`{ max: "40" }`), as the engine sends them. */
  params: Record<string, string>;
}

/** Whether `value` is a plain JSON object (not a list, not `null`). */
function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

/** The violations an error lists, `[]` when it lists none (or something unexpected). */
export function violationsOf(error: AppError | null | undefined): Violation[] {
  const list: unknown = error?.params?.violations;
  if (!Array.isArray(list)) return [];
  return list.flatMap((item: unknown) => {
    if (!isRecord(item) || typeof item.path !== "string" || typeof item.code !== "string") {
      return [];
    }
    const params: Record<string, string> = {};
    if (isRecord(item.params)) {
      for (const [name, value] of Object.entries(item.params)) {
        if (typeof value === "string" || typeof value === "number") params[name] = String(value);
      }
    }
    return [{ path: item.path, code: item.code, params }];
  });
}

/** The episodes an error names (`params.episodes` of an `errors.characterInUse` conflict). */
export function episodesOf(error: AppError | null | undefined): string[] {
  const list: unknown = error?.params?.episodes;
  if (!Array.isArray(list)) return [];
  return list.filter((title): title is string => typeof title === "string");
}

/** A number as the active language writes it (`44.4` becomes `44,4` in French). */
export function formatNumber(value: number, language: string = i18n.language): string {
  if (!Number.isFinite(value)) return String(value);
  return new Intl.NumberFormat(language, { maximumFractionDigits: 2 }).format(value);
}

/** Seconds with one decimal, as the active language writes them (`3,5`). */
export function formatSeconds(seconds: number, language: string = i18n.language): string {
  return new Intl.NumberFormat(language, {
    minimumFractionDigits: 1,
    maximumFractionDigits: 1,
  }).format(seconds);
}

/** The params of a violation as a message wants them: numbers written the way the user reads. */
function messageParams(params: Record<string, string>): Record<string, string> {
  const localized: Record<string, string> = {};
  for (const [name, value] of Object.entries(params)) {
    const number = Number(value);
    localized[name] = value.trim() !== "" && Number.isFinite(number) ? formatNumber(number) : value;
  }
  return localized;
}

/** The message of a violation in the active language; a code the UI does not know says so. */
export function violationMessage(t: TFunction, violation: Violation): string {
  return t(`violations.${violation.code}`, {
    ...messageParams(violation.params),
    defaultValue: t("violations.unknown", { code: violation.code }),
    interpolation: { escapeValue: false },
  });
}
