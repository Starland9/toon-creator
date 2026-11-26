import { cn } from "cn";
import { Clapperboard, Loader2, Plus } from "lucide-react";
import { type FormEvent, useId, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link, useNavigate } from "react-router";
import { commands, type SeriesSummary } from "@/bindings";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { NativeSelect } from "@/components/ui/native-select";
import { errorMessage, queryKeys, useCommandMutation, useCommandQuery } from "@/lib/ipc";
import { ErrorNotice } from "./ErrorNotice";
import { SERIES_LANGUAGES } from "./languages";
import { Field } from "./parts";

/** `/`: the series of the workspace, and the way to start a new one (FR-006). */
export function SeriesListPage() {
  const { t } = useTranslation();
  const [creating, setCreating] = useState(false);
  const list = useCommandQuery(queryKeys.series(), () => commands.seriesList());

  return (
    <div className="mx-auto flex w-full max-w-6xl flex-col gap-6 p-6">
      <header className="flex flex-wrap items-start justify-between gap-3">
        <div className="flex flex-col gap-1">
          <h1 className="text-2xl font-semibold tracking-tight">{t("pages.series.title")}</h1>
          <p className="text-muted-foreground">{t("series.list.intro")}</p>
        </div>
        <Button onClick={() => setCreating(true)}>
          <Plus aria-hidden="true" />
          {t("series.list.new")}
        </Button>
      </header>

      {list.data ? (
        list.data.length === 0 ? (
          <div className="flex flex-col items-start gap-3 rounded-xl border border-dashed p-8">
            <Clapperboard className="size-8 text-muted-foreground" aria-hidden="true" />
            <p className="text-muted-foreground">{t("series.list.empty")}</p>
            <Button variant="secondary" onClick={() => setCreating(true)}>
              <Plus aria-hidden="true" />
              {t("series.list.new")}
            </Button>
          </div>
        ) : (
          <ul className="grid gap-4 sm:grid-cols-2 lg:grid-cols-3">
            {list.data.map((series) => (
              <li key={series.id}>
                <SeriesCard series={series} />
              </li>
            ))}
          </ul>
        )
      ) : list.isError ? (
        <p role="alert" className="text-sm text-destructive">
          {errorMessage(t, list.error)}
        </p>
      ) : (
        <p className="flex items-center gap-2 text-sm text-muted-foreground">
          <Loader2 className="size-4 animate-spin" aria-hidden="true" />
          {t("common.loading")}
        </p>
      )}

      <NewSeriesDialog open={creating} onOpenChange={setCreating} />
    </div>
  );
}

function SeriesCard({ series }: { series: SeriesSummary }) {
  const { t, i18n } = useTranslation();
  const updated = new Intl.DateTimeFormat(i18n.language, { dateStyle: "medium" }).format(
    new Date(series.updatedAt),
  );
  return (
    <Link
      to={`/series/${series.id}`}
      className={cn(
        "flex h-full flex-col gap-3 rounded-xl bg-card p-4 ring-1 ring-foreground/10 transition-colors",
        "hover:bg-accent/40 focus-visible:outline-2 focus-visible:outline-ring",
      )}
    >
      <span className="flex items-center gap-2 text-lg font-semibold tracking-tight">
        <Clapperboard className="size-5 shrink-0 text-primary" aria-hidden="true" />
        {series.name}
      </span>
      <span className="flex flex-col gap-0.5 text-sm text-muted-foreground">
        <span>{t("series.list.episodes", { count: series.episodeCount })}</span>
        <span>{t("series.list.updated", { date: updated })}</span>
      </span>
    </Link>
  );
}

/** « Nouvelle série »: the name and the language of the videos; the rest is edited on the series. */
function NewSeriesDialog({
  open,
  onOpenChange,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
}) {
  const { t } = useTranslation();
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent>
        <DialogHeader>
          <DialogTitle>{t("series.create.title")}</DialogTitle>
          <DialogDescription>{t("series.create.description")}</DialogDescription>
        </DialogHeader>
        <NewSeriesForm onCreated={() => onOpenChange(false)} />
      </DialogContent>
    </Dialog>
  );
}

function NewSeriesForm({ onCreated }: { onCreated: () => void }) {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const nameId = useId();
  const languageId = useId();
  const [name, setName] = useState("");
  const [language, setLanguage] = useState<string>(SERIES_LANGUAGES[0]);
  const create = useCommandMutation(() => commands.seriesCreate(name, language, null, null), {
    invalidates: [queryKeys.series()],
    onSuccess: (series) => {
      onCreated();
      navigate(`/series/${series.id}`);
    },
  });

  function submit(event: FormEvent) {
    event.preventDefault();
    create.mutate();
  }

  return (
    <form onSubmit={submit} className="flex flex-col gap-3">
      <Field label={t("series.create.name")} htmlFor={nameId}>
        <Input
          id={nameId}
          value={name}
          onChange={(event) => setName(event.target.value)}
          placeholder={t("series.create.namePlaceholder")}
          autoComplete="off"
        />
      </Field>
      <Field label={t("series.create.language")} htmlFor={languageId}>
        <NativeSelect
          id={languageId}
          value={language}
          onChange={(event) => setLanguage(event.target.value)}
        >
          {SERIES_LANGUAGES.map((tag) => (
            <option key={tag} value={tag}>
              {t(`series.languages.${tag}`)}
            </option>
          ))}
        </NativeSelect>
      </Field>
      <ErrorNotice error={create.error} />
      <div className="flex justify-end">
        <Button type="submit" disabled={create.isPending}>
          {create.isPending ? <Loader2 className="animate-spin" aria-hidden="true" /> : null}
          {t("series.create.submit")}
        </Button>
      </div>
    </form>
  );
}
