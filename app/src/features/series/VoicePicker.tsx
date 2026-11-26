import { type InfiniteData, useInfiniteQuery } from "@tanstack/react-query";
import { Loader2, Play, Search, Volume2 } from "lucide-react";
import { type FormEvent, useEffect, useId, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";
import {
  type AppError,
  commands,
  type ProviderInfo,
  type VoiceInfo,
  type VoicePage,
} from "@/bindings";
import { NonCommercialBadge } from "@/components/NonCommercialBadge";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import {
  errorMessage,
  queryKeys,
  toAppError,
  useCommandMutation,
  useCommandQuery,
} from "@/lib/ipc";
import { useMediaUrl } from "@/lib/media";
import { useFormatUsd } from "@/lib/money";
import { ErrorNotice } from "./ErrorNotice";
import { VoiceServiceChoice } from "./VoiceServiceChoice";
import { voiceNonCommercialLicense } from "./voiceLicense";
import { voiceProviders } from "./voiceProviders";
import type { FullVoiceSettings } from "./voiceSettings";

interface VoicePickerProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  /** The language of the series: the sample sentence is written in it. */
  language: string;
  /** What the preview is spoken with (and what the voice will be assigned with). */
  settings: FullVoiceSettings;
  /** The user chose `voice` of the library of `provider`. */
  onAssign: (voice: VoiceInfo, provider: string) => void;
  assigning: boolean;
  assignError: AppError | null | undefined;
}

/**
 * « Choisir une voix » (FR-008, US2 scenario 2): browses the voice library of the voice service
 * (ElevenLabs, and the local service `voix` when it runs: the user chooses), plays its free
 * sample, speaks a sentence with the voice (paid by ElevenLabs, free locally: the cost is shown
 * first), and assigns the voice to the character. A voice of a model whose licence forbids
 * commercial use (Voxtral) says so (FR-041).
 */
export function VoicePicker({ open, onOpenChange, ...body }: VoicePickerProps) {
  const { t } = useTranslation();
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="max-h-[90vh] gap-3 overflow-hidden sm:max-w-2xl">
        <DialogHeader>
          <DialogTitle>{t("series.voice.picker.title")}</DialogTitle>
          <DialogDescription>{t("series.voice.picker.description")}</DialogDescription>
        </DialogHeader>
        <VoicePickerBody {...body} />
      </DialogContent>
    </Dialog>
  );
}

function VoicePickerBody(props: Omit<VoicePickerProps, "open" | "onOpenChange">) {
  const { t } = useTranslation();
  const providers = useCommandQuery(queryKeys.providers(), () => commands.providersList());
  const [chosen, setChosen] = useState<string | null>(null);

  if (providers.isPending) {
    return (
      <p className="flex items-center gap-2 text-sm text-muted-foreground">
        <Loader2 className="size-4 animate-spin" aria-hidden="true" />
        {t("common.loading")}
      </p>
    );
  }
  if (providers.isError) {
    return (
      <p role="alert" className="text-sm text-destructive">
        {errorMessage(t, providers.error)}
      </p>
    );
  }
  const usable = voiceProviders(providers.data);
  const provider = usable.find((info) => info.id === chosen) ?? usable[0];
  if (!provider) {
    return (
      <div className="flex flex-col items-start gap-3 text-sm">
        <p>{t("series.voice.picker.noService")}</p>
        <Button asChild variant="secondary" size="sm">
          <Link to="/settings">{t("series.voice.picker.openSettings")}</Link>
        </Button>
      </div>
    );
  }
  return (
    <div className="flex min-h-0 flex-col gap-3">
      <VoiceServiceChoice providers={usable} value={provider.id} onChange={setChosen} />
      {/* Another service has other voices: the library starts again. */}
      <VoiceLibrary key={provider.id} service={provider} {...props} />
    </div>
  );
}

