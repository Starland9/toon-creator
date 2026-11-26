import type { ProviderInfo } from "@/bindings";

/**
 * Whether a service can speak right now: a service of the cloud when its key is stored, a service
 * on this machine (the local voice service `voix`, which has no key) when its last check found it
 * running. A stopped local service is not offered: its voices cannot be listed or heard.
 */
export function canSpeak(provider: ProviderInfo): boolean {
  if (!provider.capabilities.includes("Voice")) return false;
  return provider.needsKey ? provider.hasKey : provider.status === "Connected";
}

/**
 * The services the user can take a voice from. `keyedOnly` leaves out the services on this
 * machine, for what only a service with an account can do (cloning a voice from recordings).
 */
export function voiceProviders(
  providers: readonly ProviderInfo[],
  { keyedOnly = false }: { keyedOnly?: boolean } = {},
): ProviderInfo[] {
  return providers.filter((provider) => canSpeak(provider) && (!keyedOnly || provider.needsKey));
}
