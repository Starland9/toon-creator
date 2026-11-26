import { useQueryClient } from "@tanstack/react-query";
import { FileAudio, Loader2 } from "lucide-react";
import { useId, useState } from "react";
import { useTranslation } from "react-i18next";
import { commands, type ImportedMedia } from "@/bindings";
import { Button } from "@/components/ui/button";
import { pickFiles } from "@/features/series/files";
import { useCommandMutation } from "@/lib/ipc";
import { EditError } from "./EditError";
import { storeEpisode, timelineKey } from "./editHooks";

interface ImportSoundProps {
  seriesId: string;
  episodeId: string;
  /** Music becomes the music of the episode; a sound effect is placed by the caller. */
  kind: "Music" | "Sfx";
  /** The file was copied into the episode. */
  onImported?: (imported: ImportedMedia) => void;
}

/**
 * Brings a sound file of the user into the episode. The rights must be confirmed first (« I have
 * the rights to use this file »): the button stays off until they are, and the engine refuses an
 * import without them anyway.
 */
export function ImportSound({ seriesId, episodeId, kind, onImported }: ImportSoundProps) {
  const { t } = useTranslation();
  const rightsId = useId();
  const queryClient = useQueryClient();
  const [rights, setRights] = useState(false);
  const mutation = useCommandMutation(
    (path: string) => commands.mediaImport(seriesId, episodeId, kind, path, true),
    {
      onSuccess: (imported) => {
        storeEpisode(queryClient, imported.episode);
        setRights(false);
        onImported?.(imported);
      },
      invalidates: [timelineKey(episodeId)],
    },
  );

  async function choose() {
    const [path] = await pickFiles("audio", false);
    if (path) mutation.mutate(path);
  }

  return (
    <div className="flex flex-col gap-2">
      <div className="flex items-center gap-2">
        <input
          id={rightsId}
          type="checkbox"
          checked={rights}
          onChange={(event) => setRights(event.target.checked)}
          className="size-4 accent-primary"
        />
        <label htmlFor={rightsId} className="text-sm">
          {t("episode.edit.import.rights")}
        </label>
      </div>
      <div className="flex">
        <Button
          type="button"
          variant="secondary"
          size="sm"
          disabled={!rights || mutation.isPending}
          onClick={() => void choose()}
        >
          {mutation.isPending ? (
            <Loader2 className="animate-spin" aria-hidden="true" />
          ) : (
            <FileAudio aria-hidden="true" />
          )}
          {t(kind === "Music" ? "episode.edit.import.music" : "episode.edit.import.sfx")}
        </Button>
      </div>
      <EditError error={mutation.error} />
    </div>
  );
}
