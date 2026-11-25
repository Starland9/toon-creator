import type { TFunction } from "i18next";
import type { Pricing } from "@/bindings";

/** One micro-dollar is a millionth of a dollar. */
const MICROS_PER_USD = 1_000_000;

/** What a price line shows when the catalog gives no usable price. */
const NO_PRICE = "—";

const WHOLE_DOLLARS = new Intl.NumberFormat("en-US", {
  maximumFractionDigits: 0,
  useGrouping: false,
});
/** At least cents, and as many digits as the price needs (`0.157`, `0.0206`), no useless zeros. */
const WITH_CENTS = new Intl.NumberFormat("en-US", {
  minimumFractionDigits: 2,
  maximumFractionDigits: 6,
  useGrouping: false,
});

/**
 * A unit price as `$0.157`, `$0.20`, `$2`. Deliberately not the locale's currency format: these
 * are compact catalog prices ("$0.15/image"), written the same way in every language, and need
 * more digits than an amount of money (`formatUsd` rounds to the cent).
 */
function price(micros: number): string {
  const usd = micros / MICROS_PER_USD;
  return `$${(Number.isInteger(usd) ? WHOLE_DOLLARS : WITH_CENTS).format(usd)}`;
}

/** A price for the screen: the line to show, and the detail to put in a tooltip when there is more. */
export interface FormattedPricing {
  label: string;
  title?: string;
}

/**
 * The indicative price of a model (FR-003), in the units it is billed in:
 * `$0.15/image`, `$0.157/s (720p)`, `$0.08 / 1000 car.`, `$2 / $10 par M tokens`, `$0.15/min`,
 * `$0.20/req`. A model billed per second by resolution shows its cheapest resolution; the
 * tooltip lists them all. Nothing here computes a cost: the engine estimates what a generation
 * costs (constitution III and V).
 */
export function formatPricing(pricing: Pricing, t: TFunction): FormattedPricing {
  switch (pricing.kind) {
    case "PerSecond":
      return perSecond(pricing, t);
    case "PerMinute":
      return {
        label: t("settings.pricing.perMinute", { price: price(pricing.usdMicrosPerMinute) }),
      };
    case "PerImage":
      return { label: t("settings.pricing.perImage", { price: price(pricing.usdMicrosPerImage) }) };
    case "PerThousandChars":
      return {
        label: t("settings.pricing.perThousandChars", {
          price: price(pricing.usdMicrosPer1kChars),
        }),
      };
    case "PerMillionTokens":
      return {
        label: t("settings.pricing.perMillionTokens", {
          input: price(pricing.inputUsdMicrosPerMTok),
          output: price(pricing.outputUsdMicrosPerMTok),
        }),
      };
    case "PerRequest":
      return { label: t("settings.pricing.perRequest", { price: price(pricing.usdMicros) }) };
  }
}

function perSecond(
  pricing: Extract<Pricing, { kind: "PerSecond" }>,
  t: TFunction,
): FormattedPricing {
  const tiers = Object.entries(pricing.byResolution ?? {}).sort(([, a], [, b]) => a - b);
  const cheapest = tiers[0];
  if (cheapest) {
    const [resolution, micros] = cheapest;
    return {
      label: t("settings.pricing.perSecondAt", { price: price(micros), resolution }),
      title:
        tiers.length > 1
          ? tiers
              .map(([name, value]) =>
                t("settings.pricing.tier", { resolution: name, price: price(value) }),
              )
              .join(" · ")
          : undefined,
    };
  }
  if (pricing.usdMicrosPerSecond != null) {
    return { label: t("settings.pricing.perSecond", { price: price(pricing.usdMicrosPerSecond) }) };
  }
  return { label: NO_PRICE };
}
