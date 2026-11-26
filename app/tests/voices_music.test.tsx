import { QueryClientProvider } from "@tanstack/react-query";
import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { createMemoryRouter, RouterProvider } from "react-router";
import type {
  BackgroundMusic,
  Character,
  ProviderInfo,
  Series,
  VoiceAssignment,
  VoiceDesignPreviews,
} from "@/bindings";
import { TooltipProvider } from "@/components/ui/tooltip";
import { createTestQueryClient, makeError, plainSpaces } from "./helpers";

const mocks = vi.hoisted(() => ({
  commands: {
    mediaBaseUrl: vi.fn(),
    settingsGet: vi.fn(),
    providersList: vi.fn(),
    seriesList: vi.fn(),
    seriesGet: vi.fn(),
    seriesFolder: vi.fn(),
    characterUpdate: vi.fn(),
    voiceDesignEstimate: vi.fn(),
    voiceDesignPreviews: vi.fn(),
    voiceDesignSave: vi.fn(),
    voiceClone: vi.fn(),
    audioFilesDurations: vi.fn(),
    seriesMusicImport: vi.fn(),
    seriesMusicRemove: vi.fn(),
    seriesMusicEstimate: vi.fn(),
    seriesMusicGenerate: vi.fn(),
  },
  pickFiles: vi.fn(),
}));
vi.mock("@/bindings", () => ({ commands: mocks.commands }));
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: mocks.pickFiles }));

import { SeriesPage } from "@/features/series/SeriesPage";
import i18n from "@/i18n";
import en from "@/i18n/en.json";
import fr from "@/i18n/fr.json";

const commands = mocks.commands;

// ------------------------------------------------------------------------------------ fixtures

const BASE = "http://127.0.0.1:5123/tok/";
const FOLDER = "series/mr-lonely-0193b2c4";
const DESCRIPTION = "Homme, 30 ans, accent camerounais, voix grave et blasée, débit lent";

