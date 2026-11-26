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
  EpisodeStage,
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
    episodeFolder: vi.fn(),
    episodeGet: vi.fn(),
    episodeEstimate: vi.fn(),
    jobsList: vi.fn(),
    jobCancel: vi.fn(),
    jobResolveAmbiguous: vi.fn(),
    videoGenerate: vi.fn(),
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

import { EpisodePage } from "@/features/episode/EpisodePage";
import { activeTakeOf } from "@/features/episode/storyboard";
import { VideoView } from "@/features/episode/VideoView";
import {
  committedCost,
  finalTakeOf,
  formatElapsed,
  needsLipSync,
  stepState,
  videoProgress,
} from "@/features/episode/video";
import { handleJobUpdated, useBudgetStore } from "@/lib/events";

const commands = mocks.commands;

// ------------------------------------------------------------------------------------ fixtures

const BASE = "http://127.0.0.1:5123/tok/";
const EPISODE_FOLDER = "series/mr-lonely-0193b2c4/episodes/le-telephone-rose-0193b2c4";
const URL_OF = (file: string) => `${BASE}${EPISODE_FOLDER}/${file}`;

/** 2 min 05 s after the jobs below were created. */
const NOW = "2026-11-26T10:02:05Z";
const STARTED = "2026-11-26T10:00:00Z";

const HERO: Character = {
  id: "c1",
  name: "Mr Lonely",
  description: "Quinquagénaire blasé.",
  referenceImages: [],
  voice: { provider: "elevenlabs", voiceId: "v1", voiceName: "Roger", origin: { kind: "Library" } },
};

function makeSeries(): Series {
  return {
    schemaVersion: 1,
    id: "s1",
    name: "Mr Lonely Comedy",
    language: "fr-FR",
    style: { prompt: "Dessin animé 2D.", images: [] },
    bible: "",
    defaultBudgetCap: null,
    characters: [HERO],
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
    cost: { estimated: 1_100_000, actual: 1_000_000 },
    media: {},
    createdAt: "2026-11-26T09:40:00Z",
    ...overrides,
  };
}

/** A shot with the takes given by kind; the first of each is the one in use. */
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

const ON_SCREEN = { speaker: "c1", text: "Quoi ?", emotion: "blasé", offScreen: false };
const OFF_SCREEN = { speaker: "c1", text: "Qui parle ?", emotion: "", offScreen: true };

const keyframe = (shot: string) => makeTake(shot, "Keyframe", `k-${shot}`);

/** On screen, no clip yet: its clip is being made. */
const SHOT_1 = makeShot("sh1", { line: ON_SCREEN }, { Keyframe: [keyframe("sh1")] });
/** Silent, no clip yet: its clip waits in the queue. */
const SHOT_2 = makeShot("sh2", {}, { Keyframe: [keyframe("sh2")] });
/** On screen, clip made; its lip-sync failed. */
const SHOT_3 = makeShot(
  "sh3",
  { line: ON_SCREEN },
  { Keyframe: [keyframe("sh3")], Video: [makeTake("sh3", "Video", "v3")] },
);
/** Off screen, the user's own clip. */
const SHOT_4 = makeShot(
  "sh4",
  { line: OFF_SCREEN },
  {
    Keyframe: [keyframe("sh4")],
    Video: [makeTake("sh4", "Video", "v4", { origin: { kind: "Imported" } })],
  },
);
/** On screen, clip and lip-sync both there. */
const SHOT_5 = makeShot(
  "sh5",
  { line: ON_SCREEN },
  {
    Keyframe: [keyframe("sh5")],
    Video: [makeTake("sh5", "Video", "v5", { cost: { estimated: 1_500_000, actual: 1_400_000 } })],
    LipSync: [makeTake("sh5", "LipSync", "l5", { cost: { estimated: 700_000, actual: 600_000 } })],
  },
);
/** On screen, clip made; its lip-sync needs the user's attention (a result that is uncertain). */
const SHOT_6 = makeShot(
  "sh6",
  { line: ON_SCREEN },
  { Keyframe: [keyframe("sh6")], Video: [makeTake("sh6", "Video", "v6")] },
);

