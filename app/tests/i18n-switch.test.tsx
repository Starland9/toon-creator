/**
 * The interface follows the language without a restart (FR-037, T066): the whole app is rendered
 * with mocked bindings, the language changes, and the screens say it in the new language while
 * staying mounted (the same DOM nodes, no new request).
 */
import { act, cleanup, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { createMemoryRouter } from "react-router";
import type { AppSettings, DoctorReport, ProviderInfo, SeriesSummary } from "@/bindings";
import { createTestQueryClient } from "./helpers";

const mocks = vi.hoisted(() => ({
  commands: {
    startupError: vi.fn(),
    doctor: vi.fn(),
    mediaBaseUrl: vi.fn(),
    settingsGet: vi.fn(),
    settingsUpdate: vi.fn(),
    providersList: vi.fn(),
    catalogList: vi.fn(),
    catalogWarnings: vi.fn(),
    catalogReload: vi.fn(),
    defaultModelGet: vi.fn(),
    defaultModelSet: vi.fn(),
    seriesList: vi.fn(),
    ledgerSeries: vi.fn(),
    ledgerEpisode: vi.fn(),
  },
}));
vi.mock("@/bindings", () => ({ commands: mocks.commands }));

import { App } from "@/App";
import i18n from "@/i18n";
import en from "@/i18n/en.json";
import fr from "@/i18n/fr.json";
import { routes } from "@/router";

const DOCTOR: DoctorReport = {
  ffmpeg: { found: true, version: "6.1.1", hasLibass: true, path: "/usr/bin/ffmpeg", error: null },
  keychain: { available: true, error: null },
  workspacePath: "/home/me/ToonCreator",
  catalogWarnings: 0,
  startupError: null,
};

const SERIES: SeriesSummary = {
  id: "series-1",
  name: "Mr Lonely",
  episodeCount: 2,
  updatedAt: "2026-11-25T09:00:00Z",
};

const FAL: ProviderInfo = {
  id: "fal",
  displayName: "fal.ai",
  capabilities: ["Image", "Video"],
  needsKey: true,
  hasKey: false,
  status: "Unknown",
  lastVerifiedAt: null,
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

/** What the engine has saved: `settings_update` changes it, as the real one does. */
let saved: AppSettings;

beforeEach(() => {
  saved = { ...SETTINGS };
  const { commands } = mocks;
  commands.startupError.mockReset().mockResolvedValue(null);
  commands.doctor.mockReset().mockResolvedValue(DOCTOR);
  commands.mediaBaseUrl.mockReset().mockResolvedValue("http://127.0.0.1:1/t/");
  commands.settingsGet.mockReset().mockImplementation(async () => saved);
  commands.settingsUpdate.mockReset().mockImplementation(async (patch: Partial<AppSettings>) => {
    saved = { ...saved, ...patch };
    return saved;
  });
  commands.providersList.mockReset().mockResolvedValue([FAL]);
  commands.catalogList.mockReset().mockResolvedValue([]);
  commands.catalogWarnings.mockReset().mockResolvedValue([]);
  commands.catalogReload.mockReset().mockResolvedValue([]);
  commands.defaultModelGet.mockReset().mockResolvedValue(null);
  commands.defaultModelSet.mockReset().mockResolvedValue(SETTINGS);
  commands.seriesList.mockReset().mockResolvedValue([SERIES]);
  commands.ledgerSeries.mockReset().mockResolvedValue([]);
  commands.ledgerEpisode.mockReset().mockResolvedValue(null);
});

function renderApp(initialPath: string) {
  const router = createMemoryRouter(routes, { initialEntries: [initialPath] });
  const view = render(<App router={router} queryClient={createTestQueryClient()} />);
  return { router, ...view };
}

/** The messages of a language file by key path. */
function flatten(node: unknown, path = ""): Map<string, string> {
  const out = new Map<string, string>();
  if (typeof node === "string") out.set(path, node);
  else if (typeof node === "object" && node !== null) {
    for (const [name, child] of Object.entries(node)) {
      for (const [key, value] of flatten(child, path === "" ? name : `${path}.${name}`)) {
        out.set(key, value);
      }
    }
  }
  return out;
}

/** The French messages that English says differently (without placeholders: they are sentences). */
const FRENCH_ONLY: ReadonlySet<string> = (() => {
  const english = flatten(en);
  const texts = new Set<string>();
  for (const [key, text] of flatten(fr)) {
    if (english.get(key) !== text && !text.includes("{{")) texts.add(text.trim());
  }
  return texts;
})();

/** The visible texts of the page that are a French message: what a missed translation looks like. */
function frenchLeftovers(): string[] {
  const leftovers: string[] = [];
  const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
  for (let node = walker.nextNode(); node; node = walker.nextNode()) {
    const text = node.textContent?.trim() ?? "";
    if (FRENCH_ONLY.has(text)) leftovers.push(text);
  }
  return leftovers;
}

describe("the language switch (FR-037)", () => {
  it("translates the shell and the pages in place, without remounting them", async () => {
    const { router } = renderApp("/");
    const nav = screen.getByRole("navigation", { name: "Navigation principale" });
    const title = await screen.findByRole("heading", { level: 1, name: "Séries" });
    await screen.findByText("Mr Lonely");
    expect(screen.getByRole("button", { name: "Nouvelle série" })).toBeInTheDocument();
    expect(mocks.commands.seriesList).toHaveBeenCalledTimes(1);
    // The detector of French leftovers sees French when there is some (it is not blind).
    expect(frenchLeftovers()).toContain("Nouvelle série");

    await act(async () => {
      await i18n.changeLanguage("en");
    });

    // The same nodes say it in English: the tree was updated, not rebuilt.
    expect(screen.getByRole("navigation", { name: "Main navigation" })).toBe(nav);
    expect(screen.getByRole("heading", { level: 1, name: "Series" })).toBe(title);
    expect(screen.getByRole("button", { name: "New series" })).toBeInTheDocument();
    expect(screen.getByText("Mr Lonely")).toBeInTheDocument();
    expect(within(nav).getByRole("link", { name: "Settings" })).toBeInTheDocument();
    expect(frenchLeftovers()).toEqual([]);
    expect(mocks.commands.seriesList).toHaveBeenCalledTimes(1);
    expect(document.documentElement.lang).toBe("en");

    // The other pages open in the language in force, and go back to French when it changes.
    await act(async () => {
      await router.navigate("/settings");
    });
    expect(await screen.findByRole("heading", { level: 1, name: "Settings" })).toBeInTheDocument();
    expect(await screen.findByText("Not verified")).toBeInTheDocument();
    expect(frenchLeftovers()).toEqual([]);

    await act(async () => {
      await router.navigate("/spending");
    });
    expect(await screen.findByRole("heading", { level: 1, name: "Spending" })).toBeInTheDocument();
    expect(frenchLeftovers()).toEqual([]);

    await act(async () => {
      await i18n.changeLanguage("fr");
    });
    expect(screen.getByRole("heading", { level: 1, name: "Dépenses" })).toBeInTheDocument();
    expect(screen.getByRole("navigation", { name: "Navigation principale" })).toBe(nav);
    expect(document.documentElement.lang).toBe("fr");
  });

  it("opens the app in the language saved in the settings", async () => {
    saved = { ...saved, uiLanguage: "en" };

    renderApp("/settings");

    expect(await screen.findByRole("heading", { level: 1, name: "Settings" })).toBeInTheDocument();
    expect(i18n.language).toBe("en");
    expect(screen.getByRole("button", { name: "English" })).toHaveAttribute("aria-pressed", "true");
  });

  it("switches at once from the settings, saves the choice, and keeps it at the next start", async () => {
    const user = userEvent.setup();
    renderApp("/settings");
    const title = await screen.findByRole("heading", { level: 1, name: "Réglages" });

    await user.click(await screen.findByRole("button", { name: "English" }));

    // Before the answer of the engine: the screen is already in English, the same one.
    expect(screen.getByRole("heading", { level: 1, name: "Settings" })).toBe(title);
    await waitFor(() => expect(saved.uiLanguage).toBe("en"));
    expect(mocks.commands.settingsUpdate).toHaveBeenCalledWith({ uiLanguage: "en" });
    expect(frenchLeftovers()).toEqual([]);

    // The settings read back after the save do not bring the old language back.
    await waitFor(() =>
      expect(screen.getByRole("button", { name: "English" })).toHaveAttribute(
        "aria-pressed",
        "true",
      ),
    );
    expect(i18n.language).toBe("en");

    // The next start: the app opens in the default language, then applies the saved one.
    cleanup();
    await act(async () => {
      await i18n.changeLanguage("fr");
    });
    renderApp("/");

    expect(await screen.findByRole("heading", { level: 1, name: "Series" })).toBeInTheDocument();
    expect(i18n.language).toBe("en");
  });

  it("goes back to French from the settings, and saves that too", async () => {
    saved = { ...saved, uiLanguage: "en" };
    const user = userEvent.setup();
    renderApp("/settings");

    await user.click(await screen.findByRole("button", { name: "Français" }));

    expect(await screen.findByRole("heading", { level: 1, name: "Réglages" })).toBeInTheDocument();
    await waitFor(() => expect(saved.uiLanguage).toBe("fr"));
    expect(mocks.commands.settingsUpdate).toHaveBeenCalledWith({ uiLanguage: "fr" });
    expect(document.documentElement.lang).toBe("fr");
  });
});
