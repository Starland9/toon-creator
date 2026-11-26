import { Plus, UserRound } from "lucide-react";
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { type Character, commands, type Series } from "@/bindings";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { CharacterEditor } from "./CharacterEditor";
import { useSeriesMutation } from "./hooks";
import { CardImage, NewItemDialog } from "./parts";

/**
 * « Personnages » (FR-007): the characters of the series as cards with their first image and their
 * voice; a click opens the editor of a character. A new character opens its editor at once, to
 * import its images.
 */
export function CharactersTab({ series }: { series: Series }) {
  const { t } = useTranslation();
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [creating, setCreating] = useState(false);
  const characters = series.characters ?? [];
  const selected = characters.find((character) => character.id === selectedId);

  const create = useSeriesMutation((input: { name: string; description: string }) =>
    commands.characterCreate(series.id, input.name, input.description),
  );

  if (selected) {
    return (
      <CharacterEditor series={series} character={selected} onBack={() => setSelectedId(null)} />
    );
  }

  return (
    <div className="flex flex-col gap-4">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h2 className="text-lg font-semibold tracking-tight">{t("series.characters.title")}</h2>
        <Button
          onClick={() => {
            create.reset();
            setCreating(true);
          }}
        >
          <Plus aria-hidden="true" />
          {t("series.characters.add")}
        </Button>
      </div>

      {characters.length === 0 ? (
        <p className="rounded-xl border border-dashed p-8 text-muted-foreground">
          {t("series.characters.empty")}
        </p>
      ) : (
        <ul className="grid grid-cols-2 gap-4 sm:grid-cols-3 lg:grid-cols-4">
          {characters.map((character) => (
            <li key={character.id}>
              <CharacterCard
                seriesId={series.id}
                character={character}
                onOpen={() => setSelectedId(character.id)}
              />
            </li>
          ))}
        </ul>
      )}

      <NewItemDialog
        open={creating}
        onOpenChange={setCreating}
        title={t("series.characters.createTitle")}
        description={t("series.characters.createDescription")}
        submitLabel={t("series.characters.create")}
        descriptionHint={t("series.characters.descriptionHint")}
        pending={create.isPending}
        error={create.error}
        onCreate={(name, description) =>
          create.mutate(
            { name, description },
            {
              onSuccess: (updated) => {
                setCreating(false);
                // The new character is the last one: its editor opens, to import its images.
                setSelectedId(updated.characters?.at(-1)?.id ?? null);
              },
            },
          )
        }
      />
    </div>
  );
}

function CharacterCard({
  seriesId,
  character,
  onOpen,
}: {
  seriesId: string;
  character: Character;
  onOpen: () => void;
}) {
  const { t } = useTranslation();
  const voice = character.voice;
  return (
    <button
      type="button"
      onClick={onOpen}
      className="flex w-full flex-col overflow-hidden rounded-xl bg-card text-left ring-1 ring-foreground/10 transition-colors hover:bg-accent/40 focus-visible:outline-2 focus-visible:outline-ring"
    >
      <CardImage
        seriesId={seriesId}
        image={character.referenceImages?.[0]}
        alt={t("series.characters.imageAlt", { name: character.name })}
        icon={UserRound}
      />
      <span className="flex flex-col gap-1.5 p-3">
        <span className="font-medium">{character.name}</span>
        {voice ? (
          <Badge variant="secondary" className="max-w-full">
            <span className="truncate">{t("series.voice.badge", { name: voice.voiceName })}</span>
          </Badge>
        ) : (
          <Badge variant="outline" className="border-warning/40 text-warning">
            {t("series.voice.none")}
          </Badge>
        )}
      </span>
    </button>
  );
}
