import { QueryClientProvider } from "@tanstack/react-query";
import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { createMemoryRouter, Outlet, RouterProvider, useLocation } from "react-router";
import type {
  AppError,
  Character,
  Episode,
  EpisodeDetail,
  EpisodeEstimate,
  EpisodeSummary,
  Series,
  SetLocation,
  Shot,
} from "@/bindings";
import { TooltipProvider } from "@/components/ui/tooltip";
import { createTestQueryClient, makeError, makeJob, plainSpaces } from "./helpers";

const mocks = vi.hoisted(() => ({
  commands: {
    mediaBaseUrl: vi.fn(),
    seriesGet: vi.fn(),
    seriesFolder: vi.fn(),
    episodeFolder: vi.fn(),
    jobsList: vi.fn(),
    episodeList: vi.fn(),
    episodeCreate: vi.fn(),
    episodeGet: vi.fn(),
    episodeEstimate: vi.fn(),
    scriptGenerate: vi.fn(),
    scriptUpdate: vi.fn(),
    scriptValidate: vi.fn(),
    scriptUnlock: vi.fn(),
  },
}));
vi.mock("@/bindings", () => ({ commands: mocks.commands }));

import { EpisodePage } from "@/features/episode/EpisodePage";
import { IdeaForm } from "@/features/episode/IdeaForm";
import {
  AUTOSAVE_DELAY_MS,
  estimateLineSeconds,
  moveShot,
  reorderOnDragEnd,
  splitLine,
  splitShot,
} from "@/features/episode/script";
import { SeriesPage } from "@/features/series/SeriesPage";
import i18n from "@/i18n";
import en from "@/i18n/en.json";
import fr from "@/i18n/fr.json";
import { errorMessage, queryKeys } from "@/lib/ipc";

const commands = mocks.commands;

// ------------------------------------------------------------------------------------ fixtures

const BASE = "http://127.0.0.1:5123/tok/";
const FOLDER = "series/mr-lonely-0193b2c4";

const HERO: Character = {
  id: "c1",
  name: "Mr Lonely",
  description: "Quinquagénaire blasé en peignoir bleu.",
  referenceImages: ["characters/c1/ref-01.png"],
  voice: {
    provider: "elevenlabs",
    voiceId: "v1",
    voiceName: "Roger",
    origin: { kind: "Library" },
  },
};
const BLEU: Character = {
  id: "c2",
  name: "Bleu",
  description: "Perruche sarcastique.",
  referenceImages: ["characters/c2/ref-01.png"],
  voice: null,
};
const SALON: SetLocation = {
  id: "d1",
  name: "Salon au rideau jaune",
  description: "Un salon années 70.",
  referenceImages: [],
};
const CUISINE: SetLocation = {
  id: "d2",
  name: "Cuisine verte",
  description: "",
  referenceImages: [],
};

function makeSeries(overrides: Partial<Series> = {}): Series {
  return {
    schemaVersion: 1,
    id: "s1",
    name: "Mr Lonely Comedy",
    language: "fr-FR",
    style: { prompt: "Dessin animé 2D.", images: [] },
    bible: "Mr Lonely est blasé.",
    defaultBudgetCap: null,
    characters: [HERO, BLEU],
    sets: [SALON, CUISINE],
    branding: null,
    backgroundMusic: [],
    createdAt: "2026-11-25T10:00:00Z",
    updatedAt: "2026-11-26T09:30:00Z",
    ...overrides,
  };
}

const HERO_LINE = "Quoi ? Vous n'avez jamais vu un homme assumer le rose ?";

function makeShot(id: string, overrides: Partial<Shot> = {}): Shot {
  return {
    id,
    visualDescription: `Description du plan ${id}.`,
    framing: "Medium",
    cameraMotion: null,
    setId: "d1",
    charactersPresent: ["c1"],
    line: null,
    plannedDurationS: 3,
    ...overrides,
  };
}

const SHOT_1 = makeShot("sh1", {
  visualDescription: "Mr Lonely fixe son téléphone rose.",
  charactersPresent: ["c1", "c2"],
  line: { speaker: "c1", text: HERO_LINE, emotion: "blasé", offScreen: false },
  plannedDurationS: 4.3,
});
const SHOT_2 = makeShot("sh2", {
  visualDescription: "Bleu penche la tête.",
  framing: "CloseUp",
  charactersPresent: ["c2"],
  line: {
    speaker: "c2",
    text: "Il est surtout en train d'assumer le fauteuil orange.",
    emotion: "sarcastique",
    offScreen: false,
  },
});
const SHOT_3 = makeShot("sh3", {
  visualDescription: "Le téléphone vibre seul sur le guéridon.",
  framing: "Insert",
  charactersPresent: [],
  line: null,
  plannedDurationS: 3,
});

function makeEpisode(overrides: Partial<Episode> = {}): Episode {
  return {
    schemaVersion: 1,
    id: "e1",
    seriesId: "s1",
    title: "Le téléphone rose",
    idea: "Mr Lonely découvre que son téléphone rose attire tous les regards.",
    tone: "comique absurde",
    summary: "Le téléphone rose sonne, la perruche se moque du fauteuil orange.",
    targetDuration: { minS: 60, maxS: 90 },
    cast: ["c1", "c2"],
    stage: "ScriptDraft",
    budgetCap: 25_000_000,
    stageModels: {},
    script: { shots: [SHOT_1, SHOT_2, SHOT_3] },
    publication: {
      caption: "Quand ton téléphone rose est ton seul ami",
      hashtags: ["#MrLonely", "#humour"],
      aiLabelReminder: true,
    },
    createdAt: "2026-11-26T09:00:00Z",
    updatedAt: "2026-11-26T09:30:00Z",
    ...overrides,
  };
}

function detail(episode: Episode, scriptWarnings: EpisodeDetail["scriptWarnings"] = []) {
  return { episode, scriptWarnings } satisfies EpisodeDetail;
}

const ESTIMATE: EpisodeEstimate = {
  byCapability: {
    Text: 0,
    Voice: 450_000,
    Image: 800_000,
    Video: 6_000_000,
    LipSync: 1_500_000,
    Music: 0,
    Sfx: 0,
  },
  total: 8_750_000,
  spent: 12_300,
  reserved: 0,
  cap: 25_000_000,
};

function violation(path: string, code: string, params: Record<string, string> = {}) {
  return { path, code, params };
}

function validationError(...violations: ReturnType<typeof violation>[]): AppError {
  return makeError({
    kind: "Validation",
    i18nKey: "errors.validation",
    params: { count: violations.length, violations },
  });
}

function voiceMissing(...names: string[]): AppError {
  return makeError({
    kind: "Validation",
    i18nKey: "errors.storyboard.voiceMissing",
    params: { characters: names },
  });
}

// ----------------------------------------------------------------------------------- rendering