const MIXED = [SHOT_1, SHOT_2, SHOT_3, SHOT_4, SHOT_5, SHOT_6];

/** Every shot has its final video. */
const READY = [
  makeShot(
    "r1",
    { line: ON_SCREEN },
    {
      Keyframe: [keyframe("r1")],
      Video: [makeTake("r1", "Video", "rv1")],
      LipSync: [makeTake("r1", "LipSync", "rl1")],
    },
  ),
  makeShot("r2", {}, { Keyframe: [keyframe("r2")], Video: [makeTake("r2", "Video", "rv2")] }),
];

function makeEpisode(shots: Shot[], stage: EpisodeStage = "StoryboardValidated"): Episode {
  return {
    schemaVersion: 1,
    id: "e1",
    seriesId: "s1",
    title: "Le téléphone rose",
    idea: "Mr Lonely découvre que son téléphone rose attire tous les regards.",
    tone: "comique absurde",
    summary: "",
    targetDuration: { minS: 60, maxS: 90 },
    cast: ["c1"],
    stage,
    budgetCap: 25_000_000,
    stageModels: {},
    script: { shots },
    publication: { caption: "", hashtags: [], aiLabelReminder: true },
    createdAt: "2026-11-26T09:00:00Z",
    updatedAt: "2026-11-26T09:30:00Z",
  };
}

function detail(episode: Episode): EpisodeDetail {
  return { episode, scriptWarnings: [] };
}

const ESTIMATE: EpisodeEstimate = {
  byCapability: {
    Text: 0,
    Voice: 0,
    Image: 0,
    Video: 3_000_000,
    LipSync: 1_000_000,
    Music: 0,
    Sfx: 0,
  },
  total: 4_000_000,
  spent: 4_300_000,
  reserved: 3_500_000,
  cap: 25_000_000,
};

function jobFor(
  id: string,
  shotId: string,
  capability: "Video" | "LipSync",
  state: JobDto["state"],
  overrides: Partial<JobDto> = {},
): JobDto {
  return makeJob({
    id,
    episodeId: "e1",
    seriesId: "s1",
    shotId,
    capability,
    state,
    createdAt: STARTED,
    updatedAt: "2026-11-26T10:00:30Z",
    ...overrides,
  });
}

/** The jobs of the mixed episode, each in a different state. */
function mixedJobs(): JobDto[] {
  return [
    jobFor("j1", "sh1", "Video", "running"),
    jobFor("j2", "sh2", "Video", "queued"),
    jobFor("j3", "sh3", "LipSync", "failed", {
      errorKind: "no_credit",
      errorMessage: "402 payment required",
    }),
    jobFor("j6", "sh6", "LipSync", "needs_attention", { estimated: 500_000 }),
  ];
}

function error(
  i18nKey: string,
  params: AppError["params"] = {},
  kind: AppError["kind"] = "Validation",
) {
  return makeError({ kind, i18nKey, params });
}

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
    pricing: { kind: "PerSecond", usdMicrosPerSecond: 200_000 },
  } as unknown as ModelSpec;
}

// ----------------------------------------------------------------------------------- rendering

let jobs: JobDto[] = [];

function renderView(episode: Episode, options: { onOpenStep?: (step: string) => void } = {}) {
  const client = createTestQueryClient();
  const view = render(
    <QueryClientProvider client={client}>
      <TooltipProvider>
        <MemoryRouter>
          <VideoView series={makeSeries()} episode={episode} onOpenStep={options.onOpenStep} />
        </MemoryRouter>
      </TooltipProvider>
    </QueryClientProvider>,
  );
  return { client, ...view };
}

function renderEpisodePage() {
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

/** One of the two lines of a card: « Vidéo » or « Lip-sync ». */
function line(card: HTMLElement, name: "Vidéo" | "Lip-sync") {
  return within(card).getByRole("region", { name });
}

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
  vi.useFakeTimers({ toFake: ["Date"] });
  vi.setSystemTime(new Date(NOW));
  commands.mediaBaseUrl.mockResolvedValue(BASE);
  commands.seriesGet.mockResolvedValue(makeSeries());
  commands.episodeFolder.mockResolvedValue(EPISODE_FOLDER);
  commands.episodeEstimate.mockResolvedValue(ESTIMATE);
  commands.jobsList.mockImplementation(async () => jobs);
  commands.catalogList.mockResolvedValue([]);
});

