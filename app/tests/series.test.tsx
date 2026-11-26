import { QueryClientProvider } from "@tanstack/react-query";
import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { createMemoryRouter, RouterProvider, useParams } from "react-router";
import type {
  Branding,
  Character,
  ModelSpec,
  ProviderInfo,
  Series,
  SeriesSummary,
  SetLocation,
  VoiceInfo,
  VoicePage,
} from "@/bindings";
import { TooltipProvider } from "@/components/ui/tooltip";
import { isVideoPath } from "@/features/series/files";
import { voiceModelOf, voiceNonCommercialLicense } from "@/features/series/voiceLicense";
import { voiceProviders } from "@/features/series/voiceProviders";
import { createTestQueryClient, makeError, plainSpaces } from "./helpers";

type DragHandler = (event: { payload: unknown }) => void;

const mocks = vi.hoisted(() => ({
  commands: {
    mediaBaseUrl: vi.fn(),
    settingsGet: vi.fn(),
    providersList: vi.fn(),
    seriesList: vi.fn(),
    seriesCreate: vi.fn(),
    seriesGet: vi.fn(),
    seriesUpdate: vi.fn(),
    seriesFolder: vi.fn(),
    seriesImportStyleImage: vi.fn(),
    seriesRemoveStyleImage: vi.fn(),
    characterCreate: vi.fn(),
    characterUpdate: vi.fn(),
    characterImportImage: vi.fn(),
    characterRemoveImage: vi.fn(),
    characterDelete: vi.fn(),
    setCreate: vi.fn(),
    setUpdate: vi.fn(),
    setImportImage: vi.fn(),
    setRemoveImage: vi.fn(),
    setDelete: vi.fn(),
    brandingImport: vi.fn(),
    brandingUpdate: vi.fn(),
    brandingAudioDuration: vi.fn(),
    voicesList: vi.fn(),
    catalogList: vi.fn(),
    estimateVoicePreview: vi.fn(),
    voicePreview: vi.fn(),
  },
  pickFiles: vi.fn(),
  drag: { handler: undefined as DragHandler | undefined, handlers: [] as DragHandler[] },
}));
vi.mock("@/bindings", () => ({ commands: mocks.commands }));
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: mocks.pickFiles }));
vi.mock("@tauri-apps/api/webview", () => ({
  getCurrentWebview: () => ({
    onDragDropEvent: async (handler: DragHandler) => {
      mocks.drag.handler = handler;
      mocks.drag.handlers.push(handler);
      return () => {
        mocks.drag.handler = undefined;
        mocks.drag.handlers = mocks.drag.handlers.filter((other) => other !== handler);
      };
    },
  }),
}));

import { SeriesListPage } from "@/features/series/SeriesListPage";
import { SeriesPage } from "@/features/series/SeriesPage";
import { VoiceCreationSlot } from "@/features/series/VoiceCreationSlot";
import i18n from "@/i18n";
import en from "@/i18n/en.json";
import fr from "@/i18n/fr.json";

const commands = mocks.commands;
/** The same object, for the commands a test adds or removes (the bindings of later tasks). */
const extraCommands = mocks.commands as Record<string, unknown>;

// ------------------------------------------------------------------------------------ fixtures

const BASE = "http://127.0.0.1:5123/tok/";
const FOLDER = "series/mr-lonely-0193b2c4";
const SAMPLE_URL = "https://storage.googleapis.com/eleven-public-prod/premade/rachel.mp3";

const HERO: Character = {
  id: "c1",
  name: "Mr Lonely",
  description: "Quinquagénaire blasé en peignoir bleu.",
  referenceImages: ["characters/c1/ref-01.png"],
  voice: null,
};
const SALON: SetLocation = {
  id: "d1",
  name: "Salon au rideau jaune",
  description: "Un salon années 70.",
  referenceImages: [],
};

function makeSeries(overrides: Partial<Series> = {}): Series {
  return {
    schemaVersion: 1,
    id: "s1",
    name: "Mr Lonely Comedy",
    language: "fr-FR",
    style: { prompt: "Dessin animé 2D, gros contours noirs.", images: [] },
    bible: "Mr Lonely est blasé.",
    defaultBudgetCap: null,
    characters: [],
    sets: [],
    branding: null,
    backgroundMusic: [],
    createdAt: "2026-11-25T10:00:00Z",
    updatedAt: "2026-11-26T09:30:00Z",
    ...overrides,
  };
}