function VoiceLibrary({
  service,
  language,
  settings,
  onAssign,
  assigning,
  assignError,
}: Omit<VoicePickerProps, "open" | "onOpenChange"> & { service: ProviderInfo }) {
  const { t } = useTranslation();
  const searchId = useId();
  const provider = service.id;
  const [draft, setDraft] = useState("");
  const [search, setSearch] = useState("");

  const voices = useInfiniteQuery<
    VoicePage,
    AppError,
    InfiniteData<VoicePage, string | null>,
    unknown[],
    string | null
  >({
    queryKey: ["voices", provider, search],
    initialPageParam: null,
    queryFn: async ({ pageParam }) => {
      try {
        return await commands.voicesList(provider, search === "" ? null : search, pageParam);
      } catch (error) {
        throw toAppError(error);
      }
    },
    getNextPageParam: (last) => last.nextCursor ?? undefined,
    staleTime: 5 * 60 * 1000,
  });

  function submit(event: FormEvent) {
    event.preventDefault();
    setSearch(draft.trim());
  }

  const list = voices.data?.pages.flatMap((page) => page.voices) ?? [];
  // The licence of the models that say the voices: which of them forbid commercial use.
  const models = useCommandQuery(queryKeys.catalog("Voice"), () => commands.catalogList("Voice"));

  return (
    <div className="flex min-h-0 flex-col gap-3">
      {service.needsKey ? null : (
        <p className="text-sm text-muted-foreground">{t("series.voice.picker.descriptionLocal")}</p>
      )}
      <search>
        <form onSubmit={submit} className="flex items-end gap-2">
          <div className="flex flex-1 flex-col gap-1.5">
            <label htmlFor={searchId} className="text-sm font-medium">
              {t("series.voice.picker.search")}
            </label>
            <Input
              id={searchId}
              type="search"
              value={draft}
              onChange={(event) => setDraft(event.target.value)}
              placeholder={t("series.voice.picker.searchPlaceholder")}
              autoComplete="off"
            />
          </div>
          <Button type="submit" variant="secondary">
            <Search aria-hidden="true" />
            {t("series.voice.picker.searchSubmit")}
          </Button>
        </form>
      </search>

      <div className="flex min-h-0 flex-col gap-3 overflow-y-auto pr-1">
        {voices.isPending ? (
          <p className="flex items-center gap-2 text-sm text-muted-foreground">
            <Loader2 className="size-4 animate-spin" aria-hidden="true" />
            {t("common.loading")}
          </p>
        ) : voices.isError ? (
          <p role="alert" className="text-sm text-destructive">
            {errorMessage(t, voices.error)}
          </p>
        ) : list.length === 0 ? (
          <p className="text-sm text-muted-foreground">{t("series.voice.picker.empty")}</p>
        ) : (
          <ul className="flex flex-col gap-2">
            {list.map((voice) => (
              <VoiceRow
                key={voice.voiceId}
                voice={voice}
                provider={provider}
                license={voiceNonCommercialLicense(models.data ?? [], provider, voice)}
                language={language}
                settings={settings}
                assigning={assigning}
                onAssign={() => onAssign(voice, provider)}
              />
            ))}
          </ul>
        )}
        {voices.hasNextPage ? (
          <Button
            type="button"
            variant="outline"
            size="sm"
            className="self-center"
            disabled={voices.isFetchingNextPage}
            onClick={() => void voices.fetchNextPage()}
          >
            {voices.isFetchingNextPage ? (
              <Loader2 className="animate-spin" aria-hidden="true" />
            ) : null}
            {t("series.voice.picker.more")}
          </Button>
        ) : null}
      </div>
      <ErrorNotice error={assignError} />
    </div>
  );
}

/** A value that follows `value` after it stayed still for `delayMs`. */
function useDebounced<T>(value: T, delayMs: number): T {
  const [debounced, setDebounced] = useState(value);
  useEffect(() => {
    const timer = setTimeout(() => setDebounced(value), delayMs);
    return () => clearTimeout(timer);
  }, [value, delayMs]);
  return debounced;
}

/** How long the sentence stays still before its cost is asked again. */
const ESTIMATE_DELAY_MS = 300;