afterEach(() => {
  vi.useRealTimers();
});

// ------------------------------------------------------------------------------ the pure parts

describe("the video step, as numbers", () => {
  it("counts the clips and the lip-syncs that are there and up to date", () => {
    const progress = videoProgress(MIXED);

    // Clips: shots 3, 4, 5 and 6. Lip-syncs: only shots 1, 3, 5 and 6 speak on screen.
    expect(progress.videos).toEqual({ done: 4, total: 6 });
    expect(progress.lipsyncs).toEqual({ done: 1, total: 4 });
    expect(progress.missing).toBe(2 + 3);
    expect(progress.complete).toBe(false);
    expect(videoProgress(READY).complete).toBe(true);
    expect(videoProgress([]).complete).toBe(false);
  });

  it("does not count an element the engine flagged « to regenerate »", () => {
    const stale = makeShot(
      "x",
      { line: ON_SCREEN, stale: { video: true } },
      {
        Keyframe: [keyframe("x")],
        Video: [makeTake("x", "Video", "vx")],
        LipSync: [makeTake("x", "LipSync", "lx")],
      },
    );

    const progress = videoProgress([stale]);

    expect(progress.videos).toEqual({ done: 0, total: 1 });
    expect(progress.lipsyncs, "a lip-sync of an old clip is not final").toEqual({
      done: 0,
      total: 1,
    });
  });

  it("knows which shots are lip-synced: a line spoken on screen", () => {
    expect(needsLipSync(SHOT_1)).toBe(true);
    expect(needsLipSync(SHOT_2)).toBe(false);
    expect(needsLipSync(SHOT_4)).toBe(false);
  });

  it("plays the lip-synced take when there is one, else the clip", () => {
    expect(finalTakeOf(SHOT_5)?.id).toBe("l5");
    expect(finalTakeOf(SHOT_3)?.id).toBe("v3");
    expect(finalTakeOf(SHOT_1)).toBeUndefined();
    const stale = { ...SHOT_5, stale: { lipsync: true } };
    expect(finalTakeOf(stale)?.id, "an out-of-date lip-sync is not played").toBe("v5");
  });

  it("adds up what was paid, and what the jobs in progress hold", () => {
    // Paid: clips of shots 3, 5, 6 (1.00 + 1.40 + 1.00) and the lip-sync of shot 5 (0.60); the
    // user's own clip is free. In progress: the clip of shot 1 and of shot 2 (1.50 each) and the
    // lip-sync of shot 6 (0.50). The lip-sync that failed holds nothing.
    expect(committedCost(MIXED, mixedJobs())).toBe(7_500_000);
    expect(committedCost([SHOT_5], [])).toBe(2_000_000);
    expect(committedCost([SHOT_4], [])).toBe(0);
  });

  it("tells where each line of a shot is", () => {
    const states = (shot: Shot, kind: "Video" | "LipSync") => stepState(shot, kind, mixedJobs());

    expect(states(SHOT_1, "Video").phase).toBe("running");
    expect(states(SHOT_2, "Video").phase).toBe("waiting");
    expect(states(SHOT_3, "Video").phase).toBe("done");
    expect(states(SHOT_3, "LipSync").phase).toBe("failed");
    expect(states(SHOT_6, "LipSync").phase).toBe("attention");
    expect(states(SHOT_5, "LipSync").phase).toBe("done");
    expect(states(SHOT_1, "LipSync").phase, "no clip to lip-sync yet").toBe("afterClip");
    expect(stepState(SHOT_2, "Video", []).phase).toBe("todo");
    expect(stepState({ ...SHOT_5, stale: { video: true } }, "Video", []).phase).toBe("stale");
  });

  it("shows a job that succeeded whose take the screen has not loaded yet", () => {
    const job = jobFor("j", "sh2", "Video", "succeeded", { resultTakeId: "not-loaded-yet" });

    expect(stepState(SHOT_2, "Video", [job]).phase).toBe("finishing");
  });

  it("writes a time as minutes and seconds", () => {
    expect(formatElapsed(5)).toBe("0:05");
    expect(formatElapsed(125)).toBe("2:05");
    expect(formatElapsed(3_725)).toBe("1:02:05");
    expect(formatElapsed(-3)).toBe("0:00");
  });
});