const HERO: Character = {
  id: "c1",
  name: "Mr Lonely",
  description: "Quinquagénaire blasé en peignoir bleu.",
  referenceImages: ["characters/c1/ref-01.png"],
  voice: null,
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
    characters: [HERO],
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

/** The local voice service: no key, free, its status comes from its own check. */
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

/** Ming listens to a described voice once: the service proposes the one voice, free. */
const MING_PREVIEWS: VoiceDesignPreviews = {
  previews: [
    { generatedVoiceId: "ming:description", audioPath: "previews/design-ming.wav", durationS: 2.5 },
  ],
  costEstimate: 0,
};

const MING_VOICE: VoiceAssignment = {
  provider: "voix",
  voiceId: "ming:description",
  voiceName: "Mr Lonely Ming",
  origin: { kind: "Designed", description: DESCRIPTION },
  settings: {},
  model: "ming",
};

const PREVIEWS: VoiceDesignPreviews = {
  previews: [
    { generatedVoiceId: "gen-1", audioPath: "previews/design-gen-1.mp3", durationS: 3.5 },
    { generatedVoiceId: "gen-2", audioPath: "previews/design-gen-2.mp3", durationS: 4 },
    { generatedVoiceId: "gen-3", audioPath: "previews/design-gen-3.mp3", durationS: null },
  ],
  costEstimate: 300_000,
};

const DESIGNED: VoiceAssignment = {
  provider: "elevenlabs",
  voiceId: "voice-42",
  voiceName: "Mr Lonely Cameroun",
  origin: { kind: "Designed", description: DESCRIPTION },
  settings: {},
};

const IMPORTED_TRACK: BackgroundMusic = {
  file: "music/music-01.mp3",
  title: "Générique maison",
  origin: { kind: "Imported", rightsConfirmed: true },
};
const GENERATED_TRACK: BackgroundMusic = {
  file: "music/music-02.mp3",
  title: "Ukulélé joyeux",
  origin: { kind: "Generated", takeId: "t1" },
};

/** A provider refusal, the way the shell reports it: the `providerCode` tells why. */
function providerError(code: string) {
  return makeError({
    kind: "Provider",
    i18nKey: "errors.provider.invalidRequest",
    message: "invalid_request: the service said no",
    params: { providerCode: code },
  });
}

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

/** The series page of `series` on the tab `tab` (`characters`, `music`). */
function renderSeries(series: Series, tab: string) {
  commands.seriesGet.mockResolvedValue(series);
  const client = createTestQueryClient();
  const router = createMemoryRouter(
    [
      { path: "/series/:seriesId", element: <SeriesPage /> },
      { path: "/settings", element: <p>Page des réglages</p> },
    ],
    { initialEntries: [`/series/${series.id}?tab=${tab}`] },
  );
  return render(
    <QueryClientProvider client={client}>
      <TooltipProvider>
        <RouterProvider router={router} />
      </TooltipProvider>
    </QueryClientProvider>,
  );
}

/** The editor of the character, where « Créer une voix » and « Cloner une voix » are. */
async function openCharacter(series: Series = makeSeries()) {
  const user = userEvent.setup();
  renderSeries(series, "characters");
  await user.click(await screen.findByRole("button", { name: /Mr Lonely/ }));
  return user;
}

async function openDesignDialog() {
  const user = await openCharacter();
  await user.click(await screen.findByRole("button", { name: "Créer une voix" }));
  const dialog = await screen.findByRole("dialog", { name: "Créer une voix" });
  return { user, dialog };
}

async function openCloneDialog() {
  const user = await openCharacter();
  await user.click(await screen.findByRole("button", { name: "Cloner une voix" }));
  const dialog = await screen.findByRole("dialog", { name: "Cloner une voix" });
  return { user, dialog };
}

async function openMusicTab(series: Series = makeSeries(), tabName = "Musiques") {
  const user = userEvent.setup();
  renderSeries(series, "music");
  const tab = await screen.findByRole("tab", { name: tabName });
  expect(tab).toHaveAttribute("data-state", "active");
  return user;
}

beforeAll(() => {
  Element.prototype.hasPointerCapture ??= () => false;
  Element.prototype.setPointerCapture ??= () => undefined;
  Element.prototype.releasePointerCapture ??= () => undefined;
  Element.prototype.scrollIntoView ??= () => undefined;
});

beforeEach(() => {
  for (const command of Object.values(commands)) command.mockReset();
  mocks.pickFiles.mockReset();
  commands.mediaBaseUrl.mockResolvedValue(BASE);
  commands.seriesFolder.mockResolvedValue(FOLDER);
  commands.seriesList.mockResolvedValue([]);
  commands.settingsGet.mockResolvedValue({ defaultBudgetCap: 25_000_000 });
  commands.providersList.mockResolvedValue([ELEVENLABS]);
  commands.voiceDesignEstimate.mockResolvedValue(300_000);
  commands.seriesMusicEstimate.mockResolvedValue(225_000);
});

afterEach(() => {
  vi.restoreAllMocks();
});

// ------------------------------------------------------------------------------ voice design

describe("VoiceDesignDialog", () => {
  it("offers the creation and the cloning of a voice next to the library", async () => {
    await openCharacter();

    expect(await screen.findByRole("button", { name: "Créer une voix" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Cloner une voix" })).toBeInTheDocument();
  });

  it("shows the cost first, then the samples to listen to, then keeps the one chosen", async () => {
    commands.voiceDesignPreviews.mockResolvedValue(PREVIEWS);
    commands.voiceDesignSave.mockResolvedValue(
      makeSeries({ characters: [{ ...HERO, voice: DESIGNED }] }),
    );
    const play = vi.spyOn(HTMLMediaElement.prototype, "play").mockResolvedValue(undefined);
    const { user, dialog } = await openDesignDialog();
    const description = await within(dialog).findByLabelText("Description de la voix");
    expect(description).toHaveAttribute("placeholder", DESCRIPTION);
    await user.click(description);
    await user.paste(DESCRIPTION);

    // The cost is shown before anything is generated (constitution III).
    const cost = await within(dialog).findByText(/Coût estimé/);
    await waitFor(() => expect(plainSpaces(cost.textContent ?? "")).toContain("0,30 $"));
    expect(commands.voiceDesignEstimate).toHaveBeenCalledWith("elevenlabs", null);
    expect(commands.voiceDesignPreviews).not.toHaveBeenCalled();

    await user.click(within(dialog).getByRole("button", { name: "Générer des échantillons" }));

    await waitFor(() =>
      expect(commands.voiceDesignPreviews).toHaveBeenCalledWith("elevenlabs", DESCRIPTION, null),
    );
    // Three samples, each one playable from the media server.
    const samples = await within(dialog).findAllByRole("radio");
    expect(samples).toHaveLength(3);
    const players = dialog.querySelectorAll("audio");
    expect(players).toHaveLength(3);
    expect(players[1]).toHaveAttribute("src", `${BASE}previews/design-gen-2.mp3`);
    await user.click(within(dialog).getByRole("button", { name: "Écouter l'échantillon 2" }));
    expect(play).toHaveBeenCalledTimes(1);
    // Nothing is kept until one is chosen and named.
    const keep = within(dialog).getByRole("button", { name: "Garder cette voix" });
    expect(keep).toBeDisabled();

    await user.click(within(dialog).getByRole("radio", { name: /Échantillon 2/ }));
    const name = within(dialog).getByLabelText("Nom de la voix");
    await user.clear(name);
    await user.type(name, "Mr Lonely Cameroun");
    await user.click(keep);

    await waitFor(() =>
      expect(commands.voiceDesignSave).toHaveBeenCalledWith(
        "s1",
        "c1",
        "elevenlabs",
        "gen-2",
        "Mr Lonely Cameroun",
        DESCRIPTION,
      ),
    );
    // The character now has the designed voice, and the dialog is closed.
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(await screen.findByText("Mr Lonely Cameroun")).toBeInTheDocument();
    expect(screen.getByText("Créée")).toBeInTheDocument();
  });

  it("counts the characters of the description and blocks the submit while it is too short", async () => {
    const { user, dialog } = await openDesignDialog();
    const generate = within(dialog).getByRole("button", { name: "Générer des échantillons" });
    expect(generate).toBeDisabled();

    await user.type(await within(dialog).findByLabelText("Description de la voix"), "voix grave");

    expect(within(dialog).getByText("10 / 1000")).toBeInTheDocument();
    expect(within(dialog).getByText(/au moins 20 caractères/i)).toBeInTheDocument();
    expect(generate).toBeDisabled();
    await user.click(generate);
    expect(commands.voiceDesignPreviews).not.toHaveBeenCalled();
  });

  it("waits for a sample text of the right length, and prices it", async () => {
    commands.voiceDesignEstimate.mockImplementation(
      async (_provider: string, text: string | null) => (text ? 120_000 : 300_000),
    );
    const { user, dialog } = await openDesignDialog();
    await user.click(await within(dialog).findByLabelText("Description de la voix"));
    await user.paste(DESCRIPTION);
    const sample = within(dialog).getByLabelText(/Texte des échantillons/);

    await user.click(sample);
    await user.paste("Un texte trop court.");

    expect(
      await within(dialog).findByText(/entre 100 et 1000 caractères, ou rester vide/),
    ).toBeInTheDocument();
    expect(within(dialog).getByRole("button", { name: "Générer des échantillons" })).toBeDisabled();

    const text = "Bonjour tout le monde, ceci est un texte lu par les voix. ".repeat(2).trim();
    await user.clear(sample);
    await user.click(sample);
    await user.paste(text);

    await waitFor(() =>
      expect(commands.voiceDesignEstimate).toHaveBeenLastCalledWith("elevenlabs", text),
    );
    await waitFor(() =>
      expect(
        within(dialog).getByRole("button", { name: "Générer des échantillons" }),
      ).toBeEnabled(),
    );
  });

  it("says plainly that the plan of the account does not allow the feature", async () => {
    commands.voiceDesignPreviews.mockRejectedValue(providerError("plan_insufficient"));
    const { user, dialog } = await openDesignDialog();
    await user.click(await within(dialog).findByLabelText("Description de la voix"));
    await user.paste(DESCRIPTION);
    const generate = within(dialog).getByRole("button", { name: "Générer des échantillons" });
    await waitFor(() => expect(generate).toBeEnabled());

    await user.click(generate);

    expect(await within(dialog).findByRole("alert")).toHaveTextContent(
      "Votre abonnement ElevenLabs ne permet pas cette fonction",
    );
    // The form stays, to try again with another description.
    expect(within(dialog).getByLabelText("Description de la voix")).toHaveValue(DESCRIPTION);
  });

  it("explains a request the engine refuses", async () => {
    commands.voiceDesignPreviews.mockRejectedValue(
      validationError(violation("description", "description.tooShort", { min: "20", max: "1000" })),
    );
    const { user, dialog } = await openDesignDialog();
    await user.click(await within(dialog).findByLabelText("Description de la voix"));
    await user.paste(DESCRIPTION);
    const generate = within(dialog).getByRole("button", { name: "Générer des échantillons" });
    await waitFor(() => expect(generate).toBeEnabled());

    await user.click(generate);

    expect(await within(dialog).findByRole("alert")).toHaveTextContent(
      "La description est trop courte (au moins 20 caractères).",
    );
  });

  it("sends the user to the settings when no voice service is connected", async () => {
    commands.providersList.mockResolvedValue([{ ...ELEVENLABS, hasKey: false }]);
    const { dialog } = await openDesignDialog();

    expect(await within(dialog).findByText(/Connectez un service de voix/)).toBeInTheDocument();
    expect(within(dialog).getByRole("link", { name: "Ouvrir les Réglages" })).toHaveAttribute(
      "href",
      "/settings",
    );
  });
});

describe("VoiceDesignDialog with the local voice service", () => {
  it("describes a voice for free, listens to it, and keeps it bound to Ming", async () => {
    commands.providersList.mockResolvedValue([{ ...ELEVENLABS, hasKey: false }, VOIX]);
    commands.voiceDesignEstimate.mockResolvedValue(0);
    commands.voiceDesignPreviews.mockResolvedValue(MING_PREVIEWS);
    commands.voiceDesignSave.mockResolvedValue(
      makeSeries({ characters: [{ ...HERO, voice: MING_VOICE }] }),
    );
    const { user, dialog } = await openDesignDialog();
    await user.click(await within(dialog).findByLabelText("Description de la voix"));
    await user.paste(DESCRIPTION);

    // Free, and said so: no amount, nothing billed.
    expect(await within(dialog).findByText("Coût estimé : gratuit")).toBeInTheDocument();
    expect(within(dialog).getByText(/rien n'est facturé/)).toBeInTheDocument();
    expect(commands.voiceDesignEstimate).toHaveBeenCalledWith("voix", null);
    // A single service is not a choice.
    expect(
      within(dialog).queryByRole("group", { name: "Service de voix" }),
    ).not.toBeInTheDocument();

    await user.click(within(dialog).getByRole("button", { name: "Générer des échantillons" }));

    await waitFor(() =>
      expect(commands.voiceDesignPreviews).toHaveBeenCalledWith("voix", DESCRIPTION, null),
    );
    expect(
      await within(dialog).findByText("Échantillons générés gratuitement sur ce PC."),
    ).toBeInTheDocument();
    expect(within(dialog).queryByText(/Coût de la génération/)).not.toBeInTheDocument();
    // The only sample is the one that is kept: no voice slot is taken at a service.
    expect(await within(dialog).findAllByRole("radio")).toHaveLength(1);
    expect(dialog.querySelector("audio")).toHaveAttribute("src", `${BASE}previews/design-ming.wav`);
    expect(within(dialog).getByText(/Aucune place de voix n'est prise/)).toBeInTheDocument();
    await user.click(within(dialog).getByRole("radio", { name: /Échantillon 1/ }));
    const name = within(dialog).getByLabelText("Nom de la voix");
    await user.clear(name);
    await user.type(name, "Mr Lonely Ming");
    await user.click(within(dialog).getByRole("button", { name: "Garder cette voix" }));

    await waitFor(() =>
      expect(commands.voiceDesignSave).toHaveBeenCalledWith(
        "s1",
        "c1",
        "voix",
        "ming:description",
        "Mr Lonely Ming",
        DESCRIPTION,
      ),
    );
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(await screen.findByText("Mr Lonely Ming")).toBeInTheDocument();
    expect(screen.getByText("Créée")).toBeInTheDocument();
  });

  it("lets the user choose between ElevenLabs and the local service, ElevenLabs first", async () => {
    commands.providersList.mockResolvedValue([ELEVENLABS, VOIX]);
    commands.voiceDesignEstimate.mockImplementation(async (provider: string) =>
      provider === "voix" ? 0 : 300_000,
    );
    const { user, dialog } = await openDesignDialog();
    await user.click(await within(dialog).findByLabelText("Description de la voix"));
    await user.paste(DESCRIPTION);

    // Nothing changes for the user who only has ElevenLabs: it is the default.
    const services = within(dialog).getByRole("group", { name: "Service de voix" });
    expect(within(services).getByRole("button", { name: "ElevenLabs" })).toHaveAttribute(
      "aria-pressed",
      "true",
    );
    await waitFor(() =>
      expect(plainSpaces(within(dialog).getByText(/Coût estimé/).textContent ?? "")).toContain(
        "0,30 $",
      ),
    );
    expect(commands.voiceDesignEstimate).toHaveBeenCalledWith("elevenlabs", null);

    await user.click(within(services).getByRole("button", { name: "voix (local)" }));

    expect(await within(dialog).findByText("Coût estimé : gratuit")).toBeInTheDocument();
    expect(commands.voiceDesignEstimate).toHaveBeenLastCalledWith("voix", null);
    expect(commands.voiceDesignPreviews).not.toHaveBeenCalled();
  });

  it("does not offer the local service while it does not answer", async () => {
    commands.providersList.mockResolvedValue([
      { ...ELEVENLABS, hasKey: false },
      { ...VOIX, status: "Unreachable" },
    ]);
    const { dialog } = await openDesignDialog();

    expect(await within(dialog).findByText(/Connectez un service de voix/)).toBeInTheDocument();
    expect(within(dialog).getByRole("link", { name: "Ouvrir les Réglages" })).toHaveAttribute(
      "href",
      "/settings",
    );
    expect(commands.voiceDesignEstimate).not.toHaveBeenCalled();
  });

  it("cannot clone with the local service: cloning needs a service with a key", async () => {
    commands.providersList.mockResolvedValue([{ ...ELEVENLABS, hasKey: false }, VOIX]);
    const { dialog } = await openCloneDialog();

    expect(await within(dialog).findByText(/Connectez un service de voix/)).toBeInTheDocument();
    expect(
      within(dialog).queryByRole("group", { name: "Service de voix" }),
    ).not.toBeInTheDocument();
  });
});

// ----------------------------------------------------------------------------- voice cloning

describe("VoiceCloneDialog", () => {
  async function chooseRecordings(user: ReturnType<typeof userEvent.setup>, dialog: HTMLElement) {
    mocks.pickFiles.mockResolvedValue(["/home/me/rec-a.mp3", "/home/me/rec-b.wav"]);
    commands.audioFilesDurations.mockResolvedValue([6.5, 7]);
    await user.click(within(dialog).getByRole("button", { name: "Choisir des fichiers audio" }));
  }

  it("lists the chosen recordings with their durations", async () => {
    const { user, dialog } = await openCloneDialog();

    await chooseRecordings(user, dialog);

    const list = await within(dialog).findByRole("list", { name: "Enregistrements choisis" });
    const items = within(list).getAllByRole("listitem");
    expect(items).toHaveLength(2);
    expect(items[0]).toHaveTextContent("rec-a.mp3");
    await waitFor(() => expect(items[0]).toHaveTextContent("6,5 s"));
    expect(items[1]).toHaveTextContent("rec-b.wav");
    expect(items[1]).toHaveTextContent("7,0 s");
    expect(mocks.pickFiles).toHaveBeenCalledWith(
      expect.objectContaining({ multiple: true, directory: false }),
    );
    expect(commands.audioFilesDurations).toHaveBeenCalledWith([
      "/home/me/rec-a.mp3",
      "/home/me/rec-b.wav",
    ]);
  });

  it("cannot clone without the consent of the person, her name and recordings", async () => {
    commands.voiceClone.mockResolvedValue(
      makeSeries({
        characters: [
          {
            ...HERO,
            voice: {
              ...DESIGNED,
              origin: {
                kind: "Cloned",
                consent: {
                  personName: "Rémy Dupont",
                  confirmedAt: "2026-11-26T10:00:00Z",
                  sampleFiles: ["characters/c1/voice-samples/sample-01.mp3"],
                },
              },
            },
          },
        ],
      }),
    );
    const { user, dialog } = await openCloneDialog();
    const submit = within(dialog).getByRole("button", { name: "Cloner la voix" });
    expect(submit).toBeDisabled();

    await chooseRecordings(user, dialog);
    await within(dialog).findByRole("list", { name: "Enregistrements choisis" });
    await user.type(within(dialog).getByLabelText("Nom de la personne enregistrée"), "Rémy Dupont");
    const voiceName = within(dialog).getByLabelText("Nom de la voix");
    await user.clear(voiceName);
    await user.type(voiceName, "Papa Rémy");

    // Everything is there but the consent: still blocked, and nothing is sent.
    expect(submit).toBeDisabled();
    await user.click(submit);
    expect(commands.voiceClone).not.toHaveBeenCalled();

    const consent = within(dialog).getByRole("checkbox", {
      name: "J'ai l'accord explicite de la personne enregistrée pour cloner sa voix",
    });
    expect(consent).not.toBeChecked();
    await user.click(consent);
    expect(submit).toBeEnabled();
    await user.click(submit);

    await waitFor(() =>
      expect(commands.voiceClone).toHaveBeenCalledWith(
        "s1",
        "c1",
        "elevenlabs",
        "Papa Rémy",
        ["/home/me/rec-a.mp3", "/home/me/rec-b.wav"],
        { personName: "Rémy Dupont", confirmed: true },
      ),
    );
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(screen.getByText("Clonée")).toBeInTheDocument();
  });

  it("removes a recording from the list", async () => {
    const { user, dialog } = await openCloneDialog();
    await chooseRecordings(user, dialog);
    await within(dialog).findByRole("list", { name: "Enregistrements choisis" });

    await user.click(within(dialog).getByRole("button", { name: "Retirer rec-a.mp3" }));

    const items = within(dialog).getAllByRole("listitem");
    expect(items).toHaveLength(1);
    expect(items[0]).toHaveTextContent("rec-b.wav");
  });

  it("tells that the voice must be verified at the service before it can be used", async () => {
    commands.voiceClone.mockRejectedValue(providerError("voice_requires_verification"));
    const { user, dialog } = await openCloneDialog();
    await chooseRecordings(user, dialog);
    await within(dialog).findByRole("list", { name: "Enregistrements choisis" });
    await user.type(within(dialog).getByLabelText("Nom de la personne enregistrée"), "Rémy");
    await user.click(within(dialog).getByRole("checkbox", { name: /J'ai l'accord explicite/ }));

    await user.click(within(dialog).getByRole("button", { name: "Cloner la voix" }));

    expect(await within(dialog).findByRole("alert")).toHaveTextContent(
      "La voix doit être vérifiée chez ElevenLabs avant usage",
    );
  });

  it("says plainly that the plan of the account does not allow cloning", async () => {
    commands.voiceClone.mockRejectedValue(providerError("plan_insufficient"));
    const { user, dialog } = await openCloneDialog();
    await chooseRecordings(user, dialog);
    await within(dialog).findByRole("list", { name: "Enregistrements choisis" });
    await user.type(within(dialog).getByLabelText("Nom de la personne enregistrée"), "Rémy");
    await user.click(within(dialog).getByRole("checkbox", { name: /J'ai l'accord explicite/ }));

    await user.click(within(dialog).getByRole("button", { name: "Cloner la voix" }));

    expect(await within(dialog).findByRole("alert")).toHaveTextContent(
      "Votre abonnement ElevenLabs ne permet pas cette fonction",
    );
  });

  it("explains recordings that are too short", async () => {
    commands.voiceClone.mockRejectedValue(
      validationError(violation("samples", "samples.tooShort", { min: "10", totalS: "4.0" })),
    );
    const { user, dialog } = await openCloneDialog();
    await chooseRecordings(user, dialog);
    await within(dialog).findByRole("list", { name: "Enregistrements choisis" });
    await user.type(within(dialog).getByLabelText("Nom de la personne enregistrée"), "Rémy");
    await user.click(within(dialog).getByRole("checkbox", { name: /J'ai l'accord explicite/ }));

    await user.click(within(dialog).getByRole("button", { name: "Cloner la voix" }));

    expect(await within(dialog).findByRole("alert")).toHaveTextContent(
      "Les enregistrements sont trop courts (4 s) : il en faut au moins 10 s au total.",
    );
  });
});

// ---------------------------------------------------------------------------- series music

describe("SeriesMusicTab", () => {
  it("shows the musics of the series, with where they come from, and what they are for", async () => {
    await openMusicTab(makeSeries({ backgroundMusic: [IMPORTED_TRACK, GENERATED_TRACK] }));

    expect(
      await screen.findByText(
        "Chaque nouvel épisode reçoit automatiquement une de ces musiques, à tour de rôle, sans coût.",
      ),
    ).toBeInTheDocument();
    const list = await screen.findByRole("list", { name: "Musiques de la série" });
    const [imported, generated] = within(list).getAllByRole("listitem");
    expect(imported).toHaveTextContent("Générique maison");
    expect(within(imported as HTMLElement).getByText("Importée")).toBeInTheDocument();
    expect(generated).toHaveTextContent("Ukulélé joyeux");
    expect(within(generated as HTMLElement).getByText("Générée")).toBeInTheDocument();
    // Playable from the media server.
    await waitFor(() =>
      expect(list.querySelectorAll("audio")[1]).toHaveAttribute(
        "src",
        `${BASE}${FOLDER}/music/music-02.mp3`,
      ),
    );
  });

  it("plays a music", async () => {
    const play = vi.spyOn(HTMLMediaElement.prototype, "play").mockResolvedValue(undefined);
    const user = await openMusicTab(makeSeries({ backgroundMusic: [IMPORTED_TRACK] }));

    const button = await screen.findByRole("button", { name: "Écouter Générique maison" });
    // The media server is asked first: the button waits for the address of the file.
    await waitFor(() => expect(button).toBeEnabled());
    await user.click(button);

    expect(play).toHaveBeenCalledTimes(1);
  });

  it("imports a music only once the rights are confirmed", async () => {
    mocks.pickFiles.mockResolvedValue(["/home/me/jingle-maison.mp3"]);
    commands.seriesMusicImport.mockResolvedValue(
      makeSeries({ backgroundMusic: [{ ...IMPORTED_TRACK, title: "Jingle maison" }] }),
    );
    const user = await openMusicTab();
    const importSection = await screen.findByRole("region", { name: "Importer une musique" });
    const submit = within(importSection).getByRole("button", { name: "Importer la musique" });
    expect(submit).toBeDisabled();

    await user.click(
      within(importSection).getByRole("button", { name: "Choisir un fichier audio" }),
    );
    expect(await within(importSection).findByText("jingle-maison.mp3")).toBeInTheDocument();
    // The title starts as the name of the file.
    const title = within(importSection).getByLabelText("Titre");
    expect(title).toHaveValue("jingle-maison");
    await user.clear(title);
    await user.type(title, "Jingle maison");

    // A file and a title, but no rights: still blocked.
    expect(submit).toBeDisabled();
    await user.click(submit);
    expect(commands.seriesMusicImport).not.toHaveBeenCalled();

    await user.click(
      within(importSection).getByRole("checkbox", { name: "J'ai les droits sur cette musique" }),
    );
    await user.click(submit);

    await waitFor(() =>
      expect(commands.seriesMusicImport).toHaveBeenCalledWith(
        "s1",
        "/home/me/jingle-maison.mp3",
        "Jingle maison",
        true,
      ),
    );
    const list = await screen.findByRole("list", { name: "Musiques de la série" });
    expect(list).toHaveTextContent("Jingle maison");
  });

  it("shows what a generation costs before it is launched, then adds the music", async () => {
    commands.seriesMusicGenerate.mockResolvedValue({
      series: makeSeries({ backgroundMusic: [GENERATED_TRACK] }),
      cost: 225_000,
    });
    const user = await openMusicTab();
    const section = await screen.findByRole("region", { name: "Générer une musique" });
    const submit = within(section).getByRole("button", { name: "Générer la musique" });
    expect(submit).toBeDisabled();

    await user.type(
      within(section).getByLabelText("Description de la musique"),
      "Ukulélé joyeux et léger",
    );
    await user.type(within(section).getByLabelText("Titre"), "Ukulélé joyeux");

    // The default length is 90 s; its price is asked, and shown, before anything is paid.
    expect(within(section).getByLabelText("Durée (secondes)")).toHaveValue(90);
    const cost = await within(section).findByText(/Coût estimé/);
    await waitFor(() => expect(plainSpaces(cost.textContent ?? "")).toContain("0,23 $"));
    expect(commands.seriesMusicEstimate).toHaveBeenCalledWith(90);
    expect(commands.seriesMusicGenerate).not.toHaveBeenCalled();

    await waitFor(() => expect(submit).toBeEnabled());
    await user.click(submit);

    await waitFor(() =>
      expect(commands.seriesMusicGenerate).toHaveBeenCalledWith(
        "s1",
        "Ukulélé joyeux et léger",
        90,
        "Ukulélé joyeux",
      ),
    );
    const list = await screen.findByRole("list", { name: "Musiques de la série" });
    expect(list).toHaveTextContent("Ukulélé joyeux");
    expect(await screen.findByText(/Musique générée/)).toBeInTheDocument();
  });

  it("prices another duration when the user changes it", async () => {
    commands.seriesMusicEstimate.mockImplementation(async (seconds: number) => seconds * 2_500);
    const user = await openMusicTab();
    const section = await screen.findByRole("region", { name: "Générer une musique" });
    const duration = within(section).getByLabelText("Durée (secondes)");

    await user.clear(duration);
    await user.type(duration, "45");

    await waitFor(() => expect(commands.seriesMusicEstimate).toHaveBeenLastCalledWith(45));
  });

  it("keeps the generation blocked while the length is out of 30 to 120 seconds", async () => {
    const user = await openMusicTab();
    const section = await screen.findByRole("region", { name: "Générer une musique" });
    await user.type(within(section).getByLabelText("Description de la musique"), "Piano calme");
    await user.type(within(section).getByLabelText("Titre"), "Piano");
    const duration = within(section).getByLabelText("Durée (secondes)");

    await user.clear(duration);
    await user.type(duration, "200");

    expect(within(section).getByRole("button", { name: "Générer la musique" })).toBeDisabled();
  });

  it("explains a generation the service refuses because of the plan", async () => {
    commands.seriesMusicGenerate.mockRejectedValue(providerError("plan_insufficient"));
    const user = await openMusicTab();
    const section = await screen.findByRole("region", { name: "Générer une musique" });
    await user.type(within(section).getByLabelText("Description de la musique"), "Piano calme");
    await user.type(within(section).getByLabelText("Titre"), "Piano");
    const submit = within(section).getByRole("button", { name: "Générer la musique" });
    await waitFor(() => expect(submit).toBeEnabled());

    await user.click(submit);

    expect(await within(section).findByRole("alert")).toHaveTextContent(
      "Votre abonnement ElevenLabs ne permet pas cette fonction",
    );
  });

  it("removes a music after a confirmation", async () => {
    commands.seriesMusicRemove.mockResolvedValue(
      makeSeries({ backgroundMusic: [GENERATED_TRACK] }),
    );
    const user = await openMusicTab(
      makeSeries({ backgroundMusic: [IMPORTED_TRACK, GENERATED_TRACK] }),
    );
    const list = await screen.findByRole("list", { name: "Musiques de la série" });
    const [first] = within(list).getAllByRole("listitem");

    await user.click(within(first as HTMLElement).getByRole("button", { name: /Retirer/ }));

    const confirm = await screen.findByRole("alertdialog", {
      name: /Retirer « Générique maison »/,
    });
    // Nothing is removed until it is confirmed.
    expect(commands.seriesMusicRemove).not.toHaveBeenCalled();
    await user.click(within(confirm).getByRole("button", { name: "Retirer" }));

    await waitFor(() => expect(commands.seriesMusicRemove).toHaveBeenCalledWith("s1", 0));
    await waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull());
    expect(await screen.findByRole("list", { name: "Musiques de la série" })).not.toHaveTextContent(
      "Générique maison",
    );
  });

  it("does not remove anything when the confirmation is cancelled", async () => {
    const user = await openMusicTab(makeSeries({ backgroundMusic: [IMPORTED_TRACK] }));
    await user.click(await screen.findByRole("button", { name: /Retirer/ }));
    const confirm = await screen.findByRole("alertdialog");

    await user.click(within(confirm).getByRole("button", { name: "Annuler" }));

    expect(commands.seriesMusicRemove).not.toHaveBeenCalled();
  });

  it("cannot add a sixth music", async () => {
    const tracks = [1, 2, 3, 4, 5].map(
      (n): BackgroundMusic => ({
        ...IMPORTED_TRACK,
        file: `music/music-0${n}.mp3`,
        title: `Musique ${n}`,
      }),
    );
    await openMusicTab(makeSeries({ backgroundMusic: tracks }));

    expect(await screen.findByText(/déjà 5 musiques/)).toBeInTheDocument();
    const importSection = screen.getByRole("region", { name: "Importer une musique" });
    expect(
      within(importSection).getByRole("button", { name: "Choisir un fichier audio" }),
    ).toBeDisabled();
    expect(
      within(importSection).getByRole("button", { name: "Importer la musique" }),
    ).toBeDisabled();
    const generateSection = screen.getByRole("region", { name: "Générer une musique" });
    expect(
      within(generateSection).getByRole("button", { name: "Générer la musique" }),
    ).toBeDisabled();
    expect(within(generateSection).getByLabelText("Description de la musique")).toBeDisabled();
  });

  it("explains an import the engine refuses", async () => {
    mocks.pickFiles.mockResolvedValue(["/home/me/silence.mp3"]);
    commands.seriesMusicImport.mockRejectedValue(
      validationError(violation("backgroundMusic", "backgroundMusic.unreadable")),
    );
    const user = await openMusicTab();
    const section = await screen.findByRole("region", { name: "Importer une musique" });
    await user.click(within(section).getByRole("button", { name: "Choisir un fichier audio" }));
    await within(section).findByText("silence.mp3");
    await user.click(within(section).getByRole("checkbox", { name: /J'ai les droits/ }));

    await user.click(within(section).getByRole("button", { name: "Importer la musique" }));

    expect(await within(section).findByRole("alert")).toHaveTextContent("n'a pas de son");
  });
});

// ------------------------------------------------------------------------------------- i18n

/** The dotted paths of the strings of a translation tree. */
function keysOf(tree: unknown, prefix = ""): string[] {
  if (typeof tree !== "object" || tree === null) return [prefix];
  return Object.entries(tree).flatMap(([key, value]) =>
    keysOf(value, prefix ? `${prefix}.${key}` : key),
  );
}

describe("translations of the voices and the music", () => {
  const SECTIONS = [
    "series.voiceService",
    "series.voiceDesign",
    "series.voiceClone",
    "series.music",
    "series.audio",
    "errors.providerCodes",
  ];

  function section(tree: unknown, path: string): unknown {
    return path
      .split(".")
      .reduce<unknown>((node, key) => (node as Record<string, unknown>)?.[key], tree);
  }

  it("exist in both languages, with the same keys", () => {
    for (const path of SECTIONS) {
      const french = keysOf(section(fr, path), path);
      const english = keysOf(section(en, path), path);
      expect(french.length, path).toBeGreaterThan(0);
      expect(english, path).toEqual(french);
    }
  });

  it("speaks English when the interface does", async () => {
    await i18n.changeLanguage("en");
    await openMusicTab(makeSeries(), "Music");

    expect(
      await screen.findByText(
        "Each new episode automatically gets one of these musics, in turn, at no cost.",
      ),
    ).toBeInTheDocument();
    expect(
      screen.getByRole("checkbox", { name: "I have the rights to this music" }),
    ).toBeInTheDocument();
  });
});
