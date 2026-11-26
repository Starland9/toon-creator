import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import type { Episode, NonCommercialUse, Series, Shot, Take, TakeKind, Timeline } from "@/bindings";
import { makeError, plainSpaces, renderWithClient } from "./helpers";

const mocks = vi.hoisted(() => ({
  commands: {
    mediaBaseUrl: vi.fn(),
    seriesFolder: vi.fn(),
    episodeFolder: vi.fn(),
    doctor: vi.fn(),
    timelineGet: vi.fn(),
    editUpdate: vi.fn(),
    takeSelect: vi.fn(),
    mediaImport: vi.fn(),
    mediaEstimate: vi.fn(),
    musicGenerate: vi.fn(),
    sfxGenerate: vi.fn(),
    previewRender: vi.fn(),
    exportRender: vi.fn(),
    episodeNoncommercialModels: vi.fn(),
    coverPreview: vi.fn(),
    renderCancel: vi.fn(),
  },
  pickFile: vi.fn(),
  reveal: vi.fn(),
}));
vi.mock("@/bindings", () => ({ commands: mocks.commands }));
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: mocks.pickFile }));
vi.mock("@tauri-apps/plugin-opener", () => ({ revealItemInDir: mocks.reveal }));

import { SLIDER_COMMIT_DELAY_MS } from "@/features/episode/EditControls";
import { EditView } from "@/features/episode/EditView";
import {
  clock,
  editViolationMessage,
  parseTypedNumber,
  parseTypedSeconds,
  tickStepS,
  ZOOM_BOUNDS,
} from "@/features/episode/edit";
import { useEditStore } from "@/features/episode/editStore";
import { ExportStage } from "@/features/episode/stages";
import i18n from "@/i18n";
import en from "@/i18n/en.json";
import fr from "@/i18n/fr.json";
import { useRenderStore } from "@/lib/events";
import { errorMessage } from "@/lib/ipc";

const commands = mocks.commands;

// ------------------------------------------------------------------------------------ fixtures

const SERIES_ID = "s1";
const EPISODE_ID = "e1";
const BASE = "http://127.0.0.1:5123/tok/";
const SERIES_FOLDER = "series/mr-lonely-0193b2c4";
const EPISODE_FOLDER = `${SERIES_FOLDER}/episodes/le-telephone-rose-0193b2c5`;
const WORKSPACE = "/home/me/ToonCreator";
const LINE_1 = "Quoi ? Vous n'avez jamais vu un homme assumer le rose ?";

function take(
  id: string,
  kind: TakeKind,
  file: string,
  durationS: number | null = null,
  imported = false,
): Take {
  return {
    id,
    kind,
    file,
    origin: imported ? { kind: "Imported" } : { kind: "Generated", jobId: "job-1" },
    media: { durationS },
    createdAt: "2026-11-26T08:00:00Z",
  };
}

const SHOT_1: Shot = {
  id: "sh1",
  visualDescription: "Mr Lonely fixe son téléphone rose.",
  framing: "Medium",
  plannedDurationS: 3,
  line: { speaker: "c1", text: LINE_1, emotion: "blasé", offScreen: false },
  takes: {
    keyframe: [take("kf1", "Keyframe", "takes/sh1/keyframe-kf1.png")],
    voice: [take("vo1", "Voice", "takes/sh1/voice-vo1.mp3", 2.2)],
    video: [
      take("v1a", "Video", "takes/sh1/video-v1a.mp4", 4),
      take("v1b", "Video", "takes/sh1/video-v1b.mp4", 3, true),
    ],
    lipsync: [take("l1", "LipSync", "takes/sh1/lipsync-l1.mp4", 4)],
  },
  active: { keyframe: "kf1", voice: "vo1", video: "v1a", lipsync: "l1" },
};
const SHOT_2: Shot = {
  id: "sh2",
  visualDescription: "Bleu penche la tête.",
  framing: "CloseUp",
  plannedDurationS: 4,
  line: {
    speaker: "c2",
    text: "Il assume surtout le fauteuil orange.",
    emotion: "sarcastique",
    offScreen: false,
  },
  takes: {
    keyframe: [take("kf2", "Keyframe", "takes/sh2/keyframe-kf2.png")],
    voice: [take("vo2", "Voice", "takes/sh2/voice-vo2.mp3", 3)],
    video: [take("v2", "Video", "takes/sh2/video-v2.mp4", 4)],
  },
  active: { keyframe: "kf2", voice: "vo2", video: "v2" },
  sfx: [{ id: "cue1", asset: { kind: "Asset", path: "media/sfx-01.mp3" }, atS: 1, volumeDb: 0 }],
};
const SHOT_3: Shot = {
  id: "sh3",
  visualDescription: "Le fauteuil orange, vide.",
  framing: "Wide",
  plannedDurationS: 3,
  line: null,
  takes: {
    keyframe: [take("kf3", "Keyframe", "takes/sh3/keyframe-kf3.png")],
    video: [take("v3", "Video", "takes/sh3/video-v3.mp4", 3)],
  },
  active: { keyframe: "kf3", video: "v3" },
};

const MUSIC = {
  media: { kind: "Asset", path: "media/music-01.mp3" },
  volumeDb: -14,
  ducking: true,
  startOffsetS: 0,
} as const;

function makeEpisode(overrides: Partial<Episode> = {}): Episode {
  return {
    id: EPISODE_ID,
    seriesId: SERIES_ID,
    title: "Le téléphone rose",
    idea: "Mr Lonely assume son téléphone rose.",
    cast: ["c1", "c2"],
    stage: "Assembly",
    budgetCap: 5_000_000,
    script: { shots: [SHOT_1, SHOT_2, SHOT_3] },
    publication: {
      caption: "Le rose, c'est une attitude 😎",
      hashtags: ["#humour", "#cartoon"],
      aiLabelReminder: true,
    },
    edit: {
      music: MUSIC,
      voiceVolumeDb: 0,
      sfxVolumeDb: -6,
      subtitles: { enabled: true, preset: "TikTokBold", maxWordsPerChunk: 3, overrides: {} },
      loudnessTargetLufs: -14,
      brandingEnabled: { logo: true, intro: true, endCard: true },
      cover: {},
    },
    createdAt: "2026-11-25T10:00:00Z",
    updatedAt: "2026-11-26T09:00:00Z",
    ...overrides,
  };
}

function makeSeries(): Series {
  return {
    schemaVersion: 1,
    id: SERIES_ID,
    name: "Mr Lonely Comedy",
    language: "fr-FR",
    style: { prompt: "Dessin animé 2D.", images: [] },
    bible: "",
    defaultBudgetCap: null,
    characters: [],
    sets: [],
    branding: {
      logo: { image: "branding/logo.png" },
      intro: { media: "branding/intro.png" },
      endCard: { media: "branding/endcard.png" },
      audioFiles: [],
    },
    backgroundMusic: [],
    createdAt: "2026-11-25T10:00:00Z",
    updatedAt: "2026-11-26T09:30:00Z",
  };
}

