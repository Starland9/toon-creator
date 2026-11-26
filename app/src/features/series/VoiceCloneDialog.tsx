import { FolderOpen, Loader2, Mic, X } from "lucide-react";
import { type FormEvent, useId, useState } from "react";
import { useTranslation } from "react-i18next";
import { type Character, commands, type Series } from "@/bindings";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { useCommandMutation } from "@/lib/ipc";
import { ErrorNotice } from "./ErrorNotice";
import { baseName } from "./fileName";
import { pickFiles } from "./files";
import { useSeriesMutation } from "./hooks";
import { Field } from "./parts";
import { VoiceServiceGate } from "./VoiceServiceGate";
import { formatSeconds } from "./violations";

const VOICE_NAME_MAX = 80;

interface VoiceCloneDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  series: Series;
  /** The character that is given the cloned voice. */
  character: Character;
}

/**
 * « Cloner une voix » (US2 scenario 6, FR-008d): the recordings of a person become a voice of the
 * character. Cloning is refused without the explicit agreement of the person (a mandatory box and
 * her name): the engine checks it again and keeps it, with the copied recordings, as proof.
 */
export function VoiceCloneDialog({ open, onOpenChange, series, character }: VoiceCloneDialogProps) {
  const { t } = useTranslation();
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="max-h-[90vh] gap-4 overflow-y-auto sm:max-w-2xl">
        <DialogHeader>
          <DialogTitle>{t("series.voiceClone.title")}</DialogTitle>
          <DialogDescription>{t("series.voiceClone.description")}</DialogDescription>
        </DialogHeader>
        <VoiceServiceGate>
          {(provider) => (
            <CloneForm
              provider={provider.id}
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

function CloneForm({
  provider,
  series,
  character,
  onDone,
}: {
  provider: string;
  series: Series;
  character: Character;
  onDone: () => void;
}) {
  const { t, i18n } = useTranslation();
  const ids = { person: useId(), name: useId(), consent: useId() };
  const [files, setFiles] = useState<string[]>([]);
  /** The length of each recording once measured: `undefined` while it is, `null` when unknown. */
  const [durations, setDurations] = useState<Record<string, number | null>>({});
  const [personName, setPersonName] = useState("");
  const [voiceName, setVoiceName] = useState(character.name);
  const [consent, setConsent] = useState(false);

  // Free, and nothing is imported: only to show what was chosen.
  const measure = useCommandMutation((paths: string[]) => commands.audioFilesDurations(paths));
  const clone = useSeriesMutation(() =>
    commands.voiceClone(series.id, character.id, provider, voiceName.trim(), files, {
      personName: personName.trim(),
      confirmed: consent,
    }),
  );

  async function pick() {
    const added = (await pickFiles("audio", true)).filter((path) => !files.includes(path));
    if (added.length === 0) return;
    setFiles((current) => [...current, ...added]);
    measure.mutate(added, {
      onSuccess: (lengths) =>
        setDurations((current) => ({
          ...current,
          ...Object.fromEntries(added.map((path, index) => [path, lengths[index] ?? null])),
        })),
      onError: () =>
        setDurations((current) => ({
          ...current,
          ...Object.fromEntries(added.map((path) => [path, null])),
        })),
    });
  }

  function remove(path: string) {
    setFiles((current) => current.filter((file) => file !== path));
  }

  // The agreement of the person is mandatory (FR-008d): nothing is sent without it.
  const canClone =
    files.length > 0 &&
    personName.trim() !== "" &&
    voiceName.trim() !== "" &&
    consent &&
    !clone.isPending;

  function submit(event: FormEvent) {
    event.preventDefault();
    if (canClone) clone.mutate(undefined, { onSuccess: onDone });
  }

  const lengths = files.map((path) => durations[path]);
  const total = lengths.every((length) => typeof length === "number")
    ? lengths.reduce<number>((sum, length) => sum + (length ?? 0), 0)
    : null;

  return (
    <form onSubmit={submit} className="flex flex-col gap-4">
      <div className="flex flex-col gap-2">
        <span className="text-sm font-medium">{t("series.voiceClone.recordings")}</span>
        {files.length === 0 ? (
          <p className="text-sm text-muted-foreground">{t("series.voiceClone.none")}</p>
        ) : (
          <ul aria-label={t("series.voiceClone.listLabel")} className="flex flex-col gap-1.5">
            {files.map((path) => {
              const name = baseName(path);
              const length = durations[path];
              return (
                <li
                  key={path}
                  className="flex items-center gap-3 rounded-lg bg-muted/40 px-3 py-1.5 text-sm"
                >
                  <Mic className="size-4 shrink-0 text-muted-foreground" aria-hidden="true" />
                  <span className="min-w-0 flex-1 truncate" title={path}>
                    {name}
                  </span>
                  <span className="text-xs tabular-nums text-muted-foreground">
                    {length === undefined ? (
                      <Loader2 className="inline size-3.5 animate-spin" aria-hidden="true" />
                    ) : length === null ? (
                      t("series.voiceClone.durationUnknown")
                    ) : (
                      t("series.voiceClone.duration", {
                        duration: formatSeconds(length, i18n.language),
                      })
                    )}
                  </span>
                  <Button
                    type="button"
                    size="icon-sm"
                    variant="ghost"
                    aria-label={t("series.voiceClone.remove", { name })}
                    onClick={() => remove(path)}
                  >
                    <X aria-hidden="true" />
                  </Button>
                </li>
              );
            })}
          </ul>
        )}
        <div className="flex flex-wrap items-center gap-3">
          <Button type="button" size="sm" variant="outline" onClick={() => void pick()}>
            <FolderOpen aria-hidden="true" />
            {files.length === 0 ? t("series.voiceClone.pick") : t("series.voiceClone.pickMore")}
          </Button>
          {total !== null && total > 0 ? (
            <span className="text-sm text-muted-foreground">
              {t("series.voiceClone.total", { duration: formatSeconds(total, i18n.language) })}
            </span>
          ) : null}
        </div>
      </div>

      <Field label={t("series.voiceClone.personName")} htmlFor={ids.person}>
        <Input
          id={ids.person}
          value={personName}
          onChange={(event) => setPersonName(event.target.value)}
          autoComplete="off"
          className="max-w-md"
        />
      </Field>
      <Field label={t("series.voiceClone.voiceName")} htmlFor={ids.name}>
        <Input
          id={ids.name}
          value={voiceName}
          maxLength={VOICE_NAME_MAX}
          onChange={(event) => setVoiceName(event.target.value)}
          autoComplete="off"
          className="max-w-md"
        />
      </Field>

      <div className="flex flex-col gap-1.5 rounded-lg border p-3">
        <label htmlFor={ids.consent} className="flex cursor-pointer items-start gap-2 text-sm">
          <input
            id={ids.consent}
            type="checkbox"
            checked={consent}
            onChange={(event) => setConsent(event.target.checked)}
            className="mt-0.5 size-4 accent-primary"
          />
          <span>{t("series.voiceClone.consent")}</span>
        </label>
        <p className="pl-6 text-xs text-muted-foreground">{t("series.voiceClone.consentHint")}</p>
      </div>

      <ErrorNotice error={clone.error} />
      <div className="flex justify-end">
        <Button type="submit" disabled={!canClone}>
          {clone.isPending ? <Loader2 className="animate-spin" aria-hidden="true" /> : null}
          {t("series.voiceClone.submit")}
        </Button>
      </div>
    </form>
  );
}