const ELEVENLABS: ProviderInfo = {
  id: "elevenlabs",
  displayName: "ElevenLabs",
  capabilities: ["Voice", "Music", "Sfx"],
  needsKey: true,
  hasKey: true,
  status: "Connected",
  lastVerifiedAt: "2026-11-26T10:00:00Z",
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

const RACHEL: VoiceInfo = {
  voiceId: "21m00Tcm4TlvDq8ikWAM",
  name: "Rachel",
  labels: { accent: "american", gender: "female" },
  previewUrl: SAMPLE_URL,
  languages: ["en"],
};
const ADAM: VoiceInfo = {
  voiceId: "pNInz6obpgDQGcFmaJgB",
  name: "Adam",
  labels: { gender: "male" },
  previewUrl: null,
  languages: ["en"],
};
const BELLA: VoiceInfo = {
  voiceId: "EXAVITQu4vr4xnSDxMaL",
  name: "Bella",
  labels: {},
  previewUrl: null,
  languages: [],
};
/** The local voice service: no key, free, running (its last check found it). */
const VOIX: ProviderInfo = {
  id: "voix",
  displayName: "voix (local)",
  capabilities: ["Voice"],
  needsKey: false,
  hasKey: false,
  status: "Connected",
  lastVerifiedAt: "2026-11-26T10:00:00Z",
  defaultBaseUrl: "http://127.0.0.1:8767",
};
const VOXTRAL_FR: VoiceInfo = {
  voiceId: "voxtral:fr_female",
  name: "Voxtral · FR female",
  labels: { engine: "voxtral", gender: "female" },
  previewUrl: null,
  languages: ["fr"],
};
const MING_CONTEUSE: VoiceInfo = {
  voiceId: "ming:style:conteuse",
  name: "Ming · conteuse",
  labels: { engine: "ming", style: "conteuse" },
  previewUrl: null,
  languages: ["fr", "en"],
};
const VOXTRAL_MODEL: ModelSpec = {
  provider: "voix",
  modelId: "voxtral",
  capability: "Voice",
  displayName: "Voxtral local (gratuit, usage non commercial)",
  pricing: { kind: "PerThousandChars", usdMicrosPer1kChars: 0 },
  license: { name: "CC BY-NC 4.0", commercialUse: false },
};
const MING_MODEL: ModelSpec = {
  provider: "voix",
  modelId: "ming",
  capability: "Voice",
  displayName: "Ming local (gratuit, voix décrite)",
  pricing: { kind: "PerThousandChars", usdMicrosPer1kChars: 0 },
  license: { name: "MIT", commercialUse: true },
};
const LOCAL_VOICES: VoicePage = { voices: [VOXTRAL_FR, MING_CONTEUSE], nextCursor: null };
const PAGE_1: VoicePage = { voices: [RACHEL, ADAM], nextCursor: "page-2" };
const PAGE_2: VoicePage = { voices: [BELLA], nextCursor: null };

const BRANDING: Branding = {
  logo: null,
  intro: { media: "branding/intro.png", audio: null, durationS: 3, position: "AfterFirstShot" },
  endCard: null,
  audioFiles: ["branding/audio-01.mp3"],
};

function violation(path: string, code: string, params: Record<string, string> = {}) {
  return { path, code, params };
}

function validationError(...violations: ReturnType<typeof violation>[]) {
  return makeError({
    kind: "Validation",
    i18nKey: "errors.validation",
    params: { count: violations.length, violations },
  });
}

// ----------------------------------------------------------------------------------- rendering

function Marker() {
  const { seriesId } = useParams();
  return <p>Page de la série {seriesId}</p>;
}

function renderRoute(initialPath: string) {
  const client = createTestQueryClient();
  const router = createMemoryRouter(
    [
      { path: "/", element: <SeriesListPage /> },
      { path: "/series/:seriesId", element: <SeriesPage /> },
      { path: "/created/:seriesId", element: <Marker /> },
      { path: "/settings", element: <p>Page des réglages</p> },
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

/** The series page of `series`, on the tab called `tab` (the first one when absent). */
async function renderSeries(series: Series, tab?: string) {
  commands.seriesGet.mockResolvedValue(series);
  const view = renderRoute(`/series/${series.id}`);
  if (tab) {
    await userEvent.click(await screen.findByRole("tab", { name: tab }));
  }
  return view;
}

type TauriWindow = Window & { __TAURI_INTERNALS__?: unknown };

beforeAll(() => {
  // jsdom lacks what Radix needs to open a select or scroll an item into view.
  Element.prototype.hasPointerCapture ??= () => false;
  Element.prototype.setPointerCapture ??= () => undefined;
  Element.prototype.releasePointerCapture ??= () => undefined;
  Element.prototype.scrollIntoView ??= () => undefined;
});

beforeEach(() => {
  for (const command of Object.values(commands)) command.mockReset();
  mocks.pickFiles.mockReset();
  mocks.drag.handler = undefined;
  mocks.drag.handlers = [];
  commands.mediaBaseUrl.mockResolvedValue(BASE);
  commands.seriesFolder.mockResolvedValue(FOLDER);
  commands.seriesList.mockResolvedValue([]);
  commands.settingsGet.mockResolvedValue({ defaultBudgetCap: 25_000_000 });
  commands.providersList.mockResolvedValue([FAL, ELEVENLABS]);
  commands.catalogList.mockResolvedValue([VOXTRAL_MODEL, MING_MODEL]);
  commands.voicesList.mockImplementation(
    async (provider: string, _search: string | null, cursor: string | null) =>
      provider === "voix" ? LOCAL_VOICES : cursor === "page-2" ? PAGE_2 : PAGE_1,
  );
  commands.brandingAudioDuration.mockResolvedValue(44.4);
});

afterEach(() => {
  delete (window as TauriWindow).__TAURI_INTERNALS__;
  vi.restoreAllMocks();
});

// -------------------------------------------------------------------------------- series list

describe("SeriesListPage", () => {
  it("shows a card per series with its episodes and its last change, linked to the series", async () => {
    const summaries: SeriesSummary[] = [
      { id: "s1", name: "Mr Lonely Comedy", episodeCount: 3, updatedAt: "2026-11-26T09:30:00Z" },
      { id: "s2", name: "Les Voisins", episodeCount: 1, updatedAt: "2026-11-20T08:00:00Z" },
    ];
    commands.seriesList.mockResolvedValue(summaries);

    renderRoute("/");

    expect(screen.getByRole("heading", { level: 1, name: "Séries" })).toBeInTheDocument();
    const lonely = await screen.findByRole("link", { name: /Mr Lonely Comedy/ });
    expect(lonely).toHaveAttribute("href", "/series/s1");
    expect(within(lonely).getByText("3 épisodes")).toBeInTheDocument();
    expect(within(lonely).getByText(/Modifiée le .*2026/)).toBeInTheDocument();
    const voisins = screen.getByRole("link", { name: /Les Voisins/ });
    expect(within(voisins).getByText("1 épisode")).toBeInTheDocument();
  });

  it("invites to create a first series when there is none", async () => {
    renderRoute("/");

    expect(await screen.findByText(/Aucune série pour le moment/)).toBeInTheDocument();
    expect(screen.getAllByRole("button", { name: "Nouvelle série" }).length).toBeGreaterThan(0);
  });

  it("creates a series from its name and language, then opens it", async () => {
    const user = userEvent.setup();
    commands.seriesCreate.mockResolvedValue(makeSeries({ id: "s-new", name: "Mr Lonely Comedy" }));
    const { router } = renderRoute("/");
    await screen.findByText(/Aucune série pour le moment/);

    await user.click(screen.getAllByRole("button", { name: "Nouvelle série" })[0] as HTMLElement);
    const dialog = await screen.findByRole("dialog", { name: "Nouvelle série" });
    await user.type(within(dialog).getByLabelText("Nom de la série"), "Mr Lonely Comedy");
    const language = within(dialog).getByLabelText("Langue des vidéos");
    expect(language).toHaveValue("fr-FR");
    await user.selectOptions(language, "en-US");
    await user.click(within(dialog).getByRole("button", { name: "Créer la série" }));

    await waitFor(() =>
      expect(commands.seriesCreate).toHaveBeenCalledWith("Mr Lonely Comedy", "en-US", null, null),
    );
    await waitFor(() => expect(router.state.location.pathname).toBe("/series/s-new"));
  });

  it("explains a refused name in plain words and keeps the dialog open", async () => {
    const user = userEvent.setup();
    commands.seriesCreate.mockRejectedValue(validationError(violation("name", "name.empty")));
    renderRoute("/");
    await screen.findByText(/Aucune série pour le moment/);

    await user.click(screen.getAllByRole("button", { name: "Nouvelle série" })[0] as HTMLElement);
    const dialog = await screen.findByRole("dialog", { name: "Nouvelle série" });
    await user.click(within(dialog).getByRole("button", { name: "Créer la série" }));

    expect(await within(dialog).findByRole("alert")).toHaveTextContent("Le nom est obligatoire");
    expect(screen.getByRole("dialog", { name: "Nouvelle série" })).toBeInTheDocument();
  });

  it("speaks English when the interface does", async () => {
    await i18n.changeLanguage("en");
    commands.seriesList.mockResolvedValue([
      { id: "s1", name: "Mr Lonely Comedy", episodeCount: 2, updatedAt: "2026-11-26T09:30:00Z" },
    ]);

    renderRoute("/");

    expect(await screen.findByText("2 episodes")).toBeInTheDocument();
    expect(screen.getByRole("heading", { level: 1, name: "Series" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "New series" })).toBeInTheDocument();
  });
});

// ------------------------------------------------------------------------- series, style, bible

describe("SeriesPage: the page and its tabs", () => {
  it("shows the series and its four tabs", async () => {
    await renderSeries(makeSeries());

    expect(
      await screen.findByRole("heading", { level: 1, name: "Mr Lonely Comedy" }),
    ).toBeInTheDocument();
    for (const tab of ["Style & bible", "Personnages", "Décors", "Habillage"]) {
      expect(screen.getByRole("tab", { name: tab })).toBeInTheDocument();
    }
    expect(screen.getByRole("link", { name: "Toutes les séries" })).toHaveAttribute("href", "/");
  });

  it("says when the series cannot be read", async () => {
    commands.seriesGet.mockRejectedValue(
      makeError({ kind: "NotFound", i18nKey: "errors.notFound" }),
    );

    renderRoute("/series/unknown");

    expect(await screen.findByRole("alert")).toHaveTextContent("Introuvable");
    expect(screen.getByRole("heading", { level: 1, name: "Série" })).toBeInTheDocument();
  });
});

describe("SeriesPage: style and bible", () => {
  it("edits the style prompt and the bible, which says what to write in it", async () => {
    const user = userEvent.setup();
    const styled = makeSeries({ style: { prompt: "Flat 2D.", images: [] } });
    commands.seriesUpdate
      .mockResolvedValueOnce(styled)
      .mockResolvedValueOnce({ ...styled, bible: "Nouvelle bible." });
    await renderSeries(makeSeries());

    const style = await screen.findByLabelText("Style visuel (texte)");
    expect(style).toHaveValue("Dessin animé 2D, gros contours noirs.");
    const bible = screen.getByLabelText("Bible de la série");
    expect(bible).toHaveValue("Mr Lonely est blasé.");
    expect(
      screen.getByText(/concept, personnalités, registre de langue, running gags/i),
    ).toBeInTheDocument();

    await user.clear(style);
    await user.type(style, "Flat 2D.");
    await user.click(screen.getByRole("button", { name: "Enregistrer le style" }));
    await waitFor(() =>
      expect(commands.seriesUpdate).toHaveBeenCalledWith("s1", { stylePrompt: "Flat 2D." }),
    );

    await user.clear(bible);
    await user.type(bible, "Nouvelle bible.");
    await user.click(screen.getByRole("button", { name: "Enregistrer la bible" }));
    await waitFor(() =>
      expect(commands.seriesUpdate).toHaveBeenCalledWith("s1", { bible: "Nouvelle bible." }),
    );
  });

  it("sets and clears the default spending cap of the episodes", async () => {
    const user = userEvent.setup();
    commands.seriesUpdate.mockResolvedValue(makeSeries({ defaultBudgetCap: 5_000_000 }));
    await renderSeries(makeSeries());

    const cap = await screen.findByLabelText("Plafond par épisode (en dollars)");
    expect(cap).toHaveValue(null);
    expect(await screen.findByText(/plafond général des Réglages/)).toBeInTheDocument();
    await user.type(cap, "5");
    await user.click(screen.getByRole("button", { name: "Enregistrer le plafond" }));
    await waitFor(() =>
      expect(commands.seriesUpdate).toHaveBeenCalledWith("s1", { defaultBudgetCap: 5_000_000 }),
    );

    await waitFor(() => expect(cap).toHaveValue(5));
    await user.clear(cap);
    await user.click(screen.getByRole("button", { name: "Enregistrer le plafond" }));
    await waitFor(() =>
      expect(commands.seriesUpdate).toHaveBeenLastCalledWith("s1", { defaultBudgetCap: null }),
    );
  });

  it("renames the series and changes the language of its videos", async () => {
    const user = userEvent.setup();
    commands.seriesUpdate.mockResolvedValue(makeSeries({ name: "Mr Lonely Show" }));
    await renderSeries(makeSeries());

    const name = await screen.findByLabelText("Nom de la série");
    await user.clear(name);
    await user.type(name, "Mr Lonely Show");
    await user.selectOptions(screen.getByLabelText("Langue des vidéos"), "en-US");
    await user.click(screen.getByRole("button", { name: "Enregistrer les informations" }));

    await waitFor(() =>
      expect(commands.seriesUpdate).toHaveBeenCalledWith("s1", {
        name: "Mr Lonely Show",
        language: "en-US",
      }),
    );
  });

  it("imports style images with the file dialog and shows them, from the series folder", async () => {
    const user = userEvent.setup();
    const withImage = makeSeries({ style: { prompt: "", images: ["style/style-01.png"] } });
    commands.seriesImportStyleImage.mockResolvedValue(withImage);
    mocks.pickFiles.mockResolvedValue(["/home/me/mood.png", "/home/me/mood2.png"]);
    await renderSeries(makeSeries());

    await user.click(await screen.findByRole("button", { name: "Importer des images de style" }));

    await waitFor(() => expect(commands.seriesImportStyleImage).toHaveBeenCalledTimes(2));
    expect(commands.seriesImportStyleImage).toHaveBeenNthCalledWith(1, "s1", "/home/me/mood.png");
    expect(commands.seriesImportStyleImage).toHaveBeenNthCalledWith(2, "s1", "/home/me/mood2.png");
    expect(mocks.pickFiles).toHaveBeenCalledWith(
      expect.objectContaining({
        multiple: true,
        filters: [expect.objectContaining({ extensions: ["png", "jpg", "jpeg", "webp"] })],
      }),
    );
    const image = await screen.findByRole("img", { name: "Image de style 1" });
    expect(image).toHaveAttribute("src", `${BASE}${FOLDER}/style/style-01.png`);
  });

  it("removes a style image", async () => {
    const user = userEvent.setup();
    commands.seriesRemoveStyleImage.mockResolvedValue(makeSeries());
    await renderSeries(makeSeries({ style: { prompt: "", images: ["style/style-01.png"] } }));

    await user.click(await screen.findByRole("button", { name: "Retirer l'image de style 1" }));

    await waitFor(() =>
      expect(commands.seriesRemoveStyleImage).toHaveBeenCalledWith("s1", "style/style-01.png"),
    );
    await waitFor(() => expect(screen.queryByRole("img", { name: "Image de style 1" })).toBeNull());
  });

  it("imports the images dropped on the zone, when the window gives their paths", async () => {
    (window as TauriWindow).__TAURI_INTERNALS__ = {};
    commands.seriesImportStyleImage.mockResolvedValue(makeSeries());
    await renderSeries(makeSeries());
    await screen.findByRole("button", { name: "Importer des images de style" });
    await waitFor(() => expect(mocks.drag.handler).toBeDefined());

    act(() => {
      mocks.drag.handler?.({
        payload: { type: "drop", paths: ["/home/me/a.webp"], position: { x: 0, y: 0 } },
      });
    });

    await waitFor(() =>
      expect(commands.seriesImportStyleImage).toHaveBeenCalledWith("s1", "/home/me/a.webp"),
    );
  });

  it("explains a file the engine refuses, translated", async () => {
    const user = userEvent.setup();
    commands.seriesImportStyleImage.mockRejectedValue(
      makeError({ kind: "Validation", i18nKey: "errors.unsupportedMedia" }),
    );
    mocks.pickFiles.mockResolvedValue(["/home/me/notes.txt"]);
    await renderSeries(makeSeries());

    await user.click(await screen.findByRole("button", { name: "Importer des images de style" }));

    expect(await screen.findByRole("alert")).toHaveTextContent(
      "Ce format de média n'est pas pris en charge",
    );
  });
});

// ------------------------------------------------------------------------------- characters

describe("SeriesPage: characters", () => {
  it("shows a card per character with its first image and its voice", async () => {
    const withVoice: Character = {
      ...HERO,
      voice: {
        provider: "elevenlabs",
        voiceId: "v1",
        voiceName: "Rachel",
        origin: { kind: "Library" },
        settings: {},
      },
    };
    const bare: Character = {
      id: "c2",
      name: "Bleu",
      description: "Perruche.",
      referenceImages: [],
    };
    await renderSeries(makeSeries({ characters: [withVoice, bare] }), "Personnages");

    const hero = await screen.findByRole("button", { name: /Mr Lonely/ });
    expect(within(hero).getByText("Voix : Rachel")).toBeInTheDocument();
    expect(within(hero).getByRole("img")).toHaveAttribute(
      "src",
      `${BASE}${FOLDER}/characters/c1/ref-01.png`,
    );
    const blue = screen.getByRole("button", { name: /Bleu/ });
    expect(within(blue).getByText("Sans voix")).toBeInTheDocument();
    expect(within(blue).queryByRole("img")).toBeNull();
  });

  it("adds a character, then imports an image for it with the file dialog", async () => {
    const user = userEvent.setup();
    const created = makeSeries({
      characters: [{ id: "c1", name: "Mr Lonely", description: "Blasé.", referenceImages: [] }],
    });
    commands.characterCreate.mockResolvedValue(created);
    commands.characterImportImage.mockResolvedValue(makeSeries({ characters: [HERO] }));
    mocks.pickFiles.mockResolvedValue(["/home/me/mr-lonely.png"]);
    await renderSeries(makeSeries(), "Personnages");

    await user.click(await screen.findByRole("button", { name: "Ajouter un personnage" }));
    const dialog = await screen.findByRole("dialog", { name: "Nouveau personnage" });
    await user.type(within(dialog).getByLabelText("Nom"), "Mr Lonely");
    await user.type(within(dialog).getByLabelText("Description"), "Blasé.");
    await user.click(within(dialog).getByRole("button", { name: "Ajouter le personnage" }));

    await waitFor(() =>
      expect(commands.characterCreate).toHaveBeenCalledWith("s1", "Mr Lonely", "Blasé."),
    );
    // The editor of the new character opens, with the reminder about the images.
    expect(await screen.findByText(/un seul personnage, sans texte incrusté/i)).toBeInTheDocument();
    expect(screen.getByRole("heading", { level: 2, name: "Mr Lonely" })).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "Importer des images" }));

    await waitFor(() =>
      expect(commands.characterImportImage).toHaveBeenCalledWith(
        "s1",
        "c1",
        "/home/me/mr-lonely.png",
      ),
    );
    const image = await screen.findByRole("img", { name: "Image de référence 1" });
    expect(image).toHaveAttribute("src", `${BASE}${FOLDER}/characters/c1/ref-01.png`);
  });

  it("removes a reference image", async () => {
    const user = userEvent.setup();
    commands.characterRemoveImage.mockResolvedValue(
      makeSeries({ characters: [{ ...HERO, referenceImages: [] }] }),
    );
    await renderSeries(makeSeries({ characters: [HERO] }), "Personnages");
    await user.click(await screen.findByRole("button", { name: /Mr Lonely/ }));

    await user.click(await screen.findByRole("button", { name: "Retirer l'image de référence 1" }));

    await waitFor(() =>
      expect(commands.characterRemoveImage).toHaveBeenCalledWith(
        "s1",
        "c1",
        "characters/c1/ref-01.png",
      ),
    );
  });

  it("saves the name and the description of a character", async () => {
    const user = userEvent.setup();
    commands.characterUpdate.mockResolvedValue(
      makeSeries({ characters: [{ ...HERO, name: "Mr Lonely 2" }] }),
    );
    await renderSeries(makeSeries({ characters: [HERO] }), "Personnages");
    await user.click(await screen.findByRole("button", { name: /Mr Lonely/ }));

    const name = await screen.findByLabelText("Nom");
    expect(name).toHaveValue("Mr Lonely");
    await user.clear(name);
    await user.type(name, "Mr Lonely 2");
    await user.click(screen.getByRole("button", { name: "Enregistrer les informations" }));

    await waitFor(() =>
      expect(commands.characterUpdate).toHaveBeenCalledWith("s1", "c1", { name: "Mr Lonely 2" }),
    );
  });

  it("explains a refused name (already used) next to the form", async () => {
    const user = userEvent.setup();
    commands.characterUpdate.mockRejectedValue(
      validationError(violation("characters[1].name", "name.duplicate")),
    );
    await renderSeries(makeSeries({ characters: [HERO] }), "Personnages");
    await user.click(await screen.findByRole("button", { name: /Mr Lonely/ }));

    await user.type(await screen.findByLabelText("Nom"), "!");
    await user.click(screen.getByRole("button", { name: "Enregistrer les informations" }));

    expect(await screen.findByRole("alert")).toHaveTextContent(
      "Un autre élément porte déjà ce nom",
    );
  });

  it("refuses to delete a character that episodes use, and lists them", async () => {
    const user = userEvent.setup();
    commands.characterDelete.mockRejectedValue(
      makeError({
        kind: "Conflict",
        i18nKey: "errors.characterInUse",
        params: { name: "Mr Lonely", episodes: ["Le téléphone rose", "Le dîner raté"] },
      }),
    );
    await renderSeries(makeSeries({ characters: [HERO] }), "Personnages");
    await user.click(await screen.findByRole("button", { name: /Mr Lonely/ }));

    await user.click(await screen.findByRole("button", { name: "Supprimer le personnage" }));
    const dialog = await screen.findByRole("alertdialog", { name: /Supprimer Mr Lonely/ });
    await user.click(within(dialog).getByRole("button", { name: "Supprimer" }));

    await waitFor(() => expect(commands.characterDelete).toHaveBeenCalledWith("s1", "c1"));
    const alert = await within(dialog).findByRole("alert");
    expect(alert).toHaveTextContent("Mr Lonely");
    expect(alert).toHaveTextContent("utilisé par des épisodes");
    const episodes = within(dialog)
      .getAllByRole("listitem")
      .map((item) => item.textContent);
    expect(episodes).toEqual(["Le téléphone rose", "Le dîner raté"]);
  });

  it("deletes a character and comes back to the list", async () => {
    const user = userEvent.setup();
    commands.characterDelete.mockResolvedValue(makeSeries({ characters: [] }));
    await renderSeries(makeSeries({ characters: [HERO] }), "Personnages");
    await user.click(await screen.findByRole("button", { name: /Mr Lonely/ }));

    await user.click(await screen.findByRole("button", { name: "Supprimer le personnage" }));
    const dialog = await screen.findByRole("alertdialog");
    await user.click(within(dialog).getByRole("button", { name: "Supprimer" }));

    expect(await screen.findByText(/Aucun personnage pour le moment/)).toBeInTheDocument();
  });
});

// ------------------------------------------------------------------------------------ voices

describe("SeriesPage: the voice of a character", () => {
  async function openPicker(series: Series = makeSeries({ characters: [HERO] })) {
    const user = userEvent.setup();
    await renderSeries(series, "Personnages");
    await user.click(await screen.findByRole("button", { name: /Mr Lonely/ }));
    await user.click(await screen.findByRole("button", { name: "Choisir une voix" }));
    const dialog = await screen.findByRole("dialog", { name: "Choisir une voix" });
    return { user, dialog };
  }

  it("lists the voices of the voice service, page after page, and assigns the chosen one", async () => {
    commands.characterUpdate.mockResolvedValue(makeSeries({ characters: [HERO] }));
    const { user, dialog } = await openPicker();

    expect(await within(dialog).findByRole("listitem", { name: "Rachel" })).toBeInTheDocument();
    expect(within(dialog).getByRole("listitem", { name: "Adam" })).toBeInTheDocument();
    expect(within(dialog).getByText("american")).toBeInTheDocument();
    expect(commands.voicesList).toHaveBeenCalledWith("elevenlabs", null, null);
    expect(within(dialog).queryByRole("listitem", { name: "Bella" })).toBeNull();

    await user.click(within(dialog).getByRole("button", { name: "Voir plus de voix" }));
    expect(await within(dialog).findByRole("listitem", { name: "Bella" })).toBeInTheDocument();
    expect(commands.voicesList).toHaveBeenLastCalledWith("elevenlabs", null, "page-2");
    expect(within(dialog).queryByRole("button", { name: "Voir plus de voix" })).toBeNull();

    await user.click(
      within(within(dialog).getByRole("listitem", { name: "Rachel" })).getByRole("button", {
        name: "Attribuer",
      }),
    );

    await waitFor(() =>
      expect(commands.characterUpdate).toHaveBeenCalledWith("s1", "c1", {
        voice: {
          provider: "elevenlabs",
          voiceId: "21m00Tcm4TlvDq8ikWAM",
          voiceName: "Rachel",
          origin: { kind: "Library" },
          settings: { stability: 0.5, similarity: 0.75, style: 0, speed: 1 },
        },
      }),
    );
    await waitFor(() =>
      expect(screen.queryByRole("dialog", { name: "Choisir une voix" })).toBeNull(),
    );
  });

  it("searches the library", async () => {
    const { user, dialog } = await openPicker();
    await within(dialog).findByRole("listitem", { name: "Rachel" });

    await user.type(within(dialog).getByLabelText("Rechercher une voix"), "grave{Enter}");

    await waitFor(() =>
      expect(commands.voicesList).toHaveBeenLastCalledWith("elevenlabs", "grave", null),
    );
  });

  it("plays the free sample of the service when it has one", async () => {
    const { user, dialog } = await openPicker();
    const rachel = within(await within(dialog).findByRole("listitem", { name: "Rachel" }));
    const adam = within(within(dialog).getByRole("listitem", { name: "Adam" }));
    expect(adam.queryByRole("button", { name: "Écouter l'échantillon" })).toBeNull();

    await user.click(rachel.getByRole("button", { name: "Écouter l'échantillon" }));

    const player = dialog.querySelector("audio");
    expect(player).not.toBeNull();
    expect(player).toHaveAttribute("src", SAMPLE_URL);
    expect(commands.estimateVoicePreview).not.toHaveBeenCalled();
    expect(commands.voicePreview).not.toHaveBeenCalled();
  });

  it("shows what a preview costs before paying for it, then plays it", async () => {
    commands.estimateVoicePreview.mockResolvedValue(2_300);
    commands.voicePreview.mockResolvedValue({
      audioPath: "previews/voice-ab12.mp3",
      cost: 2_300,
      cached: false,
    });
    const { user, dialog } = await openPicker();
    const rachel = within(await within(dialog).findByRole("listitem", { name: "Rachel" }));

    await user.click(rachel.getByRole("button", { name: "Écouter sur une phrase" }));

    // The cost first: nothing was generated yet.
    const cost = await rachel.findByText(/Coût estimé/);
    expect(plainSpaces(cost.textContent ?? "")).toContain("0,0023 $");
    expect(commands.estimateVoicePreview).toHaveBeenCalledWith(
      "elevenlabs",
      expect.stringContaining("Bonjour"),
    );
    expect(commands.voicePreview).not.toHaveBeenCalled();

    await user.click(rachel.getByRole("button", { name: "Confirmer et écouter" }));

    await waitFor(() =>
      expect(commands.voicePreview).toHaveBeenCalledWith(
        "elevenlabs",
        "21m00Tcm4TlvDq8ikWAM",
        expect.stringContaining("Bonjour"),
        { stability: 0.5, similarity: 0.75, style: 0, speed: 1 },
      ),
    );
    await waitFor(() =>
      expect(dialog.querySelector("audio[src$='previews/voice-ab12.mp3']")).not.toBeNull(),
    );
    expect(dialog.querySelector("audio")).toHaveAttribute("src", `${BASE}previews/voice-ab12.mp3`);
  });

  it("can try the voice on another sentence, and says when a preview is free", async () => {
    commands.estimateVoicePreview.mockResolvedValue(1_000);
    commands.voicePreview.mockResolvedValue({
      audioPath: "previews/voice-cd34.mp3",
      cost: 0,
      cached: true,
    });
    const { user, dialog } = await openPicker();
    const adam = within(await within(dialog).findByRole("listitem", { name: "Adam" }));

    await user.click(adam.getByRole("button", { name: "Écouter sur une phrase" }));
    const sentence = await adam.findByLabelText("Phrase d'essai");
    await user.clear(sentence);
    await user.type(sentence, "Salut la compagnie");
    // The cost shown is the cost of the sentence typed: the button waits for it.
    const confirm = adam.getByRole("button", { name: "Confirmer et écouter" });
    await waitFor(() => expect(confirm).toBeEnabled());
    await user.click(confirm);

    await waitFor(() =>
      expect(commands.voicePreview).toHaveBeenCalledWith(
        "elevenlabs",
        "pNInz6obpgDQGcFmaJgB",
        "Salut la compagnie",
        expect.anything(),
      ),
    );
    expect(await adam.findByText(/déjà généré/i)).toBeInTheDocument();
  });

  it("explains a refused preview", async () => {
    commands.estimateVoicePreview.mockResolvedValue(2_300);
    commands.voicePreview.mockRejectedValue(
      makeError({ kind: "Provider", i18nKey: "errors.provider.noCredit" }),
    );
    const { user, dialog } = await openPicker();
    const rachel = within(await within(dialog).findByRole("listitem", { name: "Rachel" }));

    await user.click(rachel.getByRole("button", { name: "Écouter sur une phrase" }));
    await user.click(await rachel.findByRole("button", { name: "Confirmer et écouter" }));

    expect(await rachel.findByRole("alert")).toHaveTextContent("Le crédit du compte est épuisé");
  });

  it("sends the user to the settings when no voice service is connected", async () => {
    commands.providersList.mockResolvedValue([FAL, { ...ELEVENLABS, hasKey: false }]);
    const user = userEvent.setup();
    await renderSeries(makeSeries({ characters: [HERO] }), "Personnages");
    await user.click(await screen.findByRole("button", { name: /Mr Lonely/ }));

    await user.click(await screen.findByRole("button", { name: "Choisir une voix" }));

    const dialog = await screen.findByRole("dialog", { name: "Choisir une voix" });
    expect(await within(dialog).findByText(/Connectez un service de voix/)).toBeInTheDocument();
    expect(within(dialog).getByRole("link", { name: "Ouvrir les Réglages" })).toHaveAttribute(
      "href",
      "/settings",
    );
    expect(commands.voicesList).not.toHaveBeenCalled();
  });

  it("shows the voice of the character, its settings, and saves them", async () => {
    const voice: NonNullable<Character["voice"]> = {
      provider: "elevenlabs",
      voiceId: "21m00Tcm4TlvDq8ikWAM",
      voiceName: "Rachel",
      origin: { kind: "Library" },
      settings: { stability: 0.4, similarity: 0.8, style: 0.1, speed: 1.1 },
    };
    commands.characterUpdate.mockResolvedValue(makeSeries({ characters: [{ ...HERO, voice }] }));
    const user = userEvent.setup();
    await renderSeries(makeSeries({ characters: [{ ...HERO, voice }] }), "Personnages");
    await user.click(await screen.findByRole("button", { name: /Mr Lonely/ }));

    const section = within(await screen.findByRole("region", { name: "Voix" }));
    expect(section.getByText("Rachel")).toBeInTheDocument();
    expect(section.getByText("Bibliothèque")).toBeInTheDocument();
    const stability = section.getByLabelText("Stabilité");
    expect(stability).toHaveValue("0.4");
    expect(stability).toHaveAttribute("min", "0");
    expect(stability).toHaveAttribute("max", "1");
    const speed = section.getByLabelText("Vitesse");
    expect(speed).toHaveAttribute("min", "0.7");
    expect(speed).toHaveAttribute("max", "1.2");
    const save = section.getByRole("button", { name: "Enregistrer les réglages de la voix" });
    expect(save).toBeDisabled();

    // `fireEvent`-style change: a range input cannot be typed into.
    const { fireEvent } = await import("@testing-library/react");
    fireEvent.change(stability, { target: { value: "0.9" } });
    expect(save).toBeEnabled();
    await user.click(save);

    await waitFor(() =>
      expect(commands.characterUpdate).toHaveBeenCalledWith("s1", "c1", {
        voice: { ...voice, settings: { stability: 0.9, similarity: 0.8, style: 0.1, speed: 1.1 } },
      }),
    );
  });

  it("removes the voice of a character", async () => {
    const voice: NonNullable<Character["voice"]> = {
      provider: "elevenlabs",
      voiceId: "v1",
      voiceName: "Rachel",
      origin: { kind: "Library" },
      settings: {},
    };
    commands.characterUpdate.mockResolvedValue(makeSeries({ characters: [HERO] }));
    const user = userEvent.setup();
    await renderSeries(makeSeries({ characters: [{ ...HERO, voice }] }), "Personnages");
    await user.click(await screen.findByRole("button", { name: /Mr Lonely/ }));

    await user.click(await screen.findByRole("button", { name: "Retirer la voix" }));

    await waitFor(() =>
      expect(commands.characterUpdate).toHaveBeenCalledWith("s1", "c1", { voice: null }),
    );
  });

  it("leaves room for creating and cloning a voice, shown only when the commands exist", async () => {
    const onDesign = vi.fn();
    const onClone = vi.fn();
    const { unmount } = render(<VoiceCreationSlot onDesign={onDesign} onClone={onClone} />);
    expect(screen.queryByRole("button", { name: "Créer une voix" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Cloner une voix" })).toBeNull();
    unmount();

    extraCommands.voiceDesignPreviews = vi.fn();
    extraCommands.voiceClone = vi.fn();
    try {
      const user = userEvent.setup();
      render(<VoiceCreationSlot onDesign={onDesign} onClone={onClone} />);
      await user.click(screen.getByRole("button", { name: "Créer une voix" }));
      await user.click(screen.getByRole("button", { name: "Cloner une voix" }));
      expect(onDesign).toHaveBeenCalledTimes(1);
      expect(onClone).toHaveBeenCalledTimes(1);
    } finally {
      delete extraCommands.voiceDesignPreviews;
      delete extraCommands.voiceClone;
    }
  });
});

describe("the voices of the local voice service", () => {
  async function openPicker(series: Series = makeSeries({ characters: [HERO] })) {
    const user = userEvent.setup();
    await renderSeries(series, "Personnages");
    await user.click(await screen.findByRole("button", { name: /Mr Lonely/ }));
    await user.click(await screen.findByRole("button", { name: "Choisir une voix" }));
    const dialog = await screen.findByRole("dialog", { name: "Choisir une voix" });
    return { user, dialog };
  }

  it("offers them next to ElevenLabs, and marks Voxtral as non-commercial", async () => {
    commands.providersList.mockResolvedValue([FAL, ELEVENLABS, VOIX]);
    commands.characterUpdate.mockResolvedValue(makeSeries({ characters: [HERO] }));
    const { user, dialog } = await openPicker();

    // ElevenLabs stays the default: nothing changes for the user who has only its key.
    expect(await within(dialog).findByRole("listitem", { name: "Rachel" })).toBeInTheDocument();
    const services = within(dialog).getByRole("group", { name: "Service de voix" });
    expect(within(services).getByRole("button", { name: "ElevenLabs" })).toHaveAttribute(
      "aria-pressed",
      "true",
    );
    expect(commands.voicesList).not.toHaveBeenCalledWith("voix", null, null);

    await user.click(within(services).getByRole("button", { name: "voix (local)" }));

    const voxtral = within(
      await within(dialog).findByRole("listitem", { name: "Voxtral · FR female" }),
    );
    expect(commands.voicesList).toHaveBeenCalledWith("voix", null, null);
    const badge = voxtral.getByText("Usage non commercial");
    expect(badge).toHaveAttribute("title", expect.stringContaining("CC BY-NC 4.0"));
    const ming = within(within(dialog).getByRole("listitem", { name: "Ming · conteuse" }));
    expect(ming.queryByText("Usage non commercial")).not.toBeInTheDocument();
    expect(within(dialog).queryByRole("listitem", { name: "Rachel" })).toBeNull();
    expect(
      within(dialog).getByText(/Voxtral sont réservées à un usage non commercial/),
    ).toBeInTheDocument();

    // The voice is assigned as any other: the engine binds it to its model.
    await user.click(voxtral.getByRole("button", { name: "Attribuer" }));
    await waitFor(() =>
      expect(commands.characterUpdate).toHaveBeenCalledWith("s1", "c1", {
        voice: {
          provider: "voix",
          voiceId: "voxtral:fr_female",
          voiceName: "Voxtral · FR female",
          origin: { kind: "Library" },
          settings: { stability: 0.5, similarity: 0.75, style: 0, speed: 1 },
        },
      }),
    );
  });

  it("is the library when it is the only service that can speak", async () => {
    commands.providersList.mockResolvedValue([FAL, { ...ELEVENLABS, hasKey: false }, VOIX]);
    const { dialog } = await openPicker();

    expect(
      await within(dialog).findByRole("listitem", { name: "Ming · conteuse" }),
    ).toBeInTheDocument();
    expect(commands.voicesList).toHaveBeenCalledWith("voix", null, null);
    expect(
      within(dialog).queryByRole("group", { name: "Service de voix" }),
    ).not.toBeInTheDocument();
  });

  it("prices a test sentence at nothing, in words", async () => {
    commands.providersList.mockResolvedValue([FAL, { ...ELEVENLABS, hasKey: false }, VOIX]);
    commands.estimateVoicePreview.mockResolvedValue(0);
    const { user, dialog } = await openPicker();
    const ming = within(await within(dialog).findByRole("listitem", { name: "Ming · conteuse" }));

    await user.click(ming.getByRole("button", { name: "Écouter sur une phrase" }));

    expect(await ming.findByText("Coût estimé : gratuit")).toBeInTheDocument();
    expect(commands.estimateVoicePreview).toHaveBeenCalledWith("voix", expect.any(String));
  });

  it("does not offer a service that does not answer", async () => {
    commands.providersList.mockResolvedValue([
      FAL,
      { ...ELEVENLABS, hasKey: false },
      { ...VOIX, status: "Unreachable" },
    ]);
    const { dialog } = await openPicker();

    expect(await within(dialog).findByText(/Connectez un service de voix/)).toBeInTheDocument();
    expect(within(dialog).getByRole("link", { name: "Ouvrir les Réglages" })).toHaveAttribute(
      "href",
      "/settings",
    );
    expect(commands.voicesList).not.toHaveBeenCalled();
  });

  it("marks the voice of a character that comes from a non-commercial model", async () => {
    const voxtral: NonNullable<Character["voice"]> = {
      provider: "voix",
      voiceId: "voxtral:fr_female",
      voiceName: "Voxtral · FR female",
      origin: { kind: "Library" },
      settings: {},
      model: "voxtral",
    };
    commands.providersList.mockResolvedValue([FAL, ELEVENLABS, VOIX]);
    const user = userEvent.setup();
    await renderSeries(makeSeries({ characters: [{ ...HERO, voice: voxtral }] }), "Personnages");
    await user.click(await screen.findByRole("button", { name: /Mr Lonely/ }));

    const section = within(await screen.findByRole("region", { name: "Voix" }));

    expect(await section.findByText("Usage non commercial")).toBeInTheDocument();
    expect(commands.catalogList).toHaveBeenCalledWith("Voice");
  });

  it("marks nothing for a voice of a model that may be used commercially", async () => {
    const ming: NonNullable<Character["voice"]> = {
      provider: "voix",
      voiceId: "ming:style:conteuse",
      voiceName: "Ming · conteuse",
      origin: { kind: "Library" },
      settings: {},
      model: "ming",
    };
    const user = userEvent.setup();
    await renderSeries(makeSeries({ characters: [{ ...HERO, voice: ming }] }), "Personnages");
    await user.click(await screen.findByRole("button", { name: /Mr Lonely/ }));

    const section = within(await screen.findByRole("region", { name: "Voix" }));

    expect(await section.findByText("Ming · conteuse")).toBeInTheDocument();
    await waitFor(() => expect(commands.catalogList).toHaveBeenCalled());
    expect(section.queryByText("Usage non commercial")).not.toBeInTheDocument();
  });

  it("does not ask the catalog for a character without a voice", async () => {
    const user = userEvent.setup();
    await renderSeries(makeSeries({ characters: [HERO] }), "Personnages");
    await user.click(await screen.findByRole("button", { name: /Mr Lonely/ }));

    await screen.findByRole("region", { name: "Voix" });

    expect(commands.catalogList).not.toHaveBeenCalled();
  });
});

describe("the helpers of the voices", () => {
  const MODELS = [VOXTRAL_MODEL, MING_MODEL];

  it("finds the model that says a voice: the one it is bound to, its engine, then its id", () => {
    const find = (voice: Parameters<typeof voiceModelOf>[2]) =>
      voiceModelOf(MODELS, "voix", voice)?.modelId;

    expect(find({ voiceId: "voxtral:fr_female", labels: { engine: "voxtral" } })).toBe("voxtral");
    expect(find({ voiceId: "ming:style:conteuse", labels: { engine: "ming" } })).toBe("ming");
    // The binding of an assigned voice comes first.
    expect(find({ voiceId: "ming:description", model: "ming" })).toBe("ming");
    expect(find({ voiceId: "x", model: "voxtral", labels: { engine: "ming" } })).toBe("voxtral");
    // Without label nor binding, the id says it.
    expect(find({ voiceId: "voxtral:neutral_male" })).toBe("voxtral");
    // A voice of another service, or of a model the catalog does not offer, is not guessed.
    expect(voiceModelOf(MODELS, "elevenlabs", { voiceId: "21m00Tcm4TlvDq8ikWAM" })).toBeUndefined();
    expect(voiceModelOf(MODELS, "elevenlabs", { voiceId: "voxtral:fr_female" })).toBeUndefined();
    expect(find({ voiceId: "other:thing" })).toBeUndefined();
    expect(voiceModelOf([], "voix", { voiceId: "voxtral:fr_female" })).toBeUndefined();
  });

  it("gives the licence only for a model that forbids commercial use", () => {
    const license = (voiceId: string) =>
      voiceNonCommercialLicense(MODELS, "voix", { voiceId, labels: {} });

    expect(license("voxtral:fr_female")).toBe("CC BY-NC 4.0");
    expect(license("ming:style:conteuse")).toBeNull();
    expect(license("unknown")).toBeNull();
    // A model with no licence declared is not flagged.
    const bare: ModelSpec = { ...MING_MODEL, license: null };
    expect(voiceNonCommercialLicense([bare], "voix", { voiceId: "ming:x" })).toBeNull();
  });

  it("keeps the services that can speak: a key for the cloud, a running local service", () => {
    const stopped = { ...VOIX, status: "Unreachable" } as const;
    const unchecked = { ...VOIX, status: "Unknown" } as const;
    const noKey = { ...ELEVENLABS, hasKey: false };
    const ids = (providers: ProviderInfo[], keyedOnly = false) =>
      voiceProviders(providers, { keyedOnly }).map((provider) => provider.id);

    expect(ids([FAL, ELEVENLABS, VOIX])).toEqual(["elevenlabs", "voix"]);
    expect(ids([FAL, noKey, VOIX])).toEqual(["voix"]);
    expect(ids([FAL, ELEVENLABS, stopped, unchecked])).toEqual(["elevenlabs"]);
    expect(ids([FAL, ELEVENLABS, VOIX], true)).toEqual(["elevenlabs"]);
    // fal.ai speaks nothing.
    expect(ids([FAL])).toEqual([]);
  });
});

// ---------------------------------------------------------------------------------------- sets

describe("SeriesPage: sets", () => {
  it("adds a set and imports its image", async () => {
    const user = userEvent.setup();
    commands.setCreate.mockResolvedValue(makeSeries({ sets: [SALON] }));
    commands.setImportImage.mockResolvedValue(
      makeSeries({ sets: [{ ...SALON, referenceImages: ["sets/d1/ref-01.jpg"] }] }),
    );
    mocks.pickFiles.mockResolvedValue(["/home/me/salon.jpg"]);
    await renderSeries(makeSeries(), "Décors");

    await user.click(await screen.findByRole("button", { name: "Ajouter un décor" }));
    const dialog = await screen.findByRole("dialog", { name: "Nouveau décor" });
    await user.type(within(dialog).getByLabelText("Nom"), "Salon au rideau jaune");
    await user.type(within(dialog).getByLabelText("Description"), "Un salon années 70.");
    await user.click(within(dialog).getByRole("button", { name: "Ajouter le décor" }));

    await waitFor(() =>
      expect(commands.setCreate).toHaveBeenCalledWith(
        "s1",
        "Salon au rideau jaune",
        "Un salon années 70.",
      ),
    );
    await user.click(await screen.findByRole("button", { name: "Importer des images" }));
    await waitFor(() =>
      expect(commands.setImportImage).toHaveBeenCalledWith("s1", "d1", "/home/me/salon.jpg"),
    );
    expect(await screen.findByRole("img", { name: "Image de référence 1" })).toHaveAttribute(
      "src",
      `${BASE}${FOLDER}/sets/d1/ref-01.jpg`,
    );
  });

  it("refuses to delete a set that episodes use", async () => {
    const user = userEvent.setup();
    commands.setDelete.mockRejectedValue(
      makeError({
        kind: "Conflict",
        i18nKey: "errors.setInUse",
        params: { name: "Salon au rideau jaune", episodes: ["Le téléphone rose"] },
      }),
    );
    await renderSeries(makeSeries({ sets: [SALON] }), "Décors");
    await user.click(await screen.findByRole("button", { name: /Salon au rideau jaune/ }));

    await user.click(await screen.findByRole("button", { name: "Supprimer le décor" }));
    const dialog = await screen.findByRole("alertdialog");
    await user.click(within(dialog).getByRole("button", { name: "Supprimer" }));

    const alert = await within(dialog).findByRole("alert");
    expect(alert).toHaveTextContent("Salon au rideau jaune");
    expect(alert).toHaveTextContent("utilisé");
    expect(within(dialog).getByRole("listitem")).toHaveTextContent("Le téléphone rose");
    expect(commands.setDelete).toHaveBeenCalledWith("s1", "d1");
  });
});

// ------------------------------------------------------------------------------------ branding

describe("SeriesPage: branding", () => {
  async function openBranding(branding: Branding | null = BRANDING) {
    const user = userEvent.setup();
    await renderSeries(makeSeries({ branding }), "Habillage");
    return user;
  }

  function section(name: string) {
    return screen.findByRole("region", { name }).then((region) => within(region));
  }

  it("imports a logo and saves its position, opacity and width", async () => {
    const withLogo: Branding = {
      ...BRANDING,
      logo: { image: "branding/logo.png", position: "TopLeft", opacity: 0.85, widthPct: 18 },
    };
    commands.brandingImport.mockResolvedValue(makeSeries({ branding: withLogo }));
    commands.brandingUpdate.mockResolvedValue(makeSeries({ branding: withLogo }));
    mocks.pickFiles.mockResolvedValue(["/home/me/logo.png"]);
    const user = await openBranding();

    const logo = await section("Logo");
    await user.click(logo.getByRole("button", { name: "Importer l'image" }));
    await waitFor(() =>
      expect(commands.brandingImport).toHaveBeenCalledWith("s1", "logo", "/home/me/logo.png"),
    );
    expect(await logo.findByRole("img", { name: "Logo" })).toHaveAttribute(
      "src",
      `${BASE}${FOLDER}/branding/logo.png`,
    );

    await user.selectOptions(logo.getByLabelText("Position"), "BottomRight");
    const { fireEvent } = await import("@testing-library/react");
    fireEvent.change(logo.getByLabelText("Opacité"), { target: { value: "0.5" } });
    const width = logo.getByLabelText("Largeur (% de l'image)");
    await user.clear(width);
    await user.type(width, "20");
    await user.click(logo.getByRole("button", { name: "Enregistrer le logo" }));

    await waitFor(() =>
      expect(commands.brandingUpdate).toHaveBeenCalledWith("s1", {
        logo: { position: "BottomRight", opacity: 0.5, widthPct: 20 },
      }),
    );
  });

  it("removes the logo", async () => {
    const withLogo: Branding = {
      ...BRANDING,
      logo: { image: "branding/logo.png", position: "TopLeft", opacity: 0.85, widthPct: 18 },
    };
    commands.brandingUpdate.mockResolvedValue(makeSeries({ branding: BRANDING }));
    const user = await openBranding(withLogo);

    const logo = await section("Logo");
    await user.click(logo.getByRole("button", { name: "Retirer l'image" }));

    await waitFor(() =>
      expect(commands.brandingUpdate).toHaveBeenCalledWith("s1", { clear: ["logo"] }),
    );
  });

  it("imports an audio file of the branding and lists it with its duration", async () => {
    commands.brandingImport.mockResolvedValue(makeSeries({ branding: BRANDING }));
    mocks.pickFiles.mockResolvedValue(["/home/me/jingle.mp3"]);
    const user = await openBranding(null);

    const audio = await section("Fichiers audio");
    await user.click(audio.getByRole("button", { name: "Importer un fichier audio" }));

    await waitFor(() =>
      expect(commands.brandingImport).toHaveBeenCalledWith("s1", "audio", "/home/me/jingle.mp3"),
    );
    expect(mocks.pickFiles).toHaveBeenCalledWith(
      expect.objectContaining({
        filters: [expect.objectContaining({ extensions: ["mp3", "wav", "m4a"] })],
      }),
    );
  });

  it("lists the audio files with their length and refuses to remove one that is in use", async () => {
    commands.brandingUpdate.mockRejectedValue(
      makeError({
        kind: "Conflict",
        i18nKey: "errors.brandingAudioInUse",
        params: { file: "branding/audio-01.mp3" },
      }),
    );
    const user = await openBranding();

    const audio = await section("Fichiers audio");
    expect(await audio.findByText("audio-01.mp3")).toBeInTheDocument();
    expect(await audio.findByText(/44,4 s/)).toBeInTheDocument();
    await user.click(audio.getByRole("button", { name: "Retirer audio-01.mp3" }));

    await waitFor(() =>
      expect(commands.brandingUpdate).toHaveBeenCalledWith("s1", {
        removeAudioFiles: ["branding/audio-01.mp3"],
      }),
    );
    expect(await audio.findByRole("alert")).toHaveTextContent("utilisé par le générique");
  });

  it("picks an excerpt of an audio file for the intro, with its length and the position", async () => {
    const saved: Branding = {
      ...BRANDING,
      intro: {
        media: "branding/intro.png",
        audio: { file: "branding/audio-01.mp3", inS: 1, outS: 4.5, fadeOutS: 0.3 },
        durationS: 3.5,
        position: "Start",
      },
    };
    commands.brandingUpdate.mockResolvedValue(makeSeries({ branding: saved }));
    const user = await openBranding();

    const intro = await section("Générique d'ouverture");
    expect(await intro.findByRole("img", { name: "Image du générique" })).toHaveAttribute(
      "src",
      `${BASE}${FOLDER}/branding/intro.png`,
    );
    // The position defaults to the recommended one.
    const position = intro.getByLabelText("Position dans l'épisode");
    expect(position).toHaveValue("AfterFirstShot");
    expect(
      within(position).getByRole("option", { name: "Après l'accroche (recommandé)" }),
    ).toBeInTheDocument();
    expect(within(position).getByRole("option", { name: "Au début" })).toBeInTheDocument();

    await user.selectOptions(intro.getByLabelText("Fichier audio"), "branding/audio-01.mp3");
    expect(await intro.findByText(/Durée du fichier : 44,4 s/)).toBeInTheDocument();
    // The default excerpt is the first 4 seconds.
    const inPoint = intro.getByLabelText("Début de l'extrait (s)");
    const outPoint = intro.getByLabelText("Fin de l'extrait (s)");
    expect(inPoint).toHaveValue(0);
    expect(outPoint).toHaveValue(4);
    expect(inPoint).toHaveAttribute("step", "0.1");
    await user.clear(inPoint);
    await user.type(inPoint, "1");
    await user.clear(outPoint);
    await user.type(outPoint, "4.5");
    expect(intro.getByText(/Durée de l'extrait : 3,5 s/)).toBeInTheDocument();
    await user.selectOptions(position, "Start");
    await user.click(intro.getByRole("button", { name: "Enregistrer le générique" }));

    await waitFor(() =>
      expect(commands.brandingUpdate).toHaveBeenCalledWith("s1", {
        intro: {
          audio: { file: "branding/audio-01.mp3", inS: 1, outS: 4.5 },
          position: "Start",
        },
      }),
    );
  });

  it("shows an excerpt past the end of its file next to the field that is wrong", async () => {
    commands.brandingUpdate.mockRejectedValue(
      validationError(
        violation("branding.intro.audio.outS", "outS.exceedsFile", {
          fileDurationS: "44.4",
          value: "99",
        }),
      ),
    );
    const user = await openBranding();
    const intro = await section("Générique d'ouverture");

    await user.selectOptions(await intro.findByLabelText("Fichier audio"), "branding/audio-01.mp3");
    const outPoint = intro.getByLabelText("Fin de l'extrait (s)");
    await user.clear(outPoint);
    await user.type(outPoint, "99");
    await user.click(intro.getByRole("button", { name: "Enregistrer le générique" }));

    const message = await intro.findByText(/dépasse la durée du fichier/);
    expect(message).toHaveTextContent("99");
    expect(plainSpaces(message.textContent ?? "")).toContain("44,4 s");
    expect(outPoint).toHaveAccessibleDescription(/dépasse la durée du fichier/);
    expect(outPoint).toHaveAttribute("aria-invalid", "true");
    expect(intro.getByLabelText("Début de l'extrait (s)")).not.toHaveAttribute(
      "aria-invalid",
      "true",
    );
  });

  it("imports a video as the intro: the dialog offers images and videos, and a video previews muted on a loop", async () => {
    const withVideo: Branding = {
      ...BRANDING,
      intro: {
        media: "branding/intro.mp4",
        audio: null,
        durationS: 2.5,
        position: "AfterFirstShot",
      },
    };
    commands.brandingImport.mockResolvedValue(makeSeries({ branding: withVideo }));
    mocks.pickFiles.mockResolvedValue(["/home/me/Intro.MP4"]);
    const user = await openBranding(null);

    const intro = await section("Générique d'ouverture");
    await user.click(intro.getByRole("button", { name: "Importer une image ou une vidéo" }));

    await waitFor(() =>
      expect(commands.brandingImport).toHaveBeenCalledWith("s1", "intro", "/home/me/Intro.MP4"),
    );
    expect(mocks.pickFiles).toHaveBeenCalledWith(
      expect.objectContaining({
        multiple: false,
        filters: [
          expect.objectContaining({
            extensions: ["png", "jpg", "jpeg", "webp", "mp4", "mov", "webm"],
          }),
        ],
      }),
    );
    const preview = await intro.findByLabelText("Vidéo du générique");
    expect(preview.tagName).toBe("VIDEO");
    expect(preview).toHaveAttribute("src", `${BASE}${FOLDER}/branding/intro.mp4`);
    expect((preview as HTMLVideoElement).muted).toBe(true);
    expect(preview).toHaveAttribute("loop");
    expect(preview).toHaveAttribute("playsinline");
    expect(intro.queryByRole("img", { name: "Image du générique" })).toBeNull();
    // Without an audio excerpt, the intro lasts as long as its video.
    expect(intro.getByText("Durée dans l'épisode : 2,5 s")).toBeInTheDocument();
    expect(
      intro.getByRole("button", { name: "Remplacer l'image ou la vidéo" }),
    ).toBeInTheDocument();
  });

  it("imports a video dropped on the end card", async () => {
    const withCard: Branding = {
      ...BRANDING,
      endCard: { media: "branding/endcard.webm", audio: null, durationS: 1.5 },
    };
    commands.brandingImport.mockResolvedValue(makeSeries({ branding: withCard }));
    (window as TauriWindow).__TAURI_INTERNALS__ = {};
    await openBranding();
    // The logo, the intro, the end card and the audio files each listen to the window.
    await waitFor(() => expect(mocks.drag.handlers).toHaveLength(4));

    const card = await section("Carton de fin");
    const zone = card
      .getByRole("button", { name: "Importer une image ou une vidéo" })
      .closest("[data-over]");
    expect(zone).not.toBeNull();
    // Only the end card is under the pointer (the other zones are empty boxes in jsdom).
    vi.spyOn(zone as HTMLElement, "getBoundingClientRect").mockReturnValue(
      new DOMRect(500, 500, 400, 200),
    );
    act(() => {
      for (const handler of mocks.drag.handlers) {
        handler({
          payload: { type: "drop", position: { x: 510, y: 510 }, paths: ["/home/me/fin.webm"] },
        });
      }
    });

    await waitFor(() =>
      expect(commands.brandingImport).toHaveBeenCalledWith("s1", "endCard", "/home/me/fin.webm"),
    );
    expect(commands.brandingImport).toHaveBeenCalledTimes(1);
    const preview = await card.findByLabelText("Vidéo du carton de fin");
    expect(preview.tagName).toBe("VIDEO");
    expect(preview).toHaveAttribute("src", `${BASE}${FOLDER}/branding/endcard.webm`);
    expect(card.getByText("Durée dans l'épisode : 1,5 s")).toBeInTheDocument();
  });

  it("keeps an <img> preview for an image intro and shows its duration", async () => {
    await openBranding();

    const intro = await section("Générique d'ouverture");
    const image = await intro.findByRole("img", { name: "Image du générique" });
    expect(image).toHaveAttribute("src", `${BASE}${FOLDER}/branding/intro.png`);
    expect(image.tagName).toBe("IMG");
    expect(intro.queryByLabelText("Vidéo du générique")).toBeNull();
    expect(intro.getByText("Durée dans l'épisode : 3,0 s")).toBeInTheDocument();
  });

  it("offers images only for the logo", async () => {
    mocks.pickFiles.mockResolvedValue([]);
    const user = await openBranding();

    const logo = await section("Logo");
    expect(logo.queryByRole("button", { name: "Importer une image ou une vidéo" })).toBeNull();
    await user.click(logo.getByRole("button", { name: "Importer l'image" }));

    await waitFor(() => expect(mocks.pickFiles).toHaveBeenCalled());
    expect(mocks.pickFiles).toHaveBeenCalledWith(
      expect.objectContaining({
        filters: [expect.objectContaining({ extensions: ["png", "jpg", "jpeg", "webp"] })],
      }),
    );
    expect(commands.brandingImport).not.toHaveBeenCalled();
  });

  it("says when a video cannot be read", async () => {
    commands.brandingImport.mockRejectedValue(
      validationError(violation("branding.intro.media", "intro.mediaUnreadable")),
    );
    mocks.pickFiles.mockResolvedValue(["/home/me/broken.mp4"]);
    const user = await openBranding(null);

    const intro = await section("Générique d'ouverture");
    await user.click(intro.getByRole("button", { name: "Importer une image ou une vidéo" }));

    expect(await intro.findByRole("alert")).toHaveTextContent(
      "Cette vidéo est illisible ou n'a pas d'image",
    );
  });

  it("says when a video of the end card cannot be read", async () => {
    commands.brandingImport.mockRejectedValue(
      validationError(violation("branding.endCard.media", "endCard.mediaUnreadable")),
    );
    mocks.pickFiles.mockResolvedValue(["/home/me/broken.mov"]);
    const user = await openBranding();

    const card = await section("Carton de fin");
    await user.click(card.getByRole("button", { name: "Importer une image ou une vidéo" }));

    expect(await card.findByRole("alert")).toHaveTextContent("illisible");
  });

  it("asks for the image of a slot before showing its settings", async () => {
    await openBranding();

    const card = await section("Carton de fin");
    expect(card.getByText(/Importez d'abord l'image ou la vidéo/)).toBeInTheDocument();
    expect(
      card.getByRole("button", { name: "Importer une image ou une vidéo" }),
    ).toBeInTheDocument();
    expect(card.queryByRole("button", { name: "Enregistrer le carton de fin" })).toBeNull();
  });

  it("plays only the excerpt: from its start to its end", async () => {
    const withClip: Branding = {
      ...BRANDING,
      intro: {
        media: "branding/intro.png",
        audio: { file: "branding/audio-01.mp3", inS: 2, outS: 5, fadeOutS: 0.3 },
        durationS: 3,
        position: "AfterFirstShot",
      },
    };
    const play = vi.spyOn(HTMLMediaElement.prototype, "play").mockResolvedValue(undefined);
    const pause = vi.spyOn(HTMLMediaElement.prototype, "pause").mockImplementation(() => undefined);
    const user = await openBranding(withClip);
    const intro = await section("Générique d'ouverture");
    await intro.findByText(/Durée du fichier : 44,4 s/);

    await user.click(intro.getByRole("button", { name: "Écouter l'extrait" }));

    const player = document.querySelector(
      "audio[src$='branding/audio-01.mp3']",
    ) as HTMLAudioElement;
    expect(player).not.toBeNull();
    expect(player.currentTime).toBe(2);
    expect(play).toHaveBeenCalledTimes(1);
    // Before the out point it keeps playing; at the out point it stops.
    player.currentTime = 4.5;
    act(() => {
      player.dispatchEvent(new Event("timeupdate"));
    });
    expect(pause).not.toHaveBeenCalled();
    player.currentTime = 5.02;
    act(() => {
      player.dispatchEvent(new Event("timeupdate"));
    });
    expect(pause).toHaveBeenCalled();
  });

  it("gives the end card a sound: an excerpt of the first four seconds, no position to choose", async () => {
    const withCard: Branding = {
      ...BRANDING,
      endCard: { media: "branding/endcard.png", audio: null, durationS: 2 },
    };
    commands.brandingUpdate.mockResolvedValue(makeSeries({ branding: withCard }));
    const user = await openBranding(withCard);

    const card = await section("Carton de fin");
    expect(await card.findByRole("img", { name: "Image du carton de fin" })).toBeInTheDocument();
    expect(card.queryByLabelText("Position dans l'épisode")).toBeNull();
    const save = card.getByRole("button", { name: "Enregistrer le carton de fin" });
    expect(save).toBeDisabled();

    await user.selectOptions(card.getByLabelText("Fichier audio"), "branding/audio-01.mp3");
    await user.click(save);

    await waitFor(() =>
      expect(commands.brandingUpdate).toHaveBeenCalledWith("s1", {
        endCard: { audio: { file: "branding/audio-01.mp3", inS: 0, outS: 4 } },
      }),
    );
  });
});

// ------------------------------------------------------------------------------ translations

describe("isVideoPath", () => {
  it("tells a video from an image by its extension, whatever the case", () => {
    for (const path of ["/home/me/intro.mp4", "branding/intro.MOV", "C:\\clips\\fin.WebM"]) {
      expect(isVideoPath(path)).toBe(true);
    }
    for (const path of ["branding/intro.png", "logo.JPG", "photo.webp", "intro", "mp4", ""]) {
      expect(isVideoPath(path)).toBe(false);
    }
    expect(isVideoPath("folder.mp4/intro")).toBe(false);
  });
});

describe("translations of the series screens", () => {
  const ERRORS = [
    "characterInUse",
    "setInUse",
    "brandingAudioInUse",
    "noVoiceLibrary",
    "noVoiceModel",
    "unsupportedMedia",
    "fileTooLarge",
  ];
  const VIOLATIONS = [
    "referenceImages.tooSmall",
    "referenceImages.tooMany",
    "referenceImages.unreadable",
    "images.tooMany",
    "file.unknown",
    "outS.exceedsFile",
    "logo.imageMissing",
    "intro.imageMissing",
    "endCard.imageMissing",
    "audioFiles.unreadable",
    "origin.notAllowed",
    "text.empty",
    "text.tooLong",
    "voiceId.empty",
    "name.tooLong",
    "name.empty",
    "name.duplicate",
  ];

  function lookup(tree: unknown, key: string): unknown {
    return key
      .split(".")
      .reduce<unknown>((node, part) => (node as Record<string, unknown>)?.[part], tree);
  }

  it.each([
    ["fr", fr],
    ["en", en],
  ])("has every error and violation the series service can send (%s)", (_language, resource) => {
    for (const key of ERRORS) {
      expect(typeof lookup(resource, `errors.${key}`), `errors.${key}`).toBe("string");
    }
    for (const code of VIOLATIONS) {
      expect(typeof lookup(resource, `violations.${code}`), `violations.${code}`).toBe("string");
    }
  });

  it("shows the series page in English", async () => {
    await i18n.changeLanguage("en");
    commands.seriesGet.mockResolvedValue(makeSeries({ characters: [HERO] }));

    renderRoute("/series/s1");

    expect(await screen.findByRole("tab", { name: "Style & bible" })).toBeInTheDocument();
    expect(screen.getByRole("tab", { name: "Characters" })).toBeInTheDocument();
    expect(screen.getByRole("tab", { name: "Sets" })).toBeInTheDocument();
    expect(screen.getByRole("tab", { name: "Branding" })).toBeInTheDocument();
    expect(screen.getByLabelText("Series bible")).toBeInTheDocument();
    expect(
      screen.getByText(/concept, personalities, language register, running gags/i),
    ).toBeInTheDocument();
  });

  it("translates a violation in English", async () => {
    await i18n.changeLanguage("en");
    const user = userEvent.setup();
    commands.seriesCreate.mockRejectedValue(
      validationError(violation("name", "name.tooLong", { max: "80" })),
    );
    renderRoute("/");
    await screen.findByText(/No series yet/);

    await user.click(screen.getAllByRole("button", { name: "New series" })[0] as HTMLElement);
    const dialog = await screen.findByRole("dialog", { name: "New series" });
    await user.click(within(dialog).getByRole("button", { name: "Create the series" }));

    expect(await within(dialog).findByRole("alert")).toHaveTextContent("80");
  });
});
