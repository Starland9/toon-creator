import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import type {
  AppSettings,
  EpisodeSpend,
  LedgerSummary,
  ProviderInfo,
  SeriesSummary,
} from "@/bindings";
import {
  createTestQueryClient,
  makeError,
  makeJob,
  plainSpaces,
  renderWithClient,
} from "./helpers";

const mocks = vi.hoisted(() => ({
  commands: {
    seriesList: vi.fn(),
    ledgerSeries: vi.fn(),
    ledgerEpisode: vi.fn(),
    settingsGet: vi.fn(),
    settingsUpdate: vi.fn(),
    providersList: vi.fn(),
    catalogList: vi.fn(),
    catalogWarnings: vi.fn(),
    catalogReload: vi.fn(),
    defaultModelGet: vi.fn(),
    defaultModelSet: vi.fn(),
  },
}));
vi.mock("@/bindings", () => ({ commands: mocks.commands }));

import { ModelsSection } from "@/features/settings/ModelsSection";
import { EpisodeSpending } from "@/features/spending/EpisodeSpending";
import { SpendingPage } from "@/features/spending/SpendingPage";
import i18n from "@/i18n";
import en from "@/i18n/en.json";
import fr from "@/i18n/fr.json";
import { queryKeys } from "@/lib/ipc";
import { rememberJob } from "@/lib/jobs";

const MR_LONELY: SeriesSummary = {
  id: "series-1",
  name: "Mr Lonely",
  episodeCount: 2,
  updatedAt: "2026-11-25T09:00:00Z",
};
const OTHER: SeriesSummary = {
  id: "series-2",
  name: "Autre série",
  episodeCount: 1,
  updatedAt: "2026-11-24T09:00:00Z",
};

const PINK_PHONE: EpisodeSpend = {
  episodeId: "episode-1",
  title: "Le téléphone rose",
  total: 1_502_300,
  cap: 25_000_000,
};
const DRAFT: EpisodeSpend = {
  episodeId: "episode-2",
  title: "Brouillon",
  total: 0,
  cap: 5_000_000,
};
const OVER_CAP: EpisodeSpend = {
  episodeId: "episode-3",
  title: "Trop cher",
  total: 30_000_000,
  cap: 25_000_000,
};

const OPENROUTER: ProviderInfo = {
  id: "openrouter",
  displayName: "OpenRouter",
  capabilities: ["Text"],
  needsKey: true,
  hasKey: true,
  status: "Connected",
  lastVerifiedAt: null,
};
const FAL: ProviderInfo = {
  id: "fal",
  displayName: "fal.ai",
  capabilities: ["Image", "Video"],
  needsKey: true,
  hasKey: true,
  status: "Connected",
  lastVerifiedAt: null,
};

/** The summary of an episode that went through the pipeline (script, 2 images, video). */
const PIPELINE: LedgerSummary = {
  totalEstimated: 1_320_000,
  totalActualOrEstimated: 1_502_300,
  byCapability: {
    Text: { estimated: 20_000, actualOrEstimated: 12_300, count: 1 },
    Image: { estimated: 300_000, actualOrEstimated: 290_000, count: 2 },
    Video: { estimated: 1_000_000, actualOrEstimated: 1_200_000, count: 1 },
  },
  byProvider: {
    openrouter: { estimated: 20_000, actualOrEstimated: 12_300, count: 1 },
    fal: { estimated: 1_300_000, actualOrEstimated: 1_490_000, count: 3 },
  },
  entries: [
    {
      id: 1,
      createdAt: "2026-11-25T10:00:00Z",
      capability: "Text",
      provider: "openrouter",
      model: "llm/script",
      estimated: 20_000,
      actual: 12_300,
    },
    {
      id: 2,
      createdAt: "2026-11-25T10:05:00Z",
      capability: "Image",
      provider: "fal",
      model: "img/one",
      estimated: 150_000,
      actual: null,
    },
    {
      id: 3,
      createdAt: "2026-11-25T10:06:00Z",
      capability: "Image",
      provider: "fal",
      model: "img/one",
      estimated: 150_000,
      actual: 140_000,
    },
    {
      id: 4,
      createdAt: "2026-11-25T10:10:00Z",
      capability: "Video",
      provider: "fal",
      model: "video/one",
      estimated: 1_000_000,
      actual: 1_200_000,
    },
  ],
  estimateVsActual: {
    estimatedTotalForEntriesWithActual: 1_170_000,
    actualTotal: 1_352_300,
    delta: 182_300,
    deltaPct: 15.581_196_581_196_58,
  },
};

