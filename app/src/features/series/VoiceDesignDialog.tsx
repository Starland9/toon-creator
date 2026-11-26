import { Loader2, Sparkles } from "lucide-react";
import { type FormEvent, useId, useState } from "react";
import { useTranslation } from "react-i18next";
import { type Character, commands, type Series, type VoiceDesignPreviews } from "@/bindings";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Textarea } from "@/components/ui/textarea";
import { useCommandMutation, useCommandQuery } from "@/lib/ipc";
import { useMediaUrl } from "@/lib/media";
import { useFormatUsd } from "@/lib/money";
import { AudioPlayButton } from "./AudioPlayButton";
import { ErrorNotice } from "./ErrorNotice";
import { useSeriesMutation } from "./hooks";
import { CharCount, Field } from "./parts";
import { useDebounced } from "./useDebounced";
import { VoiceServiceGate } from "./VoiceServiceGate";
import { formatSeconds } from "./violations";

/** The limits of the voice service (the engine checks them again): the counters follow them. */
const DESCRIPTION_MIN = 20;
const DESCRIPTION_MAX = 1000;
const SAMPLE_TEXT_MIN = 100;
const SAMPLE_TEXT_MAX = 1000;
const VOICE_NAME_MAX = 80;

/** The length of a text in characters, once trimmed (what the service counts). */
function lengthOf(text: string): number {
  return [...text.trim()].length;
}

/** An optional sample text is valid when it is empty (the service writes one) or long enough. */
function isSampleTextValid(text: string): boolean {
  const length = lengthOf(text);
  return length === 0 || (length >= SAMPLE_TEXT_MIN && length <= SAMPLE_TEXT_MAX);
}

interface VoiceDesignDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  series: Series;
  /** The character that is given the voice. */
  character: Character;
}

/**
 * « Créer une voix » (US2 scenario 5): the user describes a voice, the service proposes samples
 * (paid: the cost is shown first, constitution III), the user listens, picks one, names it and
 * keeps it: the character then speaks with it.
 */
export function VoiceDesignDialog({
  open,
  onOpenChange,
  series,
  character,
}: VoiceDesignDialogProps) {
  const { t } = useTranslation();
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="max-h-[90vh] gap-4 overflow-y-auto sm:max-w-2xl">
        <DialogHeader>
          <DialogTitle>{t("series.voiceDesign.title")}</DialogTitle>
          <DialogDescription>{t("series.voiceDesign.description")}</DialogDescription>
        </DialogHeader>
        <VoiceServiceGate local>
          {(provider) => (
            <DesignFlow
              // Another service starts the form again: its price, its samples, its rules.
              key={provider.id}
              provider={provider.id}
              local={!provider.needsKey}
              series={series}
              character={character}
              onDone={() => onOpenChange(false)}
            />
          )}
        </VoiceServiceGate>
      </DialogContent>
    </Dialog>
  );
}

/** The samples the service proposed for the description they were made from. */
interface Proposal {
  previews: VoiceDesignPreviews;
  description: string;
}

