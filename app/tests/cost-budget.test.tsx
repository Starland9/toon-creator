import { render, screen } from "@testing-library/react";
import { act } from "react";
import { BudgetMeter, budgetLevel } from "@/components/BudgetMeter";
import { CostBadge } from "@/components/CostBadge";
import i18n from "@/i18n";
import { plainSpaces } from "./helpers";

describe("budgetLevel", () => {
  const cap = 25_000_000;

  it("is ok below 80 % of the cap", () => {
    expect(budgetLevel({ spent: 0, reserved: 0, cap })).toBe("ok");
    expect(budgetLevel({ spent: 19_999_999, reserved: 0, cap })).toBe("ok");
  });

  it("warns from 80 % (spent and reserved count together)", () => {
    expect(budgetLevel({ spent: 20_000_000, reserved: 0, cap })).toBe("warning");
    expect(budgetLevel({ spent: 15_000_000, reserved: 5_000_000, cap })).toBe("warning");
    expect(budgetLevel({ spent: 24_999_999, reserved: 0, cap })).toBe("warning");
  });

  it("is exceeded from 100 %", () => {
    expect(budgetLevel({ spent: 25_000_000, reserved: 0, cap })).toBe("exceeded");
    expect(budgetLevel({ spent: 20_000_000, reserved: 5_000_000, cap })).toBe("exceeded");
    expect(budgetLevel({ spent: 30_000_000, reserved: 0, cap })).toBe("exceeded");
  });

  it("copes with a cap of zero: anything committed exceeds it, nothing committed is fine", () => {
    expect(budgetLevel({ spent: 0, reserved: 0, cap: 0 })).toBe("ok");
    expect(budgetLevel({ spent: 1, reserved: 0, cap: 0 })).toBe("exceeded");
  });
});

describe("BudgetMeter", () => {
  it("shows spent, reserved and the cap in the active language", async () => {
    render(<BudgetMeter spent={12_340_000} reserved={2_000_000} cap={25_000_000} />);

    const meter = screen.getByRole("meter");
    expect(meter).toHaveAttribute("data-level", "ok");
    expect(meter).toHaveAttribute("aria-valuemin", "0");
    expect(meter).toHaveAttribute("aria-valuemax", "25000000");
    expect(meter).toHaveAttribute("aria-valuenow", "14340000");
    const text = plainSpaces(document.body.textContent ?? "");
    expect(text).toContain("12,34 $");
    expect(text).toContain("2,00 $");
    expect(text).toContain("25,00 $");

    await act(async () => {
      await i18n.changeLanguage("en");
    });
    expect(document.body.textContent).toContain("$12.34");
    expect(document.body.textContent).toContain("$25.00");
  });

  it.each([
    [10_000_000, 0, "ok"],
    [20_000_000, 0, "warning"],
    [18_000_000, 2_000_000, "warning"],
    [25_000_000, 0, "exceeded"],
    [30_000_000, 0, "exceeded"],
  ] as const)("spent %i + reserved %i is %s", (spent, reserved, level) => {
    render(<BudgetMeter spent={spent} reserved={reserved} cap={25_000_000} />);

    expect(screen.getByRole("meter")).toHaveAttribute("data-level", level);
  });

  it("never draws more than the full bar", () => {
    render(<BudgetMeter spent={50_000_000} reserved={0} cap={25_000_000} />);

    const spentBar = screen.getByTestId("budget-spent");
    expect(Number.parseFloat(spentBar.style.width)).toBeLessThanOrEqual(100);
  });

  it("announces the warning level in words, not only in colour", () => {
    render(<BudgetMeter spent={21_000_000} reserved={0} cap={25_000_000} />);

    expect(screen.getByRole("meter")).toHaveAccessibleName(/plafond/i);
    expect(screen.getByText(/proche du plafond/i)).toBeInTheDocument();
  });
});

describe("CostBadge", () => {
  it("marks an estimate with a tilde and the estimated kind", () => {
    render(<CostBadge micros={1_500_000} kind="estimated" />);

    const badge = screen.getByText(/1,50/);
    expect(badge).toHaveAttribute("data-kind", "estimated");
    expect(plainSpaces(badge.textContent ?? "")).toBe("≈ 1,50 $");
    expect(badge).toHaveAttribute("title", "Coût estimé");
  });

  it("shows a real cost plainly", () => {
    render(<CostBadge micros={1_250_000} kind="actual" />);

    const badge = screen.getByText(/1,25/);
    expect(badge).toHaveAttribute("data-kind", "actual");
    expect(plainSpaces(badge.textContent ?? "")).toBe("1,25 $");
    expect(badge).toHaveAttribute("title", "Coût réel");
  });

  it("follows the active language", async () => {
    await act(async () => {
      await i18n.changeLanguage("en");
    });
    render(<CostBadge micros={1_500_000} kind="estimated" />);

    expect(screen.getByText("≈ $1.50")).toHaveAttribute("title", "Estimated cost");
  });

  it("defaults to an estimate: showing a cost before paying is the rule", () => {
    render(<CostBadge micros={0} />);

    expect(screen.getByText(/0,00/)).toHaveAttribute("data-kind", "estimated");
  });
});
