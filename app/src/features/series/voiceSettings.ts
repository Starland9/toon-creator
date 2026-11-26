import type { VoiceSettings } from "@/bindings";

/** The four settings of a voice, all present (the engine sends them all, a hand-edited file may not). */
export type FullVoiceSettings = Required<VoiceSettings>;

/** The neutral settings of the voice service (data-model.md `VoiceSettings`). */
export const DEFAULT_VOICE_SETTINGS: FullVoiceSettings = {
  stability: 0.5,
  similarity: 0.75,
  style: 0,
  speed: 1,
};

/** The bounds of each setting (data-model.md): the core refuses a value outside them. */
export const VOICE_SETTING_BOUNDS = {
  stability: { min: 0, max: 1, step: 0.05 },
  similarity: { min: 0, max: 1, step: 0.05 },
  style: { min: 0, max: 1, step: 0.05 },
  speed: { min: 0.7, max: 1.2, step: 0.05 },
} as const satisfies Record<keyof FullVoiceSettings, { min: number; max: number; step: number }>;

/** The settings of a voice, with the default for what is missing. */
export function fullVoiceSettings(settings: VoiceSettings | null | undefined): FullVoiceSettings {
  return {
    stability: settings?.stability ?? DEFAULT_VOICE_SETTINGS.stability,
    similarity: settings?.similarity ?? DEFAULT_VOICE_SETTINGS.similarity,
    style: settings?.style ?? DEFAULT_VOICE_SETTINGS.style,
    speed: settings?.speed ?? DEFAULT_VOICE_SETTINGS.speed,
  };
}