function DesignFlow({
  provider,
  local,
  series,
  character,
  onDone,
}: {
  provider: string;
  /** The service runs on this machine: nothing is billed and no voice slot is taken. */
  local: boolean;
  series: Series;
  character: Character;
  onDone: () => void;
}) {
  const { t } = useTranslation();
  const formatUsd = useFormatUsd();
  const ids = { description: useId(), sample: useId(), name: useId() };
  const [description, setDescription] = useState("");
  const [sampleText, setSampleText] = useState("");
  const [proposal, setProposal] = useState<Proposal | null>(null);

  const descriptionLength = lengthOf(description);
  const descriptionOk =
    descriptionLength >= DESCRIPTION_MIN && descriptionLength <= DESCRIPTION_MAX;
  const sampleOk = isSampleTextValid(sampleText);

  // The cost comes first (constitution III): free to ask, asked again when the text changes.
  const askedText = useDebounced(sampleText.trim());
  const estimate = useCommandQuery(
    ["voiceDesignEstimate", provider, [...askedText].length],
    () => commands.voiceDesignEstimate(provider, askedText === "" ? null : askedText),
    { enabled: isSampleTextValid(askedText), staleTime: Number.POSITIVE_INFINITY },
  );
  const costKnown = sampleOk && estimate.data !== undefined && askedText === sampleText.trim();

  const generate = useCommandMutation(
    () =>
      commands.voiceDesignPreviews(
        provider,
        description.trim(),
        sampleText.trim() === "" ? null : sampleText.trim(),
      ),
    { onSuccess: (previews) => setProposal({ previews, description: description.trim() }) },
  );

  function submit(event: FormEvent) {
    event.preventDefault();
    if (descriptionOk && costKnown && !generate.isPending) generate.mutate();
  }

  return (
    <div className="flex flex-col gap-4">
      <form onSubmit={submit} className="flex flex-col gap-3">
        <Field
          label={t("series.voiceDesign.descriptionLabel")}
          htmlFor={ids.description}
          hint={t("series.voiceDesign.descriptionHint", {
            min: DESCRIPTION_MIN,
            max: DESCRIPTION_MAX,
          })}
        >
          <Textarea
            id={ids.description}
            value={description}
            onChange={(event) => setDescription(event.target.value)}
            placeholder={t("series.voiceDesign.descriptionPlaceholder")}
            rows={3}
          />
          <div className="flex flex-wrap items-center justify-between gap-2">
            <span className="text-xs text-destructive">
              {descriptionLength > 0 && descriptionLength < DESCRIPTION_MIN
                ? t("series.voiceDesign.descriptionTooShort", { min: DESCRIPTION_MIN })
                : null}
            </span>
            <CharCount value={description} max={DESCRIPTION_MAX} />
          </div>
        </Field>

        <Field
          label={t("series.voiceDesign.sampleLabel")}
          htmlFor={ids.sample}
          hint={t("series.voiceDesign.sampleHint", { min: SAMPLE_TEXT_MIN, max: SAMPLE_TEXT_MAX })}
        >
          <Textarea
            id={ids.sample}
            value={sampleText}
            onChange={(event) => setSampleText(event.target.value)}
            rows={3}
            aria-invalid={!sampleOk}
          />
          <div className="flex flex-wrap items-center justify-between gap-2">
            <span className="text-xs text-destructive">
              {sampleOk
                ? null
                : t("series.voiceDesign.sampleInvalid", {
                    min: SAMPLE_TEXT_MIN,
                    max: SAMPLE_TEXT_MAX,
                  })}
            </span>
            <CharCount value={sampleText} max={SAMPLE_TEXT_MAX} />
          </div>
        </Field>

        <ErrorNotice error={estimate.error} />
        <div className="flex flex-wrap items-center gap-3">
          {sampleOk ? (
            <div className="flex flex-col gap-0.5">
              <p className="text-sm font-medium">
                {costKnown
                  ? estimate.data === 0
                    ? t("series.voiceDesign.costFree")
                    : t("series.voiceDesign.cost", { cost: formatUsd(estimate.data ?? 0) })
                  : t("series.voiceDesign.costPending")}
              </p>
              <p className="text-xs text-muted-foreground">
                {t(local ? "series.voiceDesign.costNoteLocal" : "series.voiceDesign.costNote")}
              </p>
            </div>
          ) : null}
          <Button
            type="submit"
            className="ml-auto"
            disabled={!descriptionOk || !costKnown || generate.isPending}
          >
            {generate.isPending ? (
              <Loader2 className="animate-spin" aria-hidden="true" />
            ) : (
              <Sparkles aria-hidden="true" />
            )}
            {proposal ? t("series.voiceDesign.generateAgain") : t("series.voiceDesign.generate")}
          </Button>
        </div>
        <ErrorNotice error={generate.error} />
      </form>

      {proposal ? (
        <Samples
          // New samples start the choice again.
          key={proposal.previews.previews.map((preview) => preview.generatedVoiceId).join(",")}
          provider={provider}
          local={local}
          series={series}
          character={character}
          proposal={proposal}
          onDone={onDone}
          nameId={ids.name}
          maxName={VOICE_NAME_MAX}
        />
      ) : null}
    </div>
  );
}