// -------------------------------------------------------------------- US5 scenario 1: live state

describe("VideoView: where each shot is", () => {
  it("shows the clip and the lip-sync of every shot with its state", async () => {
    jobs = mixedJobs();
    renderView(makeEpisode(MIXED));

    // Clip being made, with the time it has taken.
    const first = await shotCard(1);
    expect(await within(line(first, "Vidéo")).findByText("En cours")).toBeInTheDocument();
    expect(within(line(first, "Vidéo")).getByText("Écoulé : 2:05")).toBeInTheDocument();
    expect(within(line(first, "Lip-sync")).getByText("En attente du clip")).toBeInTheDocument();
    // Clip in the queue.
    const second = await shotCard(2);
    expect(within(line(second, "Vidéo")).getByText("En attente")).toBeInTheDocument();
    expect(within(second).queryByRole("region", { name: "Lip-sync" })).not.toBeInTheDocument();
    // Lip-sync that failed, and why.
    const third = await shotCard(3);
    expect(within(line(third, "Vidéo")).getByText("Prêt")).toBeInTheDocument();
    expect(within(line(third, "Lip-sync")).getByText("Échoué")).toBeInTheDocument();
    expect(
      within(line(third, "Lip-sync")).getByText(/crédit du compte est épuisé/),
    ).toBeInTheDocument();
    // The user's own clip, and a line spoken off screen: no lip-sync to do.
    const fourth = await shotCard(4);
    expect(within(fourth).getByText("Clip importé")).toBeInTheDocument();
    expect(within(fourth).getByText("Hors champ (pas de lip-sync)")).toBeInTheDocument();
    expect(within(fourth).queryByRole("region", { name: "Lip-sync" })).not.toBeInTheDocument();
    // Both done, with what each cost.
    const fifth = await shotCard(5);
    expect(within(line(fifth, "Vidéo")).getByText("Prêt")).toBeInTheDocument();
    expect(within(line(fifth, "Lip-sync")).getByText("Prêt")).toBeInTheDocument();
    expect(plainSpaces(line(fifth, "Vidéo").textContent ?? "")).toContain("1,40");
    expect(plainSpaces(line(fifth, "Lip-sync").textContent ?? "")).toContain("0,60");
    // A result that is uncertain needs the user.
    const sixth = await shotCard(6);
    expect(within(line(sixth, "Lip-sync")).getByText("À vérifier")).toBeInTheDocument();
  });

  it("shows the progress, the cost committed and the estimate of the step", async () => {
    jobs = mixedJobs();
    renderView(makeEpisode(MIXED));

    expect(await screen.findByText("Vidéos : 4/6")).toBeInTheDocument();
    expect(screen.getByText("Lip-sync : 1/4")).toBeInTheDocument();
    const costs = await screen.findByRole("group", { name: "Coûts de l'étape vidéo" });
    // 7.50 committed (paid and in progress), 4.00 still to come: 11.50 for the step.
    await waitFor(() => expect(plainSpaces(costs.textContent ?? "")).toContain("11,50"));
    expect(plainSpaces(costs.textContent ?? "")).toContain("7,50");
    // What « Continuer / relancer » will launch is priced next to the button (FR-021).
    const resume = screen.getByRole("button", { name: "Continuer / relancer" }).parentElement;
    expect(resume).toHaveTextContent("Reste à générer");
    expect(plainSpaces(resume?.textContent ?? "")).toContain("4,00");
  });

  it("plays the lip-synced clip of a shot, with its key image as the poster", async () => {
    renderView(makeEpisode([SHOT_5, SHOT_3]));

    const withLipSync = await shotCard(1);
    await waitFor(() =>
      expect(within(withLipSync).getByLabelText("Clip du plan 1")).toHaveAttribute(
        "src",
        URL_OF("takes/sh5/lipsync-l5.mp4"),
      ),
    );
    const player = within(withLipSync).getByLabelText("Clip du plan 1");
    expect(player).toHaveAttribute("poster", URL_OF("takes/sh5/keyframe-k-sh5.png"));
    expect(within(withLipSync).getByText("Version synchronisée")).toBeInTheDocument();
    const clipOnly = await shotCard(2);
    await waitFor(() =>
      expect(within(clipOnly).getByLabelText("Clip du plan 2")).toHaveAttribute(
        "src",
        URL_OF("takes/sh3/video-v3.mp4"),
      ),
    );
  });

  it("follows a clip from running to succeeded when the engine says so", async () => {
    let episode = makeEpisode([SHOT_2]);
    jobs = [jobFor("j2", "sh2", "Video", "running")];
    commands.episodeGet.mockImplementation(async () => detail(episode));
    const { client } = renderEpisodePage();

    const card = await shotCard(1);
    expect(await within(line(card, "Vidéo")).findByText("En cours")).toBeInTheDocument();
    expect(within(card).queryByLabelText("Clip du plan 1")).not.toBeInTheDocument();

    // `job://updated`: the job succeeded, and the take it made is now in the shot.
    const done = jobFor("j2", "sh2", "Video", "succeeded", {
      resultTakeId: "v2",
      actual: 1_000_000,
      updatedAt: "2026-11-26T10:02:00Z",
    });
    episode = makeEpisode([
      makeShot("sh2", {}, { Keyframe: [keyframe("sh2")], Video: [makeTake("sh2", "Video", "v2")] }),
    ]);
    jobs = [done];
    await act(async () => handleJobUpdated(client, done));

    await waitFor(() => expect(within(line(card, "Vidéo")).getByText("Prêt")).toBeInTheDocument());
    expect(within(card).getByLabelText("Clip du plan 1")).toHaveAttribute(
      "src",
      URL_OF("takes/sh2/video-v2.mp4"),
    );
    expect(within(line(card, "Vidéo")).queryByText("En cours")).not.toBeInTheDocument();
  });

  it("is where the episode page goes once the storyboard is validated", async () => {
    commands.episodeGet.mockResolvedValue(detail(makeEpisode([SHOT_2])));
    renderEpisodePage();

    expect(await screen.findByRole("region", { name: "Étape vidéo" })).toBeInTheDocument();
    expect(screen.queryByText(/bientôt/i)).not.toBeInTheDocument();
  });
});

