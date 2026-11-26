import { QueryClientProvider } from "@tanstack/react-query";
import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import type {
  AppSettings,
  Capability,
  DoctorReport,
  ModelSpec,
  Pricing,
  ProviderInfo,
} from "@/bindings";
import { TooltipProvider } from "@/components/ui/tooltip";
import { createTestQueryClient, makeError } from "./helpers";

const mocks = vi.hoisted(() => ({
  commands: {
    settingsGet: vi.fn(),
    settingsUpdate: vi.fn(),
    providersList: vi.fn(),
    providerSetKey: vi.fn(),
    providerVerify: vi.fn(),
    providerDeleteKey: vi.fn(),
    providerSetBaseUrl: vi.fn(),
    catalogList: vi.fn(),
    catalogWarnings: vi.fn(),
    defaultModelGet: vi.fn(),
    defaultModelSet: vi.fn(),
    doctor: vi.fn(),
  },
}));
vi.mock("@/bindings", () => ({ commands: mocks.commands }));

import { formatPricing } from "@/features/settings/pricing";
import { SettingsPage } from "@/features/settings/SettingsPage";
import { UiLanguageSync } from "@/features/settings/UiLanguageSync";
import i18n from "@/i18n";
import en from "@/i18n/en.json";
import fr from "@/i18n/fr.json";

// Fake keys: none of them is a credential.
const FAL_KEY = "test-fal-key:secret-0123456789";
const OPENROUTER_KEY = "sk-or-v1-test0123456789abcdef";

const OPENROUTER: ProviderInfo = {
  id: "openrouter",
  displayName: "OpenRouter",
  capabilities: ["Text"],
  needsKey: true,
  hasKey: true,
  status: "Connected",
  lastVerifiedAt: "2026-11-26T10:00:00Z",
};
const FAL: ProviderInfo = {
  id: "fal",
  displayName: "fal.ai",
  capabilities: ["Image", "Video", "LipSync", "Music", "Sfx"],
  needsKey: true,
  hasKey: false,
  status: "Unknown",
  lastVerifiedAt: null,
};
const ELEVENLABS: ProviderInfo = {
  id: "elevenlabs",
  displayName: "ElevenLabs",
  capabilities: ["Voice", "Music", "Sfx"],
  needsKey: true,
  hasKey: true,
  status: "InvalidKey",
  lastVerifiedAt: null,
};

/** The local voice service: no key, an address, and a status that comes from its own check. */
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

const DOCTOR: DoctorReport = {
  ffmpeg: { found: true, version: "6.1.1", hasLibass: true, path: "/usr/bin/ffmpeg", error: null },
  keychain: { available: true, error: null },
  workspacePath: "/home/me/ToonCreator",
  catalogWarnings: 0,
  startupError: null,
};

function model(
  provider: string,
  modelId: string,
  capability: Capability,
  displayName: string,
  pricing: Pricing,
  license?: ModelSpec["license"],
): ModelSpec {
  return { provider, modelId, capability, displayName, pricing, ...(license ? { license } : {}) };
}

const NANO_PRO = model("fal", "fal-ai/nano-banana-pro/edit", "Image", "Nano Banana Pro Edit", {
  kind: "PerImage",
  usdMicrosPerImage: 150_000,
});
const SEEDREAM = model("fal", "bytedance/seedream/v5.5/edit", "Image", "Seedream 5.5 Edit", {
  kind: "PerImage",
  usdMicrosPerImage: 30_000,
});
const KLING = model("fal", "kling/v4/image-to-video", "Video", "Kling 4.0", {
  kind: "PerSecond",
  byResolution: { "1080p": 235_000, "720p": 157_000 },
});
const CLAUDE = model("openrouter", "anthropic/claude-sonnet-5", "Text", "Claude Sonnet 5", {
  kind: "PerMillionTokens",
  inputUsdMicrosPerMTok: 2_000_000,
  outputUsdMicrosPerMTok: 10_000_000,
});
const FREE: Pricing = { kind: "PerThousandChars", usdMicrosPer1kChars: 0 };
const VOXTRAL = model(
  "voix",
  "voxtral",
  "Voice",
  "Voxtral local (gratuit, usage non commercial)",
  FREE,
  { name: "CC BY-NC 4.0", commercialUse: false },
);
const MING = model("voix", "ming", "Voice", "Ming local (gratuit, voix décrite)", FREE, {
  name: "MIT",
  commercialUse: true,
});
const MODELS = [NANO_PRO, SEEDREAM, KLING, CLAUDE, VOXTRAL, MING];

/** What `providers_list` answers; tests change it to simulate the engine's state. */
let providers: ProviderInfo[];
let settings: AppSettings;
let doctor: DoctorReport;

