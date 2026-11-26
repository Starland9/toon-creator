import { QueryClientProvider } from "@tanstack/react-query";
import { act, renderHook, waitFor } from "@testing-library/react";
import type { ReactNode } from "react";
import i18n from "@/i18n";
import en from "@/i18n/en.json";
import fr from "@/i18n/fr.json";
import {
  errorMessage,
  isAppError,
  queryKeys,
  toAppError,
  useCommandMutation,
  useCommandQuery,
} from "@/lib/ipc";
import { createTestQueryClient, makeError, plainSpaces } from "./helpers";

function flatKeys(tree: unknown, prefix = ""): string[] {
  if (typeof tree !== "object" || tree === null) return [prefix];
  return Object.entries(tree).flatMap(([key, value]) =>
    flatKeys(value, prefix ? `${prefix}.${key}` : key),
  );
}

const ERROR_KEYS = [
  "validation",
  "notFound",
  "alreadyExists",
  "io",
  "documentInvalid",
  "unsupportedSchema",
  "migrationFailed",
  "invalidPath",
  "seriesMismatch",
  "database",
  "workspaceLocked",
  "noHomeDir",
  "notAFile",
  "unsupportedMedia",
  "fileTooLarge",
  "keychainUnavailable",
  "secretStore",
  "stageLocked",
  "ffmpegMissing",
  "ffmpegTooOld",
  "ffmpegNoLibass",
  "mediaProbeFailed",
  "mediaProbeTimeout",
  "providerNotConnected",
  "budgetExceeded",
  "takeKindMismatch",
  "internal",
].map((key) => `errors.${key}`);
const PROVIDER_ERROR_KEYS = [
  "invalidKey",
  "noCredit",
  "rateLimited",
  "transient",
  "ambiguous",
  "contentRejected",
  "invalidRequest",
  "modelUnavailable",
  "download",
  "unknown",
].map((key) => `errors.provider.${key}`);

describe("error translations", () => {
  it.each([
    ["fr", fr],
    ["en", en],
  ])("has every error key the engine can send (%s)", (_language, resource) => {
    const keys = flatKeys(resource);
    for (const key of [...ERROR_KEYS, ...PROVIDER_ERROR_KEYS]) {
      expect(keys, key).toContain(key);
    }
  });

  it("has the same keys in French and in English", () => {
    expect(flatKeys(fr).sort()).toEqual(flatKeys(en).sort());
  });
});

describe("isAppError / toAppError", () => {
  it("recognises the error the shell sends", () => {
    expect(isAppError(makeError())).toBe(true);
    expect(
      isAppError({ kind: "NotFound", message: "m", i18nKey: "errors.notFound", params: {} }),
    ).toBe(true);
  });

  it("rejects anything else", () => {
    expect(isAppError(null)).toBe(false);
    expect(isAppError("boom")).toBe(false);
    expect(isAppError(new Error("boom"))).toBe(false);
    expect(isAppError({ kind: "NotFound", message: "m" })).toBe(false);
    expect(isAppError({ kind: "NotFound", message: "m", i18nKey: 3, params: {} })).toBe(false);
    expect(isAppError({ kind: "NotFound", message: "m", i18nKey: "k", params: null })).toBe(false);
  });

  it("keeps an AppError as is", () => {
    const error = makeError({ kind: "NotFound", i18nKey: "errors.notFound" });
    expect(toAppError(error)).toBe(error);
  });

  it("turns anything else into an internal error with a readable message", () => {
    expect(toAppError(new Error("boom"))).toMatchObject({
      kind: "Internal",
      i18nKey: "errors.internal",
      message: "boom",
      params: {},
    });
    expect(toAppError("plain text")).toMatchObject({ kind: "Internal", message: "plain text" });
    expect(toAppError(undefined)).toMatchObject({ kind: "Internal", i18nKey: "errors.internal" });
    expect(toAppError({ weird: true }).kind).toBe("Internal");
  });
});

