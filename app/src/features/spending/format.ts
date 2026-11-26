import { useTranslation } from "react-i18next";

/** A ratio (`0.06`) as a percentage in the language of the UI (`6 %`, `6%`), whole numbers. */
export function useFormatPercent(): (ratio: number) => string {
  const { i18n } = useTranslation();
  const language = i18n.language;
  return (ratio) =>
    new Intl.NumberFormat(language, { style: "percent", maximumFractionDigits: 0 }).format(ratio);
}

/**
 * The gap of an estimate as the engine reports it (`15.58` means 15.58 % more than estimated),
 * with its sign (`+15,6 %`, `-5 %`, `0 %`) and one decimal.
 */
export function useFormatGapPercent(): (percent: number) => string {
  const { i18n } = useTranslation();
  const language = i18n.language;
  return (percent) =>
    new Intl.NumberFormat(language, {
      style: "percent",
      maximumFractionDigits: 1,
      signDisplay: "exceptZero",
    }).format(percent / 100);
}

/** A date and time in the language of the UI; an unreadable date is shown as it came. */
export function formatDateTime(iso: string, language: string): string {
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return iso;
  return new Intl.DateTimeFormat(language, { dateStyle: "medium", timeStyle: "short" }).format(
    date,
  );
}