function stubEngine() {
  providers = [ELEVENLABS, FAL, OPENROUTER];
  settings = { ...SETTINGS };
  doctor = DOCTOR;
  mocks.commands.providersList.mockReset().mockImplementation(async () => providers);
  mocks.commands.settingsGet.mockReset().mockImplementation(async () => settings);
  mocks.commands.settingsUpdate.mockReset().mockImplementation(async (patch: object) => {
    settings = { ...settings, ...patch };
    return settings;
  });
  mocks.commands.doctor.mockReset().mockImplementation(async () => doctor);
  mocks.commands.catalogList
    .mockReset()
    .mockImplementation(async (capability: Capability | null) =>
      MODELS.filter((spec) => capability === null || spec.capability === capability),
    );
  mocks.commands.catalogWarnings.mockReset().mockResolvedValue([]);
  mocks.commands.defaultModelGet
    .mockReset()
    .mockImplementation(async (capability: Capability) =>
      capability === "Image" ? { provider: "fal", model: NANO_PRO.modelId } : null,
    );
  mocks.commands.defaultModelSet.mockReset().mockResolvedValue(settings);
  mocks.commands.providerSetKey.mockReset();
  mocks.commands.providerVerify.mockReset();
  mocks.commands.providerDeleteKey.mockReset();
}

function renderSettings() {
  const client = createTestQueryClient();
  const view = render(
    <QueryClientProvider client={client}>
      <TooltipProvider>
        <SettingsPage />
      </TooltipProvider>
    </QueryClientProvider>,
  );
  return { client, ...view };
}

async function card(name: string) {
  return within(await screen.findByRole("group", { name }));
}

beforeAll(() => {
  // jsdom lacks what Radix Select needs to open.
  Element.prototype.hasPointerCapture ??= () => false;
  Element.prototype.setPointerCapture ??= () => undefined;
  Element.prototype.releasePointerCapture ??= () => undefined;
  Element.prototype.scrollIntoView ??= () => undefined;
});

beforeEach(stubEngine);

