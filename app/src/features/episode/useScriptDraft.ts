import { useCallback, useEffect, useRef, useState } from "react";
import { commands, type Episode, type Shot } from "@/bindings";
import { queryKeys, useCommandMutation } from "@/lib/ipc";
import { AUTOSAVE_DELAY_MS, draftOf, isSavable, type ScriptDraft } from "./script";

/** Where the saving of the draft is. */
export type SaveStatus =
  /** Everything is on disk. */
  | "saved"
  /** Edits wait for the pause before they are saved. */
  | "pending"
  /** A save is under way. */
  | "saving"
  /** A shot or a line is not filled in: nothing is sent until it is. */
  | "incomplete"
  /** The last save was refused: the edits are kept, the error is shown. */
  | "error";

/**
 * The script being edited, and its autosave (FR-011, FR-013).
 *
 * The draft lives here, not in the query: typing must never wait for a round trip, and what the
 * server sends back (the same script, with what the engine owns) must not overwrite what the
 * user types next. Every edit starts a pause of [`AUTOSAVE_DELAY_MS`]; when it ends the **whole
 * draft** is sent with `script_update`, which validates it as a whole. Saves are queued, one at a
 * time. A draft with an empty shot or line is not sent (the editor says so) and a refused save
 * is not tried again until the next edit.
 *
 * The draft follows the episode when it changes under us (a new script was written), but only
 * while there is nothing to lose: no edit waits to be saved, and the change is not our own save.
 * After each save the queries of the episode (its warnings, its estimate) reload (FR-013).
 */
export function useScriptDraft(seriesId: string, episode: Episode) {
  const [draft, setDraft] = useState<ScriptDraft>(() => draftOf(episode));
  // The source of truth for the save, always the latest (state is for rendering).
  const latest = useRef({ draft, version: 0 });
  const [version, setVersion] = useState(0);
  const savedRef = useRef(0);
  const [savedVersion, setSavedVersion] = useState(0);
  const [failedVersion, setFailedVersion] = useState<number | null>(null);
  const adopted = useRef(episode.updatedAt);

  const save = useCommandMutation(
    async (toSave: ScriptDraft) => {
      const saved = await commands.scriptUpdate(
        seriesId,
        episode.id,
        { shots: toSave.shots },
        toSave.publication,
        toSave.summary,
      );
      // Our own save is not a change to adopt.
      adopted.current = saved.updatedAt;
      return saved;
    },
    { invalidates: [queryKeys.episode(episode.id)] },
  );
  const saveRef = useRef(save.mutateAsync);
  useEffect(() => {
    saveRef.current = save.mutateAsync;
  });

  const queue = useRef<Promise<boolean>>(Promise.resolve(true));
  /**
   * Saves what is not saved yet, edits made while a save was under way included. Resolves to
   * `true` when nothing is left unsaved, `false` when the draft is incomplete or a save failed.
   */
  const flush = useCallback((): Promise<boolean> => {
    queue.current = queue.current.then(async () => {
      for (;;) {
        const { draft: toSave, version: toSaveVersion } = latest.current;
        if (toSaveVersion === savedRef.current) return true;
        if (!isSavable(toSave)) return false;
        try {
          await saveRef.current(toSave);
        } catch {
          setFailedVersion(toSaveVersion);
          return false;
        }
        savedRef.current = toSaveVersion;
        setSavedVersion(toSaveVersion);
        setFailedVersion(null);
      }
    });
    return queue.current;
  }, []);
  const flushRef = useRef(flush);
  useEffect(() => {
    flushRef.current = flush;
  });

  /** Changes the draft; the change is a pure function of the draft it is given. */
  const edit = useCallback((change: (draft: ScriptDraft) => ScriptDraft) => {
    const next = change(latest.current.draft);
    if (next === latest.current.draft) return;
    latest.current = { draft: next, version: latest.current.version + 1 };
    setDraft(next);
    setVersion(latest.current.version);
  }, []);

  /** Changes one shot. */
  const editShot = useCallback(
    (shotId: string, change: (shot: Shot) => Shot) =>
      edit((current) => ({
        ...current,
        shots: current.shots.map((shot) => (shot.id === shotId ? change(shot) : shot)),
      })),
    [edit],
  );

  // Leaving the editor saves what the pause had not saved yet: no edit is lost to a click away.
  useEffect(
    () => () => {
      void flushRef.current();
    },
    [],
  );

  // The pause after the last edit.
  useEffect(() => {
    if (version === savedVersion || failedVersion === version) return undefined;
    const timer = setTimeout(() => {
      void flushRef.current();
    }, AUTOSAVE_DELAY_MS);
    return () => clearTimeout(timer);
  }, [version, savedVersion, failedVersion]);

  // A script that the user did not write (a new generation) replaces the draft, if it can.
  useEffect(() => {
    if (episode.updatedAt === adopted.current) return;
    adopted.current = episode.updatedAt;
    if (latest.current.version !== savedRef.current) return;
    const fresh = draftOf(episode);
    latest.current = { draft: fresh, version: latest.current.version };
    setDraft(fresh);
  }, [episode]);

  let status: SaveStatus = "saved";
  if (save.isPending) status = "saving";
  else if (version !== savedVersion) {
    if (failedVersion === version) status = "error";
    else if (!isSavable(draft)) status = "incomplete";
    else status = "pending";
  }

  return { draft, edit, editShot, flush, status, error: status === "error" ? save.error : null };
}
