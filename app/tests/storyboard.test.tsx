import { QueryClientProvider } from "@tanstack/react-query";
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { createMemoryRouter, MemoryRouter, RouterProvider } from "react-router";
import type {
  AppError,
  Character,
  Episode,
  EpisodeDetail,
  EpisodeEstimate,
  JobDto,
  ModelSpec,
  Series,
  Shot,
  Take,
  TakeKind,
} from "@/bindings";
import { TooltipProvider } from "@/components/ui/tooltip";
import { createTestQueryClient, makeError, makeJob, plainSpaces } from "./helpers";

const mocks = vi.hoisted(() => ({
  commands: {
    mediaBaseUrl: vi.fn(),
    seriesGet: vi.fn(),
    seriesFolder: vi.fn(),
    episodeFolder: vi.fn(),
    episodeGet: vi.fn(),
    episodeEstimate: vi.fn(),
    jobsList: vi.fn(),
    jobCancel: vi.fn(),
    jobResolveAmbiguous: vi.fn(),
    storyboardGenerate: vi.fn(),
    storyboardEstimate: vi.fn(),
    storyboardValidate: vi.fn(),
    elementEstimate: vi.fn(),
    elementRegenerate: vi.fn(),
    takeSelect: vi.fn(),
    takeImport: vi.fn(),
    budgetRaise: vi.fn(),
    catalogList: vi.fn(),
  },
  open: vi.fn(),
}));
vi.mock("@/bindings", () => ({ commands: mocks.commands }));
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: mocks.open }));

import { AudioPlayer } from "@/components/AudioPlayer";
import { JobsDrawer } from "@/components/JobsDrawer";
import { EpisodePage } from "@/features/episode/EpisodePage";
import { StoryboardView } from "@/features/episode/StoryboardView";
import { elementJob, storyboardProgress, takeCost, takesOf } from "@/features/episode/storyboard";
import i18n from "@/i18n";
import en from "@/i18n/en.json";
import fr from "@/i18n/fr.json";
import { handleJobUpdated, useBudgetStore } from "@/lib/events";
import { errorMessage } from "@/lib/ipc";

const commands = mocks.commands;

// ------------------------------------------------------------------------------------ fixtures

const BASE = "http://127.0.0.1:5123/tok/";
const EPISODE_FOLDER = "series/mr-lonely-0193b2c4/episodes/le-telephone-rose-0193b2c4";
const URL_OF = (file: string) => `http://127.0.0.1:5123/tok/${EPISODE_FOLDER}/${file}`;

const HERO: Character = {
  id: "c1",
  name: "Mr Lonely",
  description: "Quinquagénaire blasé.",
  referenceImages: [],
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
  referenceImages: [],
  voice: {
    provider: "elevenlabs",
    voiceId: "v2",
    voiceName: "Sarah",
    origin: { kind: "Library" },
  },
};

function makeSeries(characters: Character[] = [HERO, BLEU]): Series {
  return {
    schemaVersion: 1,
    id: "s1",
    name: "Mr Lonely Comedy",
    language: "fr-FR",
    style: { prompt: "Dessin animé 2D.", images: [] },
    bible: "",
    defaultBudgetCap: null,
    characters,
    sets: [],
    branding: null,
    backgroundMusic: [],
    createdAt: "2026-11-25T10:00:00Z",
    updatedAt: "2026-11-26T09:30:00Z",
  };
}

const EXTENSIONS: Record<string, string> = {
  Voice: "mp3",
  Keyframe: "png",
  Video: "mp4",
  LipSync: "mp4",
};

function makeTake(shotId: string, kind: TakeKind, id: string, overrides: Partial<Take> = {}): Take {
  return {
    id,
    kind,
    file: `takes/${shotId}/${kind.toLowerCase()}-${id}.${EXTENSIONS[kind] ?? "bin"}`,
    origin: { kind: "Generated", jobId: `job-${id}` },
    model: { provider: "fal", model: "some-model" },
    cost: { estimated: 150_000, actual: 140_000 },
    media: kind === "Voice" ? { durationS: 2.4 } : {},
    createdAt: "2026-11-26T09:40:00Z",
    ...overrides,
  };
}

/** A shot with the takes given by kind (`{ Keyframe: [take, take] }`); the first of each is active. */
function makeShot(
  id: string,
  overrides: Partial<Shot> = {},
  takes: Partial<Record<TakeKind, Take[]>> = {},
): Shot {
  const lists = {
    voice: takes.Voice ?? [],
    keyframe: takes.Keyframe ?? [],
    video: takes.Video ?? [],
    lipsync: takes.LipSync ?? [],
  };
  return {
    id,
    visualDescription: `Description du plan ${id}.`,
    framing: "Medium",
    cameraMotion: null,
    setId: null,
    charactersPresent: ["c1"],
    line: null,
    plannedDurationS: 3,
    takes: lists,
    active: {
      voice: lists.voice[0]?.id ?? null,
      keyframe: lists.keyframe[0]?.id ?? null,
      video: lists.video[0]?.id ?? null,
      lipsync: lists.lipsync[0]?.id ?? null,
    },
    stale: {},
    ...overrides,
  };
}

const LINE_1 = "Quoi ? Vous n'avez jamais vu un homme assumer le rose ?";
const LINE_2 = "Il est surtout en train d'assumer le fauteuil orange.";

const SHOT_1 = makeShot(
  "sh1",
  {
    visualDescription: "Mr Lonely fixe son téléphone rose.",
    line: { speaker: "c1", text: LINE_1, emotion: "blasé", offScreen: false },
    plannedDurationS: 3,
  },
  {
    Keyframe: [makeTake("sh1", "Keyframe", "k1"), makeTake("sh1", "Keyframe", "k2")],
    Voice: [makeTake("sh1", "Voice", "v1")],
  },
);
/** The second shot has its key image but its voice is not there yet. */
const SHOT_2 = makeShot(
  "sh2",
  {
    visualDescription: "Bleu penche la tête.",
    charactersPresent: ["c2"],
    line: { speaker: "c2", text: LINE_2, emotion: "sarcastique", offScreen: false },
  },
  { Keyframe: [makeTake("sh2", "Keyframe", "k3")] },
);
const SHOT_3 = makeShot(
  "sh3",
  { visualDescription: "Le téléphone vibre seul.", charactersPresent: [], line: null },
  { Keyframe: [makeTake("sh3", "Keyframe", "k4", { origin: { kind: "Imported" } })] },
);

/** The same storyboard with every element in place. */
const SHOT_2_COMPLETE = makeShot(
  "sh2",
  {
    visualDescription: SHOT_2.visualDescription,
    charactersPresent: SHOT_2.charactersPresent,
    line: SHOT_2.line,
  },
  {
    Keyframe: [makeTake("sh2", "Keyframe", "k3")],
    Voice: [makeTake("sh2", "Voice", "v2", { origin: { kind: "CacheHit", fromFingerprint: "f" } })],
  },
);