describe("SettingsPage: services", () => {
  it("shows a card per service with its capabilities and its connection status", async () => {
    renderSettings();

    expect(screen.getByRole("heading", { level: 1, name: "Réglages" })).toBeInTheDocument();
    const openrouter = await card("OpenRouter");
    expect(openrouter.getByText("Connecté")).toBeInTheDocument();
    expect(openrouter.getByText("Script")).toBeInTheDocument();
    expect(openrouter.getByText(/Dernière vérification/)).toBeInTheDocument();
    const fal = await card("fal.ai");
    expect(fal.getByText("Non vérifié")).toBeInTheDocument();
    for (const capability of ["Image", "Vidéo", "Synchro labiale", "Musique", "Bruitage"]) {
      expect(fal.getByText(capability)).toBeInTheDocument();
    }
    const elevenlabs = await card("ElevenLabs");
    expect(elevenlabs.getByText("Clé invalide")).toBeInTheDocument();
  });

  it("shows « clé enregistrée » for a stored key, and no input value, never the key", async () => {
    renderSettings();

    const openrouter = await card("OpenRouter");
    expect(openrouter.getByText("•••• clé enregistrée")).toBeInTheDocument();
    expect(openrouter.getByLabelText("Clé API")).toHaveValue("");
    const fal = await card("fal.ai");
    expect(fal.queryByText("•••• clé enregistrée")).not.toBeInTheDocument();
    expect(fal.getByText("Aucune clé enregistrée")).toBeInTheDocument();
  });

  it("only offers Verify and Delete for a service that has a key", async () => {
    renderSettings();

    const fal = await card("fal.ai");
    expect(fal.getByRole("button", { name: "Enregistrer et vérifier" })).toBeDisabled();
    expect(fal.queryByRole("button", { name: "Vérifier" })).not.toBeInTheDocument();
    expect(fal.queryByRole("button", { name: "Supprimer" })).not.toBeInTheDocument();
    const openrouter = await card("OpenRouter");
    expect(openrouter.getByRole("button", { name: "Vérifier" })).toBeEnabled();
    expect(openrouter.getByRole("button", { name: "Supprimer" })).toBeEnabled();
  });

  it("masks the key field and saves a pasted key, then clears the field", async () => {
    const user = userEvent.setup();
    mocks.commands.providerSetKey.mockImplementation(async () => {
      providers = [ELEVENLABS, { ...FAL, hasKey: true, status: "Connected" }, OPENROUTER];
      return providers[1];
    });
    renderSettings();
    const fal = await card("fal.ai");
    const input = fal.getByLabelText("Clé API");
    expect(input).toHaveAttribute("type", "password");

    await user.click(input);
    await user.paste(FAL_KEY);
    await user.click(fal.getByRole("button", { name: "Enregistrer et vérifier" }));

    await waitFor(() => expect(mocks.commands.providerSetKey).toHaveBeenCalledWith("fal", FAL_KEY));
    await waitFor(() => expect(fal.getByLabelText("Clé API")).toHaveValue(""));
    expect(await fal.findByText("Connecté")).toBeInTheDocument();
    expect(fal.getByText("•••• clé enregistrée")).toBeInTheDocument();
    expect(document.body.innerHTML).not.toContain(FAL_KEY);
  });

  it("saves with Enter", async () => {
    const user = userEvent.setup();
    mocks.commands.providerSetKey.mockResolvedValue({ ...FAL, hasKey: true, status: "Connected" });
    renderSettings();
    const fal = await card("fal.ai");

    await user.click(fal.getByLabelText("Clé API"));
    await user.paste(FAL_KEY);
    await user.keyboard("{Enter}");

    await waitFor(() => expect(mocks.commands.providerSetKey).toHaveBeenCalledWith("fal", FAL_KEY));
  });

  it("shows the account the check found", async () => {
    const user = userEvent.setup();
    mocks.commands.providerVerify.mockResolvedValue({
      ...OPENROUTER,
      account: { label: "ma clé", creditUsd: 12_500_000, detail: "limit: $20.00" },
    });
    renderSettings();

    const openrouter = await card("OpenRouter");
    await user.click(openrouter.getByRole("button", { name: "Vérifier" }));

    expect(mocks.commands.providerVerify).toHaveBeenCalledWith("openrouter");
    expect(await openrouter.findByText(/ma clé/)).toBeInTheDocument();
    expect(openrouter.getByText(/12,50/)).toBeInTheDocument();
    expect(openrouter.getByText(/limit: \$20\.00/)).toBeInTheDocument();
  });

  it.each([
    ["InvalidKey", "Clé invalide", "Le service a refusé cette clé"],
    ["NoCredit", "Crédit épuisé", "Le crédit du compte est épuisé"],
    ["Unreachable", "Injoignable", "Le service n'a pas répondu"],
  ] as const)(
    "explains a %s result in plain words and keeps the key out of the page",
    async (status, pill, message) => {
      const user = userEvent.setup();
      mocks.commands.providerSetKey.mockImplementation(async () => {
        providers = [ELEVENLABS, FAL, { ...OPENROUTER, status }];
        return providers[2];
      });
      renderSettings();
      const openrouter = await card("OpenRouter");

      await user.click(openrouter.getByLabelText("Clé API"));
      await user.paste(OPENROUTER_KEY);
      await user.click(openrouter.getByRole("button", { name: "Enregistrer et vérifier" }));

      expect(await openrouter.findByText(pill)).toBeInTheDocument();
      expect(openrouter.getByText(new RegExp(message))).toBeInTheDocument();
      expect(openrouter.queryByText("Connecté")).not.toBeInTheDocument();
      expect(document.body.innerHTML).not.toContain(OPENROUTER_KEY);
    },
  );

  it("explains a stored key that was refused, as soon as the screen opens", async () => {
    renderSettings();

    const elevenlabs = await card("ElevenLabs");
    expect(elevenlabs.getByText(/Le service a refusé cette clé/)).toBeInTheDocument();
    const openrouter = await card("OpenRouter");
    expect(openrouter.queryByText(/refusé/)).not.toBeInTheDocument();
  });

  it("shows the translated error when a command fails", async () => {
    const user = userEvent.setup();
    mocks.commands.providerSetKey.mockRejectedValue(
      makeError({ kind: "Io", i18nKey: "errors.keychainUnavailable" }),
    );
    renderSettings();
    const fal = await card("fal.ai");

    await user.click(fal.getByLabelText("Clé API"));
    await user.paste(FAL_KEY);
    await user.click(fal.getByRole("button", { name: "Enregistrer et vérifier" }));

    expect(await fal.findByRole("alert")).toHaveTextContent(
      "Le trousseau du système est inaccessible",
    );
    expect(document.body.innerHTML).not.toContain("boom");
  });

  it("asks for confirmation before deleting a key", async () => {
    const user = userEvent.setup();
    mocks.commands.providerDeleteKey.mockImplementation(async () => {
      providers = [ELEVENLABS, FAL, { ...OPENROUTER, hasKey: false, status: "Unknown" }];
      return providers[2];
    });
    renderSettings();
    const openrouter = await card("OpenRouter");

    await user.click(openrouter.getByRole("button", { name: "Supprimer" }));
    const dialog = await screen.findByRole("dialog", { name: /Supprimer la clé de OpenRouter/ });
    await user.click(within(dialog).getByRole("button", { name: "Annuler" }));
    expect(mocks.commands.providerDeleteKey).not.toHaveBeenCalled();

    await user.click(openrouter.getByRole("button", { name: "Supprimer" }));
    await user.click(
      within(await screen.findByRole("dialog")).getByRole("button", { name: "Supprimer la clé" }),
    );

    await waitFor(() =>
      expect(mocks.commands.providerDeleteKey).toHaveBeenCalledWith("openrouter"),
    );
    await waitFor(() =>
      expect(openrouter.queryByText("•••• clé enregistrée")).not.toBeInTheDocument(),
    );
  });

  it("never renders a key value anywhere on the page", async () => {
    const user = userEvent.setup();
    mocks.commands.providerVerify.mockResolvedValue({ ...OPENROUTER, account: { label: "main" } });
    renderSettings();
    const openrouter = await card("OpenRouter");
    await user.click(openrouter.getByRole("button", { name: "Vérifier" }));
    await openrouter.findByText(/main/);

    const page = document.body.innerHTML + document.body.textContent;
    for (const key of [FAL_KEY, OPENROUTER_KEY]) expect(page).not.toContain(key);
    for (const input of document.querySelectorAll("input[type=password]")) {
      expect(input).toHaveValue("");
    }
  });
});

