import type {
  CharacterId,
  EpisodeStage,
  Framing,
  Publication,
  ScriptWarning,
  Shot,
  ShotId,
} from "@/bindings";

// ------------------------------------------------------------------------------------ limits

/** How long the editor waits after the last edit before it saves the script. */
export const AUTOSAVE_DELAY_MS = 800;

/** `Episode.summary`: one sentence, at most 300 characters (data-model.md §5). */
export const SUMMARY_MAX = 300;
/** `Publication.caption`. */
export const CAPTION_MAX = 2200;
/** `Publication.hashtags`. */
export const HASHTAGS_MAX = 10;
/** `Shot.visualDescription`. */
export const DESCRIPTION_MAX = 1500;
/** `Line.text`. */
export const LINE_TEXT_MAX = 400;
/** `TargetDuration`: the bounds of the target duration of an episode, in seconds. */
export const TARGET_DURATION_BOUNDS = { min: 10, max: 180 } as const;
/** The target duration of a new episode (60 to 90 s). */
export const DEFAULT_TARGET_DURATION = { minS: 60, maxS: 90 } as const;

/**
 * The longest spoken line a shot takes, as the writing prompt promises it to the model (10 s; a
 * model with a tighter limit lowers it). It is only used to word the warning: **the warning
 * itself comes from the engine** (`ScriptWarning.LineTooLong`, which knows the real limit).
 */
export const LINE_LIMIT_HINT_S = 10;

/** The planned duration of a shot without a line (`Shot::DEFAULT_SILENT_DURATION_S`). */
export const SILENT_SHOT_DURATION_S = 3;

/** Speech rate of the estimate shown while typing (`Line::CHARS_PER_SECOND`). */
const CHARS_PER_SECOND = 15;
/** Fixed overhead of that estimate, in seconds (`Line::SPEECH_OVERHEAD_S`). */
const SPEECH_OVERHEAD_S = 0.6;

/** The framings the user can choose, in the order of the menu. */
export const FRAMINGS: readonly Framing[] = ["Wide", "Medium", "CloseUp", "OverShoulder", "Insert"];

/** The elements of a shot that can be flagged « to regenerate », in the order they are named. */
export const STALE_KINDS = ["voice", "keyframe", "video", "lipsync"] as const;
export type StaleKind = (typeof STALE_KINDS)[number];

// ------------------------------------------------------------------------------------ stages

/** The stages of an episode, in pipeline order (`EpisodeStage` is ordered). */
export const STAGES: readonly EpisodeStage[] = [
  "Idea",
  "ScriptDraft",
  "ScriptValidated",
  "StoryboardValidated",
  "Assembly",
  "Exported",
];

/** The steps of the stepper: one per stage. */
export const STEPS = ["idea", "script", "storyboard", "video", "montage", "export"] as const;
export type StepId = (typeof STEPS)[number];

/** Position of a stage in the pipeline (`stage >= ScriptValidated` is `stageIndex(..) >= 2`). */
export function stageIndex(stage: EpisodeStage | undefined): number {
  return Math.max(0, STAGES.indexOf(stage ?? "Idea"));
}

/** The step the pipeline is at. */
export function currentStep(stage: EpisodeStage | undefined): StepId {
  return STEPS[stageIndex(stage)] ?? "idea";
}

/** Whether the script is frozen (validated, or later). */
export function isScriptLocked(stage: EpisodeStage | undefined): boolean {
  return stageIndex(stage) >= stageIndex("ScriptValidated");
}

// ------------------------------------------------------------------------------------ the draft

/** What the editor edits: the three things `script_update` saves. */
export interface ScriptDraft {
  shots: Shot[];
  publication: Publication;
  summary: string;
}

/** The draft of an episode as it is saved. */
export function draftOf(episode: {
  script?: { shots: Shot[] } | null;
  publication?: Publication;
  summary?: string;
}): ScriptDraft {
  return {
    shots: episode.script?.shots ?? [],
    publication: episode.publication ?? { caption: "", hashtags: [], aiLabelReminder: true },
    summary: episode.summary ?? "",
  };
}

/**
 * Whether the draft is complete enough to be sent: every shot says what is seen and every line
 * says something. The engine checks everything else (and the whole script again); this only
 * keeps the editor from sending a shot the user has just added and not filled in yet.
 */
export function isSavable(draft: ScriptDraft): boolean {
  return draft.shots.every((shot) => {
    if (shot.visualDescription.trim() === "") return false;
    return shot.line ? shot.line.text.trim() !== "" : true;
  });
}

/** The element of an episode flagged « to regenerate » for a shot, in the order of `STALE_KINDS`. */
export function staleKinds(shot: Shot): StaleKind[] {
  return STALE_KINDS.filter((kind) => shot.stale?.[kind] === true);
}

/** The line-too-long warnings of the engine, by shot. */
export function lineTooLongByShot(
  warnings: readonly ScriptWarning[],
): Map<ShotId, { estimatedDurationS: number }> {
  const byShot = new Map<ShotId, { estimatedDurationS: number }>();
  for (const warning of warnings) {
    if (warning.kind === "LineTooLong") {
      byShot.set(warning.shotId, { estimatedDurationS: warning.estimatedDurationS });
    }
  }
  return byShot;
}

// ------------------------------------------------------------------------------------ shots

/** A new identifier for a shot: the engine takes any UUID and keeps it. */
export function newId(): string {
  const crypto = globalThis.crypto;
  if (typeof crypto?.randomUUID === "function") return crypto.randomUUID();
  const hex = (length: number) =>
    Array.from({ length }, () => Math.floor(Math.random() * 16).toString(16)).join("");
  return `${hex(8)}-${hex(4)}-4${hex(3)}-a${hex(3)}-${hex(12)}`;
}