// -------------------------------------------------------------------------- continue / resume

describe("VideoView: continuing the generation", () => {
  it("launches what is missing with the button « Continuer / relancer »", async () => {
    const user = userEvent.setup();
    commands.videoGenerate.mockResolvedValue(["j9"]);
    renderView(makeEpisode(MIXED));

    await user.click(await screen.findByRole("button", { name: "Continuer / relancer" }));

    await waitFor(() => expect(commands.videoGenerate).toHaveBeenCalledWith("s1", "e1"));
  });

  it("has nothing to continue once every shot has its final video", async () => {
    renderView(makeEpisode(READY));

    await shotCard(1);
    expect(screen.queryByRole("button", { name: "Continuer / relancer" })).not.toBeInTheDocument();
  });

  it("says why it could not start", async () => {
    const user = userEvent.setup();
    commands.videoGenerate.mockRejectedValue(
      error("errors.video.inputMissing", { input: "keyframe" }),
    );
    renderView(makeEpisode(MIXED));

    await user.click(await screen.findByRole("button", { name: "Continuer / relancer" }));

    expect(await screen.findByRole("alert")).toHaveTextContent("image de départ");
  });

  it("offers to raise the cap when the cap stops the launch, then raises it", async () => {
    const user = userEvent.setup();
    commands.videoGenerate.mockRejectedValue(
      error(
        "errors.budgetExceeded",
        {
          cap: 25_000_000,
          spent: 24_000_000,
          reserved: 500_000,
          estimate: 2_000_000,
          missing: 1_500_000,
          launched: ["j1"],
        },
        "BudgetExceeded",
      ),
    );
    commands.budgetRaise.mockResolvedValue({ ...makeEpisode(MIXED), budgetCap: 30_000_000 });
    renderView(makeEpisode(MIXED));

    await user.click(await screen.findByRole("button", { name: "Continuer / relancer" }));

    const dialog = await screen.findByRole("dialog", { name: "Plafond de dépense atteint" });
    expect(plainSpaces(dialog.textContent ?? "")).toContain("2,00");
    fireEvent.change(within(dialog).getByLabelText("Nouveau plafond (en dollars)"), {
      target: { value: "30" },
    });
    await user.click(within(dialog).getByRole("button", { name: "Relever le plafond" }));

    await waitFor(() => expect(commands.budgetRaise).toHaveBeenCalledWith("s1", "e1", 30_000_000));
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
  });

  it("opens the same dialog when the engine announces the cap by itself", async () => {
    renderView(makeEpisode(MIXED));
    await shotCard(1);

    act(() =>
      useBudgetStore.getState().block({
        episodeId: "e1",
        cap: 25_000_000,
        spent: 24_000_000,
        reserved: 0,
        estimate: 2_000_000,
      }),
    );

    expect(
      await screen.findByRole("dialog", { name: "Plafond de dépense atteint" }),
    ).toBeInTheDocument();
  });
});