describe("SettingsPage: the local voice service", () => {
  beforeEach(() => {
    providers = [ELEVENLABS, FAL, OPENROUTER, VOIX];
  });

  it("is a card without a key field: free, on this PC, with its address and its status", async () => {
    renderSettings();

    const voix = await card("voix (local)");
    expect(await voix.findByText("Connecté")).toBeInTheDocument();
    expect(voix.getByText("Voix")).toBeInTheDocument();
    expect(voix.getByText(/Gratuit, sur ce PC/)).toBeInTheDocument();
    // No key to type, store or delete.
    expect(voix.queryByLabelText("Clé API")).not.toBeInTheDocument();
    expect(voix.queryByText("Aucune clé enregistrée")).not.toBeInTheDocument();
    expect(voix.queryByRole("button", { name: "Enregistrer et vérifier" })).not.toBeInTheDocument();
    expect(voix.queryByRole("button", { name: "Supprimer" })).not.toBeInTheDocument();
    // The address is the default one until the user changes it.
    const address = voix.getByLabelText("Adresse du service");
    expect(address).toHaveValue("http://127.0.0.1:8767");
    expect(voix.getByRole("button", { name: "Vérifier" })).toBeEnabled();
    // The cards of the other services keep their key field.
    expect((await card("fal.ai")).getByLabelText("Clé API")).toBeInTheDocument();
  });

  it("checks the service on demand and says what the check found", async () => {
    const user = userEvent.setup();
    mocks.commands.providerVerify.mockResolvedValue({ ...VOIX, status: "Connected" });
    renderSettings();
    const voix = await card("voix (local)");

    await user.click(voix.getByRole("button", { name: "Vérifier" }));

    await waitFor(() => expect(mocks.commands.providerVerify).toHaveBeenCalledWith("voix"));
    expect(mocks.commands.providerSetKey).not.toHaveBeenCalled();
    expect(mocks.commands.providerSetBaseUrl).not.toHaveBeenCalled();
  });

  it("saves another address, then checks the service at that address", async () => {
    const user = userEvent.setup();
    const calls: string[] = [];
    mocks.commands.providerSetBaseUrl.mockImplementation(
      async (_id: string, baseUrl: string | null) => {
        calls.push("setBaseUrl");
        providers = [ELEVENLABS, FAL, OPENROUTER, { ...VOIX, baseUrl, status: "Unknown" }];
        return providers[3];
      },
    );
    mocks.commands.providerVerify.mockImplementation(async () => {
      calls.push("verify");
      providers = [ELEVENLABS, FAL, OPENROUTER, { ...VOIX, baseUrl: "http://192.168.1.20:8767" }];
      return providers[3];
    });
    renderSettings();
    const voix = await card("voix (local)");
    const address = voix.getByLabelText("Adresse du service");
    const save = voix.getByRole("button", { name: "Enregistrer l'adresse" });
    // Nothing to save while the address is the one that applies.
    expect(save).toBeDisabled();

    await user.clear(address);
    await user.type(address, "http://192.168.1.20:8767");
    await user.click(save);

    await waitFor(() =>
      expect(mocks.commands.providerSetBaseUrl).toHaveBeenCalledWith(
        "voix",
        "http://192.168.1.20:8767",
      ),
    );
    await waitFor(() => expect(mocks.commands.providerVerify).toHaveBeenCalledWith("voix"));
    expect(calls).toEqual(["setBaseUrl", "verify"]);
    // The key commands are never used for a service without key.
    expect(mocks.commands.providerSetKey).not.toHaveBeenCalled();
    await waitFor(() =>
      expect(voix.getByLabelText("Adresse du service")).toHaveValue("http://192.168.1.20:8767"),
    );
  });

  it("goes back to the default address with null", async () => {
    const user = userEvent.setup();
    providers = [ELEVENLABS, FAL, OPENROUTER, { ...VOIX, baseUrl: "http://192.168.1.20:8767" }];
    mocks.commands.providerSetBaseUrl.mockImplementation(async () => {
      providers = [ELEVENLABS, FAL, OPENROUTER, VOIX];
      return VOIX;
    });
    mocks.commands.providerVerify.mockResolvedValue(VOIX);
    renderSettings();
    const voix = await card("voix (local)");
    expect(voix.getByLabelText("Adresse du service")).toHaveValue("http://192.168.1.20:8767");

    await user.click(voix.getByRole("button", { name: "Adresse par défaut" }));

    await waitFor(() =>
      expect(mocks.commands.providerSetBaseUrl).toHaveBeenCalledWith("voix", null),
    );
    await waitFor(() => expect(mocks.commands.providerVerify).toHaveBeenCalledWith("voix"));
    await waitFor(() =>
      expect(voix.getByLabelText("Adresse du service")).toHaveValue("http://127.0.0.1:8767"),
    );
    // Already on the default address: nothing to reset.
    expect(voix.queryByRole("button", { name: "Adresse par défaut" })).not.toBeInTheDocument();
  });

  it("tells to run `voix api on` when the service does not answer", async () => {
    const user = userEvent.setup();
    providers = [ELEVENLABS, FAL, OPENROUTER, { ...VOIX, status: "Unreachable" }];
    mocks.commands.providerVerify.mockResolvedValue({
      ...VOIX,
      status: "Unreachable",
      lastError: "connection refused: start the service with `voix api on`",
    });
    renderSettings();
    const voix = await card("voix (local)");

    // As soon as the screen opens, with the hint.
    expect(await voix.findByText("Injoignable")).toBeInTheDocument();
    expect(voix.getByText(/Lancez « voix api on » dans un terminal/)).toBeInTheDocument();

    await user.click(voix.getByRole("button", { name: "Vérifier" }));

    // The reason the check gave is shown too (it is the service's own words).
    expect(await voix.findByText(/connection refused/)).toBeInTheDocument();
    expect(voix.getByText(/Lancez « voix api on » dans un terminal/)).toBeInTheDocument();
  });

  it("explains an address the engine refuses", async () => {
    const user = userEvent.setup();
    mocks.commands.providerSetBaseUrl.mockRejectedValue(
      makeError({
        kind: "Validation",
        i18nKey: "errors.validation",
        params: {
          count: 1,
          violations: [{ path: "providers.voix.baseUrl", code: "baseUrl.invalid", params: {} }],
        },
      }),
    );
    renderSettings();
    const voix = await card("voix (local)");
    const address = voix.getByLabelText("Adresse du service");

    await user.clear(address);
    await user.type(address, "pas une adresse");
    await user.click(voix.getByRole("button", { name: "Enregistrer l'adresse" }));

    expect(await voix.findByRole("alert")).toHaveTextContent("L'adresse n'est pas valide");
    expect(mocks.commands.providerVerify).not.toHaveBeenCalled();
  });
});