const NOTHING: LedgerSummary = {
  totalEstimated: 0,
  totalActualOrEstimated: 0,
  byCapability: {},
  byProvider: {},
  entries: [],
  estimateVsActual: {
    estimatedTotalForEntriesWithActual: 0,
    actualTotal: 0,
    delta: 0,
    deltaPct: null,
  },
};

const SETTINGS: AppSettings = {
  schemaVersion: 1,
  uiLanguage: "fr",
  workspaceDir: "~/ToonCreator",
  ffmpegPath: null,
  defaultBudgetCap: 25_000_000,
  defaultModels: {},
  providers: {},
  maxConcurrentJobsPerProvider: 3,
};

const SPEND_BY_SERIES: Record<string, EpisodeSpend[]> = {
  "series-1": [PINK_PHONE, DRAFT],
  "series-2": [OVER_CAP],
};
const SUMMARY_BY_EPISODE: Record<string, LedgerSummary> = {
  "episode-1": PIPELINE,
  "episode-2": NOTHING,
  "episode-3": { ...NOTHING, totalActualOrEstimated: 30_000_000, totalEstimated: 30_000_000 },
};

/** The spending page as the engine would answer it. */
function engineAnswers() {
  mocks.commands.seriesList.mockResolvedValue([MR_LONELY, OTHER]);
  mocks.commands.ledgerSeries.mockImplementation((seriesId: string) =>
    Promise.resolve(SPEND_BY_SERIES[seriesId] ?? []),
  );
  mocks.commands.ledgerEpisode.mockImplementation((_seriesId: string, episodeId: string) =>
    Promise.resolve(SUMMARY_BY_EPISODE[episodeId] ?? NOTHING),
  );
  mocks.commands.settingsGet.mockResolvedValue(SETTINGS);
  mocks.commands.settingsUpdate.mockImplementation((patch: Partial<AppSettings>) =>
    Promise.resolve({ ...SETTINGS, ...patch }),
  );
  mocks.commands.providersList.mockResolvedValue([OPENROUTER, FAL]);
}

beforeEach(() => {
  for (const command of Object.values(mocks.commands)) command.mockReset();
  engineAnswers();
});

/** The text of an element with the no-break spaces of `Intl` replaced. */
function textOf(element: HTMLElement): string {
  return plainSpaces(element.textContent ?? "");
}

describe("SpendingPage: the episodes of a series", () => {
  it("lists the episodes of the first series with what they cost, their cap and their share", async () => {
    renderWithClient(<SpendingPage />);

    const table = await screen.findByRole("table", { name: "Épisodes" });
    expect(mocks.commands.ledgerSeries).toHaveBeenCalledWith("series-1");
    const phone = within(table).getByRole("row", { name: /Le téléphone rose/ });
    expect(textOf(phone)).toContain("1,50 $");
    expect(textOf(phone)).toContain("25,00 $");
    expect(textOf(phone)).toContain("6 %");
    const draft = within(table).getByRole("row", { name: /Brouillon/ });
    expect(textOf(draft)).toContain("0,00 $");
    expect(textOf(draft)).toContain("5,00 $");
    // The total of the series is the sum of its episodes.
    expect(textOf(within(table).getByRole("row", { name: /Total de la série/ }))).toContain(
      "1,50 $",
    );
  });

  it("shows how far each episode is from its cap, and warns when it is over", async () => {
    const user = userEvent.setup();
    renderWithClient(<SpendingPage />);
    await screen.findByRole("table", { name: "Épisodes" });

    const select = screen.getByLabelText("Série");
    expect(
      within(select)
        .getAllByRole("option")
        .map((option) => option.textContent),
    ).toEqual(["Mr Lonely", "Autre série"]);
    await user.selectOptions(select, "series-2");

    const table = await screen.findByRole("table", { name: "Épisodes" });
    await within(table).findByRole("row", { name: /Trop cher/ });
    expect(mocks.commands.ledgerSeries).toHaveBeenLastCalledWith("series-2");
    const row = within(table).getByRole("row", { name: /Trop cher/ });
    expect(textOf(row)).toContain("120 %");
    expect(row.querySelector("[data-level]")).toHaveAttribute("data-level", "exceeded");
  });

  it("says so when there is no series, and when a series has no episode", async () => {
    mocks.commands.seriesList.mockResolvedValue([]);
    const { unmount } = renderWithClient(<SpendingPage />);
    expect(await screen.findByText(/Aucune série/)).toBeInTheDocument();
    expect(mocks.commands.ledgerSeries).not.toHaveBeenCalled();
    unmount();

    mocks.commands.seriesList.mockResolvedValue([MR_LONELY]);
    mocks.commands.ledgerSeries.mockResolvedValue([]);
    renderWithClient(<SpendingPage />);
    expect(await screen.findByText(/n'a pas encore d'épisode/)).toBeInTheDocument();
  });

  it("shows the error of the engine when the spending cannot be read", async () => {
    mocks.commands.ledgerSeries.mockRejectedValue(
      makeError({ kind: "Io", i18nKey: "errors.io", message: "disk" }),
    );
    renderWithClient(<SpendingPage />);

    expect(await screen.findByRole("alert")).toBeInTheDocument();
  });
});

