import i18n from "@/i18n";
import { formatUsd, MICROS_PER_USD, microsToUsd, usdToMicros } from "@/lib/money";
import { plainSpaces } from "./helpers";

describe("formatUsd", () => {
  it("formats dollars and cents the English way", () => {
    expect(formatUsd(12_340_000, "en")).toBe("$12.34");
    expect(formatUsd(0, "en")).toBe("$0.00");
    expect(formatUsd(25_000_000, "en")).toBe("$25.00");
    expect(formatUsd(1_234_567_890_000, "en")).toBe("$1,234,567.89");
  });

  it("formats dollars and cents the French way", () => {
    expect(plainSpaces(formatUsd(12_340_000, "fr"))).toBe("12,34 $");
    expect(plainSpaces(formatUsd(0, "fr"))).toBe("0,00 $");
    expect(plainSpaces(formatUsd(1_234_567_890_000, "fr"))).toBe("1 234 567,89 $");
  });

  it("rounds half away from zero to the cent, like the Rust side", () => {
    expect(formatUsd(12_344_999, "en")).toBe("$12.34");
    expect(formatUsd(12_345_000, "en")).toBe("$12.35");
    expect(formatUsd(1_005_000, "en")).toBe("$1.01");
    expect(formatUsd(-1_500_000, "en")).toBe("-$1.50");
    expect(formatUsd(-1_005_000, "en")).toBe("-$1.01");
  });

  it("shows amounts below a cent with more digits (estimates are tiny)", () => {
    expect(formatUsd(2_300, "en")).toBe("$0.0023");
    expect(formatUsd(9_999, "en")).toBe("$0.01");
    expect(formatUsd(160, "en")).toBe("$0.0002");
    expect(plainSpaces(formatUsd(2_300, "fr"))).toBe("0,0023 $");
  });

  it("never rounds a real cost down to zero", () => {
    expect(formatUsd(1, "en")).toBe("<$0.0001");
    expect(formatUsd(49, "en")).toBe("<$0.0001");
    expect(plainSpaces(formatUsd(1, "fr"))).toBe("<0,0001 $");
    expect(formatUsd(-1, "en")).toBe("-<$0.0001");
  });

  it("follows the active UI language when no locale is given", async () => {
    await i18n.changeLanguage("en");
    expect(formatUsd(12_340_000)).toBe("$12.34");

    await i18n.changeLanguage("fr");
    expect(plainSpaces(formatUsd(12_340_000))).toBe("12,34 $");
  });

  it("is total: NaN and infinities do not throw", () => {
    expect(formatUsd(Number.NaN, "en")).toBe("$0.00");
    expect(() => formatUsd(Number.POSITIVE_INFINITY, "en")).not.toThrow();
  });
});

describe("micro-dollars", () => {
  it("converts to dollars and back", () => {
    expect(MICROS_PER_USD).toBe(1_000_000);
    expect(microsToUsd(12_340_000)).toBe(12.34);
    expect(microsToUsd(-500_000)).toBe(-0.5);
    expect(usdToMicros(12.34)).toBe(12_340_000);
    expect(usdToMicros(0.1 + 0.2)).toBe(300_000);
  });
});