describe("SettingsPage: models per step", () => {
  it("lists the models of a step with their indicative price and the current default", async () => {
    const user = userEvent.setup();
    renderSettings();

    const select = await screen.findByRole("combobox", { name: "Image clé" });
    await waitFor(() => expect(select).toHaveTextContent("Nano Banana Pro Edit"));
    await user.click(select);

    const listbox = await screen.findByRole("listbox");
    expect(
      within(listbox).getByRole("option", { name: /Nano Banana Pro Edit/ }),
    ).toBeInTheDocument();
    expect(within(listbox).getByRole("option", { name: /Seedream 5.5 Edit/ })).toBeInTheDocument();
    expect(within(listbox).getByText("$0.15/image")).toBeInTheDocument();
    expect(within(listbox).getByText("$0.03/image")).toBeInTheDocument();
  });

  it("marks the models with a non-commercial licence and shows a free model as free", async () => {
    providers = [ELEVENLABS, FAL, OPENROUTER, VOIX];
    const user = userEvent.setup();
    renderSettings();

    const select = await screen.findByRole("combobox", { name: "Voix" });
    await user.click(select);

    const listbox = await screen.findByRole("listbox");
    const voxtral = within(listbox).getByRole("option", { name: /Voxtral local/ });
    // The badge says it, and the licence is in its tooltip.
    const badge = within(voxtral).getByText("Usage non commercial");
    expect(badge).toHaveAttribute("title", expect.stringContaining("CC BY-NC 4.0"));
    expect(within(voxtral).getByText("gratuit")).toBeInTheDocument();
    // A model with a commercial licence carries no badge.
    const ming = within(listbox).getByRole("option", { name: /Ming local/ });
    expect(within(ming).queryByText("Usage non commercial")).not.toBeInTheDocument();
    expect(within(ming).getByText("gratuit")).toBeInTheDocument();
  });

  it("shows the badge on the model that is the default of the step", async () => {
    providers = [ELEVENLABS, FAL, OPENROUTER, VOIX];
    mocks.commands.defaultModelGet.mockImplementation(async (capability: Capability) =>
      capability === "Voice" ? { provider: "voix", model: "voxtral" } : null,
    );
    renderSettings();

    const select = await screen.findByRole("combobox", { name: "Voix" });

    await waitFor(() => expect(select).toHaveTextContent("Voxtral local"));
    expect(select).toHaveTextContent("Usage non commercial");
  });

  it("saves the model chosen as the default of the step", async () => {
    const user = userEvent.setup();
    renderSettings();

    await user.click(await screen.findByRole("combobox", { name: "Image clé" }));
    await user.click(await screen.findByRole("option", { name: /Seedream 5.5 Edit/ }));

    await waitFor(() =>
      expect(mocks.commands.defaultModelSet).toHaveBeenCalledWith("Image", {
        provider: "fal",
        model: SEEDREAM.modelId,
      }),
    );
  });

  it("shows the price of a video model per second at its cheapest resolution", async () => {
    const user = userEvent.setup();
    renderSettings();

    await user.click(await screen.findByRole("combobox", { name: "Vidéo" }));

    const listbox = await screen.findByRole("listbox");
    expect(within(listbox).getByText("$0.157/s (720p)")).toBeInTheDocument();
  });

  it("asks to connect a service for a step no connected service can do", async () => {
    mocks.commands.catalogList.mockImplementation(async (capability: Capability | null) =>
      capability === "Text" ? [CLAUDE] : [],
    );
    renderSettings();

    const voice = await screen.findByRole("group", { name: "Voix" });
    expect(
      await within(voice).findByText("Connectez un service pour cette étape"),
    ).toBeInTheDocument();
    expect(within(voice).queryByRole("combobox")).not.toBeInTheDocument();
    const script = screen.getByRole("group", { name: "Script" });
    expect(await within(script).findByRole("combobox", { name: "Script" })).toBeInTheDocument();
  });

  it("says when the default model depends on a service that is not connected", async () => {
    const stable = model("fal", "fal-ai/stable-audio", "Music", "Stable Audio", {
      kind: "PerRequest",
      usdMicros: 37_600,
    });
    mocks.commands.defaultModelGet.mockImplementation(async (capability: Capability) =>
      capability === "Music" ? { provider: "elevenlabs", model: "music_v2_5" } : null,
    );
    mocks.commands.catalogList.mockImplementation(async (capability: Capability | null) =>
      capability === "Music" ? [stable] : [],
    );
    renderSettings();

    const music = await screen.findByRole("group", { name: "Musique" });

    expect(
      await within(music).findByText(/dépend de ElevenLabs, qui n'est pas connecté/),
    ).toBeInTheDocument();
    expect(within(music).getByRole("combobox", { name: "Musique" })).toBeInTheDocument();
  });

  it("lists the catalog entries that were ignored", async () => {
    mocks.commands.catalogWarnings.mockResolvedValue([
      "Override, models[2] fal/x: unknown capability",
    ]);
    renderSettings();

    expect(
      await screen.findByText("Override, models[2] fal/x: unknown capability"),
    ).toBeInTheDocument();
    expect(screen.getByText(/entrée du catalogue a été ignorée/)).toBeInTheDocument();
  });

  it("shows no warning block when the catalog is clean", async () => {
    renderSettings();

    await screen.findByRole("combobox", { name: "Image clé" });
    expect(screen.queryByText(/du catalogue (a|ont) été ignorée/)).not.toBeInTheDocument();
  });
});

describe("SettingsPage: general", () => {
  it("switches the language at once and saves it", async () => {
    const user = userEvent.setup();
    renderSettings();

    await user.click(await screen.findByRole("button", { name: "English" }));

    expect(await screen.findByRole("heading", { level: 1, name: "Settings" })).toBeInTheDocument();
    expect(mocks.commands.settingsUpdate).toHaveBeenCalledWith({ uiLanguage: "en" });
    expect(i18n.language).toBe("en");
    expect(screen.getByRole("button", { name: "English" })).toHaveAttribute("aria-pressed", "true");
    expect((await screen.findAllByText("Connected")).length).toBeGreaterThan(0);
    expect(screen.getAllByRole("button", { name: "Save & verify" }).length).toBeGreaterThan(0);
  });

  it("goes back to the previous language when saving it fails", async () => {
    const user = userEvent.setup();
    mocks.commands.settingsUpdate.mockRejectedValue(
      makeError({ i18nKey: "errors.io", kind: "Io" }),
    );
    renderSettings();

    await user.click(await screen.findByRole("button", { name: "English" }));

    await waitFor(() => expect(i18n.language).toBe("fr"));
    expect(await screen.findByRole("alert")).toHaveTextContent("Un fichier ou un dossier");
  });

  it("saves the default budget cap of an episode in micro-dollars", async () => {
    const user = userEvent.setup();
    renderSettings();

    const cap = await screen.findByLabelText("Plafond de dépense par épisode");
    expect(cap).toHaveValue(25);
    await user.clear(cap);
    await user.type(cap, "40.5");
    await user.click(screen.getByRole("button", { name: "Enregistrer le plafond" }));

    await waitFor(() =>
      expect(mocks.commands.settingsUpdate).toHaveBeenCalledWith({ defaultBudgetCap: 40_500_000 }),
    );
  });

  it("refuses a negative budget cap without calling the engine", async () => {
    const user = userEvent.setup();
    renderSettings();

    const cap = await screen.findByLabelText("Plafond de dépense par épisode");
    await user.clear(cap);
    await user.type(cap, "-3");
    await user.click(screen.getByRole("button", { name: "Enregistrer le plafond" }));

    expect(
      await screen.findByText("Entrez un montant en dollars, zéro ou plus."),
    ).toBeInTheDocument();
    expect(mocks.commands.settingsUpdate).not.toHaveBeenCalled();
  });

  it("saves the maximum number of simultaneous jobs", async () => {
    const user = userEvent.setup();
    renderSettings();

    const jobs = await screen.findByLabelText("Travaux simultanés par service");
    expect(jobs).toHaveValue(3);
    await user.clear(jobs);
    await user.type(jobs, "5");
    await user.click(screen.getByRole("button", { name: "Enregistrer le nombre de travaux" }));

    await waitFor(() =>
      expect(mocks.commands.settingsUpdate).toHaveBeenCalledWith({
        maxConcurrentJobsPerProvider: 5,
      }),
    );
  });

  it("shows the ffmpeg that was found and saves another path", async () => {
    const user = userEvent.setup();
    renderSettings();

    expect(await screen.findByText(/ffmpeg 6\.1\.1/)).toBeInTheDocument();
    expect(screen.getByText("/usr/bin/ffmpeg")).toBeInTheDocument();
    expect(screen.getByText(/sous-titres/)).toBeInTheDocument();
    expect(screen.queryByText("sudo apt install ffmpeg")).not.toBeInTheDocument();

    const path = screen.getByLabelText("Chemin de ffmpeg");
    await user.type(path, "/opt/ffmpeg/bin/ffmpeg");
    await user.click(screen.getByRole("button", { name: "Enregistrer le chemin" }));

    await waitFor(() =>
      expect(mocks.commands.settingsUpdate).toHaveBeenCalledWith({
        ffmpegPath: "/opt/ffmpeg/bin/ffmpeg",
      }),
    );
  });

  it("explains how to install ffmpeg when it is missing", async () => {
    doctor = {
      ...DOCTOR,
      ffmpeg: {
        found: false,
        version: null,
        hasLibass: false,
        path: null,
        error: makeError({ kind: "FfmpegMissing", i18nKey: "errors.ffmpegMissing" }),
      },
    };
    renderSettings();

    expect(await screen.findByText("sudo apt install ffmpeg")).toBeInTheDocument();
    expect(screen.getByText(/ffmpeg est introuvable/)).toBeInTheDocument();
  });

  it("warns when ffmpeg cannot burn subtitles", async () => {
    doctor = { ...DOCTOR, ffmpeg: { ...DOCTOR.ffmpeg, hasLibass: false } };
    renderSettings();

    expect(await screen.findByText(/libass manquant/)).toBeInTheDocument();
  });
});

describe("UiLanguageSync", () => {
  it("applies the language saved in the settings at startup", async () => {
    settings = { ...SETTINGS, uiLanguage: "en" };

    render(
      <QueryClientProvider client={createTestQueryClient()}>
        <UiLanguageSync />
      </QueryClientProvider>,
    );

    await waitFor(() => expect(i18n.language).toBe("en"));
  });

  it("keeps the default language when the settings cannot be read", async () => {
    mocks.commands.settingsGet.mockRejectedValue(makeError());

    render(
      <QueryClientProvider client={createTestQueryClient()}>
        <UiLanguageSync />
      </QueryClientProvider>,
    );

    await waitFor(() => expect(mocks.commands.settingsGet).toHaveBeenCalled());
    expect(i18n.language).toBe("fr");
  });
});

describe("formatPricing", () => {
  const t = i18n.getFixedT("fr");
  const price = (pricing: Pricing) => formatPricing(pricing, t).label;

  it("formats every way a model is billed", () => {
    expect(price({ kind: "PerImage", usdMicrosPerImage: 150_000 })).toBe("$0.15/image");
    expect(price({ kind: "PerMinute", usdMicrosPerMinute: 150_000 })).toBe("$0.15/min");
    expect(price({ kind: "PerThousandChars", usdMicrosPer1kChars: 80_000 })).toBe(
      "$0.08 / 1000 car.",
    );
    expect(
      price({
        kind: "PerMillionTokens",
        inputUsdMicrosPerMTok: 2_000_000,
        outputUsdMicrosPerMTok: 10_000_000,
      }),
    ).toBe("$2 / $10 par M tokens");
    expect(price({ kind: "PerRequest", usdMicros: 200_000 })).toBe("$0.20/req");
    expect(price({ kind: "PerSecond", usdMicrosPerSecond: 94_000 })).toBe("$0.094/s");
  });

  it("shows the cheapest resolution of a per-second price and lists the others in the title", () => {
    const formatted = formatPricing(
      { kind: "PerSecond", byResolution: { "1080p": 235_000, "720p": 157_000, "480p": 100_000 } },
      t,
    );

    expect(formatted.label).toBe("$0.10/s (480p)");
    expect(formatted.title).toBe("480p : $0.10/s · 720p : $0.157/s · 1080p : $0.235/s");
  });

  it("keeps the precision of very small prices and drops useless zeros", () => {
    expect(price({ kind: "PerSecond", usdMicrosPerSecond: 2_000 })).toBe("$0.002/s");
    expect(price({ kind: "PerRequest", usdMicros: 20_600 })).toBe("$0.0206/req");
    expect(price({ kind: "PerMinute", usdMicrosPerMinute: 5_000_000 })).toBe("$5/min");
  });

  it("uses the english units in english", () => {
    const english = i18n.getFixedT("en");

    expect(
      formatPricing({ kind: "PerThousandChars", usdMicrosPer1kChars: 80_000 }, english).label,
    ).toBe("$0.08 / 1,000 chars");
    expect(
      formatPricing(
        {
          kind: "PerMillionTokens",
          inputUsdMicrosPerMTok: 700_000,
          outputUsdMicrosPerMTok: 2_100_000,
        },
        english,
      ).label,
    ).toBe("$0.70 / $2.10 per M tokens");
  });

  it("says « gratuit » for a model that costs nothing, in each language", () => {
    const english = i18n.getFixedT("en");

    for (const pricing of [
      { kind: "PerThousandChars", usdMicrosPer1kChars: 0 },
      { kind: "PerImage", usdMicrosPerImage: 0 },
      { kind: "PerSecond", usdMicrosPerSecond: 0 },
      { kind: "PerSecond", byResolution: { "720p": 0 } },
      { kind: "PerRequest", usdMicros: 0 },
      { kind: "PerMinute", usdMicrosPerMinute: 0 },
      { kind: "PerMillionTokens", inputUsdMicrosPerMTok: 0, outputUsdMicrosPerMTok: 0 },
    ] satisfies Pricing[]) {
      expect(price(pricing)).toBe("gratuit");
      expect(formatPricing(pricing, english).label).toBe("free");
    }
    // A model with one free side only is not free.
    expect(
      price({ kind: "PerMillionTokens", inputUsdMicrosPerMTok: 0, outputUsdMicrosPerMTok: 1 }),
    ).not.toBe("gratuit");
  });

  it("has no price for a model billed with nothing", () => {
    expect(price({ kind: "PerSecond" })).toBe("—");
  });
});

describe("settings translations", () => {
  function flatKeys(tree: unknown, prefix = ""): string[] {
    if (typeof tree !== "object" || tree === null) return [prefix];
    return Object.entries(tree).flatMap(([key, value]) =>
      flatKeys(value, prefix ? `${prefix}.${key}` : key),
    );
  }

  it("has the same keys in French and in English", () => {
    const frKeys = flatKeys((fr as Record<string, unknown>).settings, "settings").sort();
    const enKeys = flatKeys((en as Record<string, unknown>).settings, "settings").sort();

    expect(frKeys.length).toBeGreaterThan(20);
    expect(enKeys).toEqual(frKeys);
  });
});
