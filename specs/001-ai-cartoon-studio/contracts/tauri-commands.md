# Contrat IPC — commandes et événements Tauri

Couche mince (constitution V) : chaque commande valide ses arguments, appelle `tc-engine` /
`tc-store`, et renvoie des DTO sérialisés en camelCase. Les types TypeScript sont **générés** depuis
Rust (cf. research.md, « Liaisons TS ») — jamais écrits à la main.

Toutes les commandes renvoient `Result<T, AppError>` ; `AppError` est sérialisé ainsi :

```ts
type AppError = {
  kind:
    | "Validation" | "NotFound" | "Conflict" | "StageLocked" | "BudgetExceeded"
    | "ProviderNotConnected" | "Provider" | "FfmpegMissing" | "Io" | "Internal";
  message: string;          // message technique (anglais), pour les journaux ; jamais affiché tel quel
  i18nKey: string;          // ex. "errors.budgetExceeded" — l'UI affiche la traduction
  params: Record<string, string | number>;
};
```

Aucun message d'erreur ne contient de secret (constitution II).

## Réglages et services (US1)

| Commande | Entrée | Sortie |
|----------|--------|--------|
| `settings_get` | — | `AppSettings` |
| `settings_update` | `SettingsPatch` (langue, budget par défaut, modèles par défaut, ffmpegPath, workspaceDir) | `AppSettings` |
| `providers_list` | — | `ProviderInfo[]` `{ id, displayName, capabilities, needsKey, hasKey, status, lastVerifiedAt, baseUrl?, defaultBaseUrl? }` — `needsKey: false` pour le service local `voix` (aucune clé, `hasKey` toujours faux) ; `baseUrl` = adresse choisie, `defaultBaseUrl` = adresse qui s'applique sinon (seulement pour un service qui tourne sur la machine) |
| `provider_set_key` | `{ providerId, key }` | `ProviderInfo` (la clé part dans le trousseau, n'est jamais renvoyée) ; `Validation` `key.notNeeded` pour un service sans clé (`voix`) : le trousseau n'est pas touché |
| `provider_verify` | `{ providerId }` | `ProviderInfo` (+ `account?: { creditUsd?, label? }` si la vérification réussit, `lastError?` si elle échoue). `voix` : `GET /etat` → `Connected`, ou `Unreachable` avec `lastError` qui indique de lancer `voix api on` ; ses modèles ne sont proposés que s'il est `Connected` |
| `provider_delete_key` | `{ providerId }` | `ProviderInfo` ; `Validation` `key.notNeeded` pour `voix` |
| `provider_set_base_url` | `{ providerId, baseUrl: string \| null }` | `ProviderInfo` — règle l'adresse d'un service qui tourne sur la machine (`voix`, défaut `http://127.0.0.1:8767`) ; `null` ou texte vide = adresse par défaut. Prise en compte **tout de suite, sans redémarrage** (l'adaptateur est remplacé) ; le statut revient à `Unknown`, rien n'est appelé : l'écran enchaîne avec `provider_verify`. `Validation` : `baseUrl.invalid` (pas une adresse `http://` ou `https://`, chemin `providers.<id>.baseUrl`) ou `baseUrl.notSupported` (service dans le nuage). Au démarrage, l'adresse enregistrée l'emporte sur la variable `TOON_VOIX_BASE_URL`, qui l'emporte sur le défaut |
| `catalog_list` | `{ capability? }` | `ModelSpecDto[]` (seulement les modèles dont le service est connecté ; `deprecated` exclus) |
| `catalog_warnings` | — | `string[]` (entrées de catalogue ignorées) |
| `doctor` | — | `{ ffmpeg: { found, version, hasLibass, path }, keychain: { available } }` |

## Séries, personnages, décors (US2)

| Commande | Entrée | Sortie |
|----------|--------|--------|
| `series_list` | — | `SeriesSummary[]` |
| `series_create` | `{ name, language, stylePrompt?, bible? }` | `Series` |
| `series_get` | `{ seriesId }` | `Series` |
| `series_update` | `{ seriesId, patch }` | `Series` |
| `series_import_style_image` | `{ seriesId, path }` | `Series` |
| `character_create` | `{ seriesId, name, description }` | `Series` |
| `character_update` | `{ seriesId, characterId, patch }` | `Series` |
| `character_import_image` | `{ seriesId, characterId, path }` | `Series` |
| `character_remove_image` | `{ seriesId, characterId, image }` | `Series` |
| `character_delete` | `{ seriesId, characterId }` | `Series` (refus si utilisé par un épisode non exporté → `Conflict`) |
| `set_create` / `set_update` / `set_import_image` / `set_delete` | idem personnages | `Series` |
| `branding_import` | `{ seriesId, slot: "logo" \| "intro" \| "endCard" \| "audio", path }` | `Series` — `intro` et `endCard` acceptent une image ou une vidéo (2026-11-26), `logo` une image |
| `branding_update` | `{ seriesId, patch }` | `Series` |
| `voices_list` | `{ providerId, search?, cursor? }` | `{ voices: VoiceDto[], nextCursor? }` |
| `voice_preview` | `{ providerId, voiceId, text, settings }` | `{ audioPath, cost: UsdMicros }` (payant si le service facture ; coût affiché avant via `estimate_voice_preview`) |
| `estimate_voice_preview` | `{ providerId, text }` | `UsdMicros` |
| `series_folder` | `{ seriesId }` | `string` (`series/<slug>-<id8>`, pour construire les URL des médias) — ajouté en implémentation |
| `series_remove_style_image` | `{ seriesId, image }` | `Series` — ajouté en implémentation |
| `set_remove_image` | `{ seriesId, setId, image }` | `Series` — ajouté en implémentation |
| `branding_audio_duration` | `{ seriesId, file }` | `number` (secondes) — ajouté en implémentation |
| `voice_design_estimate` | `{ providerId, sampleText? }` | `UsdMicros` (gratuit, à afficher avant `voice_design_previews`) — ajouté en implémentation |
| `voice_design_previews` | `{ providerId, description, sampleText }` | `{ previews: { generatedVoiceId, audioPath, durationS? }[], costEstimate }` (payant, appel direct sans file de travaux, estimation affichée avant ; erreur du service avec `params.providerCode`, ex. `plan_insufficient`) |
| `audio_files_durations` | `{ paths }` | `(number \| null)[]` (durée de chaque fichier audio choisi, sans l'importer) — ajouté en implémentation |
| `voice_design_save` | `{ seriesId, characterId, providerId, generatedVoiceId, voiceName, description }` | `Series` (voix `Designed` attribuée) |
| `voice_clone` | `{ seriesId, characterId, providerId, voiceName, samplePaths, consent: { personName, confirmed: true } }` | `Series` (refus `Validation` sans consentement ; échantillons copiés) |
| `series_music_import` | `{ seriesId, path, title, rightsConfirmed: true }` | `Series` (≤ 5 musiques) |
| `series_music_estimate` | `{ durationS }` | `UsdMicros` (gratuit, à afficher avant `series_music_generate`) — ajouté en implémentation |
| `series_music_generate` | `{ seriesId, prompt, durationS, title }` | `{ series, cost }` (payant, appel direct sans file de travaux : une musique de série n'appartient à aucun épisode ; estimation affichée avant) — écart : pas de `{ jobId, estimate }` |
| `series_music_remove` | `{ seriesId, index }` | `Series` |

## Épisodes et pipeline (US3–US5)

| Commande | Entrée | Sortie |
|----------|--------|--------|
| `episode_list` | `{ seriesId }` | `EpisodeSummary[]` |
| `episode_create` | `{ seriesId, title, idea, tone, targetDuration, cast }` | `Episode` |
| `episode_get` | `{ seriesId, episodeId }` | `Episode` |
| `episode_estimate` | `{ seriesId, episodeId }` | `EpisodeEstimate { byCapability: Record<Capability, UsdMicros>, total, spent, reserved, cap }` |
| `script_generate` | `{ seriesId, episodeId, modelOverride? }` | `JobId` (job texte ; résultat → `Episode.script`, `Episode.summary`, stage `ScriptDraft`) — lancé automatiquement par `episode_create` (FR-014) |
| `script_update` | `{ seriesId, episodeId, script, publication }` | `Episode` (stage `ScriptDraft` requis, sinon `StageLocked`) |
| `script_validate` | `{ seriesId, episodeId }` | `Episode` (stage → `ScriptValidated`, puis lance automatiquement le storyboard — FR-014) |
| `script_unlock` | `{ seriesId, episodeId }` | `Episode` (stage → `ScriptDraft`, éléments dépendants `stale` après modification) |
| `storyboard_generate` | `{ seriesId, episodeId }` | `JobId[]` (voix puis images clés de tous les plans sans prise active) |
| `storyboard_validate` | `{ seriesId, episodeId, confirmCostUsdMicros }` | `Episode` (refus si `confirmCostUsdMicros` < estimation vidéo courante ; sinon lance automatiquement vidéo puis lip-sync — FR-014) |
| `video_generate` | `{ seriesId, episodeId }` | `JobId[]` (vidéo puis lip-sync de chaque plan sans prise active) |
| `element_regenerate` | `{ seriesId, episodeId, shotId, kind, promptOverride?, modelOverride? }` | `{ jobId, estimate }` |
| `take_select` | `{ seriesId, episodeId, shotId, kind, takeId }` | `Episode` |
| `storyboard_estimate` | `{ seriesId, episodeId }` | `UsdMicros` (vidéo + lip-sync restant) — ajouté en implémentation |
| `element_estimate` | `{ seriesId, episodeId, shotId, kind, promptOverride?, modelOverride? }` | `UsdMicros` (coût d'une régénération, affiché avant) — ajouté en implémentation |
| `episode_folder` | `{ seriesId, episodeId }` | `string` (pour les URL des prises) — ajouté en implémentation |
| `take_import` | `{ seriesId, episodeId, shotId, kind: "Keyframe" \| "Video", path }` | `Episode` (prise `Imported` active, coût 0) |
| `budget_raise` | `{ seriesId, episodeId, newCap }` | `Episode` |
| `jobs_list` | `{ episodeId? , states? }` | `JobDto[]` |
| `job_cancel` | `{ jobId }` | `JobDto` |
| `job_resolve_ambiguous` | `{ jobId, action: "retry" \| "abandon" }` | `JobDto` (« retry » = risque de double facturation, confirmé par l'utilisateur) |

## Montage et export (US6)

| Commande | Entrée | Sortie |
|----------|--------|--------|
| `timeline_get` | `{ seriesId, episodeId }` | `TimelineDto` (pistes, clips, positions en secondes, vignettes) |
| `edit_update` | `{ seriesId, episodeId, patch: EditPatch }` | `Episode` (trim, volumes, sous-titres, musique, habillage) |
| `media_import` | `{ seriesId, episodeId, kind: "Music" \| "Sfx", path, rightsConfirmed: true }` | `Episode` |
| `music_generate` | `{ seriesId, episodeId, prompt, durationS }` | `{ jobId, estimate }` |
| `sfx_generate` | `{ seriesId, episodeId, shotId, prompt, durationS, atS }` | `{ jobId, estimate }` |
| `preview_render` | `{ seriesId, episodeId }` | `RenderId` (540×960 rapide) |
| `export_render` | `{ seriesId, episodeId, acknowledgeNoncommercial }` | `RenderId` (1080×1920 final + `cover.png` + `publication.txt`). Refusé (`Validation`, `errors.noncommercialExport`, params `models` et `uses`) si une prise active vient d'un modèle à usage non commercial (Voxtral) et que `acknowledgeNoncommercial` est faux : l'écran affiche la liste (`episode_noncommercial_models`), puis renvoie `true` après confirmation (FR-041). Gratuit dans tous les cas |
| `episode_noncommercial_models` | `{ seriesId, episodeId }` | `NonCommercialUse[]` `{ model: "provider/modelId", displayName, license, capability, shots: { shotId, index }[] }` — les modèles à usage non commercial dont les prises actives servent l'épisode (un par modèle), `index` compté depuis 0 ; vide si aucun. Gratuit, à tout stade |
| `cover_preview` | `{ seriesId, episodeId, shotId?, title? }` | `{ imagePath }` (gratuit) |
| `render_cancel` | `{ renderId }` | — |

## Dépenses (US7)

| Commande | Entrée | Sortie |
|----------|--------|--------|
| `ledger_episode` | `{ episodeId }` | `LedgerSummary { total, byCapability, byProvider, entries[] , estimateVsActual }` |

## Événements (Rust → interface)

| Événement | Charge utile | Quand |
|-----------|--------------|-------|
| `job://updated` | `JobDto` | chaque transition d'état d'un job |
| `episode://updated` | `{ seriesId, episodeId }` | après toute écriture d'`episode.json` (l'UI invalide sa requête) |
| `render://progress` | `{ renderId, phase, progress: 0..1 }` | pendant aperçu/export |
| `render://done` | `{ renderId, outputPath, publicationPath? }` | fin de rendu |
| `render://failed` | `{ renderId, error: AppError }` | échec de rendu |
| `budget://blocked` | `{ episodeId, cap, spent, reserved, estimate }` | génération refusée par le plafond |

## Fichiers locaux dans l'interface

`<video>` via le protocole d'assets ne fonctionne pas sur WebKitGTK (research.md §R8) : images,
audio et vidéos du workspace sont servis par le serveur média local du shell Tauri
(`http://127.0.0.1:<port>/<jeton>/<chemin relatif au workspace>`, requêtes `Range` prises en charge,
lecture seule, limité au workspace).

| Commande | Entrée | Sortie |
|----------|--------|--------|
| `media_base_url` | — | `string` (préfixe `http://127.0.0.1:<port>/<jeton>/`) |
