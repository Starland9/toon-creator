import { useTranslation } from "react-i18next";
import i18n from "@/i18n";

/** Money is an integer number of micro-dollars everywhere (Rust `UsdMicros`, TS `number`). */
export const MICROS_PER_USD = 1_000_000;

/** One cent, in micro-dollars: below it, amounts are shown with more digits. */
const MICROS_PER_CENT = MICROS_PER_USD / 100;
/** The smallest amount shown as such: half of it rounds to `$0.0001`. */
const SMALLEST_SHOWN_MICROS = 50;

/** The `Intl` locale of each UI language (the UI language is `fr` or `en`, `Intl` wants a region). */
const INTL_LOCALES: Readonly<Record<string, string>> = { fr: "fr-FR", en: "en-US" };

const formatters = new Map<string, Intl.NumberFormat>();

function currencyFormat(locale: string, fractionDigits: { min: number; max: number }) {
  const key = `${locale}/${fractionDigits.min}/${fractionDigits.max}`;
  let format = formatters.get(key);
  if (!format) {
    format = new Intl.NumberFormat(locale, {
      style: "currency",
      currency: "USD",
      // `$12.34` / `12,34 $` rather than `US$12.34` / `12,34 $US`.
      currencyDisplay: "narrowSymbol",
      minimumFractionDigits: fractionDigits.min,
      maximumFractionDigits: fractionDigits.max,
    });
    formatters.set(key, format);
  }
  return format;
}

/** Dollars, as a float: for display and ratios only, never for accounting. */
export function microsToUsd(micros: number): number {
  return micros / MICROS_PER_USD;
}

/** Micro-dollars from a number of dollars typed by the user (`12.34` becomes `12_340_000`). */
export function usdToMicros(usd: number): number {
  return Math.round(usd * MICROS_PER_USD);
}

/**
 * An amount for the screen: `$12.34` in English, `12,34 $` in French (`locale` is a UI language,
 * by default the active one).
 *
 * Rounded half away from zero to the cent, like the Rust `Display` of `UsdMicros`. Amounts
 * below one cent keep up to four digits (`$0.0023`: an estimate of a sound effect must not read
 * `$0.00`), and anything under `$0.0001` reads `<$0.0001` rather than zero.
 */
export function formatUsd(micros: number, locale: string = i18n.language): string {
  const intlLocale = INTL_LOCALES[locale] ?? locale;
  if (!Number.isFinite(micros)) {
    return currencyFormat(intlLocale, { min: 2, max: 2 }).format(0);
  }
  const sign = micros < 0 ? -1 : 1;
  const absolute = Math.abs(micros);

  if (absolute === 0) {
    return currencyFormat(intlLocale, { min: 2, max: 2 }).format(0);
  }
  if (absolute < SMALLEST_SHOWN_MICROS) {
    const smallest = currencyFormat(intlLocale, { min: 4, max: 4 }).format(1 / 10_000);
    return `${sign < 0 ? "-" : ""}<${smallest}`;
  }
  if (absolute < MICROS_PER_CENT) {
    return currencyFormat(intlLocale, { min: 2, max: 4 }).format(sign * microsToUsd(absolute));
  }
  const cents = Math.round(absolute / MICROS_PER_CENT);
  return currencyFormat(intlLocale, { min: 2, max: 2 }).format((sign * cents) / 100);
}

/** `formatUsd` bound to the active UI language, re-created when the language changes. */
export function useFormatUsd(): (micros: number) => string {
  const { i18n: instance } = useTranslation();
  const language = instance.language;
  return (micros) => formatUsd(micros, language);
}