describe("SpendingPage: the detail of an episode", () => {
  async function openPinkPhone() {
    const user = userEvent.setup();
    renderWithClient(<SpendingPage />);
    await user.click(await screen.findByRole("button", { name: "Le téléphone rose" }));
    const detail = await screen.findByRole("region", { name: /Détail : Le téléphone rose/ });
    await within(detail).findByRole("table", { name: "Par étape" });
    return { user, detail };
  }

  it("shows the totals, the groups by step and by service, and every line", async () => {
    const { detail } = await openPinkPhone();

    expect(mocks.commands.ledgerEpisode).toHaveBeenCalledWith("series-1", "episode-1");
    // Totals: what it cost (actual when known) and what was estimated.
    expect(textOf(within(detail).getByTestId("spending-total-spent"))).toContain("1,50 $");
    expect(textOf(within(detail).getByTestId("spending-total-estimated"))).toContain("1,32 $");

    // By step, with the translated names of the steps, in the order of the pipeline.
    const steps = within(detail).getByRole("table", { name: "Par étape" });
    const stepRows = within(steps).getAllByRole("row").slice(1);
    expect(stepRows.map((row) => within(row).getAllByRole("cell")[0]?.textContent)).toEqual([
      "Script",
      "Image",
      "Vidéo",
    ]);
    const images = textOf(within(steps).getByRole("row", { name: /Image/ }));
    expect(images).toContain("2");
    expect(images).toContain("0,30 $");
    expect(images).toContain("0,29 $");

    // By service, named as in the settings.
    const providers = within(detail).getByRole("table", { name: "Par service" });
    const fal = textOf(within(providers).getByRole("row", { name: /fal\.ai/ }));
    expect(fal).toContain("1,49 $");
    expect(within(providers).getByRole("row", { name: /OpenRouter/ })).toBeInTheDocument();

    // Every line of the ledger, oldest first.
    const entries = within(detail).getByRole("table", { name: "Journal des dépenses" });
    const lines = within(entries).getAllByRole("row").slice(1);
    expect(lines).toHaveLength(4);
    const first = textOf(lines[0] as HTMLElement);
    expect(first).toContain("Script");
    expect(first).toContain("OpenRouter");
    expect(first).toContain("llm/script");
    expect(first).toContain("0,02 $");
    expect(first).toContain("0,01 $");
    // A cost the service did not report is not shown as zero.
    expect(textOf(lines[1] as HTMLElement)).toContain("non communiqué");
    expect(textOf(lines[3] as HTMLElement)).toContain("1,20 $");
  });

  it("shows the gap between estimated and real costs, red when it cost more", async () => {
    const { detail } = await openPinkPhone();

    const gap = within(detail).getByTestId("spending-gap");
    expect(gap).toHaveAttribute("data-trend", "over");
    expect(textOf(gap)).toContain("+0,18 $");
    expect(textOf(gap)).toContain("+15,6 %");
    // What is compared: the rows with a real cost, on both sides.
    const text = textOf(within(detail).getByRole("region", { name: "Estimé et réel" }));
    expect(text).toContain("1,17 $");
    expect(text).toContain("1,35 $");
  });

  it.each([
    [{ delta: -50_000, deltaPct: -5, actualTotal: 950_000 }, "under", "-0,05 $", "-5 %"],
    [{ delta: 0, deltaPct: 0, actualTotal: 1_000_000 }, "same", "0,00 $", "0 %"],
    [{ delta: 50_000, deltaPct: null, actualTotal: 50_000 }, "over", "+0,05 $", "—"],
  ] as const)("colours the gap %j as %s", async (figures, trend, amount, percent) => {
    mocks.commands.ledgerEpisode.mockResolvedValue({
      ...PIPELINE,
      estimateVsActual: {
        estimatedTotalForEntriesWithActual: 1_000_000,
        ...figures,
      },
    });
    const { detail } = await openPinkPhone();

    const gap = within(detail).getByTestId("spending-gap");
    expect(gap).toHaveAttribute("data-trend", trend);
    expect(textOf(gap)).toContain(amount);
    expect(textOf(gap)).toContain(percent);
  });

  it("says that nothing was spent yet for an episode without spending", async () => {
    const user = userEvent.setup();
    renderWithClient(<SpendingPage />);
    await user.click(await screen.findByRole("button", { name: "Brouillon" }));

    const detail = await screen.findByRole("region", { name: /Détail : Brouillon/ });
    expect(await within(detail).findByText(/Aucune dépense enregistrée/)).toBeInTheDocument();
    expect(within(detail).queryByRole("table", { name: "Par étape" })).not.toBeInTheDocument();
    // No real cost is known: there is no gap to show.
    expect(within(detail).queryByTestId("spending-gap")).not.toBeInTheDocument();
  });

  it("follows the language of the interface", async () => {
    await i18n.changeLanguage("en");
    const user = userEvent.setup();
    renderWithClient(<SpendingPage />);
    await user.click(await screen.findByRole("button", { name: "Le téléphone rose" }));

    const detail = await screen.findByRole("region", { name: /Detail: Le téléphone rose/ });
    const steps = await within(detail).findByRole("table", { name: "By step" });
    expect(within(steps).getByRole("row", { name: /Video/ })).toBeInTheDocument();
    expect(textOf(within(detail).getByTestId("spending-total-spent"))).toContain("$1.50");
    expect(textOf(within(detail).getByTestId("spending-gap"))).toContain("+15.6%");
  });

  it("shows the error of the engine when the detail cannot be read", async () => {
    mocks.commands.ledgerEpisode.mockRejectedValue(
      makeError({ kind: "NotFound", i18nKey: "errors.notFound", message: "gone" }),
    );
    const user = userEvent.setup();
    renderWithClient(<SpendingPage />);
    await user.click(await screen.findByRole("button", { name: "Le téléphone rose" }));

    const detail = await screen.findByRole("region", { name: /Détail : Le téléphone rose/ });
    expect(await within(detail).findByRole("alert")).toBeInTheDocument();
  });

  it("can be used on its own for an episode", async () => {
    renderWithClient(
      <EpisodeSpending seriesId="series-1" episodeId="episode-1" title="Le téléphone rose" />,
    );

    expect(await screen.findByRole("table", { name: "Journal des dépenses" })).toBeInTheDocument();
  });
});