describe("errorMessage", () => {
  const notFound = makeError({
    kind: "NotFound",
    i18nKey: "errors.notFound",
    params: { what: "épisode 0193" },
  });

  it("translates the i18n key with its params, in the active language", () => {
    expect(errorMessage(i18n.getFixedT("fr"), notFound)).toContain("épisode 0193");
    expect(errorMessage(i18n.getFixedT("fr"), notFound)).toBe(
      fr.errors.notFound.replace("{{what}}", "épisode 0193"),
    );
    expect(errorMessage(i18n.getFixedT("en"), notFound)).toBe(
      en.errors.notFound.replace("{{what}}", "épisode 0193"),
    );
  });

  it("formats the amounts of a budget error as dollars in the active language", async () => {
    const error = makeError({
      kind: "BudgetExceeded",
      i18nKey: "errors.budgetExceeded",
      params: {
        cap: 25_000_000,
        spent: 24_000_000,
        reserved: 500_000,
        estimate: 2_000_000,
        missing: 1_500_000,
      },
    });

    await i18n.changeLanguage("en");
    const english = errorMessage(i18n.t.bind(i18n), error);
    expect(english).toContain("$25.00");
    expect(english).toContain("$1.50");
    expect(english).not.toContain("25000000");

    await i18n.changeLanguage("fr");
    const french = plainSpaces(errorMessage(i18n.t.bind(i18n), error));
    expect(french).toContain("25,00 $");
    expect(french).toContain("1,50 $");
  });

  it("interpolates the details of the error", () => {
    const error = makeError({
      kind: "ProviderNotConnected",
      i18nKey: "errors.providerNotConnected",
      params: { provider: "elevenlabs" },
    });

    expect(errorMessage(i18n.getFixedT("en"), error)).toContain("elevenlabs");
    expect(errorMessage(i18n.getFixedT("fr"), error)).toContain("elevenlabs");
  });

  it("never shows a raw placeholder when a param is missing", () => {
    const error = makeError({ kind: "Io", i18nKey: "errors.io", params: {} });

    for (const language of ["fr", "en"]) {
      const message = errorMessage(i18n.getFixedT(language), error);
      expect(message).not.toContain("{{");
      expect(message.length).toBeGreaterThan(5);
    }
  });

  it("does not interpolate lists and objects (validation details are shown elsewhere)", () => {
    const error = makeError({
      kind: "Validation",
      i18nKey: "errors.validation",
      params: { count: 2, violations: [{ path: "title", code: "empty", params: {} }] },
    });

    const message = errorMessage(i18n.getFixedT("en"), error);

    expect(message).toContain("2");
    expect(message).not.toContain("[object Object]");
  });

  it("says which model a voice is bound to when the error tells it, and still reads well when not", () => {
    const bound = makeError({
      kind: "Validation",
      i18nKey: "errors.voiceModelMismatch",
      params: { model: "voix/ming", provider: "voix", voiceModel: "voxtral" },
    });
    const free = makeError({
      kind: "Validation",
      i18nKey: "errors.voiceModelMismatch",
      params: { model: "fal/some-tts", provider: "elevenlabs" },
    });

    for (const language of ["fr", "en"]) {
      const t = i18n.getFixedT(language);
      const withModel = errorMessage(t, bound);
      for (const detail of ["voix/ming", "voix", "voxtral"]) expect(withModel).toContain(detail);
      const without = errorMessage(t, free);
      expect(without).toContain("fal/some-tts");
      expect(without).toContain("elevenlabs");
      expect(without).not.toContain("{{");
      expect(without).not.toContain("voxtral");
    }
  });

  it("names the service and the model a voice cannot be said by (no voice model)", () => {
    const missing = makeError({
      kind: "Validation",
      i18nKey: "errors.noVoiceModel",
      params: { provider: "elevenlabs" },
    });
    const bound = makeError({
      kind: "Validation",
      i18nKey: "errors.noVoiceModel",
      params: { provider: "voix", model: "voxtral" },
    });

    for (const language of ["fr", "en"]) {
      const t = i18n.getFixedT(language);
      expect(errorMessage(t, missing)).toContain("elevenlabs");
      expect(errorMessage(t, missing)).not.toContain("{{");
      const withModel = errorMessage(t, bound);
      expect(withModel).toContain("voxtral");
      expect(withModel).toContain("voix");
      // An old error without any param still gives a sentence.
      const bare = errorMessage(t, makeError({ i18nKey: "errors.noVoiceModel", params: {} }));
      expect(bare.length).toBeGreaterThan(10);
    }
  });

  it("falls back to the generic message for a key it does not know", () => {
    const error = makeError({ i18nKey: "errors.somethingNew" });

    expect(errorMessage(i18n.getFixedT("en"), error)).toBe(en.errors.internal);
    expect(errorMessage(i18n.getFixedT("fr"), error)).toBe(fr.errors.internal);
  });

  it("accepts a thrown Error or a string", () => {
    expect(errorMessage(i18n.getFixedT("en"), new Error("boom"))).toBe(en.errors.internal);
    expect(errorMessage(i18n.getFixedT("fr"), "boom")).toBe(fr.errors.internal);
  });
});