function VoiceRow({
  voice,
  provider,
  license,
  language,
  settings,
  assigning,
  onAssign,
}: {
  voice: VoiceInfo;
  provider: string;
  /** The licence of the model of the voice when it forbids commercial use (`null` otherwise). */
  license: string | null;
  language: string;
  settings: FullVoiceSettings;
  assigning: boolean;
  onAssign: () => void;
}) {
  const { t } = useTranslation();
  const sentenceId = useId();
  const formatUsd = useFormatUsd();
  const [showSample, setShowSample] = useState(false);
  const [trying, setTrying] = useState(false);
  const [sentence, setSentence] = useState(() =>
    t("series.voice.picker.sampleSentence", { lng: language.startsWith("en") ? "en" : "fr" }),
  );
  const debounced = useDebounced(sentence, ESTIMATE_DELAY_MS);
  const hasSentence = sentence.trim() !== "";

  // The cost comes first (constitution III): free to ask, asked again when the sentence changes.
  const estimate = useCommandQuery(
    ["voiceEstimate", provider, debounced],
    () => commands.estimateVoicePreview(provider, debounced),
    { enabled: trying && debounced.trim() !== "", staleTime: Number.POSITIVE_INFINITY },
  );
  const costKnown = estimate.data !== undefined && debounced === sentence && hasSentence;

  const preview = useCommandMutation(() =>
    commands.voicePreview(provider, voice.voiceId, sentence, settings),
  );
  const previewUrl = useMediaUrl(preview.data?.audioPath);

  const name = voice.name ?? voice.voiceId;
  return (
    <li aria-label={name} className="flex flex-col gap-2 rounded-lg bg-muted/40 p-3">
      <div className="flex flex-wrap items-center gap-2">
        <span className="font-medium">{name}</span>
        {Object.values(voice.labels).map((label) => (
          <Badge key={label} variant="secondary">
            {label}
          </Badge>
        ))}
        {license ? <NonCommercialBadge license={license} /> : null}
        <div className="ml-auto flex flex-wrap items-center gap-2">
          {voice.previewUrl ? (
            <Button type="button" size="sm" variant="ghost" onClick={() => setShowSample(true)}>
              <Volume2 aria-hidden="true" />
              {t("series.voice.picker.sample")}
            </Button>
          ) : null}
          <Button type="button" size="sm" variant="outline" onClick={() => setTrying(true)}>
            <Play aria-hidden="true" />
            {t("series.voice.picker.tryText")}
          </Button>
          <Button type="button" size="sm" onClick={onAssign} disabled={assigning}>
            {assigning ? <Loader2 className="animate-spin" aria-hidden="true" /> : null}
            {t("series.voice.picker.assign")}
          </Button>
        </div>
      </div>

      {showSample && voice.previewUrl ? (
        // biome-ignore lint/a11y/useMediaCaption: a voice sample has nothing to caption
        <audio controls autoPlay src={voice.previewUrl} className="h-9 w-full" />
      ) : null}

      {trying ? (
        <div className="flex flex-col gap-2 rounded-lg bg-background p-3">
          <label htmlFor={sentenceId} className="text-sm font-medium">
            {t("series.voice.picker.sentence")}
          </label>
          <Input
            id={sentenceId}
            value={sentence}
            onChange={(event) => setSentence(event.target.value)}
            autoComplete="off"
          />
          <ErrorNotice error={estimate.error} />
          <div className="flex flex-wrap items-center gap-3">
            <p className="text-sm text-muted-foreground">
              {costKnown
                ? estimate.data === 0
                  ? t("series.voice.picker.costFree")
                  : t("series.voice.picker.cost", { cost: formatUsd(estimate.data) })
                : t("series.voice.picker.costPending")}
            </p>
            <Button
              type="button"
              size="sm"
              disabled={!costKnown || preview.isPending}
              onClick={() => preview.mutate()}
            >
              {preview.isPending ? <Loader2 className="animate-spin" aria-hidden="true" /> : null}
              {t("series.voice.picker.confirm")}
            </Button>
          </div>
          <ErrorNotice error={preview.error} />
          {preview.data ? (
            <div className="flex flex-col gap-1">
              {previewUrl ? (
                // biome-ignore lint/a11y/useMediaCaption: a voice sample has nothing to caption
                <audio controls autoPlay src={previewUrl} className="h-9 w-full" />
              ) : null}
              <p className="text-xs text-muted-foreground">
                {preview.data.cached
                  ? t("series.voice.picker.cached")
                  : t("series.voice.picker.paid", { cost: formatUsd(preview.data.cost) })}
              </p>
            </div>
          ) : null}
        </div>
      ) : null}
    </li>
  );
}