/** sh1 (3 s), the intro (2 s), sh2 (4 s), sh3 (3 s), the end card (2 s): 14 s. */
const TIMELINE: Timeline = {
  segments: [
    {
      startS: 0,
      durationS: 3,
      kind: {
        kind: "Shot",
        shotId: "sh1",
        video: "takes/sh1/lipsync-l1.mp4",
        sourceInS: 0,
        sourceDurationS: 3,
        needsExtendS: 0,
        stripAudio: true,
      },
    },
    {
      startS: 3,
      durationS: 2,
      kind: { kind: "Intro", media: "branding/intro.png", video: false, audio: null },
    },
    {
      startS: 5,
      durationS: 4,
      kind: {
        kind: "Shot",
        shotId: "sh2",
        video: "takes/sh2/video-v2.mp4",
        sourceInS: 0,
        sourceDurationS: 4,
        needsExtendS: 0,
        stripAudio: true,
      },
    },
    {
      startS: 9,
      durationS: 3,
      kind: {
        kind: "Shot",
        shotId: "sh3",
        video: "takes/sh3/video-v3.mp4",
        sourceInS: 0,
        sourceDurationS: 3,
        needsExtendS: 0,
        stripAudio: true,
      },
    },
    {
      startS: 12,
      durationS: 2,
      kind: { kind: "EndCard", media: "branding/endcard.png", video: false, audio: null },
    },
  ],
  voiceEvents: [
    { shotId: "sh1", file: "takes/sh1/voice-vo1.mp3", atS: 0.25, durationS: 2.2, gainDb: 0 },
    { shotId: "sh2", file: "takes/sh2/voice-vo2.mp3", atS: 5.25, durationS: 3, gainDb: 0 },
  ],
  sfxEvents: [{ shotId: "sh2", cueId: "cue1", file: "media/sfx-01.mp3", atS: 6, gainDb: -6 }],
  brandingAudioEvents: [],
  music: {
    file: "media/music-01.mp3",
    gainDb: -14,
    ducking: true,
    startOffsetS: 0,
    muteRanges: [
      [3, 5],
      [12, 14],
    ],
  },
  subtitles: [
    {
      shotId: "sh1",
      startS: 0.25,
      endS: 1,
      words: [
        { text: "Quoi", startS: 0.25, endS: 0.5 },
        { text: "?", startS: 0.5, endS: 0.7 },
        { text: "Vous", startS: 0.7, endS: 1 },
      ],
    },
    {
      shotId: "sh2",
      startS: 5.25,
      endS: 7,
      words: [
        { text: "Il", startS: 5.25, endS: 5.5 },
        { text: "assume", startS: 5.5, endS: 7 },
      ],
    },
  ],
  logo: null,
  totalDurationS: 14,
};

const PREVIEW_FILE = `${EPISODE_FOLDER}/render/preview.mp4`;
const EXPORT_DIR = `${EPISODE_FOLDER}/exports/20261126-101010`;

function renderEdit(episode: Episode = makeEpisode(), series: Series = makeSeries()) {
  return renderWithClient(<EditView series={series} episode={episode} />);
}

beforeEach(() => {
  for (const command of Object.values(commands)) command.mockReset();
  mocks.pickFile.mockReset();
  mocks.reveal.mockReset();
  useRenderStore.getState().reset();
  useEditStore.getState().reset();
  commands.mediaBaseUrl.mockResolvedValue(BASE);
  commands.seriesFolder.mockResolvedValue(SERIES_FOLDER);
  commands.episodeFolder.mockResolvedValue(EPISODE_FOLDER);
  commands.doctor.mockResolvedValue({ workspacePath: WORKSPACE });
  commands.timelineGet.mockResolvedValue(TIMELINE);
  commands.editUpdate.mockImplementation(async () => makeEpisode());
  commands.takeSelect.mockImplementation(async () => makeEpisode());
  commands.mediaEstimate.mockResolvedValue(120_000);
  commands.coverPreview.mockResolvedValue({
    imagePath: `${EPISODE_FOLDER}/render/cover-preview.png`,
  });
  // No model with a non-commercial licence, unless a test says so.
  commands.episodeNoncommercialModels.mockResolvedValue([]);
});

/** The timeline region, once it has been drawn. */
async function timelineRegion() {
  return screen.findByRole("region", { name: "Timeline de l'épisode" });
}

/** Clicks the shot `number` of the timeline and returns the inspector. */
async function selectShot(user: ReturnType<typeof userEvent.setup>, number: number) {
  const region = await timelineRegion();
  await user.click(within(region).getByRole("button", { name: `Plan ${number}` }));
  return screen.getByRole("region", { name: "Inspecteur" });
}

// ------------------------------------------------------------------------------------ helpers

describe("the helpers of the editing screen", () => {
  it("spaces the marks of the ruler so that their labels do not collide", () => {
    expect(tickStepS(ZOOM_BOUNDS.max)).toBe(1);
    expect(tickStepS(ZOOM_BOUNDS.min)).toBe(5);
    for (const zoom of [20, 40, 60, 100, 240]) {
      expect(tickStepS(zoom) * zoom).toBeGreaterThanOrEqual(56);
    }
  });

  it("reads seconds typed with a comma, tells empty from invalid and refuses negatives", () => {
    expect(parseTypedSeconds("1,5")).toEqual({ kind: "value", value: 1.5 });
    expect(parseTypedSeconds("  ")).toEqual({ kind: "empty" });
    expect(parseTypedSeconds("abc")).toEqual({ kind: "invalid" });
    expect(parseTypedSeconds("-1")).toEqual({ kind: "invalid" });
    expect(parseTypedNumber("-14")).toEqual({ kind: "value", value: -14 });
  });

  it("tells the trim, the prompt and the rights apart from the other fields of the same code", () => {
    const t = i18n.t.bind(i18n);
    const trim = editViolationMessage(t, {
      path: "script.shots[0].trim.inS",
      code: "inS.outOfRange",
      params: { max: "4" },
    });
    expect(trim).toContain("découpe");
    expect(trim).toContain("4");
    const generic = editViolationMessage(t, {
      path: "branding.intro.audio.inS",
      code: "inS.outOfRange",
      params: {},
    });
    expect(generic).toBe(fr.violations.inS.outOfRange);
    expect(
      editViolationMessage(t, { path: "rightsConfirmed", code: "rights.required", params: {} }),
    ).toBe(fr.episode.edit.violations.rights.required);
  });

  it("writes a length in the language of the app", () => {
    expect(clock(i18n.t.bind(i18n), "fr", 3.5)).toBe("3,5 s");
  });
});

// ----------------------------------------------------------------------------------- timeline