/** Tells where the router is, for the tests that follow a navigation. */
function Shell() {
  const location = useLocation();
  return (
    <>
      <Outlet />
      <p data-testid="where">
        {location.pathname}
        {location.search}
      </p>
    </>
  );
}

function renderApp(initialPath: string, client = createTestQueryClient()) {
  const router = createMemoryRouter(
    [
      {
        element: <Shell />,
        children: [
          { path: "/series/:seriesId", element: <SeriesPage /> },
          { path: "/series/:seriesId/episodes/:episodeId", element: <EpisodePage /> },
          { path: "/settings", element: <p>Page des réglages</p> },
        ],
      },
    ],
    { initialEntries: [initialPath] },
  );
  const view = render(
    <QueryClientProvider client={client}>
      <TooltipProvider>
        <RouterProvider router={router} />
      </TooltipProvider>
    </QueryClientProvider>,
  );
  return { client, router, ...view };
}

/** The episode page, with `episode` as what the shell answers. */
function renderEpisode(
  episode: Episode,
  options: {
    warnings?: EpisodeDetail["scriptWarnings"];
    client?: ReturnType<typeof createTestQueryClient>;
  } = {},
) {
  commands.episodeGet.mockResolvedValue(detail(episode, options.warnings));
  return renderApp(`/series/${episode.seriesId}/episodes/${episode.id}`, options.client);
}

/** `IdeaForm` alone, with a route that stands for the episode it navigates to. */
function renderIdeaForm(series: Series) {
  const client = createTestQueryClient();
  const router = createMemoryRouter(
    [
      {
        element: <Shell />,
        children: [
          { path: "/", element: <IdeaForm series={series} /> },
          { path: "/series/:seriesId/episodes/:episodeId", element: <EpisodePage /> },
        ],
      },
    ],
    { initialEntries: ["/"] },
  );
  const view = render(
    <QueryClientProvider client={client}>
      <TooltipProvider>
        <RouterProvider router={router} />
      </TooltipProvider>
    </QueryClientProvider>,
  );
  return { client, router, ...view };
}

async function shotCard(number: number) {
  return screen.findByRole("article", { name: `Plan ${number}` });
}

/** What the last `scriptUpdate` was given. */
function lastSave() {
  const call = commands.scriptUpdate.mock.calls.at(-1);
  if (!call) throw new Error("scriptUpdate was never called");
  const [seriesId, episodeId, script, publication, summary] = call as [
    string,
    string,
    { shots: Shot[] },
    Episode["publication"],
    string | null,
  ];
  return { seriesId, episodeId, script, publication, summary };
}

const SAVE_WAIT = { timeout: AUTOSAVE_DELAY_MS + 2500 };

beforeAll(() => {
  Element.prototype.hasPointerCapture ??= () => false;
  Element.prototype.setPointerCapture ??= () => undefined;
  Element.prototype.releasePointerCapture ??= () => undefined;
  Element.prototype.scrollIntoView ??= () => undefined;
});

beforeEach(() => {
  for (const command of Object.values(commands)) command.mockReset();
  commands.mediaBaseUrl.mockResolvedValue(BASE);
  commands.seriesFolder.mockResolvedValue(FOLDER);
  commands.episodeFolder.mockResolvedValue(`${FOLDER}/episodes/le-telephone-rose-0193b2c4`);
  commands.jobsList.mockResolvedValue([]);
  commands.seriesGet.mockResolvedValue(makeSeries());
  commands.episodeList.mockResolvedValue([]);
  commands.episodeEstimate.mockResolvedValue(ESTIMATE);
  commands.scriptUpdate.mockImplementation(async () => makeEpisode());
});

afterEach(() => {
  vi.restoreAllMocks();
});

// ------------------------------------------------------------------------------ pure helpers

describe("script helpers", () => {
  it("estimates the spoken duration like the engine (15 characters a second and 0.6 s)", () => {
    expect(estimateLineSeconds("a".repeat(15))).toBeCloseTo(1.6, 5);
    expect(estimateLineSeconds("")).toBeCloseTo(0.6, 5);
    // Characters, not bytes: accents and emoji count once.
    expect(estimateLineSeconds("é".repeat(30))).toBeCloseTo(2.6, 5);
  });

  it("splits a line at the sentence end nearest to the middle", () => {
    const text = "Première phrase courte. Deuxième phrase qui est nettement plus longue. Fin.";

    const [first, second] = splitLine(text) ?? [];

    expect(first).toBe("Première phrase courte.");
    expect(second).toBe("Deuxième phrase qui est nettement plus longue. Fin.");
  });

  it("splits at a word when the line has no sentence end, and refuses a single word", () => {
    expect(splitLine("un deux trois quatre")).toEqual(["un deux", "trois quatre"]);
    expect(splitLine("Incroyablement")).toBeNull();
    expect(splitLine("   ")).toBeNull();
  });

  it("splits a shot in two with the same speaker, the second one new", () => {
    const shot = makeShot("a", {
      line: {
        speaker: "c1",
        text: "Une phrase. Une autre phrase.",
        emotion: "las",
        offScreen: true,
      },
      plannedDurationS: 4,
    });
    const other = makeShot("b");

    const shots = splitShot([shot, other], 0);

    expect(shots).toHaveLength(3);
    expect(shots[0]?.id).toBe("a");
    expect(shots[0]?.line?.text).toBe("Une phrase.");
    expect(shots[1]?.id).not.toBe("a");
    expect(shots[1]?.line).toEqual({
      speaker: "c1",
      text: "Une autre phrase.",
      emotion: "las",
      offScreen: true,
    });
    expect(shots[1]?.visualDescription).toBe(shot.visualDescription);
    expect(shots[2]?.id).toBe("b");
  });

  it("moves a shot, and ignores a move outside the list", () => {
    const shots = [makeShot("a"), makeShot("b"), makeShot("c")];

    expect(moveShot(shots, 0, 1).map((shot) => shot.id)).toEqual(["b", "a", "c"]);
    expect(moveShot(shots, 2, 0).map((shot) => shot.id)).toEqual(["c", "a", "b"]);
    expect(moveShot(shots, 0, -1)).toBe(shots);
    expect(moveShot(shots, 1, 3)).toBe(shots);
  });

  it("reorders on the end of a drag, by shot id", () => {
    const shots = [makeShot("a"), makeShot("b"), makeShot("c")];

    const moved = reorderOnDragEnd(shots, { active: { id: "a" }, over: { id: "c" } });

    expect(moved.map((shot) => shot.id)).toEqual(["b", "c", "a"]);
    expect(reorderOnDragEnd(shots, { active: { id: "a" }, over: null })).toBe(shots);
    expect(reorderOnDragEnd(shots, { active: { id: "a" }, over: { id: "a" } })).toBe(shots);
  });

  it("has the error messages of the pipeline in both languages", () => {
    const keys = [
      "errors.storyboard.voiceMissing",
      "errors.script.validatedMeanwhile",
      "errors.script.invalidOutput",
      "errors.script.emptyCast",
      "errors.script.castNotInSeries",
    ];
    for (const resource of [fr, en]) {
      for (const key of keys) {
        const found = key
          .split(".")
          .reduce<unknown>((node, part) => (node as Record<string, unknown>)?.[part], resource);
        expect(found, key).toEqual(expect.any(String));
      }
    }
  });

  it("shows the characters of a list in a message", async () => {
    const message = errorMessage(i18n.t.bind(i18n), voiceMissing("Bleu", "Mr Lonely"));

    expect(message).toContain("Bleu, Mr Lonely");
  });
});

