import type { TFunction } from "i18next";
import type { Episode, MediaRef, Shot, ShotId, Take, TakeKind } from "@/bindings";
import { fileName } from "@/features/series/AudioClipPicker";
import { formatSeconds, type Violation, violationMessage } from "@/features/series/violations";

// ------------------------------------------------------------------------------------ zoom

/** Pixels per second of the timeline: the bounds of the zoom slider and where it starts. */
export const ZOOM_BOUNDS = { min: 20, max: 240, step: 10, initial: 60 } as const;

/** The labels of the ruler are at least this far apart (pixels). */
const MIN_TICK_SPACING_PX = 56;
/** The spacings the ruler picks from (seconds). */
const TICK_STEPS_S = [1, 2, 5, 10, 15, 30, 60, 120] as const;

/** The interval between two marks of the ruler at `pxPerSecond`, so that labels do not collide. */
export function tickStepS(pxPerSecond: number): number {
  return (
    TICK_STEPS_S.find((step) => step * pxPerSecond >= MIN_TICK_SPACING_PX) ??
    TICK_STEPS_S[TICK_STEPS_S.length - 1] ??
    1
  );
}

// ------------------------------------------------------------------------------------ shots

/** The shots of the script, in order. */
export function shotsOf(episode: Episode): Shot[] {
  return episode.script?.shots ?? [];
}

/** The position of a shot in the script, from 1; `0` when the episode has no such shot. */
export function shotNumber(episode: Episode, shotId: ShotId): number {
  return shotsOf(episode).findIndex((shot) => shot.id === shotId) + 1;
}

/** The elements of a shot the user can choose a take for. */
export const TAKE_SLOTS = ["video", "lipsync", "voice"] as const;
export type TakeSlot = (typeof TAKE_SLOTS)[number];

/** The kind `take_select` wants for each slot. */
export const TAKE_KIND_OF: Record<TakeSlot, TakeKind> = {
  video: "Video",
  lipsync: "LipSync",
  voice: "Voice",
};

/** Every take of a shot for `slot`, oldest first. */
export function takesOf(shot: Shot, slot: TakeSlot | "keyframe"): Take[] {
  return shot.takes?.[slot] ?? [];
}

/** The take in use for `slot`. */
export function activeTake(shot: Shot, slot: TakeSlot | "keyframe"): Take | undefined {
  const id = shot.active?.[slot];
  return id ? takesOf(shot, slot).find((take) => take.id === id) : undefined;
}

/** The key image shown for a shot: its active one, else the latest. */
export function keyframeOf(shot: Shot): Take | undefined {
  return activeTake(shot, "keyframe") ?? takesOf(shot, "keyframe").at(-1);
}

/** The clip the render uses for a shot: the active lip-sync clip, else the active video. */
export function finalClipOf(shot: Shot): Take | undefined {
  return activeTake(shot, "lipsync") ?? activeTake(shot, "video");
}

/** The file (relative to the episode folder) a media reference points to. */
export function mediaFileOf(episode: Episode, media: MediaRef): string | undefined {
  if (media.kind === "Asset") return media.path;
  for (const shot of shotsOf(episode)) {
    for (const slot of [...TAKE_SLOTS, "keyframe"] as const) {
      const take = takesOf(shot, slot).find((candidate) => candidate.id === media.takeId);
      if (take) return take.file;
    }
  }
  return undefined;
}

/** A short name for a sound file (`media/music-01.mp3` becomes `music-01.mp3`). */
export function mediaLabel(episode: Episode, media: MediaRef): string {
  const file = mediaFileOf(episode, media);
  return file ? fileName(file) : "";
}

// ------------------------------------------------------------------------------- typed seconds

/** What was typed in a numeric field. */
export type TypedNumber =
  | { kind: "empty" }
  | { kind: "value"; value: number }
  | { kind: "invalid" };

/** A number typed by the user (a comma is accepted): empty, a number, or invalid. */
export function parseTypedNumber(text: string): TypedNumber {
  const normalized = text.trim().replace(",", ".");
  if (normalized === "") return { kind: "empty" };
  const value = Number(normalized);
  return Number.isFinite(value) ? { kind: "value", value } : { kind: "invalid" };
}

/** Seconds typed by the user: empty, a number of at least 0, or invalid. */
export function parseTypedSeconds(text: string): TypedNumber {
  const typed = parseTypedNumber(text);
  return typed.kind === "value" && typed.value < 0 ? { kind: "invalid" } : typed;
}

/** A number as it is written in a field (`1.5`), for a value the engine sent. */
export function seconds(value: number): string {
  return String(Math.round(value * 1000) / 1000);
}

/** « 3,5 s » in the active language. */
export function clock(t: TFunction, language: string, value: number): string {
  return t("episode.edit.time", { value: formatSeconds(value, language) });
}

// -------------------------------------------------------------------------------- violations

/**
 * The message of a rule an edit broke. The engine's codes are shared by several fields, so the
 * ones that mean something else here are told by their path: where a trim starts or ends, the
 * prompt of a generated sound. Any other code has its message under `violations`.
 */
export function editViolationMessage(t: TFunction, violation: Violation): string {
  if (isOwnViolation(violation)) {
    return t(`episode.edit.violations.${violation.code}`, {
      ...violation.params,
      defaultValue: violationMessage(t, violation),
      interpolation: { escapeValue: false },
    });
  }
  return violationMessage(t, violation);
}

/** The violations whose codes mean something else here: they have their own words. */
function isOwnViolation(violation: Violation): boolean {
  return (
    isTrimViolation(violation) ||
    violation.path === "prompt" ||
    violation.path === "rightsConfirmed" ||
    violation.path.startsWith("edit.subtitles.overrides.")
  );
}

/** Whether `violation` is about the trim of a shot (shown next to the trim fields). */
export function isTrimViolation(violation: Violation): boolean {
  return /\.trim\.(inS|outS)$/.test(violation.path);
}