describe("the timeline", () => {
  it("draws the tracks, the shots with their thumbnails, the branding and the muted music", async () => {
    renderEdit();

    const region = await timelineRegion();
    for (const track of ["Vidéo", "Voix", "Musique", "Bruitages", "Sous-titres"]) {
      expect(within(region).getByRole("group", { name: track })).toBeInTheDocument();
    }
    const video = within(region).getByRole("group", { name: "Vidéo" });
    for (const number of [1, 2, 3]) {
      expect(within(video).getByRole("button", { name: `Plan ${number}` })).toBeInTheDocument();
    }
    // The intro and the end card are told apart from the shots.
    expect(within(video).getByRole("figure", { name: "Générique" })).toHaveAttribute(
      "data-kind",
      "intro",
    );
    expect(within(video).getByRole("figure", { name: "Carton de fin" })).toHaveAttribute(
      "data-kind",
      "endCard",
    );
    expect(
      within(video)
        .getAllByRole("button")
        .every((b) => b.dataset.kind === "shot"),
    ).toBe(true);
    // A thumbnail is the key image of the shot, served by the media server.
    await waitFor(() => {
      const thumbnail = within(video).getByRole("button", { name: "Plan 1" }).querySelector("img");
      expect(thumbnail).toHaveAttribute(
        "src",
        `${BASE}${EPISODE_FOLDER}/takes/sh1/keyframe-kf1.png`,
      );
    });
    // The branding image comes from the series.
    await waitFor(() => {
      const intro = within(video).getByRole("figure", { name: "Générique" }).querySelector("img");
      expect(intro).toHaveAttribute("src", `${BASE}${SERIES_FOLDER}/branding/intro.png`);
    });

    expect(
      within(region).getByRole("figure", { name: "Musique : music-01.mp3" }),
    ).toBeInTheDocument();
    expect(within(region).getAllByText(/Musique coupée de/)).toHaveLength(2);
    expect(within(region).getByText("Musique coupée de 3,0 s à 5,0 s")).toBeInTheDocument();
    expect(within(region).getByRole("figure", { name: "Voix du plan 1" })).toBeInTheDocument();
    expect(within(region).getByRole("button", { name: "Bruitage du plan 2" })).toBeInTheDocument();
    expect(within(region).getByRole("button", { name: "Quoi ? Vous" })).toBeInTheDocument();
    expect(within(region).getByText("Durée totale : 14,0 s")).toBeInTheDocument();
  });

  it("shows a muted video thumbnail for a video intro and keeps the image for a card", async () => {
    commands.timelineGet.mockResolvedValue({
      ...TIMELINE,
      segments: TIMELINE.segments.map((segment) =>
        segment.kind.kind === "Intro"
          ? { ...segment, kind: { ...segment.kind, media: "branding/intro.mp4", video: true } }
          : segment,
      ),
    });
    renderEdit();

    const region = await timelineRegion();
    const video = within(region).getByRole("group", { name: "Vidéo" });
    const intro = within(video).getByRole("figure", { name: "Générique" });
    await waitFor(() => {
      expect(intro.querySelector("video")).toHaveAttribute(
        "src",
        `${BASE}${SERIES_FOLDER}/branding/intro.mp4`,
      );
    });
    expect(intro.querySelector("img")).toBeNull();
    const thumbnail = intro.querySelector("video");
    expect(thumbnail?.muted).toBe(true);
    expect(thumbnail).toHaveAttribute("preload", "metadata");
    // The end card is still an image.
    const card = within(video).getByRole("figure", { name: "Carton de fin" });
    await waitFor(() => {
      expect(card.querySelector("img")).toHaveAttribute(
        "src",
        `${BASE}${SERIES_FOLDER}/branding/endcard.png`,
      );
    });
    expect(card.querySelector("video")).toBeNull();
  });

  it("zooms: the lanes get longer", async () => {
    renderEdit();
    const region = await timelineRegion();
    const lane = within(region).getByRole("group", { name: "Vidéo" });
    expect(lane).toHaveStyle({ width: `${14 * ZOOM_BOUNDS.initial}px` });

    fireEvent.change(within(region).getByLabelText("Zoom"), { target: { value: "120" } });

    expect(lane).toHaveStyle({ width: `${14 * 120}px` });
  });

  it("selects a shot on click and shows it in the inspector", async () => {
    const user = userEvent.setup();
    renderEdit();
    const region = await timelineRegion();
    expect(screen.getByText(/Cliquez sur un plan de la timeline/)).toBeInTheDocument();

    const second = within(region).getByRole("button", { name: "Plan 2" });
    await user.click(second);

    expect(second).toHaveAttribute("aria-pressed", "true");
    expect(within(region).getByRole("button", { name: "Plan 1" })).toHaveAttribute(
      "aria-pressed",
      "false",
    );
    const inspector = screen.getByRole("region", { name: "Inspecteur" });
    expect(within(inspector).getByRole("heading", { name: "Plan 2" })).toBeInTheDocument();
    // A click on a marker of another track selects its shot too.
    await user.click(within(region).getByRole("button", { name: "Quoi ? Vous" }));
    expect(within(region).getByRole("button", { name: "Plan 1" })).toHaveAttribute(
      "aria-pressed",
      "true",
    );
  });

  it("moves the playhead with the ruler", async () => {
    renderEdit();
    const region = await timelineRegion();
    const ruler = within(region).getByRole("slider", { name: "Position de lecture" });
    expect(ruler).toHaveAttribute("max", "14");

    fireEvent.change(ruler, { target: { value: "4.5" } });

    expect(ruler).toHaveAttribute("aria-valuetext", "Tête de lecture : 4,5 s");
    expect(screen.getByTestId("playhead")).toHaveStyle({ left: `${4.5 * ZOOM_BOUNDS.initial}px` });
  });

  it("says why the timeline cannot be drawn, naming the shot", async () => {
    commands.timelineGet.mockRejectedValue(
      makeError({
        kind: "Validation",
        i18nKey: "errors.timeline.missingVideo",
        params: { shotId: "sh2", shotIndex: 1 },
      }),
    );
    renderEdit();

    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent("Le plan 2 n'a pas encore sa vidéo");
  });
});

// -------------------------------------------------------------------------------- inspector