function makeEpisode(overrides: Partial<Episode> = {}): Episode {
  return {
    schemaVersion: 1,
    id: "e1",
    seriesId: "s1",
    title: "Le téléphone rose",
    idea: "Mr Lonely découvre que son téléphone rose attire tous les regards.",
    tone: "comique absurde",
    summary: "",
    targetDuration: { minS: 60, maxS: 90 },
    cast: ["c1", "c2"],
    stage: "ScriptValidated",
    budgetCap: 25_000_000,
    stageModels: {},
    script: { shots: [SHOT_1, SHOT_2, SHOT_3] },
    publication: { caption: "", hashtags: [], aiLabelReminder: true },
    createdAt: "2026-11-26T09:00:00Z",
    updatedAt: "2026-11-26T09:30:00Z",
    ...overrides,
  };
}

/** A storyboard where nothing is missing. */
function completeEpisode(overrides: Partial<Episode> = {}): Episode {
  return makeEpisode({ script: { shots: [SHOT_1, SHOT_2_COMPLETE, SHOT_3] }, ...overrides });
}

function detail(episode: Episode): EpisodeDetail {
  return { episode, scriptWarnings: [] };
}

const ESTIMATE: EpisodeEstimate = {
  byCapability: {
    Text: 0,
    Voice: 0,
    Image: 0,
    Video: 6_000_000,
    LipSync: 1_500_000,
    Music: 0,
    Sfx: 0,
  },
  total: 7_500_000,
  spent: 300_000,
  reserved: 0,
  cap: 25_000_000,
};

function model(
  provider: string,
  modelId: string,
  capability: ModelSpec["capability"],
  name: string,
) {
  return {
    provider,
    modelId,
    capability,
    displayName: name,
    pricing: { kind: "PerImage", usdMicrosPerImage: 150_000 },
  } as unknown as ModelSpec;
}
const IMAGE_A = model("fal", "fal-ai/model-a", "Image", "Modèle A");
const IMAGE_B = model("fal", "fal-ai/model-b", "Image", "Modèle B");
const VOICE_A = model("elevenlabs", "eleven-a", "Voice", "Voix A");
const VOICE_OTHER = model("other", "other-voice", "Voice", "Voix d'ailleurs");
/** The local voice models: Voxtral forbids commercial use, Ming does not. */
const VOICE_VOXTRAL = {
  ...model("voix", "voxtral", "Voice", "Voxtral local"),
  license: { name: "CC BY-NC 4.0", commercialUse: false },
} as ModelSpec;
const VOICE_MING = {
  ...model("voix", "ming", "Voice", "Ming local"),
  license: { name: "MIT", commercialUse: true },
} as ModelSpec;

function error(
  i18nKey: string,
  params: AppError["params"] = {},
  kind: AppError["kind"] = "Validation",
) {
  return makeError({ kind, i18nKey, params });
}

// ----------------------------------------------------------------------------------- rendering

function renderView(
  episode: Episode,
  options: { onValidated?: (validation: unknown) => void; characters?: Character[] } = {},
) {
  const client = createTestQueryClient();
  const view = render(
    <QueryClientProvider client={client}>
      <TooltipProvider>
        <MemoryRouter>
          <StoryboardView
            series={makeSeries(options.characters)}
            episode={episode}
            onValidated={options.onValidated}
          />
        </MemoryRouter>
      </TooltipProvider>
    </QueryClientProvider>,
  );
  return { client, ...view };
}

function renderEpisodePage(episode: Episode) {
  commands.episodeGet.mockResolvedValue(detail(episode));
  const client = createTestQueryClient();
  const router = createMemoryRouter(
    [{ path: "/series/:seriesId/episodes/:episodeId", element: <EpisodePage /> }],
    { initialEntries: ["/series/s1/episodes/e1"] },
  );
  const view = render(
    <QueryClientProvider client={client}>
      <TooltipProvider>
        <RouterProvider router={router} />
      </TooltipProvider>
    </QueryClientProvider>,
  );
  return { client, ...view };
}

async function shotCard(number: number) {
  return screen.findByRole("article", { name: `Plan ${number}` });
}

/** The badge that says what the regeneration will cost (the button repeats the amount). */
function estimateBadge(dialog: HTMLElement) {
  return within(dialog).findByTitle("Coût estimé");
}

function region(card: HTMLElement, name: string) {
  return within(card).getByRole("region", { name });
}

let jobs: JobDto[] = [];

beforeAll(() => {
  Element.prototype.hasPointerCapture ??= () => false;
  Element.prototype.setPointerCapture ??= () => undefined;
  Element.prototype.releasePointerCapture ??= () => undefined;
  Element.prototype.scrollIntoView ??= () => undefined;
});

beforeEach(() => {
  for (const command of Object.values(commands)) command.mockReset();
  mocks.open.mockReset();
  useBudgetStore.getState().reset();
  jobs = [];
  commands.mediaBaseUrl.mockResolvedValue(BASE);
  commands.seriesGet.mockResolvedValue(makeSeries());
  commands.episodeFolder.mockResolvedValue(EPISODE_FOLDER);
  commands.episodeEstimate.mockResolvedValue(ESTIMATE);
  commands.jobsList.mockImplementation(async () => jobs);
  commands.catalogList.mockResolvedValue([]);
});

// ------------------------------------------------------------------------------ the pure parts

