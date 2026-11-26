import type { ModelSpec } from "@/bindings";
import { nonCommercialLicense } from "@/lib/license";

/** What tells which model says a voice: a voice of the library, or one assigned to a character. */
export interface VoiceOfModel {
  voiceId: string;
  /** The labels of the service for a voice of its library (the local service says its `engine`). */
  labels?: Readonly<Record<string, string>> | null;
  /** The model the voice is bound to once it is assigned (`VoiceAssignment.model`). */
  model?: string | null;
}

/**
 * The catalog model that says `voice`, for the services whose voices belong to a model (the local
 * voice service: Voxtral and Ming): the model the voice is bound to, else its `engine` label, else
 * the prefix of its id (`voxtral:fr_female`). Only a `Voice` model of `provider` that the catalog
 * has counts, so the voices of a service whose voices belong to no model (ElevenLabs) give
 * `undefined`, whatever their id looks like.
 */
export function voiceModelOf(
  models: readonly ModelSpec[],
  provider: string,
  voice: VoiceOfModel,
): ModelSpec | undefined {
  const candidates = [voice.model, voice.labels?.engine, voice.voiceId.split(":")[0]];
  for (const id of candidates) {
    if (!id) continue;
    const found = models.find(
      (model) =>
        model.provider === provider && model.modelId === id && model.capability === "Voice",
    );
    if (found) return found;
  }
  return undefined;
}

/**
 * The licence to flag next to `voice` (« usage non commercial »), `null` when its model may be
 * used commercially or is not known.
 */
export function voiceNonCommercialLicense(
  models: readonly ModelSpec[],
  provider: string,
  voice: VoiceOfModel,
): string | null {
  return nonCommercialLicense(voiceModelOf(models, provider, voice));
}