describe("the inspector of a shot", () => {
  it("trims the clip: the patch carries the start and the end", async () => {
    const user = userEvent.setup();
    renderEdit();
    const inspector = await selectShot(user, 1);

    expect(within(inspector).getByText("Clip utilisé : 4,0 s")).toBeInTheDocument();
    await user.type(
      within(inspector).getByLabelText("Début de la découpe (s)"),
      "{Control>}a{/Control}0,5",
    );
    await user.tab();
    await waitFor(() => expect(commands.editUpdate).toHaveBeenCalledTimes(1));
    expect(commands.editUpdate).toHaveBeenLastCalledWith(SERIES_ID, EPISODE_ID, {
      shotTrims: { sh1: { inS: 0.5, outS: null } },
    });

    await user.type(within(inspector).getByLabelText("Fin de la découpe (s)"), "3.2{Enter}");
    await waitFor(() => expect(commands.editUpdate).toHaveBeenCalledTimes(2));
    expect(commands.editUpdate).toHaveBeenLastCalledWith(SERIES_ID, EPISODE_ID, {
      shotTrims: { sh1: { inS: 0, outS: 3.2 } },
    });
  });

  it("does not send something that is not a number of seconds", async () => {
    const user = userEvent.setup();
    renderEdit();
    const inspector = await selectShot(user, 1);

    await user.type(within(inspector).getByLabelText("Début de la découpe (s)"), "abc");
    await user.tab();

    expect(await within(inspector).findByText(/Entrez un nombre de secondes/)).toBeInTheDocument();
    expect(commands.editUpdate).not.toHaveBeenCalled();
  });

  it("puts what the engine refuses next to the trim fields", async () => {
    commands.editUpdate.mockRejectedValue(
      makeError({
        kind: "Validation",
        i18nKey: "errors.validation",
        params: {
          violations: [
            { path: "script.shots[0].trim.inS", code: "inS.outOfRange", params: { max: 4 } },
          ],
        },
      }),
    );
    const user = userEvent.setup();
    renderEdit();
    const inspector = await selectShot(user, 1);

    await user.type(within(inspector).getByLabelText("Début de la découpe (s)"), "9");
    await user.tab();

    const alert = await within(inspector).findByRole("alert");
    expect(alert).toHaveTextContent("Le début de la découpe doit être positif");
    // The same fault is not said twice.
    expect(within(inspector).getAllByRole("alert")).toHaveLength(1);
  });

  it("keeps everything of the clip with one click", async () => {
    const user = userEvent.setup();
    const trimmed = makeEpisode({
      script: { shots: [{ ...SHOT_1, trim: { inS: 0.5, outS: 2 } }, SHOT_2, SHOT_3] },
    });
    renderEdit(trimmed);
    const inspector = await selectShot(user, 1);

    expect(within(inspector).getByLabelText("Début de la découpe (s)")).toHaveValue("0.5");
    expect(within(inspector).getByLabelText("Fin de la découpe (s)")).toHaveValue("2");
    await user.click(within(inspector).getByRole("button", { name: "Tout garder" }));

    expect(commands.editUpdate).toHaveBeenCalledWith(SERIES_ID, EPISODE_ID, {
      shotTrims: { sh1: { inS: 0, outS: null } },
    });
  });

  it("switches the take in use", async () => {
    const user = userEvent.setup();
    renderEdit();
    const inspector = await selectShot(user, 1);

    const choose = within(inspector).getByLabelText("Prise utilisée : Vidéo");
    expect(choose).toHaveValue("v1a");
    expect(within(choose).getByRole("option", { name: "Prise 2 (importée)" })).toBeInTheDocument();
    await user.selectOptions(choose, "v1b");

    await waitFor(() =>
      expect(commands.takeSelect).toHaveBeenCalledWith(
        SERIES_ID,
        EPISODE_ID,
        "sh1",
        "Video",
        "v1b",
      ),
    );
    // What has a single take is only said.
    expect(within(inspector).getAllByText("Une seule prise").length).toBeGreaterThan(0);
  });

  it("corrects the text of a subtitle, and goes back to the voice", async () => {
    const user = userEvent.setup();
    renderEdit();
    const inspector = await selectShot(user, 1);

    const text = within(inspector).getByLabelText("Texte du sous-titre");
    expect(text).toHaveValue(LINE_1);
    await user.clear(text);
    await user.type(text, "Salut les amis");
    await user.tab();
    await waitFor(() => expect(commands.editUpdate).toHaveBeenCalledTimes(1));
    expect(commands.editUpdate).toHaveBeenLastCalledWith(SERIES_ID, EPISODE_ID, {
      subtitles: { overrides: { sh1: "Salut les amis" } },
    });

    // Emptying the field is going back to the words of the voice.
    await user.clear(text);
    await user.tab();
    expect(commands.editUpdate).toHaveBeenCalledTimes(1); // nothing to reset: no correction yet
    expect(text).toHaveValue(LINE_1);
  });

  it("restores the voice's text with a button when the subtitle was corrected", async () => {
    const user = userEvent.setup();
    const corrected = makeEpisode();
    corrected.edit = {
      ...corrected.edit,
      subtitles: { enabled: true, maxWordsPerChunk: 3, overrides: { sh1: "Salut" } },
    };
    renderEdit(corrected);
    const inspector = await selectShot(user, 1);

    expect(within(inspector).getByLabelText("Texte du sous-titre")).toHaveValue("Salut");
    await user.click(
      within(inspector).getByRole("button", { name: "Rétablir le texte de la voix" }),
    );

    expect(commands.editUpdate).toHaveBeenCalledWith(SERIES_ID, EPISODE_ID, {
      subtitles: { overrides: { sh1: null } },
    });
  });

  it("says that a silent shot has no subtitle", async () => {
    const user = userEvent.setup();
    renderEdit();
    const inspector = await selectShot(user, 3);

    expect(within(inspector).getByText(/n'a pas de réplique/)).toBeInTheDocument();
    expect(within(inspector).queryByLabelText("Texte du sous-titre")).not.toBeInTheDocument();
  });
});

describe("the sound effects of a shot", () => {
  it("lists the cues, moves one and removes it", async () => {
    const user = userEvent.setup();
    renderEdit();
    const inspector = await selectShot(user, 2);

    expect(within(inspector).getByText("sfx-01.mp3")).toBeInTheDocument();
    const at = within(inspector).getByLabelText("Début (s)");
    expect(at).toHaveValue("1");
    await user.clear(at);
    await user.type(at, "1,5");
    await user.tab();
    await waitFor(() => expect(commands.editUpdate).toHaveBeenCalledTimes(1));
    expect(commands.editUpdate).toHaveBeenLastCalledWith(SERIES_ID, EPISODE_ID, {
      sfxCues: { sh2: [{ ...SHOT_2.sfx?.[0], atS: 1.5 }] },
    });

    await user.click(
      within(inspector).getByRole("button", { name: "Retirer le bruitage sfx-01.mp3" }),
    );
    await waitFor(() => expect(commands.editUpdate).toHaveBeenCalledTimes(2));
    expect(commands.editUpdate).toHaveBeenLastCalledWith(SERIES_ID, EPISODE_ID, {
      sfxCues: { sh2: [] },
    });
  });

  it("asks the rights before importing a sound, then places it on the shot", async () => {
    const user = userEvent.setup();
    mocks.pickFile.mockResolvedValue("/home/me/boum.mp3");
    commands.mediaImport.mockResolvedValue({ episode: makeEpisode(), asset: "media/sfx-02.mp3" });
    renderEdit();
    const inspector = await selectShot(user, 2);

    await user.click(within(inspector).getByRole("button", { name: "Importer un bruitage" }));
    const choose = within(inspector).getByRole("button", { name: "Choisir un son…" });
    expect(choose).toBeDisabled();
    await user.click(within(inspector).getByLabelText("J'ai les droits pour utiliser ce fichier"));
    await user.click(choose);

    await waitFor(() =>
      expect(commands.mediaImport).toHaveBeenCalledWith(
        SERIES_ID,
        EPISODE_ID,
        "Sfx",
        "/home/me/boum.mp3",
        true,
      ),
    );
    await waitFor(() => expect(commands.editUpdate).toHaveBeenCalledTimes(1));
    const patch = commands.editUpdate.mock.calls[0]?.[2];
    expect(patch.sfxCues.sh2).toHaveLength(2);
    expect(patch.sfxCues.sh2[0]).toEqual(SHOT_2.sfx?.[0]);
    expect(patch.sfxCues.sh2[1]).toMatchObject({
      asset: { kind: "Asset", path: "media/sfx-02.mp3" },
      atS: 0,
    });
    expect(patch.sfxCues.sh2[1].id).toEqual(expect.any(String));
  });

  it("shows what a generated sound costs before launching it", async () => {
    const user = userEvent.setup();
    commands.sfxGenerate.mockResolvedValue({ jobId: "job-9", estimate: 120_000 });
    renderEdit();
    const inspector = await selectShot(user, 2);

    await user.click(within(inspector).getByRole("button", { name: "Générer un bruitage" }));
    const start = within(inspector).getByLabelText("Démarre à (s dans le plan)");
    await user.clear(start);
    await user.type(start, "0,5");
    await user.tab();
    await user.type(within(inspector).getByLabelText("Décrivez le son"), "claquement de porte");

    await waitFor(() =>
      expect(commands.mediaEstimate).toHaveBeenCalledWith(SERIES_ID, EPISODE_ID, "Sfx", 2),
    );
    expect(await within(inspector).findByText(/≈/)).toBeInTheDocument();
    await user.click(within(inspector).getByRole("button", { name: "Générer" }));

    await waitFor(() =>
      expect(commands.sfxGenerate).toHaveBeenCalledWith(
        SERIES_ID,
        EPISODE_ID,
        "sh2",
        "claquement de porte",
        2,
        0.5,
      ),
    );
    // The price was known before the generation was launched.
    expect(Math.min(...commands.mediaEstimate.mock.invocationCallOrder)).toBeLessThan(
      Math.min(...commands.sfxGenerate.mock.invocationCallOrder),
    );
  });
});

// ------------------------------------------------------------------------ the whole episode

describe("the settings of the whole episode", () => {
  it("saves the volumes shortly after the slider stops", async () => {
    renderEdit();
    await timelineRegion();

    fireEvent.change(screen.getByLabelText("Volume des voix"), { target: { value: "-4" } });
    expect(commands.editUpdate).not.toHaveBeenCalled(); // not at every step of the slider
    await waitFor(() =>
      expect(commands.editUpdate).toHaveBeenCalledWith(SERIES_ID, EPISODE_ID, {
        voiceVolumeDb: -4,
      }),
    );

    fireEvent.change(screen.getByLabelText("Volume des bruitages"), { target: { value: "-10" } });
    await waitFor(() =>
      expect(commands.editUpdate).toHaveBeenCalledWith(SERIES_ID, EPISODE_ID, {
        sfxVolumeDb: -10,
      }),
    );

    fireEvent.change(screen.getByLabelText("Volume de la musique"), { target: { value: "-20" } });
    await waitFor(() =>
      expect(commands.editUpdate).toHaveBeenCalledWith(SERIES_ID, EPISODE_ID, {
        music: { ...MUSIC, volumeDb: -20 },
      }),
    );
    expect(SLIDER_COMMIT_DELAY_MS).toBeLessThan(1000);
  });

  it("turns the subtitles off and sets the words per group and the loudness", async () => {
    const user = userEvent.setup();
    renderEdit();
    await timelineRegion();

    await user.click(screen.getByLabelText("Afficher les sous-titres"));
    expect(commands.editUpdate).toHaveBeenLastCalledWith(SERIES_ID, EPISODE_ID, {
      subtitles: { enabled: false },
    });

    const words = screen.getByLabelText("Mots par groupe");
    await user.clear(words);
    await user.type(words, "4");
    await user.tab();
    await waitFor(() =>
      expect(commands.editUpdate).toHaveBeenLastCalledWith(SERIES_ID, EPISODE_ID, {
        subtitles: { maxWordsPerChunk: 4 },
      }),
    );

    const loudness = screen.getByLabelText("Niveau sonore cible (LUFS)");
    await user.clear(loudness);
    await user.type(loudness, "-16");
    await user.tab();
    await waitFor(() =>
      expect(commands.editUpdate).toHaveBeenLastCalledWith(SERIES_ID, EPISODE_ID, {
        loudnessTargetLufs: -16,
      }),
    );

    // Not a number of words: nothing is sent.
    const calls = commands.editUpdate.mock.calls.length;
    await user.clear(words);
    await user.type(words, "0");
    await user.tab();
    expect(await screen.findByText(/nombre entier de mots/)).toBeInTheDocument();
    expect(commands.editUpdate).toHaveBeenCalledTimes(calls);
  });

  it("turns branding elements of the series on and off, the three flags together", async () => {
    const user = userEvent.setup();
    renderEdit();
    await timelineRegion();

    await user.click(screen.getByLabelText("Générique d'ouverture"));

    expect(commands.editUpdate).toHaveBeenCalledWith(SERIES_ID, EPISODE_ID, {
      brandingEnabled: { logo: true, intro: false, endCard: true },
    });
  });

  it("offers no branding switch to a series without branding", async () => {
    renderEdit(makeEpisode(), { ...makeSeries(), branding: null });
    await timelineRegion();

    expect(screen.getByText(/n'a pas d'habillage/)).toBeInTheDocument();
    expect(screen.queryByLabelText("Générique d'ouverture")).not.toBeInTheDocument();
  });

  it("says what the engine refuses, with the words of the user", async () => {
    commands.editUpdate.mockRejectedValue(
      makeError({
        kind: "Validation",
        i18nKey: "errors.validation",
        params: {
          violations: [
            {
              path: "edit.voiceVolumeDb",
              code: "voiceVolumeDb.outOfRange",
              params: { min: -60, max: 12 },
            },
          ],
        },
      }),
    );
    const user = userEvent.setup();
    renderEdit();
    await timelineRegion();

    await user.click(screen.getByLabelText("Afficher les sous-titres"));

    expect(await screen.findByRole("alert")).toHaveTextContent(
      "Le volume des voix doit être compris entre -60 et 12 dB.",
    );
  });
});

// ------------------------------------------------------------------------------------ music

describe("the music", () => {
  it("shows the music of the episode, lets the user keep the ducking off, and remove it", async () => {
    const user = userEvent.setup();
    renderEdit();
    const panel = await screen.findByRole("region", { name: "Musique" });

    expect(within(panel).getByText("music-01.mp3")).toBeInTheDocument();
    expect(within(panel).getByRole("button", { name: "Écouter la musique" })).toBeInTheDocument();
    await user.click(within(panel).getByLabelText("Baisser la musique pendant les répliques"));
    expect(commands.editUpdate).toHaveBeenLastCalledWith(SERIES_ID, EPISODE_ID, {
      music: { ...MUSIC, ducking: false },
    });

    await user.click(within(panel).getByRole("button", { name: "Retirer la musique" }));
    expect(commands.editUpdate).toHaveBeenLastCalledWith(SERIES_ID, EPISODE_ID, { music: null });
  });

  it("says that there is no music", async () => {
    const episode = makeEpisode();
    episode.edit = { ...episode.edit, music: null };
    renderEdit(episode);
    const panel = await screen.findByRole("region", { name: "Musique" });

    expect(within(panel).getByText("Cet épisode n'a pas de musique.")).toBeInTheDocument();
    expect(screen.getByLabelText("Volume de la musique")).toBeDisabled();
  });

  it("imports a music only once the rights are confirmed", async () => {
    const user = userEvent.setup();
    mocks.pickFile.mockResolvedValue("/home/me/theme.mp3");
    commands.mediaImport.mockResolvedValue({ episode: makeEpisode(), asset: "media/music-02.mp3" });
    renderEdit();
    const panel = await screen.findByRole("region", { name: "Musique" });

    const choose = within(panel).getByRole("button", { name: "Choisir une musique…" });
    expect(choose).toBeDisabled();
    await user.click(choose);
    expect(mocks.pickFile).not.toHaveBeenCalled();
    expect(commands.mediaImport).not.toHaveBeenCalled();

    await user.click(within(panel).getByLabelText("J'ai les droits pour utiliser ce fichier"));
    expect(choose).toBeEnabled();
    await user.click(choose);

    await waitFor(() =>
      expect(commands.mediaImport).toHaveBeenCalledWith(
        SERIES_ID,
        EPISODE_ID,
        "Music",
        "/home/me/theme.mp3",
        true,
      ),
    );
    // The rights are to be confirmed again for the next file.
    await waitFor(() =>
      expect(
        within(panel).getByLabelText("J'ai les droits pour utiliser ce fichier"),
      ).not.toBeChecked(),
    );
  });

  it("does nothing when the file dialog is cancelled", async () => {
    const user = userEvent.setup();
    mocks.pickFile.mockResolvedValue(null);
    renderEdit();
    const panel = await screen.findByRole("region", { name: "Musique" });

    await user.click(within(panel).getByLabelText("J'ai les droits pour utiliser ce fichier"));
    await user.click(within(panel).getByRole("button", { name: "Choisir une musique…" }));

    await waitFor(() => expect(mocks.pickFile).toHaveBeenCalled());
    expect(commands.mediaImport).not.toHaveBeenCalled();
  });

  it("shows the estimate before a music is generated, and generates what was priced", async () => {
    const user = userEvent.setup();
    commands.musicGenerate.mockResolvedValue({ jobId: "job-7", estimate: 120_000 });
    renderEdit();
    const panel = await screen.findByRole("region", { name: "Musique" });

    // The price of the default length is there before anything is typed.
    await waitFor(() =>
      expect(commands.mediaEstimate).toHaveBeenCalledWith(SERIES_ID, EPISODE_ID, "Music", 30),
    );
    expect(await within(panel).findByText(/≈/)).toBeInTheDocument();
    expect(plainSpaces(within(panel).getByText(/≈/).textContent ?? "")).toMatch(/0,12/);
    const generate = within(panel).getByRole("button", { name: "Générer" });
    expect(generate).toBeDisabled(); // no description yet

    await user.type(within(panel).getByLabelText("Décrivez le son"), "un thème léger");
    const length = within(panel).getByLabelText("Durée (s)");
    await user.clear(length);
    await user.type(length, "20");
    await user.tab();
    await waitFor(() =>
      expect(commands.mediaEstimate).toHaveBeenCalledWith(SERIES_ID, EPISODE_ID, "Music", 20),
    );
    await user.click(generate);

    await waitFor(() =>
      expect(commands.musicGenerate).toHaveBeenCalledWith(
        SERIES_ID,
        EPISODE_ID,
        "un thème léger",
        20,
      ),
    );
    expect(Math.max(...commands.mediaEstimate.mock.invocationCallOrder)).toBeLessThan(
      Math.min(...commands.musicGenerate.mock.invocationCallOrder),
    );
    expect(await within(panel).findByText(/Génération lancée/)).toBeInTheDocument();
  });

  it("says that a generation served by the cache costs nothing", async () => {
    const user = userEvent.setup();
    commands.musicGenerate.mockResolvedValue({ jobId: null, estimate: 120_000 });
    renderEdit();
    const panel = await screen.findByRole("region", { name: "Musique" });
    await within(panel).findByText(/≈/);

    await user.type(within(panel).getByLabelText("Décrivez le son"), "un thème léger");
    await user.click(within(panel).getByRole("button", { name: "Générer" }));

    expect(await within(panel).findByText(/appliqué sans frais/)).toBeInTheDocument();
  });

  it("does not offer to generate when the price cannot be known", async () => {
    const user = userEvent.setup();
    commands.mediaEstimate.mockRejectedValue(
      makeError({ kind: "Validation", i18nKey: "errors.noMusicModel" }),
    );
    renderEdit();
    const panel = await screen.findByRole("region", { name: "Musique" });

    await user.type(within(panel).getByLabelText("Décrivez le son"), "un thème léger");

    expect(await within(panel).findByRole("alert")).toBeInTheDocument();
    expect(within(panel).getByRole("button", { name: "Générer" })).toBeDisabled();
    expect(commands.musicGenerate).not.toHaveBeenCalled();
  });
});

// ----------------------------------------------------------------------------------- preview

describe("the preview", () => {
  it("renders on demand, follows the progress, then plays the file of the media server", async () => {
    const user = userEvent.setup();
    commands.previewRender.mockResolvedValue("r1");
    renderEdit();
    const section = await screen.findByRole("region", { name: "Aperçu" });
    expect(within(section).queryByLabelText("Aperçu de l'épisode")).not.toBeInTheDocument();

    await user.click(within(section).getByRole("button", { name: "Générer l'aperçu" }));
    await waitFor(() => expect(commands.previewRender).toHaveBeenCalledWith(SERIES_ID, EPISODE_ID));

    act(() => {
      useRenderStore.getState().progress({ renderId: "r1", phase: "encode", progress: 0.4 });
    });
    expect(await within(section).findByText(/Encodage de la vidéo — 40 %/)).toBeInTheDocument();
    expect(within(section).getByRole("progressbar")).toHaveAttribute("aria-valuenow", "40");
    expect(
      within(section).queryByRole("button", { name: "Générer l'aperçu" }),
    ).not.toBeInTheDocument();

    act(() => {
      useRenderStore
        .getState()
        .done({ renderId: "r1", outputPath: PREVIEW_FILE, publicationPath: null });
    });
    const video = await within(section).findByLabelText("Aperçu de l'épisode");
    const src = video.getAttribute("src") ?? "";
    expect(src.startsWith(`${BASE}${PREVIEW_FILE}?v=`)).toBe(true);
    expect(src).toMatch(/\?v=\d+$/);
    expect(within(section).getByRole("button", { name: "Régénérer l'aperçu" })).toBeInTheDocument();
    // A preview costs nothing: no generation is ever asked.
    expect(commands.musicGenerate).not.toHaveBeenCalled();
    expect(commands.sfxGenerate).not.toHaveBeenCalled();
  });

  it("moves the playhead with the video, and the video with the ruler", async () => {
    const user = userEvent.setup();
    commands.previewRender.mockResolvedValue("r1");
    renderEdit();
    const section = await screen.findByRole("region", { name: "Aperçu" });
    await user.click(within(section).getByRole("button", { name: "Générer l'aperçu" }));
    await waitFor(() => expect(commands.previewRender).toHaveBeenCalled());
    act(() => {
      useRenderStore
        .getState()
        .done({ renderId: "r1", outputPath: PREVIEW_FILE, publicationPath: null });
    });
    const video = (await within(section).findByLabelText(
      "Aperçu de l'épisode",
    )) as HTMLVideoElement;
    const ruler = within(await timelineRegion()).getByRole("slider", {
      name: "Position de lecture",
    });

    // The video plays: the playhead follows.
    video.currentTime = 2;
    fireEvent.timeUpdate(video);
    expect(ruler).toHaveAttribute("aria-valuetext", "Tête de lecture : 2,0 s");

    // The user clicks the ruler: the video goes there.
    fireEvent.change(ruler, { target: { value: "6.5" } });
    expect(video.currentTime).toBe(6.5);
  });

  it("can be cancelled while it renders", async () => {
    const user = userEvent.setup();
    commands.previewRender.mockResolvedValue("r1");
    commands.renderCancel.mockResolvedValue(true);
    renderEdit();
    const section = await screen.findByRole("region", { name: "Aperçu" });
    await user.click(within(section).getByRole("button", { name: "Générer l'aperçu" }));
    await waitFor(() => expect(commands.previewRender).toHaveBeenCalled());
    act(() => {
      useRenderStore.getState().progress({ renderId: "r1", phase: "normalize", progress: 0.1 });
    });

    await user.click(await within(section).findByRole("button", { name: "Annuler" }));
    expect(commands.renderCancel).toHaveBeenCalledWith("r1");

    // The engine then reports the cancellation as a failed render.
    act(() => {
      useRenderStore.getState().failed({
        renderId: "r1",
        error: makeError({ kind: "Conflict", i18nKey: "errors.render.cancelled" }),
      });
    });
    expect(await within(section).findByText("Rendu annulé.")).toBeInTheDocument();
    expect(within(section).getByRole("button", { name: "Générer l'aperçu" })).toBeInTheDocument();
  });

  it("says why a render failed", async () => {
    const user = userEvent.setup();
    commands.previewRender.mockResolvedValue("r1");
    renderEdit();
    const section = await screen.findByRole("region", { name: "Aperçu" });
    await user.click(within(section).getByRole("button", { name: "Générer l'aperçu" }));
    await waitFor(() => expect(commands.previewRender).toHaveBeenCalled());

    act(() => {
      useRenderStore.getState().failed({
        renderId: "r1",
        error: makeError({
          kind: "Io",
          i18nKey: "errors.render.ffmpegFailed",
          params: { step: "encode", status: 1, stderr: "..." },
        }),
      });
    });

    expect(await within(section).findByRole("alert")).toHaveTextContent(
      "ffmpeg a échoué pendant l'étape « encode » du rendu.",
    );
  });

  it("refuses to start a second render and says so", async () => {
    const user = userEvent.setup();
    commands.previewRender.mockRejectedValue(
      makeError({ kind: "Conflict", i18nKey: "errors.render.inProgress" }),
    );
    renderEdit();
    const section = await screen.findByRole("region", { name: "Aperçu" });

    await user.click(within(section).getByRole("button", { name: "Générer l'aperçu" }));

    expect(await within(section).findByRole("alert")).toHaveTextContent(/déjà en cours/);
  });
});

// ------------------------------------------------------------------------------------ export

describe("the cover and the export", () => {
  it("draws the cover, then exports and shows where the files are", async () => {
    const user = userEvent.setup();
    commands.exportRender.mockResolvedValue("r2");
    renderEdit();
    const panel = await screen.findByRole("region", { name: "Couverture et export" });

    const cover = await within(panel).findByAltText("Aperçu de la couverture");
    expect(cover.getAttribute("src")).toMatch(
      new RegExp(`^${BASE}${EPISODE_FOLDER}/render/cover-preview\\.png\\?v=\\d+$`),
    );
    expect(commands.coverPreview).toHaveBeenCalledWith(SERIES_ID, EPISODE_ID, null, null);
    // The reminders are there before the export, and the price of re-exporting is said.
    expect(
      within(panel).getByText("Active l'étiquette « Contenu généré par IA » dans TikTok."),
    ).toBeInTheDocument();
    expect(within(panel).getByText("Re-monter et ré-exporter ne coûte rien.")).toBeInTheDocument();

    await user.click(within(panel).getByRole("button", { name: "Exporter" }));
    await waitFor(() =>
      expect(commands.exportRender).toHaveBeenCalledWith(SERIES_ID, EPISODE_ID, false),
    );
    act(() => {
      useRenderStore.getState().progress({ renderId: "r2", phase: "encode", progress: 0.75 });
    });
    expect(await within(panel).findByText(/Encodage de la vidéo — 75 %/)).toBeInTheDocument();

    act(() => {
      useRenderStore.getState().done({
        renderId: "r2",
        outputPath: `${EXPORT_DIR}/episode.mp4`,
        publicationPath: `${EXPORT_DIR}/publication.txt`,
      });
    });
    expect(await within(panel).findByText("Export terminé")).toBeInTheDocument();
    expect(within(panel).getByText(`${WORKSPACE}/${EXPORT_DIR}/episode.mp4`)).toBeInTheDocument();
    expect(
      within(panel).getByText(`${WORKSPACE}/${EXPORT_DIR}/publication.txt`),
    ).toBeInTheDocument();
    // The export is free: no generation was asked.
    expect(commands.musicGenerate).not.toHaveBeenCalled();
    expect(commands.sfxGenerate).not.toHaveBeenCalled();

    // Exporting again is offered at once.
    expect(within(panel).getByRole("button", { name: "Exporter à nouveau" })).toBeInTheDocument();
  });

  it("opens the folder of the export in the file manager", async () => {
    const user = userEvent.setup();
    commands.exportRender.mockResolvedValue("r2");
    mocks.reveal.mockResolvedValue(undefined);
    renderEdit();
    const panel = await screen.findByRole("region", { name: "Couverture et export" });
    await user.click(within(panel).getByRole("button", { name: "Exporter" }));
    await waitFor(() => expect(commands.exportRender).toHaveBeenCalled());
    act(() => {
      useRenderStore.getState().done({
        renderId: "r2",
        outputPath: `${EXPORT_DIR}/episode.mp4`,
        publicationPath: `${EXPORT_DIR}/publication.txt`,
      });
    });

    await user.click(await within(panel).findByRole("button", { name: "Ouvrir le dossier" }));

    expect(mocks.reveal).toHaveBeenCalledWith(`${WORKSPACE}/${EXPORT_DIR}/episode.mp4`);
  });

  it("copies the caption and the hashtags", async () => {
    const user = userEvent.setup();
    commands.exportRender.mockResolvedValue("r2");
    renderEdit();
    const panel = await screen.findByRole("region", { name: "Couverture et export" });
    await user.click(within(panel).getByRole("button", { name: "Exporter" }));
    await waitFor(() => expect(commands.exportRender).toHaveBeenCalled());
    act(() => {
      useRenderStore.getState().done({
        renderId: "r2",
        outputPath: `${EXPORT_DIR}/episode.mp4`,
        publicationPath: `${EXPORT_DIR}/publication.txt`,
      });
    });

    await user.click(await within(panel).findByRole("button", { name: "Copier la légende" }));

    expect(await navigator.clipboard.readText()).toBe(
      "Le rose, c'est une attitude 😎\n\n#humour #cartoon",
    );
    expect(await within(panel).findByText("Légende et hashtags copiés.")).toBeInTheDocument();
  });

  it("previews the cover of another shot with another title, and saves it before exporting", async () => {
    const user = userEvent.setup();
    commands.exportRender.mockResolvedValue("r2");
    renderEdit();
    const panel = await screen.findByRole("region", { name: "Couverture et export" });
    await within(panel).findByAltText("Aperçu de la couverture");

    await user.selectOptions(within(panel).getByLabelText("Plan de la couverture"), "sh2");
    await waitFor(() =>
      expect(commands.coverPreview).toHaveBeenLastCalledWith(SERIES_ID, EPISODE_ID, "sh2", null),
    );
    const title = within(panel).getByLabelText("Titre de la couverture");
    expect(title).toHaveAttribute("placeholder", "Le téléphone rose");
    await user.type(title, "Le rose{Enter}");
    await waitFor(() =>
      expect(commands.coverPreview).toHaveBeenLastCalledWith(
        SERIES_ID,
        EPISODE_ID,
        "sh2",
        "Le rose",
      ),
    );
    expect(commands.editUpdate).not.toHaveBeenCalled(); // the preview saves nothing

    await user.click(within(panel).getByRole("button", { name: "Exporter" }));

    await waitFor(() => expect(commands.exportRender).toHaveBeenCalled());
    expect(commands.editUpdate).toHaveBeenCalledWith(SERIES_ID, EPISODE_ID, {
      cover: { shotId: "sh2", title: "Le rose" },
    });
    // What is exported is what the preview showed: the cover is saved first.
    expect(commands.editUpdate.mock.invocationCallOrder[0]).toBeLessThan(
      Math.min(...commands.exportRender.mock.invocationCallOrder),
    );
  });

  it("does not export when saving the cover failed", async () => {
    const user = userEvent.setup();
    commands.editUpdate.mockRejectedValue(
      makeError({ kind: "Validation", i18nKey: "errors.validation", params: {} }),
    );
    renderEdit();
    const panel = await screen.findByRole("region", { name: "Couverture et export" });
    await within(panel).findByAltText("Aperçu de la couverture");
    await user.selectOptions(within(panel).getByLabelText("Plan de la couverture"), "sh3");

    await user.click(within(panel).getByRole("button", { name: "Exporter" }));

    expect(await within(panel).findByRole("alert")).toBeInTheDocument();
    expect(commands.exportRender).not.toHaveBeenCalled();
  });

  it("can be cancelled, and says so calmly", async () => {
    const user = userEvent.setup();
    commands.exportRender.mockResolvedValue("r2");
    commands.renderCancel.mockResolvedValue(true);
    renderEdit();
    const panel = await screen.findByRole("region", { name: "Couverture et export" });
    await user.click(within(panel).getByRole("button", { name: "Exporter" }));
    await waitFor(() => expect(commands.exportRender).toHaveBeenCalled());
    act(() => {
      useRenderStore.getState().progress({ renderId: "r2", phase: "cover", progress: 0.02 });
    });

    await user.click(await within(panel).findByRole("button", { name: "Annuler" }));
    expect(commands.renderCancel).toHaveBeenCalledWith("r2");
    act(() => {
      useRenderStore.getState().failed({
        renderId: "r2",
        error: makeError({ kind: "Conflict", i18nKey: "errors.render.cancelled" }),
      });
    });

    expect(await within(panel).findByText("Rendu annulé.")).toBeInTheDocument();
    expect(within(panel).getByRole("button", { name: "Exporter" })).toBeInTheDocument();
    expect(within(panel).queryByText("Export terminé")).not.toBeInTheDocument();
  });

  it("explains an export that cannot be made (a shot without video)", async () => {
    const user = userEvent.setup();
    commands.exportRender.mockRejectedValue(
      makeError({
        kind: "Validation",
        i18nKey: "errors.timeline.missingVideo",
        params: { shotId: "sh3", shotIndex: 2 },
      }),
    );
    renderEdit();
    const panel = await screen.findByRole("region", { name: "Couverture et export" });

    await user.click(within(panel).getByRole("button", { name: "Exporter" }));

    expect(await within(panel).findByRole("alert")).toHaveTextContent(
      "Le plan 3 n'a pas encore sa vidéo",
    );
  });

  it("is the whole export step once the episode is exported", async () => {
    renderWithClient(
      <ExportStage series={makeSeries()} episode={makeEpisode({ stage: "Exported" })} />,
    );

    const panel = await screen.findByRole("region", { name: "Couverture et export" });
    expect(within(panel).getByRole("button", { name: "Exporter à nouveau" })).toBeInTheDocument();
    expect(within(panel).getByText(/déjà été exporté/)).toBeInTheDocument();
    expect(
      within(panel).getByText("Active l'étiquette « Contenu généré par IA » dans TikTok."),
    ).toBeInTheDocument();
  });

  describe("an episode with a voice under a non-commercial licence (FR-041)", () => {
    const VOXTRAL: NonCommercialUse = {
      model: "voix/voxtral",
      displayName: "Voxtral local (gratuit, usage non commercial)",
      license: "CC BY-NC 4.0",
      capability: "Voice",
      shots: [
        { shotId: "sh2", index: 1 },
        { shotId: "sh3", index: 4 },
      ],
    };

    it("asks the engine first, and exports at once when nothing is concerned", async () => {
      const user = userEvent.setup();
      commands.exportRender.mockResolvedValue("r2");
      renderEdit();
      const panel = await screen.findByRole("region", { name: "Couverture et export" });

      await user.click(within(panel).getByRole("button", { name: "Exporter" }));

      await waitFor(() =>
        expect(commands.exportRender).toHaveBeenCalledWith(SERIES_ID, EPISODE_ID, false),
      );
      expect(commands.episodeNoncommercialModels).toHaveBeenCalledWith(SERIES_ID, EPISODE_ID);
      expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument();
    });

    it("lists the models, their licence and the shots, and exports nothing yet", async () => {
      const user = userEvent.setup();
      commands.episodeNoncommercialModels.mockResolvedValue([VOXTRAL]);
      renderEdit();
      const panel = await screen.findByRole("region", { name: "Couverture et export" });

      await user.click(within(panel).getByRole("button", { name: "Exporter" }));

      const dialog = await screen.findByRole("alertdialog", {
        name: "Voix sous licence non commerciale",
      });
      expect(within(dialog).getByText(/Voxtral local/)).toBeInTheDocument();
      expect(within(dialog).getByText(/CC BY-NC 4\.0/)).toBeInTheDocument();
      // Positions in the script count from 0: the user reads « plan 2 » and « plan 5 ».
      expect(within(dialog).getByText(/plan 2, plan 5/)).toBeInTheDocument();
      // What it means for a monetised TikTok, and how to avoid the question.
      expect(within(dialog).getByText(/monétisée/)).toBeInTheDocument();
      expect(within(dialog).getByText(/remplacez ces voix/)).toBeInTheDocument();
      expect(commands.exportRender).not.toHaveBeenCalled();
      // Nothing is generated, nothing is paid.
      expect(commands.musicGenerate).not.toHaveBeenCalled();
      expect(commands.sfxGenerate).not.toHaveBeenCalled();
    });

    it("exports nothing when the user cancels, and asks again next time", async () => {
      const user = userEvent.setup();
      commands.episodeNoncommercialModels.mockResolvedValue([VOXTRAL]);
      commands.exportRender.mockResolvedValue("r2");
      renderEdit();
      const panel = await screen.findByRole("region", { name: "Couverture et export" });
      await user.click(within(panel).getByRole("button", { name: "Exporter" }));
      const dialog = await screen.findByRole("alertdialog");

      await user.click(within(dialog).getByRole("button", { name: "Annuler" }));

      await waitFor(() => expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument());
      expect(commands.exportRender).not.toHaveBeenCalled();
      expect(within(panel).getByRole("button", { name: "Exporter" })).toBeEnabled();

      await user.click(within(panel).getByRole("button", { name: "Exporter" }));
      expect(await screen.findByRole("alertdialog")).toBeInTheDocument();
      expect(commands.exportRender).not.toHaveBeenCalled();
    });

    it("exports with the confirmation once the user accepts", async () => {
      const user = userEvent.setup();
      commands.episodeNoncommercialModels.mockResolvedValue([VOXTRAL]);
      commands.exportRender.mockResolvedValue("r2");
      renderEdit();
      const panel = await screen.findByRole("region", { name: "Couverture et export" });
      await user.click(within(panel).getByRole("button", { name: "Exporter" }));
      const dialog = await screen.findByRole("alertdialog");

      await user.click(within(dialog).getByRole("button", { name: "Exporter quand même" }));

      await waitFor(() =>
        expect(commands.exportRender).toHaveBeenCalledWith(SERIES_ID, EPISODE_ID, true),
      );
      expect(commands.exportRender).toHaveBeenCalledTimes(1);
      await waitFor(() => expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument());
      act(() => {
        useRenderStore.getState().progress({ renderId: "r2", phase: "encode", progress: 0.5 });
      });
      expect(await within(panel).findByText(/Encodage de la vidéo — 50 %/)).toBeInTheDocument();
    });

    it("shows the same question when the engine refuses an export that was not confirmed", async () => {
      const user = userEvent.setup();
      // The list was empty a moment ago (a voice changed since), the engine knows better.
      commands.exportRender.mockRejectedValueOnce(
        makeError({
          kind: "Validation",
          i18nKey: "errors.noncommercialExport",
          params: { models: "voix/voxtral (CC BY-NC 4.0)", uses: [VOXTRAL] },
        }),
      );
      commands.exportRender.mockResolvedValue("r2");
      renderEdit();
      const panel = await screen.findByRole("region", { name: "Couverture et export" });

      await user.click(within(panel).getByRole("button", { name: "Exporter" }));

      const dialog = await screen.findByRole("alertdialog");
      expect(within(dialog).getByText(/plan 2, plan 5/)).toBeInTheDocument();
      // The refusal is the question, not an error under the button.
      expect(within(panel).queryByRole("alert")).not.toBeInTheDocument();

      await user.click(within(dialog).getByRole("button", { name: "Exporter quand même" }));

      await waitFor(() =>
        expect(commands.exportRender).toHaveBeenLastCalledWith(SERIES_ID, EPISODE_ID, true),
      );
      expect(commands.exportRender).toHaveBeenCalledTimes(2);
    });

    it("says what went wrong when the engine cannot tell which models are concerned", async () => {
      const user = userEvent.setup();
      commands.episodeNoncommercialModels.mockRejectedValue(
        makeError({ kind: "NotFound", i18nKey: "errors.notFound" }),
      );
      renderEdit();
      const panel = await screen.findByRole("region", { name: "Couverture et export" });

      await user.click(within(panel).getByRole("button", { name: "Exporter" }));

      expect(await within(panel).findByRole("alert")).toBeInTheDocument();
      expect(commands.exportRender).not.toHaveBeenCalled();
      expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument();
    });

    it("speaks English when the interface does", async () => {
      await i18n.changeLanguage("en");
      try {
        const user = userEvent.setup();
        commands.episodeNoncommercialModels.mockResolvedValue([VOXTRAL]);
        renderEdit();
        const panel = await screen.findByRole("region", { name: "Cover and export" });

        await user.click(within(panel).getByRole("button", { name: "Export" }));

        const dialog = await screen.findByRole("alertdialog", {
          name: "Voices under a non-commercial licence",
        });
        expect(within(dialog).getByText(/shot 2, shot 5/)).toBeInTheDocument();
        expect(within(dialog).getByRole("button", { name: "Export anyway" })).toBeInTheDocument();
        expect(within(dialog).getByRole("button", { name: "Cancel" })).toBeInTheDocument();
      } finally {
        await i18n.changeLanguage("fr");
      }
    });
  });

  it("keeps the result of an export when the step changes under it", async () => {
    // Leaving the montage for the export step unmounts the view that started the export.
    const user = userEvent.setup();
    commands.exportRender.mockResolvedValue("r2");
    const first = renderEdit();
    const panel = await screen.findByRole("region", { name: "Couverture et export" });
    await user.click(within(panel).getByRole("button", { name: "Exporter" }));
    await waitFor(() => expect(commands.exportRender).toHaveBeenCalled());
    first.unmount();
    act(() => {
      useRenderStore.getState().done({
        renderId: "r2",
        outputPath: `${EXPORT_DIR}/episode.mp4`,
        publicationPath: `${EXPORT_DIR}/publication.txt`,
      });
    });

    renderWithClient(
      <ExportStage series={makeSeries()} episode={makeEpisode({ stage: "Exported" })} />,
    );

    expect(await screen.findByText("Export terminé")).toBeInTheDocument();
  });
});

// --------------------------------------------------------------------------------- translations

describe("the messages of the engine for the editing screen", () => {
  const KEYS = [
    "errors.timeline.noShots",
    "errors.timeline.missingVideo",
    "errors.timeline.missingVideoDuration",
    "errors.timeline.invalidTrim",
    "errors.timeline.missingVoice",
    "errors.timeline.missingVoiceDuration",
    "errors.timeline.unknownTake",
    "errors.render.inProgress",
    "errors.render.cancelled",
    "errors.render.emptyTimeline",
    "errors.render.missingInput",
    "errors.render.spawn",
    "errors.render.ffmpegFailed",
    "errors.render.io",
    "errors.cover.noKeyframe",
    "errors.cover.shotWithoutKeyframe",
    "errors.media.kindNotSupported",
    "errors.media.unreadable",
    "errors.noSfxModel",
    "errors.noMusicModel",
    "violations.rights.required",
    "violations.media.missing",
    "violations.media.unknown",
    "violations.media.invalid",
    "violations.shotId.unknown",
    "violations.inS.outOfRange",
    "violations.atS.outOfRange",
    "violations.volumeDb.outOfRange",
    "violations.voiceVolumeDb.outOfRange",
    "violations.sfxVolumeDb.outOfRange",
    "violations.loudnessTargetLufs.outOfRange",
    "violations.maxWordsPerChunk.outOfRange",
  ];

  function has(bundle: unknown, key: string): boolean {
    let node: unknown = bundle;
    for (const part of key.split(".")) {
      if (typeof node !== "object" || node === null || !(part in node)) return false;
      node = (node as Record<string, unknown>)[part];
    }
    return typeof node === "string";
  }

  it.each(KEYS)("has %s in French and in English", (key) => {
    expect(has(fr, key)).toBe(true);
    expect(has(en, key)).toBe(true);
  });

  it("says the number of the shot, counted from 1, whatever the engine counted from", () => {
    const message = errorMessage(
      i18n.t.bind(i18n),
      makeError({
        kind: "Validation",
        i18nKey: "errors.timeline.invalidTrim",
        params: { shotId: "sh1", shotIndex: 0 },
      }),
    );
    expect(message).toContain("plan 1");
  });

  it("has the same keys for the editing screen in both languages", () => {
    const keys = (node: unknown, prefix = ""): string[] =>
      typeof node === "object" && node !== null
        ? Object.entries(node).flatMap(([name, child]) => keys(child, `${prefix}${name}.`))
        : [prefix];
    expect(keys(en.episode.edit).sort()).toEqual(keys(fr.episode.edit).sort());
  });
});