// ------------------------------------------------------------------------ one shot, redone

describe("VideoView: regenerating a clip or a lip-sync", () => {
  beforeEach(() => {
    commands.catalogList.mockImplementation(async (capability: string) =>
      capability === "Video" ? [model("fal", "fal-ai/clip-a", "Video", "Clip A")] : [],
    );
    commands.elementEstimate.mockImplementation(
      async (_series: string, _episode: string, _shot: string, kind: string) =>
        kind === "Video" ? 1_200_000 : 600_000,
    );
  });

  it("shows what a new clip will cost before it is launched, then launches it", async () => {
    const user = userEvent.setup();
    commands.elementRegenerate.mockResolvedValue({
      jobId: "jn",
      estimate: 1_200_000,
      cacheHitTake: null,
    });
    renderView(makeEpisode([SHOT_5]));
    const card = await shotCard(1);

    await user.click(
      within(line(card, "Vidéo")).getByRole("button", { name: "Régénérer la vidéo" }),
    );

    const dialog = await screen.findByRole("dialog", { name: "Régénérer la vidéo" });
    // The estimate comes first: of the clip, and of the lip-sync that is made again from it.
    const confirm = await within(dialog).findByRole("button", { name: /Régénérer \(≈ 1,20/ });
    expect(commands.elementRegenerate).not.toHaveBeenCalled();
    expect(commands.elementEstimate).toHaveBeenCalledWith("s1", "e1", "sh5", "Video", null, null);
    await waitFor(() =>
      expect(commands.elementEstimate).toHaveBeenCalledWith(
        "s1",
        "e1",
        "sh5",
        "LipSync",
        null,
        null,
      ),
    );
    expect(await within(dialog).findByText(/refaite sur le nouveau clip/)).toBeInTheDocument();
    fireEvent.change(within(dialog).getByLabelText(/Consigne de mouvement/), {
      target: { value: "Il se retourne lentement." },
    });
    await user.click(confirm);

    await waitFor(() =>
      expect(commands.elementRegenerate).toHaveBeenCalledWith(
        "s1",
        "e1",
        "sh5",
        "Video",
        "Il se retourne lentement.",
        null,
      ),
    );
    expect(await within(dialog).findByRole("status")).toHaveTextContent("Régénération lancée");
  });

  it("tells that an identical request is served from the cache, and how to get another clip", async () => {
    const user = userEvent.setup();
    commands.elementRegenerate.mockResolvedValue({
      jobId: null,
      estimate: 1_200_000,
      cacheHitTake: makeTake("sh3", "Video", "cached", {
        origin: { kind: "CacheHit", fromFingerprint: "f" },
      }),
    });
    renderView(makeEpisode([SHOT_3]));
    const card = await shotCard(1);

    await user.click(
      within(line(card, "Vidéo")).getByRole("button", { name: "Régénérer la vidéo" }),
    );
    const dialog = await screen.findByRole("dialog", { name: "Régénérer la vidéo" });
    await user.click(await within(dialog).findByRole("button", { name: /Régénérer \(≈/ }));

    const status = await within(dialog).findByRole("status");
    expect(status).toHaveTextContent("gratuit");
    expect(status).toHaveTextContent(/Changez la consigne ou le modèle pour obtenir un autre clip/);
  });

  it("regenerates a lip-sync without any instruction to give", async () => {
    const user = userEvent.setup();
    commands.elementRegenerate.mockResolvedValue({
      jobId: "jl",
      estimate: 600_000,
      cacheHitTake: null,
    });
    renderView(makeEpisode([SHOT_5]));
    const card = await shotCard(1);

    await user.click(
      within(line(card, "Lip-sync")).getByRole("button", { name: "Régénérer le lip-sync" }),
    );

    const dialog = await screen.findByRole("dialog", { name: "Régénérer le lip-sync" });
    expect(within(dialog).queryByRole("textbox")).not.toBeInTheDocument();
    await user.click(await within(dialog).findByRole("button", { name: /Régénérer \(≈ 0,60/ }));
    await waitFor(() =>
      expect(commands.elementRegenerate).toHaveBeenCalledWith(
        "s1",
        "e1",
        "sh5",
        "LipSync",
        null,
        null,
      ),
    );
  });

  it("cannot redo a clip that is being made, nor a lip-sync with no clip to start from", async () => {
    jobs = [jobFor("j1", "sh1", "Video", "running")];
    renderView(makeEpisode([SHOT_1]));
    const card = await shotCard(1);

    // The clip is being made: nothing to redo until it is there; the lip-sync starts from it.
    await waitFor(() =>
      expect(
        within(line(card, "Vidéo")).getByRole("button", { name: "Régénérer la vidéo" }),
      ).toBeDisabled(),
    );
    expect(
      within(line(card, "Lip-sync")).getByRole("button", { name: "Régénérer le lip-sync" }),
    ).toBeDisabled();
  });
});

// ------------------------------------------------------------------------ comparing the takes

describe("VideoView: comparing the takes", () => {
  const FIRST = makeTake("sh2", "Video", "a", { createdAt: "2026-11-26T09:00:00Z" });
  const SECOND = makeTake("sh2", "Video", "b", {
    createdAt: "2026-11-26T09:50:00Z",
    promptOverride: "Plus lent",
  });
  const TWO_TAKES = makeShot("sh2", {}, { Keyframe: [keyframe("sh2")], Video: [FIRST, SECOND] });

  it("shows two players side by side and makes the other take the one in use", async () => {
    const user = userEvent.setup();
    commands.takeSelect.mockResolvedValue(makeEpisode([TWO_TAKES]));
    renderView(makeEpisode([TWO_TAKES]));
    const card = await shotCard(1);

    await user.click(
      within(line(card, "Vidéo")).getByRole("button", { name: "Comparer les prises (2)" }),
    );

    const dialog = await screen.findByRole("dialog", {
      name: "Comparer les prises de la vidéo du plan 1",
    });
    await waitFor(() =>
      expect(within(dialog).getByLabelText("Prise utilisée")).toHaveAttribute(
        "src",
        URL_OF("takes/sh2/video-a.mp4"),
      ),
    );
    expect(within(dialog).getByLabelText("Prise à comparer")).toHaveAttribute(
      "src",
      URL_OF("takes/sh2/video-b.mp4"),
    );
    expect(within(dialog).getByText(/Plus lent/)).toBeInTheDocument();
    await user.click(within(dialog).getByRole("button", { name: "Utiliser cette prise" }));

    await waitFor(() =>
      expect(commands.takeSelect).toHaveBeenCalledWith("s1", "e1", "sh2", "Video", "b"),
    );
  });

  it("offers the comparison only when there are two takes to compare", async () => {
    renderView(makeEpisode([SHOT_3]));

    const card = await shotCard(1);

    expect(
      within(card).queryByRole("button", { name: /Comparer les prises/ }),
    ).not.toBeInTheDocument();
  });

  it("picks which of several other takes to compare with the one in use", async () => {
    const user = userEvent.setup();
    const third = makeTake("sh2", "Video", "c", { createdAt: "2026-11-26T09:55:00Z" });
    const shot = makeShot(
      "sh2",
      {},
      { Keyframe: [keyframe("sh2")], Video: [FIRST, SECOND, third] },
    );
    commands.takeSelect.mockResolvedValue(makeEpisode([shot]));
    renderView(makeEpisode([shot]));
    const card = await shotCard(1);

    await user.click(
      within(line(card, "Vidéo")).getByRole("button", { name: "Comparer les prises (3)" }),
    );
    const dialog = await screen.findByRole("dialog");
    // The most recent take is the first suggestion.
    await waitFor(() =>
      expect(within(dialog).getByLabelText("Prise à comparer")).toHaveAttribute(
        "src",
        URL_OF("takes/sh2/video-c.mp4"),
      ),
    );
    await user.selectOptions(within(dialog).getByLabelText("Choisir la prise à comparer"), "b");
    await user.click(within(dialog).getByRole("button", { name: "Utiliser cette prise" }));

    await waitFor(() =>
      expect(commands.takeSelect).toHaveBeenCalledWith("s1", "e1", "sh2", "Video", "b"),
    );
    expect(activeTakeOf(shot, "Video")?.id).toBe("a");
  });
});

// --------------------------------------------------------------------------- the user's own clip

describe("VideoView: importing a clip", () => {
  it("imports the clip the user picked as the clip of the shot", async () => {
    const user = userEvent.setup();
    mocks.open.mockResolvedValue("/home/me/mon-clip.mp4");
    commands.takeImport.mockResolvedValue(makeEpisode([SHOT_2]));
    renderView(makeEpisode([SHOT_2]));
    const card = await shotCard(1);

    await user.click(within(line(card, "Vidéo")).getByRole("button", { name: "Importer un clip" }));

    await waitFor(() =>
      expect(commands.takeImport).toHaveBeenCalledWith(
        "s1",
        "e1",
        "sh2",
        "Video",
        "/home/me/mon-clip.mp4",
      ),
    );
  });

  it("imports nothing when the dialog is cancelled", async () => {
    const user = userEvent.setup();
    mocks.open.mockResolvedValue(null);
    renderView(makeEpisode([SHOT_2]));
    const card = await shotCard(1);

    await user.click(within(line(card, "Vidéo")).getByRole("button", { name: "Importer un clip" }));

    await waitFor(() => expect(mocks.open).toHaveBeenCalled());
    expect(commands.takeImport).not.toHaveBeenCalled();
  });
});

// ------------------------------------------------------------------------------- the way out

describe("VideoView: every shot is ready", () => {
  it("says so once the episode is at the assembly, and goes to the montage", async () => {
    const user = userEvent.setup();
    const onOpenStep = vi.fn();
    renderView(makeEpisode(READY, "Assembly"), { onOpenStep });

    const banner = await screen.findByRole("status", {
      name: "Tous les plans sont prêts",
    });
    expect(banner).toHaveTextContent("Tous les plans sont prêts — passez au montage");
    await user.click(within(banner).getByRole("button", { name: "Ouvrir le montage" }));

    expect(onOpenStep).toHaveBeenCalledWith("montage");
  });

  it("does not announce it while the video step is still going", async () => {
    renderView(makeEpisode(MIXED));

    await shotCard(1);

    expect(screen.queryByText(/Tous les plans sont prêts/)).not.toBeInTheDocument();
  });

  it("does not announce it while a clip is being redone", async () => {
    const redone = [
      { ...READY[0], stale: { video: true, lipsync: true } } as Shot,
      READY[1] as Shot,
    ];
    renderView(makeEpisode(redone, "Assembly"));

    await shotCard(1);

    expect(screen.queryByText(/Tous les plans sont prêts/)).not.toBeInTheDocument();
  });
});
