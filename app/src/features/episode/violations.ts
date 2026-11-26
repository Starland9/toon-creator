import type { TFunction } from "i18next";
import { type Violation, violationMessage } from "@/features/series/violations";
import i18n from "@/i18n";

/**
 * The message of a rule the script broke. The codes are the engine's (`text.tooLong`), shared by
 * several fields: the words for the text of a line live under `episode.violations.line`, since
 * `violations.text` talks about the sample sentence of a voice. Any other code has its message
 * under `violations`.
 */
export function episodeViolationMessage(t: TFunction, violation: Violation): string {
  if (/\.line\.text$/.test(violation.path)) {
    const key = `episode.violations.line.${violation.code}`;
    if (i18n.exists(key)) {
      return t(key, { ...violation.params, interpolation: { escapeValue: false } });
    }
  }
  return violationMessage(t, violation);
}
