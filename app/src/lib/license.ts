import type { ModelSpec } from "@/bindings";

/**
 * The licence of `model` when it forbids commercial use (FR-041), `null` when the model may be
 * used commercially, declares no licence, or is not known: only a declared « non commercial »
 * is flagged. The catalog says it (`license.commercialUse`); nothing is guessed from a name.
 */
export function nonCommercialLicense(model: ModelSpec | null | undefined): string | null {
  return model?.license && !model.license.commercialUse ? model.license.name : null;
}