describe("the storyboard, as numbers", () => {
  it("counts the voices and the key images that are there and current", () => {
    const stale = makeShot(
      "x",
      {
        line: { speaker: "c1", text: "a", emotion: "", offScreen: false },
        stale: { keyframe: true },
      },
      { Voice: [makeTake("x", "Voice", "vx")], Keyframe: [makeTake("x", "Keyframe", "kx")] },
    );

    const progress = storyboardProgress([SHOT_1, SHOT_2, SHOT_3, stale]);

    expect(progress.voices).toEqual({ done: 2, total: 3 });
    expect(progress.keyframes).toEqual({ done: 3, total: 4 });
    expect(progress.complete).toBe(false);
    expect(storyboardProgress([SHOT_1, SHOT_2_COMPLETE, SHOT_3]).complete).toBe(true);
    expect(storyboardProgress([]).complete).toBe(false);
  });

  it("lets the user's own clip stand in for the key image", () => {
    const ownClip = makeShot(
      "c",
      {},
      { Video: [makeTake("c", "Video", "vc", { origin: { kind: "Imported" } })] },
    );

    expect(storyboardProgress([ownClip]).keyframes).toEqual({ done: 1, total: 1 });
    expect(storyboardProgress([makeShot("d")]).keyframes).toEqual({ done: 0, total: 1 });
  });

  it("tells a take that costs nothing from one that was paid", () => {
    const paid = makeTake("a", "Keyframe", "p");
    const estimated = makeTake("a", "Keyframe", "e", { cost: { estimated: 90_000 } });
    const imported = makeTake("a", "Keyframe", "i", { origin: { kind: "Imported" } });
    const cached = makeTake("a", "Voice", "c", {
      origin: { kind: "CacheHit", fromFingerprint: "f" },
    });

    expect(takeCost(paid)).toEqual({ micros: 140_000, kind: "actual" });
    expect(takeCost(estimated)).toEqual({ micros: 90_000, kind: "estimated" });
    expect(takeCost(imported)).toEqual({ free: "Imported" });
    expect(takeCost(cached)).toEqual({ free: "CacheHit" });
    expect(takesOf(SHOT_1, "Keyframe").map((take) => take.id)).toEqual(["k1", "k2"]);
  });

  it("shows a job that is going or that failed after the take in use, not a finished one", () => {
    const base = { shotId: "sh1", capability: "Image" as const };
    const running = makeJob({
      ...base,
      id: "run",
      state: "running",
      updatedAt: "2026-11-26T10:00:00Z",
    });
    const failedLate = makeJob({
      ...base,
      id: "late",
      state: "failed",
      updatedAt: "2026-11-26T10:30:00Z",
    });
    const failedEarly = makeJob({
      ...base,
      id: "early",
      state: "failed",
      updatedAt: "2026-11-26T09:00:00Z",
    });
    const done = makeJob({ ...base, id: "done", state: "succeeded" });
    const voice = makeJob({ shotId: "sh1", capability: "Voice", id: "voice", state: "running" });

    expect(elementJob([done, voice], SHOT_1, "Keyframe")).toBeUndefined();
    expect(elementJob([failedLate, running], SHOT_1, "Keyframe")?.id).toBe("run");
    // The take in use (09:40) is newer than the failure at 09:00: that failure is history.
    expect(elementJob([failedEarly], SHOT_1, "Keyframe")).toBeUndefined();
    expect(elementJob([failedLate], SHOT_1, "Keyframe")?.id).toBe("late");
    expect(elementJob([voice], SHOT_1, "Voice")?.id).toBe("voice");
  });
});

// ------------------------------------------------------------------------------- the grid

describe("StoryboardView: the shots", () => {
  it("shows a card per shot with its key image, its line, its speaker and its voice", async () => {
    renderView(makeEpisode());

    const first = await shotCard(1);
    const image = await within(first).findByAltText("Image clé du plan 1");
    expect(image).toHaveAttribute("src", URL_OF("takes/sh1/keyframe-k1.png"));
    expect(within(first).getByText("Mr Lonely")).toBeInTheDocument();
    expect(within(first).getByText(LINE_1)).toBeInTheDocument();
    await waitFor(() =>
      expect(first.querySelector("audio")).toHaveAttribute("src", URL_OF("takes/sh1/voice-v1.mp3")),
    );
    expect(within(first).getByRole("button", { name: "Écouter la voix" })).toBeInTheDocument();
    // The cost of each take, as it was paid.
    expect(plainSpaces(region(first, "Image clé").textContent ?? "")).toContain("0,14");
    expect(plainSpaces(region(first, "Voix").textContent ?? "")).toContain("0,14");

    // Shot 2 has no voice yet; shot 3 has no line at all and an image of the user's.
    const second = await shotCard(2);
    expect(within(second).getByText("Bleu")).toBeInTheDocument();
    expect(within(second).getByText("Pas encore de voix")).toBeInTheDocument();
    expect(second.querySelector("audio")).toBeNull();
    const third = await shotCard(3);
    expect(within(third).getByText("Plan sans réplique")).toBeInTheDocument();
    expect(within(region(third, "Image clé")).getByText(/Importée/)).toBeInTheDocument();
  });

  it("shows how far the voices and the key images are", async () => {
    renderView(makeEpisode());

    const progress = await screen.findByRole("group", { name: "Avancement du storyboard" });
    expect(progress).toHaveTextContent("Voix : 1/2");
    expect(progress).toHaveTextContent("Images clés : 3/3");
  });

  it("flags what is out of date", async () => {
    const stale = makeEpisode({
      script: {
        shots: [{ ...SHOT_1, stale: { keyframe: true, lipsync: true } }, SHOT_2, SHOT_3],
      },
    });
    renderView(stale);

    const first = await shotCard(1);
    expect(within(region(first, "Image clé")).getByText("À régénérer")).toBeInTheDocument();
    expect(within(first).getByText("À régénérer : synchro labiale")).toBeInTheDocument();
    expect(within(region(first, "Voix")).queryByText("À régénérer")).not.toBeInTheDocument();
  });

  it("follows the jobs of each element as the events come in", async () => {
    jobs = [makeJob({ id: "j-img", shotId: "sh2", capability: "Voice", state: "queued" })];
    const { client } = renderView(makeEpisode());
    const second = await shotCard(2);

    expect(await within(region(second, "Voix")).findByText("En attente")).toBeInTheDocument();
    expect(within(await shotCard(1)).queryByText("En attente")).not.toBeInTheDocument();

    jobs = [{ ...jobs[0], state: "running", updatedAt: "2026-11-26T10:05:00Z" } as JobDto];
    await act(async () => handleJobUpdated(client, jobs[0] as JobDto));
    expect(await within(region(second, "Voix")).findByText("En cours")).toBeInTheDocument();

    jobs = [
      {
        ...jobs[0],
        state: "failed",
        errorKind: "content_rejected",
        updatedAt: "2026-11-26T10:06:00Z",
      } as JobDto,
    ];
    await act(async () => handleJobUpdated(client, jobs[0] as JobDto));
    expect(await within(region(second, "Voix")).findByText("Échoué")).toBeInTheDocument();
    expect(within(region(second, "Voix")).getByText(/refusé le contenu/)).toBeInTheDocument();

    jobs = [
      {
        ...jobs[0],
        state: "needs_attention",
        errorKind: "ambiguous",
        updatedAt: "2026-11-26T10:07:00Z",
      } as JobDto,
    ];
    await act(async () => handleJobUpdated(client, jobs[0] as JobDto));
    expect(await within(region(second, "Voix")).findByText("À vérifier")).toBeInTheDocument();
    expect(within(region(second, "Voix")).getByText(/Résultat incertain/)).toBeInTheDocument();
  });
});

// ------------------------------------------------------------------------- starting it