/**
 * The estimated duration of a spoken line, in seconds: what the engine plans for a shot until
 * the voice exists (`Line::estimated_duration_s`). Shown while typing; the engine recomputes it.
 */
export function estimateLineSeconds(text: string): number {
  return [...text].length / CHARS_PER_SECOND + SPEECH_OVERHEAD_S;
}

/** A new, empty shot at the end of the script: in the set of the last shot, nobody on screen. */
export function newShot(previous?: Shot): Shot {
  return {
    id: newId(),
    visualDescription: "",
    framing: "Medium",
    cameraMotion: null,
    setId: previous?.setId ?? null,
    charactersPresent: [],
    line: null,
    plannedDurationS: SILENT_SHOT_DURATION_S,
  };
}

/** `items` with the item at `from` moved to `to`. The same array when either is out of range. */
export function moveShot<T>(items: readonly T[], from: number, to: number): T[] {
  const inRange = (index: number) => Number.isInteger(index) && index >= 0 && index < items.length;
  if (from === to || !inRange(from) || !inRange(to)) return items as T[];
  const moved = [...items];
  const [item] = moved.splice(from, 1);
  moved.splice(to, 0, item as T);
  return moved;
}

/** What `@dnd-kit` reports at the end of a drag. */
interface DragEndLike {
  active: { id: string | number };
  over: { id: string | number } | null;
}

/** The shots after a drag: the dragged one takes the place of the one it was dropped on. */
export function reorderOnDragEnd(shots: Shot[], event: DragEndLike): Shot[] {
  if (!event.over || event.over.id === event.active.id) return shots;
  const from = shots.findIndex((shot) => shot.id === event.active.id);
  const to = shots.findIndex((shot) => shot.id === event.over?.id);
  return moveShot(shots, from, to);
}

/** `shot` with its first line change. */
export function withLine(
  shot: Shot,
  change: (line: NonNullable<Shot["line"]>) => Shot["line"],
): Shot {
  return shot.line ? { ...shot, line: change(shot.line) } : shot;
}

/** `ids` with `id` added when it is not there. */
export function withCharacter(ids: readonly CharacterId[], id: CharacterId): CharacterId[] {
  return ids.includes(id) ? [...ids] : [...ids, id];
}

// ------------------------------------------------------------------------------- splitting

/** A sentence end: `.`, `!`, `?` or `…` (and the quotes that close it), then a blank. */
const SENTENCE_END = /[.!?…]+["'»”)\]]*(?=\s)/g;

/** The position (in `text`) nearest to the middle among `cuts`, the first one on a tie. */
function nearestToMiddle(text: string, cuts: readonly number[]): number | null {
  const middle = text.length / 2;
  let best: number | null = null;
  for (const cut of cuts) {
    if (best === null || Math.abs(cut - middle) < Math.abs(best - middle)) best = cut;
  }
  return best;
}

/**
 * Cuts a line in two for two shots (FR-012): at the end of the sentence nearest to the middle,
 * else at the blank nearest to it. `null` when there is nothing to cut (a single word, a blank).
 */
export function splitLine(text: string): [string, string] | null {
  const trimmed = text.trim();
  if (trimmed === "") return null;
  const sentences: number[] = [];
  for (const match of trimmed.matchAll(SENTENCE_END)) {
    sentences.push(match.index + match[0].length);
  }
  const words: number[] = [];
  for (const match of trimmed.matchAll(/\s+/g)) {
    // A blank after the last word or before the first one cuts nothing.
    if (match.index > 0 && match.index + match[0].length < trimmed.length) words.push(match.index);
  }
  const cut = nearestToMiddle(trimmed, sentences) ?? nearestToMiddle(trimmed, words);
  if (cut === null) return null;
  const first = trimmed.slice(0, cut).trim();
  const second = trimmed.slice(cut).trim();
  return first === "" || second === "" ? null : [first, second];
}

/**
 * The shots with the shot at `index` split in two: the first keeps its place and its identity
 * (and what was generated for it), the second is a new shot just after it, with the same
 * speaker, emotion, framing, set and characters. The same list when the line cannot be cut.
 */
export function splitShot(shots: readonly Shot[], index: number): Shot[] {
  const shot = shots[index];
  const halves = shot?.line ? splitLine(shot.line.text) : null;
  if (!shot?.line || !halves) return shots as Shot[];
  const [first, second] = halves;
  const line = shot.line;
  const head: Shot = {
    ...shot,
    line: { ...line, text: first },
    plannedDurationS: estimateLineSeconds(first),
  };
  const tail: Shot = {
    id: newId(),
    visualDescription: shot.visualDescription,
    framing: shot.framing,
    cameraMotion: shot.cameraMotion ?? null,
    setId: shot.setId ?? null,
    charactersPresent: [...(shot.charactersPresent ?? [])],
    line: { ...line, text: second },
    plannedDurationS: estimateLineSeconds(second),
  };
  return [...shots.slice(0, index), head, tail, ...shots.slice(index + 1)];
}

// ------------------------------------------------------------------------------- hashtags

/** What typing a hashtag gives: the tag as it is saved, or why it is not one. */
export type HashtagInput = { tag: string } | { error: "invalid" | "empty" };

/** `#` followed by letters, digits or `_` (what the engine accepts), typed with or without `#`. */
export function parseHashtag(input: string): HashtagInput {
  const word = input.trim().replace(/^#+/, "");
  if (word === "") return { error: "empty" };
  return /^[\p{L}\p{N}_]+$/u.test(word) ? { tag: `#${word}` } : { error: "invalid" };
}
