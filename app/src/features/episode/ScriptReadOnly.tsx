import { Loader2, Lock, LockOpen } from "lucide-react";
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { commands, type Episode, type Series, type Shot } from "@/bindings";
import {
  AlertDialog,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from "@/components/ui/alert-dialog";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { ErrorNotice } from "@/features/series/ErrorNotice";
import { formatSeconds } from "@/features/series/violations";
import { queryKeys, useCommandMutation } from "@/lib/ipc";
import { staleKinds } from "./script";

interface ScriptReadOnlyProps {
  series: Series;
  /** An episode whose script is validated (or further along). */
  episode: Episode;
}

/**
 * The script once it is validated (US3 scenario 3): frozen, shown as it is, with the way to open
 * it again. Unlocking changes nothing by itself: what depends on the shots the user then edits is
 * flagged « to regenerate » by the engine (FR-020), and nothing is regenerated automatically.
 */
export function ScriptReadOnly({ series, episode }: ScriptReadOnlyProps) {
  const { t } = useTranslation();
  const [confirming, setConfirming] = useState(false);
  const shots = episode.script?.shots ?? [];
  const publication = episode.publication;
  const unlock = useCommandMutation(() => commands.scriptUnlock(series.id, episode.id), {
    invalidates: [queryKeys.episode(episode.id)],
    onSuccess: () => setConfirming(false),
  });

  return (
    <div className="flex flex-col gap-4">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h2 className="flex items-center gap-2 text-lg font-semibold tracking-tight">
          <Lock className="size-4 text-muted-foreground" aria-hidden="true" />
          {t("episode.readOnly.title")}
        </h2>
        <Button
          type="button"
          variant="outline"
          onClick={() => {
            unlock.reset();
            setConfirming(true);
          }}
        >
          <LockOpen aria-hidden="true" />
          {t("episode.readOnly.unlock")}
        </Button>
      </div>

      <div className="flex flex-col gap-3">
        {shots.map((shot, index) => (
          <ReadOnlyShot key={shot.id} series={series} shot={shot} number={index + 1} />
        ))}
      </div>

      <section className="flex flex-col gap-2 rounded-xl bg-card p-4 ring-1 ring-foreground/10">
        <h3 className="text-base font-semibold tracking-tight">{t("episode.publication.title")}</h3>
        {episode.summary ? (
          <p className="text-sm text-muted-foreground">{episode.summary}</p>
        ) : null}
        {publication?.caption ? <p className="text-sm">{publication.caption}</p> : null}
        {(publication?.hashtags ?? []).length > 0 ? (
          <ul className="flex flex-wrap gap-1.5">
            {publication?.hashtags?.map((tag) => (
              <li key={tag}>
                <Badge variant="secondary">{tag}</Badge>
              </li>
            ))}
          </ul>
        ) : null}
      </section>

      <AlertDialog
        open={confirming}
        onOpenChange={(open) => !unlock.isPending && setConfirming(open)}
      >
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>{t("episode.readOnly.confirmTitle")}</AlertDialogTitle>
            <AlertDialogDescription>{t("episode.readOnly.confirmBody")}</AlertDialogDescription>
          </AlertDialogHeader>
          <ErrorNotice error={unlock.error} />
          <AlertDialogFooter>
            <AlertDialogCancel asChild>
              <Button variant="outline" disabled={unlock.isPending}>
                {t("common.cancel")}
              </Button>
            </AlertDialogCancel>
            <Button onClick={() => unlock.mutate()} disabled={unlock.isPending}>
              {unlock.isPending ? <Loader2 className="animate-spin" aria-hidden="true" /> : null}
              {t("episode.readOnly.confirm")}
            </Button>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </div>
  );
}

function ReadOnlyShot({ series, shot, number }: { series: Series; shot: Shot; number: number }) {
  const { t, i18n } = useTranslation();
  const characters = series.characters ?? [];
  const nameOf = (id: string) => characters.find((character) => character.id === id)?.name ?? id;
  const set = (series.sets ?? []).find((candidate) => candidate.id === shot.setId);
  const stale = staleKinds(shot);
  const present = (shot.charactersPresent ?? []).map(nameOf);
  const line = shot.line;

  return (
    <article
      aria-label={t("episode.script.shot", { number })}
      className="flex flex-col gap-2 rounded-xl bg-card p-4 ring-1 ring-foreground/10"
    >
      <header className="flex flex-wrap items-center gap-2">
        <h3 className="text-sm font-semibold">{t("episode.script.shot", { number })}</h3>
        <Badge variant="outline">{t(`episode.script.framing.${shot.framing}`)}</Badge>
        {set ? <Badge variant="outline">{set.name}</Badge> : null}
        <span className="ml-auto text-xs tabular-nums text-muted-foreground">
          {t("episode.script.seconds", {
            seconds: formatSeconds(shot.plannedDurationS, i18n.language),
          })}
        </span>
      </header>
      <p className="text-sm">{shot.visualDescription}</p>
      {shot.cameraMotion ? (
        <p className="text-xs text-muted-foreground">{shot.cameraMotion}</p>
      ) : null}
      {present.length > 0 ? (
        <p className="text-xs text-muted-foreground">
          {t("episode.readOnly.present", { names: present.join(", ") })}
        </p>
      ) : null}
      {line ? (
        <p className="flex flex-wrap items-baseline gap-x-2 rounded-lg bg-muted/40 px-3 py-2 text-sm">
          <strong className="font-semibold">{nameOf(line.speaker)}</strong>
          {line.emotion ? (
            <span className="text-xs text-muted-foreground">({line.emotion})</span>
          ) : null}
          {line.offScreen ? <Badge variant="outline">{t("episode.script.offScreen")}</Badge> : null}
          <span>{line.text}</span>
        </p>
      ) : null}
      {stale.length > 0 ? (
        <p className="text-xs text-warning">
          {t("episode.script.stale", {
            kinds: stale.map((kind) => t(`episode.script.staleKind.${kind}`)).join(", "),
          })}
        </p>
      ) : null}
    </article>
  );
}