// ---------------------------------------------------------------------------- the idea form

describe("IdeaForm: a new episode", () => {
  it("creates the episode from the idea, the tone, the duration and the cast, then opens it", async () => {
    const user = userEvent.setup();
    commands.episodeCreate.mockResolvedValue({
      episode: makeEpisode({ id: "e-new", stage: "Idea", script: null }),
      scriptJob: "job-1",
      scriptError: null,
    });
    commands.episodeGet.mockResolvedValue(
      detail(makeEpisode({ id: "e-new", stage: "Idea", script: null })),
    );
    renderIdeaForm(makeSeries());

    await user.type(
      screen.getByLabelText("Idée"),
      "Mr Lonely découvre que son téléphone rose attire tous les regards.",
    );
    await user.type(screen.getByLabelText("Ton"), "comique absurde");
    const min = screen.getByLabelText("Durée minimale (secondes)");
    const max = screen.getByLabelText("Durée maximale (secondes)");
    expect(min).toHaveValue(60);
    expect(max).toHaveValue(90);
    await user.clear(max);
    await user.type(max, "120");
    await user.click(screen.getByRole("button", { name: "Créer l'épisode" }));

    await waitFor(() =>
      expect(commands.episodeCreate).toHaveBeenCalledWith(
        "s1",
        "",
        "Mr Lonely découvre que son téléphone rose attire tous les regards.",
        "comique absurde",
        { minS: 60, maxS: 120 },
        ["c1", "c2"],
      ),
    );
    await waitFor(() =>
      expect(screen.getByTestId("where")).toHaveTextContent("/series/s1/episodes/e-new"),
    );
  });

  it("sends the title when there is one, and only the characters that are ticked", async () => {
    const user = userEvent.setup();
    commands.episodeCreate.mockResolvedValue({
      episode: makeEpisode({ id: "e-new", stage: "Idea", script: null }),
      scriptJob: "job-1",
      scriptError: null,
    });
    commands.episodeGet.mockResolvedValue(detail(makeEpisode({ stage: "Idea", script: null })));
    renderIdeaForm(makeSeries());

    await user.type(screen.getByLabelText("Titre (facultatif)"), "Le téléphone rose");
    await user.type(screen.getByLabelText("Idée"), "Une idée.");
    await user.click(screen.getByRole("checkbox", { name: /Bleu/ }));
    await user.click(screen.getByRole("button", { name: "Créer l'épisode" }));

    await waitFor(() =>
      expect(commands.episodeCreate).toHaveBeenCalledWith(
        "s1",
        "Le téléphone rose",
        "Une idée.",
        "",
        { minS: 60, maxS: 90 },
        ["c1"],
      ),
    );
  });

  it("shows the characters with their picture and warns about the one that has no voice", async () => {
    const user = userEvent.setup();
    const { container } = renderIdeaForm(makeSeries());

    expect(screen.getByRole("checkbox", { name: /Mr Lonely/ })).toBeChecked();
    expect(screen.getByRole("checkbox", { name: /Bleu/ })).toBeChecked();
    await waitFor(() => {
      const sources = [...container.querySelectorAll("img")].map((img) => img.getAttribute("src"));
      expect(sources).toEqual([
        `${BASE}${FOLDER}/characters/c1/ref-01.png`,
        `${BASE}${FOLDER}/characters/c2/ref-01.png`,
      ]);
    });
    const warning = screen.getByText(/Bleu n'a pas de voix/);
    expect(warning).toBeInTheDocument();
    expect(screen.queryByText(/Mr Lonely n'a pas de voix/)).not.toBeInTheDocument();

    // Not in the cast: nothing to warn about.
    await user.click(screen.getByRole("checkbox", { name: /Bleu/ }));
    expect(screen.queryByText(/Bleu n'a pas de voix/)).not.toBeInTheDocument();
  });

  it("explains what the engine refused and stays on the form", async () => {
    const user = userEvent.setup();
    commands.episodeCreate.mockRejectedValue(
      validationError(
        violation("idea", "idea.empty"),
        violation("cast", "cast.tooFew", { min: "1" }),
      ),
    );
    renderIdeaForm(makeSeries());

    await user.click(screen.getByRole("button", { name: "Créer l'épisode" }));

    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent("L'idée est obligatoire");
    expect(alert).toHaveTextContent("au moins un personnage");
    expect(screen.getByTestId("where")).toHaveTextContent(/^\/$/);
  });

  it("opens the new episode with the reason why its script did not start", async () => {
    const user = userEvent.setup();
    const scriptError = makeError({
      kind: "ProviderNotConnected",
      i18nKey: "errors.providerNotConnected",
      params: { provider: "openrouter" },
    });
    commands.episodeCreate.mockResolvedValue({
      episode: makeEpisode({ id: "e-new", stage: "Idea", script: null }),
      scriptJob: null,
      scriptError,
    });
    commands.episodeGet.mockResolvedValue(
      detail(makeEpisode({ id: "e-new", stage: "Idea", script: null })),
    );
    renderIdeaForm(makeSeries());

    await user.type(screen.getByLabelText("Idée"), "Une idée.");
    await user.click(screen.getByRole("button", { name: "Créer l'épisode" }));

    expect(await screen.findByText(/Aucune clé API pour openrouter/)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Générer le script" })).toBeInTheDocument();
  });
});

// ------------------------------------------------------------------------ the episodes tab

describe("SeriesPage: the episodes", () => {
  const summaries: EpisodeSummary[] = [
    {
      id: "e1",
      title: "Le téléphone rose",
      stage: "ScriptDraft",
      summary: "Un homme et son téléphone.",
      createdAt: "2026-11-24T09:00:00Z",
      updatedAt: "2026-11-24T10:00:00Z",
    },
    {
      id: "e2",
      title: "Le fauteuil orange",
      stage: "Idea",
      summary: "",
      createdAt: "2026-11-26T09:00:00Z",
      updatedAt: "2026-11-26T09:00:00Z",
    },
  ];

  it("lists the episodes, the latest first, each linked to its page with its stage", async () => {
    commands.episodeList.mockResolvedValue(summaries);

    renderApp("/series/s1?tab=episodes");

    const latest = await screen.findByRole("link", { name: /Le fauteuil orange/ });
    const oldest = screen.getByRole("link", { name: /Le téléphone rose/ });
    expect(latest).toHaveAttribute("href", "/series/s1/episodes/e2");
    expect(oldest).toHaveAttribute("href", "/series/s1/episodes/e1");
    expect(latest.compareDocumentPosition(oldest) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(within(latest).getByText("Idée")).toBeInTheDocument();
    expect(within(oldest).getByText("Script à relire")).toBeInTheDocument();
    expect(within(oldest).getByText("Un homme et son téléphone.")).toBeInTheDocument();
    expect(commands.episodeList).toHaveBeenCalledWith("s1");
  });

  it("is a tab of the series page, and opens the form of a new episode", async () => {
    const user = userEvent.setup();
    renderApp("/series/s1");

    await user.click(await screen.findByRole("tab", { name: "Épisodes" }));
    expect(await screen.findByText(/Aucun épisode pour le moment/)).toBeInTheDocument();
    await user.click(screen.getAllByRole("button", { name: "Nouvel épisode" })[0] as HTMLElement);

    const dialog = await screen.findByRole("dialog", { name: "Nouvel épisode" });
    expect(within(dialog).getByLabelText("Idée")).toBeInTheDocument();
  });

  it("cannot start an episode in a series without a character", async () => {
    commands.seriesGet.mockResolvedValue(makeSeries({ characters: [] }));

    renderApp("/series/s1?tab=episodes");

    expect(await screen.findByText(/Ajoutez d'abord un personnage/)).toBeInTheDocument();
    for (const button of screen.getAllByRole("button", { name: "Nouvel épisode" })) {
      expect(button).toBeDisabled();
    }
  });
});

// ------------------------------------------------------------------------- the episode page

describe("EpisodePage: the steps and the budget", () => {
  it("shows the title, the six steps with the current one marked, and the budget", async () => {
    renderEpisode(makeEpisode());

    expect(
      await screen.findByRole("heading", { level: 1, name: "Le téléphone rose" }),
    ).toBeInTheDocument();
    const steps = screen.getByRole("navigation", { name: "Étapes de l'épisode" });
    const names = within(steps)
      .getAllByRole("listitem")
      .map((item) => item.textContent);
    expect(names).toEqual([
      expect.stringContaining("Idée"),
      expect.stringContaining("Script"),
      expect.stringContaining("Storyboard"),
      expect.stringContaining("Vidéo"),
      expect.stringContaining("Montage"),
      expect.stringContaining("Export"),
    ]);
    const current = within(steps).getByRole("button", { current: "step" });
    expect(current).toHaveTextContent("Script");
    const meter = await screen.findByRole("meter");
    expect(meter).toHaveAttribute("aria-valuenow", "12300");
    expect(meter).toHaveAttribute("aria-valuemax", "25000000");
    expect(commands.episodeEstimate).toHaveBeenCalledWith("s1", "e1");
    expect(screen.getByRole("link", { name: "Épisodes de la série" })).toHaveAttribute(
      "href",
      "/series/s1?tab=episodes",
    );
  });

  it("follows the stage to the video step, and lets the user go back to a step behind", async () => {
    const user = userEvent.setup();
    renderEpisode(makeEpisode({ stage: "StoryboardValidated" }));

    const steps = await screen.findByRole("navigation", { name: "Étapes de l'épisode" });
    expect(within(steps).getByRole("button", { current: "step" })).toHaveTextContent("Vidéo");
    expect(await screen.findByRole("region", { name: "Étape vidéo" })).toBeInTheDocument();
    // What is ahead cannot be opened; what is behind can.
    expect(within(steps).getByRole("button", { name: /Montage/ })).toBeDisabled();
    await user.click(within(steps).getByRole("button", { name: /Script/ }));
    expect(await screen.findByText("Script validé")).toBeInTheDocument();
  });

  it("says that an episode cannot be read", async () => {
    commands.episodeGet.mockRejectedValue(
      makeError({ kind: "NotFound", i18nKey: "errors.notFound", params: { what: "épisode" } }),
    );

    renderApp("/series/s1/episodes/nope");

    expect(await screen.findByRole("alert")).toHaveTextContent("Introuvable");
  });
});

describe("EpisodePage: the script being written", () => {
  const idea = makeEpisode({ stage: "Idea", script: null, summary: "" });

  it("says that the script is being written, from the job in progress", async () => {
    const client = createTestQueryClient();
    client.setQueryData(queryKeys.jobs(), [
      makeJob({ episodeId: "e1", capability: "Text", state: "running" }),
    ]);

    renderEpisode(idea, { client });

    expect(await screen.findByText("Génération du script en cours…")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Relancer" })).not.toBeInTheDocument();
    expect(screen.getByText(idea.idea)).toBeInTheDocument();
  });

  it("shows why the script failed and starts it again on demand", async () => {
    const user = userEvent.setup();
    commands.scriptGenerate.mockResolvedValue("job-2");
    const client = createTestQueryClient();
    client.setQueryData(queryKeys.jobs(), [
      makeJob({
        episodeId: "e1",
        capability: "Text",
        state: "failed",
        errorKind: "no_credit",
        errorMessage: "payment required",
      }),
    ]);

    renderEpisode(idea, { client });

    expect(await screen.findByRole("alert")).toHaveTextContent("crédit du compte est épuisé");
    await user.click(screen.getByRole("button", { name: "Relancer" }));
    await waitFor(() => expect(commands.scriptGenerate).toHaveBeenCalledWith("s1", "e1", null));
  });

  it("shows what the script will cost before it is asked for", async () => {
    commands.episodeEstimate.mockResolvedValue({
      ...ESTIMATE,
      byCapability: {
        ...ESTIMATE.byCapability,
        Text: 12_000,
        Voice: 0,
        Image: 0,
        Video: 0,
        LipSync: 0,
      },
      total: 12_000,
    });

    renderEpisode(idea);

    const panel = await screen.findByRole("region", { name: "Coût estimé de l'épisode" });
    expect(await within(panel).findByText("Script")).toBeInTheDocument();
    expect(plainSpaces(panel.textContent ?? "")).toContain("0,01");
  });

  it("ignores the jobs of other episodes and of other steps", async () => {
    const client = createTestQueryClient();
    client.setQueryData(queryKeys.jobs(), [
      makeJob({ id: "j1", episodeId: "other", capability: "Text", state: "running" }),
      makeJob({ id: "j2", episodeId: "e1", capability: "Image", state: "running" }),
    ]);

    renderEpisode(idea, { client });

    expect(await screen.findByRole("button", { name: "Générer le script" })).toBeInTheDocument();
    expect(screen.queryByText("Génération du script en cours…")).not.toBeInTheDocument();
  });

  it("explains what the engine refuses when the script is asked again", async () => {
    const user = userEvent.setup();
    commands.scriptGenerate.mockRejectedValue(
      makeError({
        kind: "BudgetExceeded",
        i18nKey: "errors.budgetExceeded",
        params: {
          cap: 1_000_000,
          spent: 900_000,
          reserved: 0,
          estimate: 300_000,
          missing: 200_000,
        },
      }),
    );

    renderEpisode(idea);

    await user.click(await screen.findByRole("button", { name: "Générer le script" }));

    expect(await screen.findByRole("alert")).toHaveTextContent("Plafond de dépense dépassé");
  });
});

// ---------------------------------------------------------------------------- script editor

describe("ScriptEditor: the shots", () => {
  it("shows every shot as a card with its fields, in order", async () => {
    renderEpisode(makeEpisode());

    const first = await shotCard(1);
    const second = await shotCard(2);
    expect(screen.getAllByRole("article")).toHaveLength(3);
    expect(first.compareDocumentPosition(second) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();

    expect(within(first).getByLabelText("Description visuelle")).toHaveValue(
      "Mr Lonely fixe son téléphone rose.",
    );
    expect(within(first).getByLabelText("Cadrage")).toHaveValue("Medium");
    expect(within(first).getByLabelText("Décor")).toHaveValue("d1");
    expect(within(first).getByLabelText("Qui parle")).toHaveValue("c1");
    expect(within(first).getByLabelText("Texte de la réplique")).toHaveValue(HERO_LINE);
    expect(within(first).getByLabelText("Émotion")).toHaveValue("blasé");
    expect(within(first).getByLabelText("Hors champ")).not.toBeChecked();
    expect(
      within(first).getByRole("button", { name: "Mr Lonely", pressed: true }),
    ).toBeInTheDocument();
    expect(within(first).getByRole("button", { name: "Bleu", pressed: true })).toBeInTheDocument();

    // The live count and the estimated duration of what is said.
    const length = [...HERO_LINE].length;
    expect(within(first).getByText(`${length} / 400`)).toBeInTheDocument();
    const seconds = (length / 15 + 0.6).toFixed(1).replace(".", ",");
    expect(within(first).getByText(`≈ ${seconds} s`)).toBeInTheDocument();

    // A silent shot has no line and a duration of its own.
    const third = await shotCard(3);
    expect(within(third).queryByLabelText("Texte de la réplique")).not.toBeInTheDocument();
    expect(within(third).getByLabelText("Durée du plan (secondes)")).toHaveValue(3);
    expect(within(third).getByRole("button", { name: "Ajouter une réplique" })).toBeInTheDocument();
  });

  it("limits the speaker to the cast of the episode", async () => {
    const third = makeSeries().characters?.concat({ id: "c3", name: "Voisine", voice: null }) ?? [];
    commands.seriesGet.mockResolvedValue(makeSeries({ characters: third }));
    renderEpisode(makeEpisode({ cast: ["c1", "c2"] }));

    const first = await shotCard(1);

    const options = within(within(first).getByLabelText("Qui parle")).getAllByRole("option");
    expect(options.map((option) => option.textContent)).toEqual(["Mr Lonely", "Bleu"]);
  });

  it("saves an edited line once the user stops typing, with the whole script and its texts", async () => {
    const user = userEvent.setup();
    renderEpisode(makeEpisode());
    const first = await shotCard(1);
    const text = within(first).getByLabelText("Texte de la réplique");

    await user.clear(text);
    await user.type(text, "Rose, et alors ?");

    // Not at every key stroke: the save waits for a pause.
    expect(commands.scriptUpdate).not.toHaveBeenCalled();
    await waitFor(() => expect(commands.scriptUpdate).toHaveBeenCalledTimes(1), SAVE_WAIT);
    const saved = lastSave();
    expect([saved.seriesId, saved.episodeId]).toEqual(["s1", "e1"]);
    expect(saved.script.shots.map((shot) => shot.id)).toEqual(["sh1", "sh2", "sh3"]);
    expect(saved.script.shots[0]?.line?.text).toBe("Rose, et alors ?");
    expect(saved.script.shots[0]?.line?.speaker).toBe("c1");
    expect(saved.script.shots[1]).toEqual(SHOT_2);
    expect(saved.publication).toEqual(makeEpisode().publication);
    expect(saved.summary).toBe(makeEpisode().summary);
    expect(await screen.findByText("Enregistré")).toBeInTheDocument();
  });

  it("saves the edits that are still waiting when the user leaves the editor", async () => {
    const view = renderEpisode(makeEpisode());
    const first = await shotCard(1);

    fireEvent.change(within(first).getByLabelText("Émotion"), { target: { value: "las" } });
    expect(commands.scriptUpdate).not.toHaveBeenCalled();
    view.unmount();

    await waitFor(() => expect(commands.scriptUpdate).toHaveBeenCalledTimes(1));
    expect(lastSave().script.shots[0]?.line?.emotion).toBe("las");
  });

  it("recomputes the estimate after each save", async () => {
    renderEpisode(makeEpisode());
    const first = await shotCard(1);
    await waitFor(() => expect(commands.episodeEstimate).toHaveBeenCalledTimes(1));

    fireEvent.change(within(first).getByLabelText("Émotion"), { target: { value: "las" } });

    await waitFor(() => expect(commands.scriptUpdate).toHaveBeenCalledTimes(1), SAVE_WAIT);
    await waitFor(() => expect(commands.episodeEstimate.mock.calls.length).toBeGreaterThan(1));
  });

  it("shows the estimate step by step, the total and what is left under the cap", async () => {
    renderEpisode(makeEpisode());

    const panel = await screen.findByRole("region", { name: "Coût estimé de l'épisode" });
    await waitFor(() => expect(within(panel).getByText("Voix")).toBeInTheDocument());
    const row = (label: string) => within(panel).getByText(label).closest("li") as HTMLElement;
    expect(plainSpaces(row("Voix").textContent ?? "")).toContain("0,45");
    expect(plainSpaces(row("Image").textContent ?? "")).toContain("0,80");
    expect(plainSpaces(row("Vidéo").textContent ?? "")).toContain("6,00");
    expect(plainSpaces(row("Synchro labiale").textContent ?? "")).toContain("1,50");
    // Nothing to pay for a step that costs nothing.
    expect(within(panel).queryByText("Bruitage")).not.toBeInTheDocument();
    expect(
      plainSpaces(
        within(panel)
          .getByText(/Total estimé/)
          .closest("p")?.textContent ?? "",
      ),
    ).toContain("8,75");
    expect(plainSpaces(panel.textContent ?? "")).toContain("25,00");
    expect(within(panel).queryByText(/dépasse le plafond/)).not.toBeInTheDocument();
  });

  it("warns when the estimate does not fit under the cap", async () => {
    commands.episodeEstimate.mockResolvedValue({ ...ESTIMATE, total: 30_000_000 });
    renderEpisode(makeEpisode());

    expect(await screen.findByText(/dépasse le plafond/)).toBeInTheDocument();
  });

  it("saves a reordering, with the buttons that move a shot", async () => {
    const user = userEvent.setup();
    renderEpisode(makeEpisode());
    const first = await shotCard(1);

    expect(within(first).getByRole("button", { name: "Monter le plan" })).toBeDisabled();
    await user.click(within(first).getByRole("button", { name: "Descendre le plan" }));

    const cards = screen.getAllByRole("article");
    expect(within(cards[0] as HTMLElement).getByLabelText("Description visuelle")).toHaveValue(
      "Bleu penche la tête.",
    );
    await waitFor(() => expect(commands.scriptUpdate).toHaveBeenCalledTimes(1), SAVE_WAIT);
    expect(lastSave().script.shots.map((shot) => shot.id)).toEqual(["sh2", "sh1", "sh3"]);
  });

  it("offers a handle to drag a shot, with instructions for the keyboard", async () => {
    renderEpisode(makeEpisode());
    const first = await shotCard(1);

    const handle = within(first).getByRole("button", { name: "Déplacer le plan" });

    expect(handle).toHaveAttribute("aria-roledescription", "sortable");
    expect(document.body.textContent).toContain("barre d'espace");
  });

  it("adds a shot, and saves it once it has a description", async () => {
    const user = userEvent.setup();
    renderEpisode(makeEpisode());
    await shotCard(1);

    await user.click(screen.getByRole("button", { name: "Ajouter un plan" }));

    const added = await shotCard(4);
    expect(screen.getAllByRole("article")).toHaveLength(4);
    const description = within(added).getByLabelText("Description visuelle");
    expect(description).toHaveValue("");
    expect(await screen.findByText(/Complétez les champs vides/)).toBeInTheDocument();
    await user.type(description, "Un plan de plus.");
    await waitFor(() => expect(commands.scriptUpdate).toHaveBeenCalledTimes(1), SAVE_WAIT);
    const shots = lastSave().script.shots;
    expect(shots).toHaveLength(4);
    expect(shots[3]?.visualDescription).toBe("Un plan de plus.");
    expect(shots[3]?.id).toMatch(/^[0-9a-f-]{36}$/);
    expect(shots[3]?.line).toBeNull();
    expect(shots[3]?.plannedDurationS).toBe(3);
  });

  it("does not try to save a shot that is not filled in", async () => {
    const user = userEvent.setup();
    renderEpisode(makeEpisode());
    await shotCard(1);

    await user.click(screen.getByRole("button", { name: "Ajouter un plan" }));
    await shotCard(4);
    await new Promise((resolve) => setTimeout(resolve, AUTOSAVE_DELAY_MS + 300));

    expect(commands.scriptUpdate).not.toHaveBeenCalled();
  });

  it("deletes a shot", async () => {
    const user = userEvent.setup();
    renderEpisode(makeEpisode());
    const second = await shotCard(2);

    await user.click(within(second).getByRole("button", { name: "Supprimer le plan" }));

    expect(screen.getAllByRole("article")).toHaveLength(2);
    await waitFor(() => expect(commands.scriptUpdate).toHaveBeenCalledTimes(1), SAVE_WAIT);
    expect(lastSave().script.shots.map((shot) => shot.id)).toEqual(["sh1", "sh3"]);
  });

  it("puts the speaker of a line on screen, and takes a line away or gives one", async () => {
    const user = userEvent.setup();
    renderEpisode(makeEpisode());
    const third = await shotCard(3);

    await user.click(within(third).getByRole("button", { name: "Ajouter une réplique" }));
    const text = within(third).getByLabelText("Texte de la réplique");
    await user.type(text, "Allô ?");
    await user.selectOptions(within(third).getByLabelText("Qui parle"), "c2");

    // A speaker on screen is among the characters present, the first one as well as the new one.
    expect(within(third).getByRole("button", { name: "Bleu", pressed: true })).toBeInTheDocument();
    expect(
      within(third).getByRole("button", { name: "Mr Lonely", pressed: true }),
    ).toBeInTheDocument();
    await waitFor(() => expect(commands.scriptUpdate).toHaveBeenCalledTimes(1), SAVE_WAIT);
    expect(lastSave().script.shots[2]?.line).toEqual({
      speaker: "c2",
      text: "Allô ?",
      emotion: "",
      offScreen: false,
    });
    expect(lastSave().script.shots[2]?.charactersPresent).toEqual(["c1", "c2"]);

    await user.click(within(third).getByRole("button", { name: "Retirer la réplique" }));
    await waitFor(() => expect(commands.scriptUpdate).toHaveBeenCalledTimes(2), SAVE_WAIT);
    expect(lastSave().script.shots[2]?.line).toBeNull();
  });

  it("toggles the characters present, the set, the framing and the off-screen voice", async () => {
    const user = userEvent.setup();
    renderEpisode(makeEpisode());
    const second = await shotCard(2);

    await user.click(within(second).getByRole("button", { name: "Mr Lonely", pressed: false }));
    await user.selectOptions(within(second).getByLabelText("Décor"), "d2");
    await user.selectOptions(within(second).getByLabelText("Cadrage"), "Wide");
    await user.click(within(second).getByLabelText("Hors champ"));

    await waitFor(() => expect(commands.scriptUpdate).toHaveBeenCalledTimes(1), SAVE_WAIT);
    const saved = lastSave().script.shots[1] as Shot;
    expect(saved.charactersPresent).toEqual(["c2", "c1"]);
    expect(saved.setId).toBe("d2");
    expect(saved.framing).toBe("Wide");
    expect(saved.line?.offScreen).toBe(true);
  });

  it("edits the publication text and the summary", async () => {
    const user = userEvent.setup();
    renderEpisode(makeEpisode());
    await shotCard(1);

    const caption = screen.getByLabelText("Légende");
    expect(caption).toHaveValue("Quand ton téléphone rose est ton seul ami");
    expect(
      screen.getByText(`${[...(makeEpisode().publication?.caption ?? "")].length} / 2200`),
    ).toBeInTheDocument();
    fireEvent.change(caption, { target: { value: "Une autre légende" } });
    fireEvent.change(screen.getByLabelText("Résumé de l'épisode"), {
      target: { value: "Un autre résumé." },
    });
    await user.type(screen.getByLabelText("Ajouter un hashtag"), "cartoon{Enter}");
    await user.click(screen.getByRole("button", { name: "Retirer #humour" }));

    await waitFor(() => expect(commands.scriptUpdate).toHaveBeenCalledTimes(1), SAVE_WAIT);
    const saved = lastSave();
    expect(saved.publication?.caption).toBe("Une autre légende");
    expect(saved.publication?.hashtags).toEqual(["#MrLonely", "#cartoon"]);
    expect(saved.publication?.aiLabelReminder).toBe(true);
    expect(saved.summary).toBe("Un autre résumé.");
  });

  it("refuses a hashtag that is not one, and a tenth-plus-one", async () => {
    const user = userEvent.setup();
    const tags = Array.from({ length: 9 }, (_, index) => `#tag${index}`);
    renderEpisode(
      makeEpisode({ publication: { caption: "", hashtags: tags, aiLabelReminder: true } }),
    );
    await shotCard(1);
    const input = screen.getByLabelText("Ajouter un hashtag");

    await user.type(input, "pas valide!{Enter}");
    expect(screen.getByText(/lettres, des chiffres ou _/)).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /Retirer #pas/ })).not.toBeInTheDocument();

    await user.clear(input);
    await user.type(input, "dixieme{Enter}");
    expect(screen.getByRole("button", { name: "Retirer #dixieme" })).toBeInTheDocument();
    await user.type(input, "onzieme{Enter}");
    expect(screen.queryByRole("button", { name: "Retirer #onzieme" })).not.toBeInTheDocument();
    expect(screen.getByText("10 / 10")).toBeInTheDocument();
  });

  it("says why a save was refused and keeps the edits", async () => {
    commands.scriptUpdate.mockRejectedValue(
      validationError(violation("script.shots[0].line.text", "text.tooLong", { max: "400" })),
    );
    renderEpisode(makeEpisode());
    const first = await shotCard(1);

    fireEvent.change(within(first).getByLabelText("Texte de la réplique"), {
      target: { value: "x".repeat(401) },
    });

    await waitFor(() => expect(commands.scriptUpdate).toHaveBeenCalledTimes(1), SAVE_WAIT);
    expect(await screen.findByText("Échec de l'enregistrement")).toBeInTheDocument();
    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent("Plan 1");
    expect(alert).toHaveTextContent("réplique est trop longue");
    expect(within(first).getByLabelText("Texte de la réplique")).toHaveValue("x".repeat(401));
  });
});

describe("ScriptEditor: a line too long for a shot", () => {
  const FIRST = "Première phrase assez longue pour peser un peu dans la balance.";
  const SECOND = "Deuxième phrase tout aussi longue que la première à vrai dire.";
  const THIRD = "Troisième.";
  const LONG = `${FIRST} ${SECOND} ${THIRD}`;
  const longShot = makeShot("sh-long", {
    charactersPresent: ["c1"],
    line: { speaker: "c1", text: LONG, emotion: "las", offScreen: false },
    plannedDurationS: 10,
  });
  const episode = makeEpisode({ script: { shots: [longShot, SHOT_2] } });
  const warning: EpisodeDetail["scriptWarnings"] = [
    { kind: "LineTooLong", shotId: "sh-long", shotIndex: 0, estimatedDurationS: 12.4 },
  ];

  it("flags the shot and proposes to split it", async () => {
    renderEpisode(episode, { warnings: warning });

    const card = await shotCard(1);

    expect(within(card).getByText(/réplique trop longue : 12,4 s > 10 s/i)).toBeInTheDocument();
    expect(within(card).getByRole("button", { name: "Scinder" })).toBeInTheDocument();
    const other = await shotCard(2);
    expect(within(other).queryByRole("button", { name: "Scinder" })).not.toBeInTheDocument();
  });

  it("splits the line into two shots with the same speaker, at the sentence nearest the middle", async () => {
    const user = userEvent.setup();
    renderEpisode(episode, { warnings: warning });
    const card = await shotCard(1);

    await user.click(within(card).getByRole("button", { name: "Scinder" }));

    expect(screen.getAllByRole("article")).toHaveLength(3);
    const first = await shotCard(1);
    const second = await shotCard(2);
    expect(within(first).getByLabelText("Texte de la réplique")).toHaveValue(FIRST);
    expect(within(second).getByLabelText("Texte de la réplique")).toHaveValue(`${SECOND} ${THIRD}`);
    expect(within(second).getByLabelText("Qui parle")).toHaveValue("c1");
    // What the split made is not flagged again before the engine measured it.
    expect(within(first).queryByRole("button", { name: "Scinder" })).not.toBeInTheDocument();

    await waitFor(() => expect(commands.scriptUpdate).toHaveBeenCalledTimes(1), SAVE_WAIT);
    const shots = lastSave().script.shots;
    expect(shots.map((shot) => shot.line?.text)).toEqual([
      FIRST,
      `${SECOND} ${THIRD}`,
      SHOT_2.line?.text,
    ]);
    expect(shots[0]?.id).toBe("sh-long");
    expect(new Set(shots.map((shot) => shot.id)).size).toBe(3);
    expect(shots[1]?.line?.speaker).toBe("c1");
    expect(shots[1]?.line?.emotion).toBe("las");
  });
});

// ---------------------------------------------------------------- validating and unlocking

describe("ScriptEditor: validating the script", () => {
  it("asks for confirmation with the estimate, then validates", async () => {
    const user = userEvent.setup();
    const validated = makeEpisode({ stage: "ScriptValidated" });
    commands.scriptValidate.mockImplementation(async () => {
      commands.episodeGet.mockResolvedValue(detail(validated));
      return { episode: validated, nextStep: null };
    });
    renderEpisode(makeEpisode());
    await shotCard(1);

    await user.click(screen.getByRole("button", { name: "Valider le script" }));

    const dialog = await screen.findByRole("alertdialog", { name: "Valider le script ?" });
    expect(plainSpaces(dialog.textContent ?? "")).toContain("8,75");
    expect(commands.scriptValidate).not.toHaveBeenCalled();
    await user.click(within(dialog).getByRole("button", { name: "Valider" }));

    await waitFor(() => expect(commands.scriptValidate).toHaveBeenCalledWith("s1", "e1"));
    // The script is frozen: the editor gives way to the next step, the storyboard.
    expect(await screen.findByRole("region", { name: "Storyboard" })).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Valider le script" })).not.toBeInTheDocument();
    expect(screen.queryByText("Le storyboard n'a pas pu démarrer")).not.toBeInTheDocument();
  });

  it("keeps the dialog away until it is confirmed: cancelling validates nothing", async () => {
    const user = userEvent.setup();
    renderEpisode(makeEpisode());
    await shotCard(1);

    await user.click(screen.getByRole("button", { name: "Valider le script" }));
    const dialog = await screen.findByRole("alertdialog");
    await user.click(within(dialog).getByRole("button", { name: "Annuler" }));

    expect(commands.scriptValidate).not.toHaveBeenCalled();
    expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument();
  });

  it("saves the pending edits before validating", async () => {
    const user = userEvent.setup();
    const validated = makeEpisode({ stage: "ScriptValidated" });
    commands.scriptValidate.mockImplementation(async () => {
      commands.episodeGet.mockResolvedValue(detail(validated));
      return { episode: validated, nextStep: null };
    });
    renderEpisode(makeEpisode());
    const first = await shotCard(1);

    fireEvent.change(within(first).getByLabelText("Émotion"), { target: { value: "furieux" } });
    await user.click(screen.getByRole("button", { name: "Valider le script" }));
    const dialog = await screen.findByRole("alertdialog");
    await user.click(within(dialog).getByRole("button", { name: "Valider" }));

    await waitFor(() => expect(commands.scriptValidate).toHaveBeenCalled());
    expect(commands.scriptUpdate).toHaveBeenCalledTimes(1);
    expect(lastSave().script.shots[0]?.line?.emotion).toBe("furieux");
    expect(commands.scriptUpdate.mock.invocationCallOrder[0]).toBeLessThan(
      commands.scriptValidate.mock.invocationCallOrder[0] as number,
    );
  });

  it("does not validate a script that could not be saved", async () => {
    const user = userEvent.setup();
    commands.scriptUpdate.mockRejectedValue(
      validationError(violation("script.shots[0].visualDescription", "visualDescription.empty")),
    );
    renderEpisode(makeEpisode());
    const first = await shotCard(1);

    fireEvent.change(within(first).getByLabelText("Émotion"), { target: { value: "furieux" } });
    await user.click(screen.getByRole("button", { name: "Valider le script" }));
    const dialog = await screen.findByRole("alertdialog");
    await user.click(within(dialog).getByRole("button", { name: "Valider" }));

    await waitFor(() => expect(commands.scriptUpdate).toHaveBeenCalled());
    expect(commands.scriptValidate).not.toHaveBeenCalled();
    expect(await screen.findByText("Échec de l'enregistrement")).toBeInTheDocument();
  });

  it("tells why the storyboard could not start, and where to choose the missing voice", async () => {
    const user = userEvent.setup();
    const validated = makeEpisode({ stage: "ScriptValidated" });
    commands.scriptValidate.mockImplementation(async () => {
      commands.episodeGet.mockResolvedValue(detail(validated));
      return { episode: validated, nextStep: voiceMissing("Bleu") };
    });
    renderEpisode(makeEpisode());
    await shotCard(1);

    await user.click(screen.getByRole("button", { name: "Valider le script" }));
    const dialog = await screen.findByRole("alertdialog");
    await user.click(within(dialog).getByRole("button", { name: "Valider" }));

    const notice = await screen.findByRole("alert");
    expect(notice).toHaveTextContent("Le storyboard n'a pas pu démarrer");
    expect(notice).toHaveTextContent("Aucune voix n'est choisie pour : Bleu");
    expect(within(notice).getByRole("link", { name: "Choisir les voix" })).toHaveAttribute(
      "href",
      "/series/s1?tab=characters",
    );
  });

  it("shows what the engine refuses when validating", async () => {
    const user = userEvent.setup();
    commands.scriptValidate.mockRejectedValue(
      validationError(violation("script.shots", "shots.tooFew", { min: "1" })),
    );
    renderEpisode(makeEpisode());
    await shotCard(1);

    await user.click(screen.getByRole("button", { name: "Valider le script" }));
    const dialog = await screen.findByRole("alertdialog");
    await user.click(within(dialog).getByRole("button", { name: "Valider" }));

    expect(await within(dialog).findByRole("alert")).toHaveTextContent("au moins un plan");
  });
});

describe("ScriptEditor: a validated script", () => {
  const validated = makeEpisode({ stage: "ScriptValidated" });

  async function openScript(episode: Episode) {
    const user = userEvent.setup();
    renderEpisode(episode);
    const steps = await screen.findByRole("navigation", { name: "Étapes de l'épisode" });
    await user.click(within(steps).getByRole("button", { name: /Script/ }));
    await screen.findByText("Script validé");
    return user;
  }

  it("is read only: the shots are shown, nothing can be edited", async () => {
    await openScript(validated);

    expect(screen.getAllByRole("article")).toHaveLength(3);
    expect(screen.getByText(HERO_LINE)).toBeInTheDocument();
    expect(screen.getByText("Mr Lonely fixe son téléphone rose.")).toBeInTheDocument();
    expect(screen.queryByLabelText("Description visuelle")).not.toBeInTheDocument();
    expect(screen.queryByLabelText("Texte de la réplique")).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Ajouter un plan" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Valider le script" })).not.toBeInTheDocument();
    expect(screen.getByText("Quand ton téléphone rose est ton seul ami")).toBeInTheDocument();
    expect(commands.scriptUpdate).not.toHaveBeenCalled();
  });

  it("is unlocked after a warning that what was modified will need to be regenerated", async () => {
    const reopened = makeEpisode({ stage: "ScriptDraft" });
    commands.scriptUnlock.mockImplementation(async () => {
      commands.episodeGet.mockResolvedValue(detail(reopened));
      return reopened;
    });
    const user = await openScript(validated);

    await user.click(screen.getByRole("button", { name: "Déverrouiller le script" }));

    const dialog = await screen.findByRole("alertdialog", { name: "Déverrouiller le script ?" });
    expect(dialog).toHaveTextContent(/à régénérer/);
    expect(dialog).toHaveTextContent(/rien n'est régénéré automatiquement/i);
    expect(commands.scriptUnlock).not.toHaveBeenCalled();
    await user.click(within(dialog).getByRole("button", { name: "Déverrouiller" }));

    await waitFor(() => expect(commands.scriptUnlock).toHaveBeenCalledWith("s1", "e1"));
    // The editor is back.
    expect(await screen.findAllByLabelText("Texte de la réplique")).toHaveLength(2);
  });

  it("shows the elements flagged to regenerate", async () => {
    const stale = makeEpisode({
      stage: "ScriptValidated",
      script: {
        shots: [
          { ...SHOT_1, stale: { voice: true, keyframe: false, video: false, lipsync: true } },
          SHOT_2,
        ],
      },
    });

    await openScript(stale);

    const first = await shotCard(1);
    expect(within(first).getByText("À régénérer : voix, synchro labiale")).toBeInTheDocument();
    const second = await shotCard(2);
    expect(within(second).queryByText(/À régénérer/)).not.toBeInTheDocument();
  });

  it("shows what the engine refuses when unlocking", async () => {
    commands.scriptUnlock.mockRejectedValue(
      makeError({ kind: "StageLocked", i18nKey: "errors.stageLocked" }),
    );
    const user = await openScript(validated);

    await user.click(screen.getByRole("button", { name: "Déverrouiller le script" }));
    const dialog = await screen.findByRole("alertdialog");
    await user.click(within(dialog).getByRole("button", { name: "Déverrouiller" }));

    expect(await within(dialog).findByRole("alert")).toHaveTextContent(
      "pas possible à cette étape",
    );
  });
});

describe("English", () => {
  it("speaks English when the interface does", async () => {
    await i18n.changeLanguage("en");
    renderEpisode(makeEpisode());

    expect(await screen.findByRole("button", { name: "Validate the script" })).toBeInTheDocument();
    expect(screen.getByRole("navigation", { name: "Episode steps" })).toBeInTheDocument();
    const first = await screen.findByRole("article", { name: "Shot 1" });
    expect(within(first).getByLabelText("Visual description")).toBeInTheDocument();
  });
});
