import type { Capability, JobDto, Shot, Take, TakeKind } from "@/bindings";
import { isActiveJob } from "@/lib/jobs";

/**
 * What the storyboard step makes, shot by shot: a voice for each line and a key image for each
 * shot. (The clip and the lip-sync are the next step.)
 */
export type ElementKind = Extract<TakeKind, "Voice" | "Keyframe">;

export const ELEMENT_KINDS: readonly ElementKind[] = ["Voice", "Keyframe"];

/**
 * What the video step makes, shot by shot: a clip, then the lip-sync of it for a line spoken on
 * screen (`features/episode/video.ts`).
 */
export type VideoElementKind = Extract<TakeKind, "Video" | "LipSync">;

/** The name of the list of takes of a kind in `Shot.takes`, `Shot.active` and `Shot.stale`. */
const LIST_KEYS = {
  Voice: "voice",
  Keyframe: "keyframe",
  Video: "video",
  LipSync: "lipsync",
} as const;

type ListedKind = keyof typeof LIST_KEYS;

function isListed(kind: TakeKind): kind is ListedKind {
  return kind in LIST_KEYS;
}

/** The step of the pipeline that makes this kind of take. */
export function capabilityOf(kind: TakeKind): Capability {
  switch (kind) {
    case "Keyframe":
      return "Image";
    case "Voice":
    case "Video":
    case "LipSync":
    case "Music":
    case "Sfx":
      return kind;
  }
}

/** Every take of this kind in the shot, oldest first (as the engine keeps them). */
export function takesOf(shot: Shot, kind: TakeKind): Take[] {
  return isListed(kind) ? (shot.takes?.[LIST_KEYS[kind]] ?? []) : [];
}

/** The take of this kind in use, if there is one. */
export function activeTakeOf(shot: Shot, kind: TakeKind): Take | undefined {
  if (!isListed(kind)) return undefined;
  const id = shot.active?.[LIST_KEYS[kind]];
  return id ? takesOf(shot, kind).find((take) => take.id === id) : undefined;
}

/** Whether the engine flagged this element of the shot « to regenerate ». */
export function isStale(shot: Shot, kind: TakeKind): boolean {
  return isListed(kind) && shot.stale?.[LIST_KEYS[kind]] === true;
}

/** The shot has its own clip, imported by the user: it stands in for the video step (FR-019a). */
export function hasOwnClip(shot: Shot): boolean {
  const clip = activeTakeOf(shot, "Video");
  return clip?.origin.kind === "Imported" && !isStale(shot, "Video");
}

/** Whether an element is there and up to date. */
function isCurrent(shot: Shot, kind: TakeKind): boolean {
  return activeTakeOf(shot, kind) !== undefined && !isStale(shot, kind);
}

// -------------------------------------------------------------------------------- progress

/** How many of the elements of a kind are done. */
export interface Counter {
  done: number;
  total: number;
}

/** How far the storyboard is. */
export interface StoryboardProgress {
  voices: Counter;
  keyframes: Counter;
  /** Elements still to make (missing, or out of date). */
  missing: number;
  /** Every voice and every key image (or own clip) is there and up to date. */
  complete: boolean;
}

/**
 * The voices and key images that are there, from the shots as the engine saved them. It only
 * serves to show the progress and to keep the validation button closed until there is something
 * to validate: **the engine checks the storyboard again** when it is validated (FR-014).
 */
export function storyboardProgress(shots: readonly Shot[]): StoryboardProgress {
  const speaking = shots.filter((shot) => shot.line);
  const voices = {
    done: speaking.filter((shot) => isCurrent(shot, "Voice")).length,
    total: speaking.length,
  };
  const keyframes = {
    done: shots.filter((shot) => isCurrent(shot, "Keyframe") || hasOwnClip(shot)).length,
    total: shots.length,
  };
  const missing = voices.total - voices.done + (keyframes.total - keyframes.done);
  return { voices, keyframes, missing, complete: shots.length > 0 && missing === 0 };
}

// ------------------------------------------------------------------------------------ cost

/** What a take cost: an amount (paid or estimated), or nothing at all and why. */
export type TakeCost =
  | { micros: number; kind: "actual" | "estimated" }
  | { free: "Imported" | "CacheHit" };

/** The cost of a take: imports and cache hits are free, a paid take shows what it really cost. */
export function takeCost(take: Take): TakeCost {
  if (take.origin.kind !== "Generated") return { free: take.origin.kind };
  const actual = take.cost?.actual;
  if (actual !== null && actual !== undefined) return { micros: actual, kind: "actual" };
  return { micros: take.cost?.estimated ?? 0, kind: "estimated" };
}

// ------------------------------------------------------------------------------------ jobs

function timeOf(timestamp: string): number {
  const time = Date.parse(timestamp);
  return Number.isNaN(time) ? 0 : time;
}

function newestFirst(a: JobDto, b: JobDto): number {
  return timeOf(b.updatedAt) - timeOf(a.updatedAt);
}

/**
 * The job to show for an element of a shot: the one that is going (or waits for the user), else
 * the last one that failed, unless a take was made since (then that failure is history). A job
 * that succeeded or was cancelled shows nothing: the take (or its absence) says it.
 */
export function elementJob(
  jobs: readonly JobDto[],
  shot: Shot,
  kind: ElementKind | VideoElementKind,
): JobDto | undefined {
  const capability = capabilityOf(kind);
  const mine = jobs.filter((job) => job.shotId === shot.id && job.capability === capability);
  const live = mine
    .filter((job) => isActiveJob(job) || job.state === "needs_attention")
    .sort(newestFirst)[0];
  if (live) return live;
  const failed = mine.filter((job) => job.state === "failed").sort(newestFirst)[0];
  if (!failed) return undefined;
  const current = activeTakeOf(shot, kind);
  return current && timeOf(current.createdAt) >= timeOf(failed.updatedAt) ? undefined : failed;
}