/** The samples to listen to, the choice of one, its name and « Garder cette voix ». */
function Samples({
  provider,
  local,
  series,
  character,
  proposal,
  onDone,
  nameId,
  maxName,
}: {
  provider: string;
  local: boolean;
  series: Series;
  character: Character;
  proposal: Proposal;
  onDone: () => void;
  nameId: string;
  maxName: number;
}) {
  const { t } = useTranslation();
  const formatUsd = useFormatUsd();
  const groupName = useId();
  // A single proposal (the local service describes one voice) is the one to keep.
  const [chosen, setChosen] = useState<string | null>(
    proposal.previews.previews.length === 1
      ? (proposal.previews.previews[0]?.generatedVoiceId ?? null)
      : null,
  );
  const [voiceName, setVoiceName] = useState(character.name);

  const save = useSeriesMutation((input: { generatedVoiceId: string; name: string }) =>
    commands.voiceDesignSave(
      series.id,
      character.id,
      provider,
      input.generatedVoiceId,
      input.name,
      proposal.description,
    ),
  );

  const canKeep = chosen !== null && voiceName.trim() !== "" && !save.isPending;
  function keep(event: FormEvent) {
    event.preventDefault();
    if (chosen === null || !canKeep) return;
    save.mutate({ generatedVoiceId: chosen, name: voiceName.trim() }, { onSuccess: onDone });
  }

  return (
    <form onSubmit={keep} className="flex flex-col gap-3 border-t pt-4">
      <div className="flex flex-col gap-1">
        <h3 className="text-base font-semibold tracking-tight">
          {t("series.voiceDesign.resultsTitle")}
        </h3>
        <p className="text-sm text-muted-foreground">
          {t(local ? "series.voiceDesign.resultsHintLocal" : "series.voiceDesign.resultsHint")}
        </p>
        <p className="text-xs text-muted-foreground">
          {proposal.previews.costEstimate === 0
            ? t("series.voiceDesign.paidFree")
            : t("series.voiceDesign.paid", { cost: formatUsd(proposal.previews.costEstimate) })}
        </p>
      </div>

      <ul className="flex flex-col gap-2">
        {proposal.previews.previews.map((preview, index) => (
          <SampleRow
            key={preview.generatedVoiceId}
            n={index + 1}
            groupName={groupName}
            audioPath={preview.audioPath}
            durationS={preview.durationS}
            checked={chosen === preview.generatedVoiceId}
            onChoose={() => setChosen(preview.generatedVoiceId)}
          />
        ))}
      </ul>

      <Field
        label={t("series.voiceDesign.voiceName")}
        htmlFor={nameId}
        hint={t(
          local ? "series.voiceDesign.voiceNameHintLocal" : "series.voiceDesign.voiceNameHint",
        )}
      >
        <Input
          id={nameId}
          value={voiceName}
          maxLength={maxName}
          onChange={(event) => setVoiceName(event.target.value)}
          autoComplete="off"
          className="max-w-md"
        />
      </Field>
      <ErrorNotice error={save.error} />
      <div className="flex flex-wrap items-center gap-3">
        <p className="text-xs text-muted-foreground">
          {t(local ? "series.voiceDesign.keepNoteLocal" : "series.voiceDesign.keepNote")}
        </p>
        <Button type="submit" className="ml-auto" disabled={!canKeep}>
          {save.isPending ? <Loader2 className="animate-spin" aria-hidden="true" /> : null}
          {t("series.voiceDesign.keep")}
        </Button>
      </div>
    </form>
  );
}

function SampleRow({
  n,
  groupName,
  audioPath,
  durationS,
  checked,
  onChoose,
}: {
  n: number;
  groupName: string;
  audioPath: string;
  durationS: number | null;
  checked: boolean;
  onChoose: () => void;
}) {
  const { t, i18n } = useTranslation();
  const url = useMediaUrl(audioPath);
  return (
    <li className="flex flex-wrap items-center gap-3 rounded-lg bg-muted/40 p-3">
      <label className="flex cursor-pointer items-center gap-2">
        <input
          type="radio"
          name={groupName}
          checked={checked}
          onChange={onChoose}
          className="size-4 accent-primary"
        />
        <span className="font-medium">{t("series.voiceDesign.sample", { n })}</span>
        {durationS === null ? null : (
          <span className="text-xs tabular-nums text-muted-foreground">
            {t("series.voiceDesign.duration", {
              duration: formatSeconds(durationS, i18n.language),
            })}
          </span>
        )}
      </label>
      <div className="ml-auto">
        <AudioPlayButton url={url} label={t("series.voiceDesign.playSample", { n })} />
      </div>
    </li>
  );
}