describe("SpendingPage: the default cap", () => {
  it("shows the cap that new episodes get, and says it does not change existing ones", async () => {
    renderWithClient(<SpendingPage />);

    const input = await screen.findByLabelText("Plafond par défaut d'un nouvel épisode");
    await waitFor(() => expect(input).toHaveValue(25));
    expect(screen.getByText(/nouveaux épisodes/)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Enregistrer le plafond" })).toBeDisabled();
  });

  it("saves the cap in micro-dollars with settings_update", async () => {
    const user = userEvent.setup();
    renderWithClient(<SpendingPage />);
    const input = await screen.findByLabelText("Plafond par défaut d'un nouvel épisode");
    await waitFor(() => expect(input).toHaveValue(25));

    await user.clear(input);
    await user.type(input, "12.5");
    await user.click(screen.getByRole("button", { name: "Enregistrer le plafond" }));

    await waitFor(() =>
      expect(mocks.commands.settingsUpdate).toHaveBeenCalledWith({ defaultBudgetCap: 12_500_000 }),
    );
    expect(await screen.findByText(/Plafond par défaut enregistré/)).toBeInTheDocument();
  });

  it("refuses a negative or empty amount without asking the engine", async () => {
    const user = userEvent.setup();
    renderWithClient(<SpendingPage />);
    const input = await screen.findByLabelText("Plafond par défaut d'un nouvel épisode");
    await waitFor(() => expect(input).toHaveValue(25));

    await user.clear(input);
    await user.type(input, "-3");
    await user.click(screen.getByRole("button", { name: "Enregistrer le plafond" }));

    expect(await screen.findByText(/zéro ou plus/)).toBeInTheDocument();
    expect(mocks.commands.settingsUpdate).not.toHaveBeenCalled();
  });

  it("shows the refusal of the engine", async () => {
    mocks.commands.settingsUpdate.mockRejectedValue(
      makeError({ kind: "Validation", i18nKey: "errors.validation", message: "bad" }),
    );
    const user = userEvent.setup();
    renderWithClient(<SpendingPage />);
    const input = await screen.findByLabelText("Plafond par défaut d'un nouvel épisode");
    await waitFor(() => expect(input).toHaveValue(25));

    await user.clear(input);
    await user.type(input, "30");
    await user.click(screen.getByRole("button", { name: "Enregistrer le plafond" }));

    expect(await screen.findByRole("alert")).toBeInTheDocument();
  });
});

describe("the ledger follows the jobs", () => {
  it("is reloaded when a job ends, not while it runs", () => {
    const client = createTestQueryClient();
    const invalidate = vi.spyOn(client, "invalidateQueries");

    rememberJob(client, makeJob({ state: "running" }));
    expect(invalidate).not.toHaveBeenCalledWith({ queryKey: queryKeys.ledgerAll() });

    rememberJob(client, makeJob({ state: "succeeded" }));
    expect(invalidate).toHaveBeenCalledWith({ queryKey: queryKeys.ledgerAll() });
  });

  it("covers the series and episode queries", () => {
    expect(queryKeys.ledgerSeries("s")).toEqual([...queryKeys.ledgerAll(), "series", "s"]);
    expect(queryKeys.ledgerEpisode("e")).toEqual([...queryKeys.ledgerAll(), "episode", "e"]);
  });
});

describe("the catalog reload button of the settings", () => {
  beforeEach(() => {
    mocks.commands.catalogList.mockResolvedValue([]);
    mocks.commands.defaultModelGet.mockResolvedValue(null);
    mocks.commands.catalogWarnings.mockResolvedValue([]);
  });

  it("reloads the catalog, shows how many entries were ignored and refreshes the queries", async () => {
    mocks.commands.catalogReload.mockResolvedValue(["fal-ai/broken: prix négatif", "{ not json"]);
    const user = userEvent.setup();
    const { client } = renderWithClient(<ModelsSection />);
    const invalidate = vi.spyOn(client, "invalidateQueries");
    // The help text names the file that is read again.
    expect(await screen.findByText(/catalog\.override\.json/)).toBeInTheDocument();

    // After the reload the engine reports the same warnings to the query of the section.
    mocks.commands.catalogWarnings.mockResolvedValue(["fal-ai/broken: prix négatif", "{ not json"]);
    await user.click(screen.getByRole("button", { name: "Recharger le catalogue" }));

    await waitFor(() => expect(mocks.commands.catalogReload).toHaveBeenCalledTimes(1));
    expect(await screen.findByText("Catalogue rechargé : 2 avertissements.")).toBeInTheDocument();
    for (const queryKey of [
      queryKeys.catalogAll(),
      queryKeys.catalogWarnings(),
      queryKeys.defaultModelAll(),
    ]) {
      expect(invalidate).toHaveBeenCalledWith({ queryKey });
    }
    expect(await screen.findByText("2 entrées du catalogue ont été ignorées")).toBeInTheDocument();
  });

  it("says so when the reload found nothing to complain about", async () => {
    mocks.commands.catalogReload.mockResolvedValue([]);
    const user = userEvent.setup();
    renderWithClient(<ModelsSection />);

    await user.click(await screen.findByRole("button", { name: "Recharger le catalogue" }));

    expect(
      await screen.findByText("Catalogue rechargé : aucun avertissement."),
    ).toBeInTheDocument();
  });

  it("shows the error when the reload fails", async () => {
    mocks.commands.catalogReload.mockRejectedValue(makeError({ kind: "Internal" }));
    const user = userEvent.setup();
    renderWithClient(<ModelsSection />);

    await user.click(await screen.findByRole("button", { name: "Recharger le catalogue" }));

    expect(await screen.findByRole("alert")).toBeInTheDocument();
  });
});

describe("spending translations", () => {
  function flatKeys(tree: unknown, prefix = ""): string[] {
    if (typeof tree !== "object" || tree === null) return [prefix];
    return Object.entries(tree).flatMap(([key, value]) =>
      flatKeys(value, prefix ? `${prefix}.${key}` : key),
    );
  }

  it("has the same keys in French and in English", () => {
    const frKeys = flatKeys((fr as Record<string, unknown>).spending, "spending").sort();
    const enKeys = flatKeys((en as Record<string, unknown>).spending, "spending").sort();

    expect(frKeys.length).toBeGreaterThan(30);
    expect(enKeys).toEqual(frKeys);
  });
});