describe("query keys", () => {
  it("follows the convention of the screens", () => {
    expect(queryKeys.series()).toEqual(["series"]);
    expect(queryKeys.seriesDetail("s1")).toEqual(["series", "s1"]);
    expect(queryKeys.episode("e1")).toEqual(["episode", "e1"]);
    expect(queryKeys.jobs()).toEqual(["jobs", {}]);
    expect(queryKeys.jobs({ episodeId: "e1" })).toEqual(["jobs", { episodeId: "e1" }]);
    expect(queryKeys.settings()).toEqual(["settings"]);
    expect(queryKeys.catalog("Video")).toEqual(["catalog", "Video"]);
    expect(queryKeys.catalog()).toEqual(["catalog", "all"]);
  });
});

describe("useCommandQuery / useCommandMutation", () => {
  function setup() {
    const client = createTestQueryClient();
    const wrapper = ({ children }: { children: ReactNode }) => (
      <QueryClientProvider client={client}>{children}</QueryClientProvider>
    );
    return { client, wrapper };
  }

  it("returns the data of the command", async () => {
    const { wrapper } = setup();

    const { result } = renderHook(() => useCommandQuery(["demo"], async () => 42), { wrapper });

    await waitFor(() => expect(result.current.data).toBe(42));
  });

  it("exposes a rejected AppError as is", async () => {
    const { wrapper } = setup();
    const error = makeError({
      kind: "NotFound",
      i18nKey: "errors.notFound",
      params: { what: "x" },
    });

    const { result } = renderHook(
      () =>
        useCommandQuery(["demo"], async () => {
          throw error;
        }),
      { wrapper },
    );

    await waitFor(() => expect(result.current.error).toEqual(error));
  });

  it("normalises any other rejection into an AppError", async () => {
    const { wrapper } = setup();

    const { result } = renderHook(
      () =>
        useCommandQuery(["demo"], async () => {
          throw new Error("ipc down");
        }),
      { wrapper },
    );

    await waitFor(() => expect(result.current.error).not.toBeNull());
    expect(isAppError(result.current.error)).toBe(true);
    expect(result.current.error?.message).toBe("ipc down");
  });

  it("runs the mutation, normalises its error and invalidates the keys on success", async () => {
    const { client, wrapper } = setup();
    const invalidate = vi.spyOn(client, "invalidateQueries");
    const run = vi.fn(async (name: string) => `hello ${name}`);

    const { result } = renderHook(
      () => useCommandMutation(run, { invalidates: [queryKeys.series(), queryKeys.episode("e1")] }),
      { wrapper },
    );
    await act(async () => {
      await result.current.mutateAsync("toon");
    });

    expect(run).toHaveBeenCalledWith("toon");
    expect(invalidate).toHaveBeenCalledWith({ queryKey: ["series"] });
    expect(invalidate).toHaveBeenCalledWith({ queryKey: ["episode", "e1"] });
  });

  it("does not invalidate when the mutation fails, and reports an AppError", async () => {
    const { client, wrapper } = setup();
    const invalidate = vi.spyOn(client, "invalidateQueries");

    const { result } = renderHook(
      () =>
        useCommandMutation(
          async () => {
            throw "nope";
          },
          { invalidates: [queryKeys.series()] },
        ),
      { wrapper },
    );
    await act(async () => {
      await result.current.mutateAsync(undefined).catch(() => undefined);
    });

    await waitFor(() => expect(result.current.error).not.toBeNull());
    expect(isAppError(result.current.error)).toBe(true);
    expect(invalidate).not.toHaveBeenCalled();
  });
});