describe("StoryboardView: generating", () => {
  it("starts the storyboard for what is missing", async () => {
    const user = userEvent.setup();
    commands.storyboardGenerate.mockResolvedValue(["job-1"]);
    renderView(makeEpisode());

    await user.click(await screen.findByRole("button", { name: "Relancer le storyboard" }));

    await waitFor(() => expect(commands.storyboardGenerate).toHaveBeenCalledWith("s1", "e1"));
  });

  it("offers nothing to start when everything is there", async () => {
    renderView(completeEpisode());

    expect(await screen.findByRole("button", { name: "Relancer le storyboard" })).toBeDisabled();
  });

  it("says « lancer » while nothing was made yet", async () => {
    const empty = makeEpisode({
      script: { shots: [makeShot("a", { line: SHOT_1.line }), makeShot("b")] },
    });
    renderView(empty);

    expect(await screen.findByRole("button", { name: "Lancer le storyboard" })).toBeEnabled();
  });

  it("says which voice is missing and where to choose it", async () => {
    const user = userEvent.setup();
    commands.storyboardGenerate.mockRejectedValue(
      error("errors.storyboard.voiceMissing", { characters: ["Bleu"] }),
    );
    renderView(makeEpisode());

    await user.click(await screen.findByRole("button", { name: "Relancer le storyboard" }));

    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent("Aucune voix n'est choisie pour : Bleu");
    expect(within(alert).getByRole("link", { name: "Choisir les voix" })).toHaveAttribute(
      "href",
      "/series/s1?tab=characters",
    );
  });
});

// ----------------------------------------------------------------------- regenerating

describe("RegenerateDialog", () => {
  it("shows the estimate before it asks, then asks for the new take with what was typed", async () => {
    const user = userEvent.setup();
    commands.catalogList.mockResolvedValue([IMAGE_A, IMAGE_B]);
    commands.elementEstimate.mockImplementation(async (...args: unknown[]) =>
      args[5] ? 300_000 : 150_000,
    );
    commands.elementRegenerate.mockResolvedValue({
      jobId: "job-new",
      estimate: 300_000,
      cacheHitTake: null,
    });
    renderView(makeEpisode());
    const card = await shotCard(1);

    await user.click(within(region(card, "Image clé")).getByRole("button", { name: "Régénérer" }));

    const dialog = await screen.findByRole("dialog", { name: "Régénérer l'image clé" });
    expect(await estimateBadge(dialog)).toHaveTextContent(/0,15/);
    expect(commands.elementEstimate).toHaveBeenCalledWith(
      "s1",
      "e1",
      "sh1",
      "Keyframe",
      null,
      null,
    );
    expect(commands.catalogList).toHaveBeenCalledWith("Image");
    expect(commands.elementRegenerate).not.toHaveBeenCalled();

    await user.type(within(dialog).getByLabelText(/Consigne/), "Plus de rose");
    await user.selectOptions(within(dialog).getByLabelText("Modèle"), "Modèle B");
    await waitFor(() => expect(within(dialog).getByTitle("Coût estimé")).toHaveTextContent(/0,30/));
    expect(commands.elementEstimate).toHaveBeenLastCalledWith("s1", "e1", "sh1", "Keyframe", null, {
      provider: "fal",
      model: "fal-ai/model-b",
    });
    expect(commands.elementRegenerate).not.toHaveBeenCalled();

    await user.click(within(dialog).getByRole("button", { name: /Régénérer \(/ }));

    await waitFor(() =>
      expect(commands.elementRegenerate).toHaveBeenCalledWith(
        "s1",
        "e1",
        "sh1",
        "Keyframe",
        "Plus de rose",
        { provider: "fal", model: "fal-ai/model-b" },
      ),
    );
    expect(await within(dialog).findByText(/Régénération lancée/)).toBeInTheDocument();
  });

  it("sends nothing when the fields are left alone", async () => {
    const user = userEvent.setup();
    commands.elementEstimate.mockResolvedValue(150_000);
    commands.elementRegenerate.mockResolvedValue({
      jobId: "j",
      estimate: 150_000,
      cacheHitTake: null,
    });
    renderView(makeEpisode());
    const card = await shotCard(1);

    await user.click(within(region(card, "Image clé")).getByRole("button", { name: "Régénérer" }));
    const dialog = await screen.findByRole("dialog", { name: "Régénérer l'image clé" });
    await estimateBadge(dialog);
    await user.click(within(dialog).getByRole("button", { name: /Régénérer \(/ }));

    await waitFor(() =>
      expect(commands.elementRegenerate).toHaveBeenCalledWith(
        "s1",
        "e1",
        "sh1",
        "Keyframe",
        null,
        null,
      ),
    );
  });

  it("does not let it start before the estimate is known", async () => {
    const user = userEvent.setup();
    commands.elementEstimate.mockRejectedValue(
      error("errors.modelUnknown", { provider: "x", model: "y" }),
    );
    renderView(makeEpisode());
    const card = await shotCard(1);

    await user.click(within(region(card, "Image clé")).getByRole("button", { name: "Régénérer" }));

    const dialog = await screen.findByRole("dialog", { name: "Régénérer l'image clé" });
    expect(await within(dialog).findByRole("alert")).toHaveTextContent(
      "n'est pas dans le catalogue",
    );
    expect(within(dialog).getByRole("button", { name: /Régénérer \(/ })).toBeDisabled();
  });

  it("says when the cache served it, for free", async () => {
    const user = userEvent.setup();
    commands.elementEstimate.mockResolvedValue(20_000);
    commands.elementRegenerate.mockResolvedValue({
      jobId: null,
      estimate: 20_000,
      cacheHitTake: makeTake("sh1", "Voice", "v9", {
        origin: { kind: "CacheHit", fromFingerprint: "f" },
      }),
    });
    renderView(makeEpisode());
    const card = await shotCard(1);

    await user.click(within(region(card, "Voix")).getByRole("button", { name: "Régénérer" }));
    const dialog = await screen.findByRole("dialog", { name: "Régénérer la voix" });
    await estimateBadge(dialog);
    await user.click(within(dialog).getByRole("button", { name: /Régénérer \(/ }));

    expect(await within(dialog).findByText(/servi depuis le cache, gratuit/i)).toBeInTheDocument();
  });

  it("prices the voice from the text typed, and offers only models of the service of the voice", async () => {
    const user = userEvent.setup();
    commands.catalogList.mockResolvedValue([VOICE_A, VOICE_OTHER]);
    commands.elementEstimate.mockResolvedValue(10_000);
    renderView(makeEpisode());
    const card = await shotCard(1);

    await user.click(within(region(card, "Voix")).getByRole("button", { name: "Régénérer" }));
    const dialog = await screen.findByRole("dialog", { name: "Régénérer la voix" });

    expect(commands.catalogList).toHaveBeenCalledWith("Voice");
    const select = within(dialog).getByLabelText("Modèle");
    await waitFor(() =>
      expect(within(select).getByRole("option", { name: "Voix A" })).toBeInTheDocument(),
    );
    expect(
      within(select).queryByRole("option", { name: "Voix d'ailleurs" }),
    ).not.toBeInTheDocument();
    await user.type(within(dialog).getByLabelText(/Texte à dire/), "Un autre texte");
    await waitFor(() =>
      expect(commands.elementEstimate).toHaveBeenLastCalledWith(
        "s1",
        "e1",
        "sh1",
        "Voice",
        "Un autre texte",
        null,
      ),
    );
  });

  describe("with the voice of the local service", () => {
    /** Mr Lonely speaks with a voice bound to `modelId` of the local service. */
    function localHero(modelId: string): Character {
      return {
        ...HERO,
        voice: {
          provider: "voix",
          voiceId: `${modelId}:voice`,
          voiceName: "Voix locale",
          origin: { kind: "Library" },
          model: modelId,
        },
      };
    }

    async function openVoiceDialog(modelId: string) {
      const user = userEvent.setup();
      commands.catalogList.mockResolvedValue([VOICE_VOXTRAL, VOICE_MING, VOICE_A]);
      commands.elementEstimate.mockResolvedValue(0);
      renderView(makeEpisode(), { characters: [localHero(modelId), BLEU] });
      const card = await shotCard(1);
      await user.click(within(region(card, "Voix")).getByRole("button", { name: "Régénérer" }));
      const dialog = await screen.findByRole("dialog", { name: "Régénérer la voix" });
      await estimateBadge(dialog);
      return { user, dialog };
    }

    it("offers only the model the voice is bound to, flagged when it forbids commercial use", async () => {
      const { dialog } = await openVoiceDialog("voxtral");

      const select = within(dialog).getByLabelText("Modèle");
      await waitFor(() =>
        expect(
          within(select).getByRole("option", { name: "Voxtral local · Usage non commercial" }),
        ).toBeInTheDocument(),
      );
      // Ming and another service cannot say this voice: the engine would refuse them.
      expect(within(select).queryByRole("option", { name: /Ming local/ })).not.toBeInTheDocument();
      expect(within(select).queryByRole("option", { name: "Voix A" })).not.toBeInTheDocument();
      // The badge is there even before the user touches the choice: the default is that model.
      const badge = within(dialog).getByText("Usage non commercial", { selector: "span" });
      expect(badge).toHaveAttribute("title", expect.stringContaining("CC BY-NC 4.0"));
    });

    it("shows no badge for a model that may be used commercially", async () => {
      const { dialog } = await openVoiceDialog("ming");

      const select = within(dialog).getByLabelText("Modèle");
      await waitFor(() =>
        expect(within(select).getByRole("option", { name: "Ming local" })).toBeInTheDocument(),
      );
      expect(within(select).queryByRole("option", { name: /Voxtral/ })).not.toBeInTheDocument();
      expect(within(dialog).queryByText("Usage non commercial")).not.toBeInTheDocument();
    });
  });

  it("shows what the engine refuses", async () => {
    const user = userEvent.setup();
    commands.elementEstimate.mockResolvedValue(150_000);
    commands.elementRegenerate.mockRejectedValue(
      error("errors.regenerate.inProgress", {}, "Conflict"),
    );
    renderView(makeEpisode());
    const card = await shotCard(1);

    await user.click(within(region(card, "Image clé")).getByRole("button", { name: "Régénérer" }));
    const dialog = await screen.findByRole("dialog", { name: "Régénérer l'image clé" });
    await estimateBadge(dialog);
    await user.click(within(dialog).getByRole("button", { name: /Régénérer \(/ }));

    expect(await within(dialog).findByRole("alert")).toHaveTextContent(
      "déjà en cours de génération",
    );
  });
});

// --------------------------------------------------------------------------- importing

describe("importing one's own media", () => {
  it("copies the picked image in as the key image, for free", async () => {
    const user = userEvent.setup();
    mocks.open.mockResolvedValue("/home/me/ma-photo.png");
    commands.takeImport.mockResolvedValue(makeEpisode());
    renderView(makeEpisode());
    const card = await shotCard(1);

    await user.click(
      within(region(card, "Image clé")).getByRole("button", { name: "Importer mon image" }),
    );

    await waitFor(() =>
      expect(commands.takeImport).toHaveBeenCalledWith(
        "s1",
        "e1",
        "sh1",
        "Keyframe",
        "/home/me/ma-photo.png",
      ),
    );
    expect(mocks.open).toHaveBeenCalledWith(
      expect.objectContaining({
        multiple: false,
        filters: [expect.objectContaining({ extensions: ["png", "jpg", "jpeg", "webp"] })],
      }),
    );
  });

  it("copies the picked clip in, which stands in for the video step", async () => {
    const user = userEvent.setup();
    mocks.open.mockResolvedValue("/home/me/mon-clip.mp4");
    commands.takeImport.mockResolvedValue(makeEpisode());
    renderView(makeEpisode());
    const card = await shotCard(2);

    await user.click(within(card).getByRole("button", { name: "Importer mon clip" }));

    await waitFor(() =>
      expect(commands.takeImport).toHaveBeenCalledWith(
        "s1",
        "e1",
        "sh2",
        "Video",
        "/home/me/mon-clip.mp4",
      ),
    );
    expect(mocks.open).toHaveBeenCalledWith(
      expect.objectContaining({
        filters: [expect.objectContaining({ extensions: ["mp4", "mov", "webm"] })],
      }),
    );
  });

  it("does nothing when the dialog is cancelled, and shows what the engine refuses", async () => {
    const user = userEvent.setup();
    renderView(makeEpisode());
    const card = await shotCard(1);
    const button = () =>
      within(region(card, "Image clé")).getByRole("button", { name: "Importer mon image" });

    mocks.open.mockResolvedValue(null);
    await user.click(button());
    await waitFor(() => expect(mocks.open).toHaveBeenCalled());
    expect(commands.takeImport).not.toHaveBeenCalled();

    mocks.open.mockResolvedValue("/home/me/notes.png");
    commands.takeImport.mockRejectedValue(
      error("errors.takeImport.unreadable", { reason: "it has no picture" }),
    );
    await user.click(button());
    expect(await within(card).findByRole("alert")).toHaveTextContent("ne peut pas servir");
  });

  it("says that the clip of the user replaces the video of the shot", async () => {
    const withClip = makeEpisode({
      script: {
        shots: [
          {
            ...SHOT_1,
            takes: {
              ...SHOT_1.takes,
              video: [makeTake("sh1", "Video", "c1", { origin: { kind: "Imported" } })],
            },
            active: { ...SHOT_1.active, video: "c1" },
          },
          SHOT_2,
          SHOT_3,
        ],
      },
    });
    renderView(withClip);

    const card = await shotCard(1);
    expect(within(card).getByText(/votre clip remplace l'étape vidéo/i)).toBeInTheDocument();
  });
});

// ---------------------------------------------------------------------- the takes

describe("TakeCarousel", () => {
  it("browses the takes of an element and chooses one", async () => {
    const user = userEvent.setup();
    commands.takeSelect.mockResolvedValue(makeEpisode());
    renderView(makeEpisode());
    const card = await shotCard(1);

    // Only an element with several takes can be browsed.
    expect(
      within(region(card, "Voix")).queryByRole("button", { name: /Prises/ }),
    ).not.toBeInTheDocument();
    await user.click(within(region(card, "Image clé")).getByRole("button", { name: "Prises (2)" }));

    const dialog = await screen.findByRole("dialog", { name: "Prises de l'image clé du plan 1" });
    expect(within(dialog).getByText("Prise 1 sur 2")).toBeInTheDocument();
    expect(within(dialog).getByText("Prise utilisée")).toBeInTheDocument();
    expect(
      within(dialog).queryByRole("button", { name: "Utiliser cette prise" }),
    ).not.toBeInTheDocument();
    expect(within(dialog).getByAltText("Image clé, prise 1")).toHaveAttribute(
      "src",
      URL_OF("takes/sh1/keyframe-k1.png"),
    );

    await user.click(within(dialog).getByRole("button", { name: "Prise suivante" }));

    expect(within(dialog).getByText("Prise 2 sur 2")).toBeInTheDocument();
    expect(within(dialog).getByAltText("Image clé, prise 2")).toHaveAttribute(
      "src",
      URL_OF("takes/sh1/keyframe-k2.png"),
    );
    expect(commands.takeSelect).not.toHaveBeenCalled();
    await user.click(within(dialog).getByRole("button", { name: "Utiliser cette prise" }));

    await waitFor(() =>
      expect(commands.takeSelect).toHaveBeenCalledWith("s1", "e1", "sh1", "Keyframe", "k2"),
    );
  });

  it("plays the voice takes", async () => {
    const user = userEvent.setup();
    const twoVoices = makeEpisode({
      script: {
        shots: [
          {
            ...SHOT_1,
            takes: {
              ...SHOT_1.takes,
              voice: [
                makeTake("sh1", "Voice", "v1"),
                makeTake("sh1", "Voice", "v1b", { promptOverride: "Quoi donc ?" }),
              ],
            },
          },
          SHOT_2,
          SHOT_3,
        ],
      },
    });
    renderView(twoVoices);
    const card = await shotCard(1);

    await user.click(within(region(card, "Voix")).getByRole("button", { name: "Prises (2)" }));
    const dialog = await screen.findByRole("dialog", { name: "Prises de la voix du plan 1" });
    await user.click(within(dialog).getByRole("button", { name: "Prise suivante" }));

    await waitFor(() =>
      expect(dialog.querySelector("audio")).toHaveAttribute(
        "src",
        URL_OF("takes/sh1/voice-v1b.mp3"),
      ),
    );
    expect(within(dialog).getByText(/Quoi donc \?/)).toBeInTheDocument();
  });

  it("shows what the engine refuses", async () => {
    const user = userEvent.setup();
    commands.takeSelect.mockRejectedValue(error("errors.takeSelect.kindNotSupported"));
    renderView(makeEpisode());
    const card = await shotCard(1);

    await user.click(within(region(card, "Image clé")).getByRole("button", { name: "Prises (2)" }));
    const dialog = await screen.findByRole("dialog");
    await user.click(within(dialog).getByRole("button", { name: "Prise suivante" }));
    await user.click(within(dialog).getByRole("button", { name: "Utiliser cette prise" }));

    expect(await within(dialog).findByRole("alert")).toHaveTextContent("ne peut pas être choisi");
  });
});

// -------------------------------------------------------------------------- validating

describe("ConfirmCostDialog: the second pause", () => {
  it("shows the video estimate and passes that very amount when the user confirms", async () => {
    const user = userEvent.setup();
    const onValidated = vi.fn();
    const validation = {
      episode: completeEpisode({ stage: "StoryboardValidated" }),
      nextStep: null,
    };
    commands.storyboardEstimate.mockResolvedValue(7_500_000);
    commands.storyboardValidate.mockResolvedValue(validation);
    renderView(completeEpisode(), { onValidated });

    await user.click(await screen.findByRole("button", { name: "Valider le storyboard" }));

    const dialog = await screen.findByRole("alertdialog", { name: "Valider le storyboard ?" });
    await waitFor(() => expect(plainSpaces(dialog.textContent ?? "")).toContain("7,50"));
    expect(commands.storyboardEstimate).toHaveBeenCalledWith("s1", "e1");
    expect(commands.storyboardValidate).not.toHaveBeenCalled();
    const confirm = within(dialog).getByRole("button", {
      name: /Confirmer .*7,50.* lancer la vidéo/,
    });
    await user.click(confirm);

    await waitFor(() =>
      expect(commands.storyboardValidate).toHaveBeenCalledWith("s1", "e1", 7_500_000),
    );
    await waitFor(() => expect(onValidated).toHaveBeenCalledWith(validation));
    await waitFor(() => expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument());
  });

  it("warns when the video would not fit under the cap", async () => {
    const user = userEvent.setup();
    commands.storyboardEstimate.mockResolvedValue(30_000_000);
    renderView(completeEpisode());

    await user.click(await screen.findByRole("button", { name: "Valider le storyboard" }));

    const dialog = await screen.findByRole("alertdialog");
    expect(await within(dialog).findByText(/dépasse le plafond/)).toBeInTheDocument();
  });

  it("does not validate when the user cancels", async () => {
    const user = userEvent.setup();
    commands.storyboardEstimate.mockResolvedValue(7_500_000);
    renderView(completeEpisode());

    await user.click(await screen.findByRole("button", { name: "Valider le storyboard" }));
    const dialog = await screen.findByRole("alertdialog");
    await user.click(within(dialog).getByRole("button", { name: "Annuler" }));

    expect(commands.storyboardValidate).not.toHaveBeenCalled();
    expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument();
  });

  it("shows what is missing when the engine refuses an incomplete storyboard", async () => {
    const user = userEvent.setup();
    commands.storyboardEstimate.mockResolvedValue(7_500_000);
    commands.storyboardValidate.mockRejectedValue(
      error("errors.validation", {
        count: 2,
        violations: [
          { path: "script.shots[1].voice", code: "voice.missing", params: {} },
          { path: "script.shots[2].keyframe", code: "keyframe.stale", params: {} },
        ],
      }),
    );
    renderView(completeEpisode());

    await user.click(await screen.findByRole("button", { name: "Valider le storyboard" }));
    const dialog = await screen.findByRole("alertdialog");
    await user.click(await within(dialog).findByRole("button", { name: /Confirmer/ }));

    const alert = await within(dialog).findByRole("alert");
    expect(alert).toHaveTextContent("Plan 2 : La voix n'est pas encore faite");
    expect(alert).toHaveTextContent("Plan 3 : L'image clé est à régénérer");
  });

  it("tells that the confirmation was too low, with the amount", async () => {
    const user = userEvent.setup();
    commands.storyboardEstimate.mockResolvedValue(7_500_000);
    commands.storyboardValidate.mockRejectedValue(
      error("errors.storyboard.costNotConfirmed", { estimate: 8_000_000, confirmed: 7_500_000 }),
    );
    renderView(completeEpisode());

    await user.click(await screen.findByRole("button", { name: "Valider le storyboard" }));
    const dialog = await screen.findByRole("alertdialog");
    await user.click(await within(dialog).findByRole("button", { name: /Confirmer/ }));

    const alert = await within(dialog).findByRole("alert");
    expect(plainSpaces(alert.textContent ?? "")).toContain("8,00");
  });

  it("is closed while the storyboard is incomplete, or while something is being generated", async () => {
    renderView(makeEpisode());

    expect(await screen.findByRole("button", { name: "Valider le storyboard" })).toBeDisabled();
    expect(screen.getByText(/Chaque plan doit avoir sa voix/)).toBeInTheDocument();
  });

  it("waits for the running generations", async () => {
    jobs = [makeJob({ id: "j", shotId: "sh1", capability: "Image", state: "running" })];
    renderView(completeEpisode());

    expect(await screen.findByText(/Attendez la fin des générations/)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Valider le storyboard" })).toBeDisabled();
  });

  it("shows that the storyboard is validated once it is, and nothing to validate again", async () => {
    renderView(completeEpisode({ stage: "StoryboardValidated" }));

    expect(await screen.findByText("Storyboard validé")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Valider le storyboard" })).not.toBeInTheDocument();
  });

  it("tells, on the episode page, why the video step did not start", async () => {
    const user = userEvent.setup();
    const validated = completeEpisode({ stage: "StoryboardValidated" });
    commands.storyboardEstimate.mockResolvedValue(7_500_000);
    commands.storyboardValidate.mockImplementation(async () => {
      commands.episodeGet.mockResolvedValue(detail(validated));
      return {
        episode: validated,
        nextStep: error("errors.video.inputMissing", { input: "key image" }),
      };
    });
    renderEpisodePage(completeEpisode());

    await user.click(await screen.findByRole("button", { name: "Valider le storyboard" }));
    const dialog = await screen.findByRole("alertdialog");
    await user.click(await within(dialog).findByRole("button", { name: /Confirmer/ }));

    const notice = await screen.findByRole("alert");
    expect(notice).toHaveTextContent("L'étape vidéo n'a pas pu démarrer");
    expect(notice).toHaveTextContent("image de départ");
    // The storyboard is validated: the page moved on to the video step.
    expect(await screen.findByRole("region", { name: "Étape vidéo" })).toBeInTheDocument();
  });
});

// --------------------------------------------------------------------------- the cap

describe("BudgetBlockedDialog", () => {
  const BLOCKED = {
    episodeId: "e1",
    cap: 25_000_000,
    spent: 24_000_000,
    reserved: 500_000,
    estimate: 2_000_000,
  };

  it("offers to raise the cap when a generation was refused, and raises it", async () => {
    const user = userEvent.setup();
    commands.budgetRaise.mockResolvedValue(makeEpisode({ budgetCap: 30_000_000 }));
    renderView(makeEpisode());
    await shotCard(1);

    act(() => useBudgetStore.getState().block(BLOCKED));

    const dialog = await screen.findByRole("dialog", { name: "Plafond de dépense atteint" });
    expect(plainSpaces(dialog.textContent ?? "")).toContain("2,00");
    expect(plainSpaces(dialog.textContent ?? "")).toContain("25,00");
    const input = within(dialog).getByLabelText("Nouveau plafond (en dollars)");
    // Enough for what was refused, rounded up to the next dollar.
    expect(input).toHaveValue(27);
    fireEvent.change(input, { target: { value: "30" } });
    await user.click(within(dialog).getByRole("button", { name: "Relever le plafond" }));

    await waitFor(() => expect(commands.budgetRaise).toHaveBeenCalledWith("s1", "e1", 30_000_000));
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    expect(useBudgetStore.getState().blockedByEpisode.e1).toBeUndefined();
  });

  it("lets the user keep the cap", async () => {
    const user = userEvent.setup();
    renderView(makeEpisode());
    await shotCard(1);
    act(() => useBudgetStore.getState().block(BLOCKED));

    const dialog = await screen.findByRole("dialog", { name: "Plafond de dépense atteint" });
    await user.click(within(dialog).getByRole("button", { name: "Annuler" }));

    expect(commands.budgetRaise).not.toHaveBeenCalled();
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    expect(useBudgetStore.getState().blockedByEpisode.e1).toBeUndefined();
  });

  it("refuses an amount that is not above the cap, and ignores the other episodes", async () => {
    const user = userEvent.setup();
    renderView(makeEpisode());
    await shotCard(1);
    act(() => useBudgetStore.getState().block({ ...BLOCKED, episodeId: "e2" }));
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();

    act(() => useBudgetStore.getState().block(BLOCKED));
    const dialog = await screen.findByRole("dialog", { name: "Plafond de dépense atteint" });
    fireEvent.change(within(dialog).getByLabelText("Nouveau plafond (en dollars)"), {
      target: { value: "10" },
    });

    expect(within(dialog).getByRole("button", { name: "Relever le plafond" })).toBeDisabled();
    await user.click(within(dialog).getByRole("button", { name: "Annuler" }));
  });
});

// ------------------------------------------------------------------------ the drawer

describe("JobsDrawer", () => {
  function renderDrawer() {
    const client = createTestQueryClient();
    const view = render(
      <QueryClientProvider client={client}>
        <TooltipProvider>
          <JobsDrawer open onOpenChange={() => undefined} />
        </TooltipProvider>
      </QueryClientProvider>,
    );
    return { client, ...view };
  }

  it("loads the jobs the app has not seen yet", async () => {
    jobs = [
      makeJob({ id: "old", state: "succeeded", model: "model-old" }),
      makeJob({ id: "now", state: "running", model: "model-now" }),
    ];

    renderDrawer();

    expect(await screen.findByText("model-now")).toBeInTheDocument();
    expect(screen.getByText("model-old")).toBeInTheDocument();
    expect(commands.jobsList).toHaveBeenCalledWith(null, null);
  });

  it("cancels a job that is going, and shows it cancelled", async () => {
    const user = userEvent.setup();
    jobs = [makeJob({ id: "run-1", state: "running", model: "model-run" })];
    commands.jobCancel.mockResolvedValue(
      makeJob({
        id: "run-1",
        state: "cancelled",
        model: "model-run",
        updatedAt: "2026-11-26T10:10:00Z",
      }),
    );
    renderDrawer();

    await user.click(await screen.findByRole("button", { name: "Annuler" }));

    await waitFor(() => expect(commands.jobCancel).toHaveBeenCalledWith("run-1"));
    const cancelled = await screen.findByRole("region", { name: "Annulés" });
    expect(within(cancelled).getByText("model-run")).toBeInTheDocument();
  });

  it("says why a job could not be cancelled", async () => {
    const user = userEvent.setup();
    jobs = [makeJob({ id: "run-1", state: "downloading" })];
    commands.jobCancel.mockRejectedValue(
      error("errors.jobNotCancellable", { state: "downloading" }, "Conflict"),
    );
    renderDrawer();

    await user.click(await screen.findByRole("button", { name: "Annuler" }));

    // The refusal is a toast, which this test does not mount: the job is simply still there.
    await waitFor(() => expect(commands.jobCancel).toHaveBeenCalled());
    expect(screen.getByRole("button", { name: "Annuler" })).toBeInTheDocument();
  });

  it("warns about paying twice before it retries a job whose billing is uncertain", async () => {
    const user = userEvent.setup();
    jobs = [makeJob({ id: "amb-1", state: "needs_attention", errorKind: "ambiguous" })];
    commands.jobResolveAmbiguous.mockResolvedValue(
      makeJob({ id: "amb-1", state: "queued", updatedAt: "2026-11-26T10:10:00Z" }),
    );
    renderDrawer();

    await user.click(await screen.findByRole("button", { name: "Réessayer" }));

    const warning = await screen.findByRole("dialog", { name: "Réessayer cette génération ?" });
    expect(warning).toHaveTextContent("payer deux fois");
    expect(commands.jobResolveAmbiguous).not.toHaveBeenCalled();
    await user.click(within(warning).getByRole("button", { name: "Réessayer quand même" }));

    await waitFor(() =>
      expect(commands.jobResolveAmbiguous).toHaveBeenCalledWith("amb-1", "retry"),
    );
  });

  it("abandons an uncertain job without asking twice", async () => {
    const user = userEvent.setup();
    jobs = [makeJob({ id: "amb-1", state: "needs_attention", errorKind: "ambiguous" })];
    commands.jobResolveAmbiguous.mockResolvedValue(
      makeJob({ id: "amb-1", state: "cancelled", updatedAt: "2026-11-26T10:10:00Z" }),
    );
    renderDrawer();

    await user.click(await screen.findByRole("button", { name: "Abandonner" }));

    await waitFor(() =>
      expect(commands.jobResolveAmbiguous).toHaveBeenCalledWith("amb-1", "abandon"),
    );
    expect(await screen.findByRole("region", { name: "Annulés" })).toBeInTheDocument();
  });
});

// ------------------------------------------------------------------- the audio player

describe("AudioPlayer", () => {
  it("plays and pauses the sound", async () => {
    const user = userEvent.setup();
    const play = vi.spyOn(HTMLMediaElement.prototype, "play").mockResolvedValue(undefined);
    const pause = vi.spyOn(HTMLMediaElement.prototype, "pause").mockImplementation(() => undefined);
    const { container } = render(
      <AudioPlayer src="http://127.0.0.1/voice.mp3" label="Écouter la voix" durationS={2.4} />,
    );

    expect(container.querySelector("audio")).toHaveAttribute("src", "http://127.0.0.1/voice.mp3");
    expect(screen.getByText(/2,4/)).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Écouter la voix" }));
    expect(play).toHaveBeenCalled();
    await user.click(await screen.findByRole("button", { name: "Pause" }));
    expect(pause).toHaveBeenCalled();
    play.mockRestore();
    pause.mockRestore();
  });

  it("is idle while the file is not known yet", () => {
    render(<AudioPlayer src={undefined} label="Écouter la voix" />);

    expect(screen.getByRole("button", { name: "Écouter la voix" })).toBeDisabled();
  });
});

// ------------------------------------------------------------------------ the words

function keysOf(tree: unknown, prefix = ""): string[] {
  if (typeof tree !== "object" || tree === null) return [prefix];
  return Object.entries(tree).flatMap(([key, value]) =>
    keysOf(value, prefix ? `${prefix}.${key}` : key),
  );
}

describe("the words of the storyboard", () => {
  it("has the same keys in both languages", () => {
    const french = keysOf((fr as Record<string, unknown>).episode, "episode").filter(
      (key) => key.startsWith("episode.storyboard") || key.startsWith("episode.nextStep"),
    );
    const english = keysOf((en as Record<string, unknown>).episode, "episode").filter(
      (key) => key.startsWith("episode.storyboard") || key.startsWith("episode.nextStep"),
    );

    expect(french.length).toBeGreaterThan(30);
    expect(english).toEqual(french);
  });

  const ENGINE_KEYS = [
    "errors.storyboard.voiceMissing",
    "errors.storyboard.costNotConfirmed",
    "errors.regenerate.kindNotSupported",
    "errors.regenerate.noLine",
    "errors.regenerate.inProgress",
    "errors.regenerate.noOnScreenLine",
    "errors.regenerate.noInstruction",
    "errors.takeSelect.kindNotSupported",
    "errors.takeImport.kindNotSupported",
    "errors.takeImport.unreadable",
    "errors.video.inputMissing",
    "errors.video.inputUnreadable",
    "errors.jobNotCancellable",
    "errors.jobNotWaiting",
    "violations.voice.missing",
    "violations.voice.stale",
    "violations.keyframe.missing",
    "violations.keyframe.stale",
  ];

  it.each(["fr", "en"])("explains every error and violation of the engine in %s", (language) => {
    const t = i18n.getFixedT(language);
    for (const key of ENGINE_KEYS) {
      expect(i18n.exists(key, { lng: language }), `${language}: ${key}`).toBe(true);
      expect(t(key, { defaultValue: "MISSING" })).not.toBe("MISSING");
    }
    const message = errorMessage(
      t,
      error("errors.storyboard.costNotConfirmed", { estimate: 8_000_000, confirmed: 7_500_000 }),
    );
    expect(message).not.toBe(t("errors.internal"));
    expect(plainSpaces(message)).toMatch(/8[.,]00/);
  });

  it("is in English too", async () => {
    await act(async () => {
      await i18n.changeLanguage("en");
    });
    renderView(makeEpisode());

    expect(
      await screen.findByRole("button", { name: "Restart the storyboard" }),
    ).toBeInTheDocument();
    expect(await screen.findByText("Voices: 1/2")).toBeInTheDocument();
  });
});
