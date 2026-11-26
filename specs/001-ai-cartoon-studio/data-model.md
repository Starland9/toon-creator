# Data Model — Studio de dessins animés IA

Types Rust du crate `tc-domain` (sérialisés en JSON camelCase sur disque et vers l'interface).
Les identifiants sont des UUID v7 (triables par date) encapsulés dans des newtypes.
L'argent est toujours un entier en **micro-dollars US** (`UsdMicros(i64)`) : jamais de flottants
pour l'argent.

## 1. Vue d'ensemble

```text
Workspace (dossier racine, défaut ~/ToonCreator)
├── settings.json            → AppSettings (aucune clé API)
├── toon.db                  → SQLite : jobs, ledger, cache
└── series/<slug>-<id8>/
    ├── series.json          → Series (+ Characters)
    ├── characters/<characterId>/ref-NN.<ext>
    ├── sets/<setId>/ref-NN.<ext>
    ├── branding/{logo,intro,endcard}.<ext>, branding/audio-NN.<ext>
    ├── style/style-NN.<ext>
    ├── music/music-NN.<ext>       → musiques de fond de série
    └── episodes/<slug>-<id8>/
        ├── episode.json     → Episode (+ Script, Shots, Takes, Edit, Publication)
        ├── takes/<shotId>/<kind>-<takeId>.<ext>
        ├── media/           → musiques et bruitages importés ou générés (épisode)
        ├── render/          → intermédiaires de rendu (cache, jetable)
        └── exports/<AAAAMMJJ-HHMMSS>/{episode.mp4, cover.png, publication.txt}
```

Tous les chemins stockés dans les JSON sont **relatifs** au dossier qui contient le JSON
(constitution VII : aucun chemin absolu). Écritures atomiques : fichier temporaire + `rename`.

## 2. Types transverses

| Type | Définition | Règles |
|------|-----------|--------|
| `UsdMicros` | `i64` | ≥ 0 pour coûts et plafonds ; affichage `$12.34` (arrondi au centime) |
| `Capability` | `Text \| Image \| Video \| Voice \| LipSync \| Music \| Sfx` | une étape du pipeline = une capacité |
| `ProviderId` | newtype `String` (`"openrouter"`, `"fal"`, `"elevenlabs"`) | `[a-z0-9-]+` |
| `ModelRef` | `{ provider: ProviderId, model: String }` | doit exister dans le catalogue pour lancer une génération |
| `Fingerprint` | hex BLAKE3 (64 car.) | empreinte canonique d'une requête (cf. §6) |
| `AssetPath` | newtype `String` relatif | pas de `..`, pas de chemin absolu |
| `LanguageTag` | BCP-47 (`fr-FR`, `en-US`) | défaut `fr-FR` |
| `SchemaVersion` | `u32` | `series.json`/`episode.json` portent `schemaVersion`; v1 = `1` |

## 3. Réglages et services

### AppSettings (`settings.json`)

| Champ | Type | Notes |
|-------|------|-------|
| `schemaVersion` | u32 | 1 |
| `uiLanguage` | `"fr" \| "en"` | défaut `fr` |
| `workspaceDir` | String | absolu ici seulement (propre à la machine), défaut `~/ToonCreator` |
| `ffmpegPath` | Option<String> | `None` = recherche dans le PATH |
| `defaultBudgetCap` | UsdMicros | défaut 25 000 000 (25 $) |
| `defaultModels` | Map<Capability, ModelRef> | choix par étape |
| `providers` | Map<ProviderId, ProviderSettings> | `{ enabled: bool, lastVerifiedAt: Option<DateTime>, lastStatus: ConnectionStatus, baseUrl: Option<String> }` — `baseUrl` : adresse d'un service local (`voix`, défaut `http://127.0.0.1:8767`), sans clé (2026-11-26) |
| `maxConcurrentJobsPerProvider` | u8 | défaut 3 |

`ConnectionStatus` : `Unknown | Connected | InvalidKey | NoCredit | Unreachable`.
**Aucune clé** dans ce fichier : les clés vivent dans le trousseau, entrée
`service = "toon-creator"`, `account = "<providerId>"`.

### ModelSpec (catalogue, cf. `contracts/catalog.schema.json`)

| Champ | Type | Notes |
|-------|------|-------|
| `provider` | ProviderId | |
| `modelId` | String | identifiant chez le fournisseur (ex. endpoint fal) |
| `capability` | Capability | |
| `displayName` | String | |
| `pricing` | `Pricing` | voir ci-dessous |
| `limits` | `ModelLimits` | `{ minDurationS?, maxDurationS?, allowedDurationsS?: [f32], maxRefImages?, maxChars?, aspectRatios?: [String], supportsAudioOff?: bool }` |
| `defaults` | JSON object | paramètres par défaut envoyés au modèle |
| `paramMap` | Map<String,String> | correspondance paramètres génériques → noms du modèle (`durationS → duration`, `audioOff → generate_audio:false`…) |
| `deprecated` | bool | modèle retiré : visible pour les vieux projets, non proposable |
| `license` | Option<`{ name: String, commercialUse: bool }`> | licence des sorties (2026-11-26) ; absent = conditions du service ; `commercialUse: false` → signalé dans l'interface et confirmation à l'export (FR-041) |

`Pricing` (enum, tagué `kind`) : `PerSecond`, `PerMinute`, `PerImage`, `PerThousandChars`,
`PerMillionTokens`, `PerRequest` — définition normative et champs dans
[contracts/catalog.schema.json](./contracts/catalog.schema.json). L'estimation est une fonction pure
`estimate(spec, &EstimateInput) -> UsdMicros` (arrondi au micro-dollar supérieur), testée par
cas sur chaque variante.

## 4. Séries et personnages

### Series (`series.json`)

| Champ | Type | Règles |
|-------|------|--------|
| `schemaVersion` | u32 | 1 |
| `id` | SeriesId | |
| `name` | String | 1–80 car., non vide |
| `language` | LanguageTag | langue des vidéos |
| `style` | `VisualStyle { prompt: String, images: Vec<AssetPath> }` | prompt ≤ 2000 car. ; ≤ 6 images |
| `bible` | String | ≤ 6000 car. : concept, personnalités, registre de langue, running gags — injectée dans le prompt du script |
| `defaultBudgetCap` | Option<UsdMicros> | sinon réglage global |
| `characters` | Vec<Character> | noms uniques (insensible à la casse) dans la série |
| `sets` | Vec<SetLocation> | décors récurrents, noms uniques |
| `branding` | Option<Branding> | habillage facultatif |
| `backgroundMusic` | Vec<`{ file: AssetPath, title: String, origin: Imported{rightsConfirmed:true} \| Generated{takeId} }`> | 0–5 musiques instrumentales de série (`music/music-NN.<ext>`) ; rotation à la création d'épisode |
| `recentSummaries` | — | (calculé) résumés des 10 derniers épisodes, triés par date, transmis au script |
| `createdAt`, `updatedAt` | DateTime UTC | |

### Character

| Champ | Type | Règles |
|-------|------|--------|
| `id` | CharacterId | |
| `name` | String | 1–40 car. |
| `description` | String | ≤ 1000 car. (apparence, personnalité) — injectée dans les prompts |
| `referenceImages` | Vec<AssetPath> | 1–8 images PNG/JPG/WebP, ≤ 20 Mo chacune, ≥ 256 px de côté |
| `voice` | Option<VoiceAssignment> | requis avant la génération des voix |

`VoiceAssignment { provider, voiceId, voiceName, origin: VoiceOrigin, settings: VoiceSettings, model: Option<String> }` ;
`model` (2026-11-26) : le modèle du catalogue auquel la voix est liée (`None` = tout modèle de voix
du service, cas d'ElevenLabs) ; service local `voix` : `voxtral:<voix>` → `voxtral`,
`ming:style:<style>` et `ming:description` (texte dans `origin.Designed.description`) → `ming` ;
`VoiceOrigin = Library | Designed { description: String ≤ 1000 } | Cloned { consent: CloneConsent }` ;
`CloneConsent { personName: String, confirmedAt: DateTime, sampleFiles: Vec<AssetPath> }` (échantillons
copiés dans `characters/<id>/voice-samples/`, consentement obligatoire avant tout clonage) ;
`VoiceSettings { stability: f32 0..1, similarity: f32 0..1, style: f32 0..1, speed: f32 0.7..1.2 }`.

### SetLocation (décor)

| Champ | Type | Règles |
|-------|------|--------|
| `id` | SetId | |
| `name` | String | 1–60 car. (ex. « Salon au rideau jaune ») |
| `description` | String | ≤ 1000 car. |
| `referenceImages` | Vec<AssetPath> | 1–6 images, mêmes règles que les personnages (`sets/<setId>/ref-NN.<ext>`) |

### Branding (habillage)

| Champ | Type | Défaut |
|-------|------|--------|
| `logo` | Option<`{ image: AssetPath, position: TopLeft\|TopRight\|BottomLeft\|BottomRight, opacity: f32 0..1, widthPct: f32 }`> | `TopLeft`, 0.85, 18 % de la largeur ; placé dans la zone sûre |
| `intro` | Option<`{ media: AssetPath, audio: Option<AudioClip>, durationS: f32, position: AfterFirstShot\|Start }`> | `media` = image (PNG, JPEG, WebP) ou vidéo (MP4, MOV, WebM) ; durée = durée de l'extrait, sinon celle de la vidéo, sinon 3 s ; `AfterFirstShot` (l'accroche reste en tête) |
| `endCard` | Option<`{ media: AssetPath, audio: Option<AudioClip>, durationS: f32 }`> | `media` comme l'intro ; durée = durée de l'extrait, sinon celle de la vidéo, sinon 2 s |
| `audioFiles` | Vec<AssetPath> | fichiers audio d'habillage importés (`branding/audio-NN.<ext>`), ex. le générique de la chaîne |

`AudioClip { file: AssetPath, inS: f32, outS: f32, fadeOutS: f32 }` — extrait d'un fichier audio
d'habillage ; `0 ≤ inS < outS ≤ durée du fichier` ; défaut `fadeOutS = 0.3`. Les segments
d'habillage (intro, carton de fin) sont des **segments vidéo à part entière** dans la timeline :
leur son n'est jamais mixé sous une réplique, et la musique de fond est coupée pendant ces
segments. Le `media` (image ou vidéo) est ajusté en 1080×1920 sur un fond flou s'il n'est pas en
9:16 ; le son propre d'une vidéo est retiré ; une vidéo plus courte que le segment garde sa
dernière image, une vidéo plus longue est coupée. Le champ s'appelait `image` avant le
2026-11-26 : cette ancienne clé est toujours lue (et réécrite en `media`).

Images de référence : de préférence un seul personnage, sans texte incrusté ; l'interface le
rappelle à l'import (une affiche avec texte reste acceptée).

## 5. Épisode

### Episode (`episode.json`)

| Champ | Type | Règles |
|-------|------|--------|
| `schemaVersion` | u32 | 1 |
| `id`, `seriesId` | ids | |
| `title` | String | 1–100 car. |
| `idea` | String | 1–4000 car. |
| `tone` | String | ex. « comique absurde » |
| `summary` | String | ≤ 300 car. ; généré avec le script, modifiable ; alimente la mémoire légère de la série |
| `targetDuration` | `{ minS: u16, maxS: u16 }` | défaut 60–90 ; min ≥ 10, max ≤ 180 |
| `cast` | Vec<CharacterId> | ≥ 1, tous dans la série |
| `stage` | EpisodeStage | cf. machine à états |
| `budgetCap` | UsdMicros | copié du défaut à la création |
| `stageModels` | Map<Capability, ModelRef> | surcharge des défauts pour cet épisode |
| `script` | Option<Script> | |
| `publication` | Publication | `{ caption: String ≤ 2200, hashtags: Vec<String> ≤ 10, aiLabelReminder: true }` |
| `edit` | EditDecisions | |
| `createdAt`, `updatedAt` | DateTime | |

### EpisodeStage — machine à états

```text
Idea ──generate_script──▶ ScriptDraft ──validate_script──▶ ScriptValidated
  (pause 1)                    ▲                               │ voix + images clés autorisées
                               │ unlock_script                  ▼
                               └──────────────────────── validate_storyboard (pause 2,
                                                          confirmation du coût vidéo)
                                                                │
                                                                ▼
                                                      StoryboardValidated ──▶ vidéo + lip-sync
                                                                │ autorisés
                                    (toutes les vidéos finales actives présentes)
                                                                ▼
                                                            Assembly ──export──▶ Exported
                                                                ▲                    │
                                                                └──── ré-export ─────┘
```

Règles :
- Génération de **voix** et d'**images clés** : seulement si `stage ≥ ScriptValidated`.
- Génération de **vidéo** et **lip-sync** : seulement si `stage ≥ StoryboardValidated`.
- `validate_storyboard` exige pour chaque plan : une voix active (si réplique) et une image clé
  active ; il renvoie le coût estimé de l'étape vidéo, qui doit être confirmé (`confirm=true`).
- `unlock_script` (retour à `ScriptDraft`) marque `stale` tous les éléments dépendants des plans
  modifiés ; rien n'est régénéré automatiquement (FR-020).
- `Assembly` est atteint automatiquement quand chaque plan a une vidéo finale active
  (lip-sync si réplique à l'écran, sinon vidéo).

### Script / Shot / Line

`Script { shots: Vec<Shot> }` — l'ordre du vecteur est l'ordre de l'épisode.

| Shot | Type | Règles |
|------|------|--------|
| `id` | ShotId | stable malgré réordonnancement |
| `visualDescription` | String | 1–1500 car. |
| `framing` | `Wide \| Medium \| CloseUp \| OverShoulder \| Insert` | |
| `cameraMotion` | Option<String> | ex. « léger travelling avant » |
| `setId` | Option<SetId> | décor du plan (images envoyées comme références à l'image clé) |
| `charactersPresent` | Vec<CharacterId> | ⊆ cast ; le locuteur à l'écran doit y figurer |
| `line` | Option<Line> | au plus une réplique |
| `plannedDurationS` | f32 | estimé au script (≈ 15 car./s + 0,6 s), puis = durée voix + marges |
| `takes` | `ShotTakes { voice, keyframe, video, lipsync: Vec<Take> }` | historique complet |
| `active` | `ActiveTakes { voice, keyframe, video, lipsync: Option<TakeId> }` | |
| `stale` | `StaleFlags { voice, keyframe, video, lipsync: bool }` | |
| `trim` | `{ inS: f32, outS: Option<f32> }` | défaut 0 / none |
| `sfx` | Vec<SfxCue> | `{ id, asset: MediaRef, atS: f32, volumeDb: f32 }` |

`Line { speaker: CharacterId, text: String (1–400 car.), emotion: String, offScreen: bool }`.
Contrainte : durée finale du plan > min(`limits.maxDurationS` du modèle vidéo, du modèle lip-sync — 10 s avec le lip-sync par défaut) → avertissement
`LineTooLong` + découpe proposée (FR-012).

Durée finale d'un plan = `leadIn (0,25 s) + durée voix + tail (0,35 s)`, arrondie à la durée
autorisée supérieure du modèle vidéo ; plans sans réplique : `plannedDurationS` (défaut 3 s).

### Take

| Champ | Type | Notes |
|-------|------|-------|
| `id` | TakeId | |
| `kind` | `Voice \| Keyframe \| Video \| LipSync \| Music \| Sfx` | |
| `file` | AssetPath | relatif au dossier de l'épisode |
| `origin` | `Generated { jobId } \| Imported \| CacheHit { fromFingerprint }` | `Imported` possible pour `Keyframe` (PNG/JPG/WebP) et `Video` (MP4/MOV/WebM, ≤ 500 Mo) : coût 0, devient active ; un clip importé rend le job `Video` du plan inutile |
| `model` | Option<ModelRef> | absent si importé |
| `promptOverride` | Option<String> | consigne modifiée par l'utilisateur |
| `fingerprint` | Option<Fingerprint> | |
| `cost` | `{ estimated: UsdMicros, actual: Option<UsdMicros> }` | 0 pour import/cache |
| `media` | `MediaMeta { durationS?, width?, height?, wordTimings?: Vec<WordTiming> }` | via ffprobe / fournisseur |
| `createdAt` | DateTime | |

`WordTiming { word: String, startS: f32, endS: f32 }` (issu de l'alignement par caractère du
service de voix, regroupé en mots).

### EditDecisions

| Champ | Type | Défaut |
|-------|------|--------|
| `music` | Option<`MusicTrack { media: MediaRef, volumeDb: f32, ducking: bool, startOffsetS: f32 }`> | none ; `ducking = true`, `volumeDb = -14` |
| `voiceVolumeDb` | f32 | 0 |
| `sfxVolumeDb` | f32 | -6 |
| `subtitles` | `SubtitleSettings { enabled: bool, preset: SubtitlePreset, maxWordsPerChunk: u8, overrides: Map<ShotId, String> }` | activés, `TikTokBold`, 3 mots |
| `loudnessTargetLufs` | f32 | -14 |
| `brandingEnabled` | `{ logo: bool, intro: bool, endCard: bool }` | `true/true` si la série a un habillage |
| `cover` | `{ shotId: Option<ShotId>, title: Option<String ≤ 60> }` | none = premier plan + titre de l'épisode |

À la création d'un épisode, `music` reçoit la musique de série utilisée le moins récemment
(`Series.backgroundMusic`), sans génération payante.

`MediaRef = Take(TakeId) | Asset(AssetPath)` — décision d'implémentation (2026-11-25) : les
musiques et bruitages **générés** sont écrits dans `media/` (épisode) ou `music/` (série) et
référencés par `Asset` ; leur provenance et leur coût sont tracés par le job et le ledger.
`Take` reste réservé aux prises liées à un plan ; un média importé (musique, bruitage) exige la case
« j'ai les droits » cochée à l'import (`rightsConfirmed: true`).

## 6. Persistance SQLite (`toon.db`)

### jobs

| Colonne | Type | Notes |
|---------|------|-------|
| `id` | TEXT PK | JobId |
| `episode_id`, `series_id` | TEXT | |
| `shot_id` | TEXT NULL | null pour script/musique |
| `capability`, `provider`, `model` | TEXT | |
| `fingerprint` | TEXT | index |
| `request_json` | TEXT | requête générique **sans secret** |
| `state` | TEXT | `queued \| submitting \| submitted \| running \| downloading \| succeeded \| failed \| cancelled \| needs_attention` |
| `attempts` | INT | |
| `remote_json` | TEXT NULL | identifiants chez le fournisseur (request_id, urls de statut/résultat) |
| `estimated_micros` | INT | |
| `actual_micros` | INT NULL | |
| `error_kind`, `error_message` | TEXT NULL | `ProviderErrorKind`, message lisible (secrets masqués) |
| `result_take_id` | TEXT NULL | |
| `created_at`, `updated_at` | TEXT ISO-8601 | |

Transitions :

```text
queued → submitting → submitted → running → downloading → succeeded
   │          │            │          │            └──▶ failed (téléchargement, disque)
   │          │            └──────────┴──▶ failed (erreur définitive) / cancelled
   │          └──▶ needs_attention   (délai dépassé APRÈS envoi : facturation incertaine)
   └──▶ cancelled
transitoire (réseau AVANT envoi, 429, 5xx) : retour à queued, attempts+1, délai 2^n s (max 4 essais)
```

Reprise au démarrage : `submitted/running` avec `remote_json` → reprise du **polling** (jamais de
nouvel envoi) ; `downloading` → re-téléchargement ; `submitting` → `needs_attention` ;
`queued` → relancé normalement.

### ledger

`id, job_id, episode_id, series_id, capability, provider, model, estimated_micros,
actual_micros NULL, created_at` — une ligne par génération facturable réussie ou facturée.

### cache

`fingerprint PK, capability, file_path (relatif au workspace), media_json, created_at` — une
requête dont l'empreinte existe déjà réutilise le fichier (copie dans l'épisode) : `origin =
CacheHit`, coût 0.

### Empreinte (Fingerprint)

BLAKE3 du JSON canonique (clés triées, sans espaces) de :
`{ provider, model, capability, params (après fusion defaults + paramMap), inputs: [BLAKE3 du
contenu de chaque fichier d'entrée], text/prompt }`. Les chemins de fichiers n'entrent jamais
dans l'empreinte (seulement leur contenu).

## 7. Budget

- `spent(ep)` = Σ ledger(ep) (`actual` sinon `estimated`).
- `reserved(ep)` = Σ estimated des jobs de l'épisode dans `queued..downloading` **et**
  `needs_attention` (un appel ambigu a peut-être été facturé : on le compte tant qu'il n'est pas
  résolu — décision 2026-11-26, principe III), **sauf** les jobs déjà inscrits au ledger (facturés,
  encore en `downloading` pendant leur traitement de fin) : ils sont comptés une seule fois.
- Avant chaque mise en file : si `spent + reserved + estimate > budgetCap` → erreur
  `BudgetExceeded { cap, spent, reserved, estimate }` ; seule une action explicite
  `raise_budget(ep, newCap)` débloque (FR-022). Le contrôle est fait dans `tc-engine`, jamais
  seulement dans l'interface.

## 8. Erreurs fournisseur (`ProviderErrorKind`)

`InvalidKey · NoCredit · RateLimited { retryAfterS } · Transient · Ambiguous ·
ContentRejected { message } · InvalidRequest { message } · ModelUnavailable · Download · Unknown`

Politique : `Transient`, `RateLimited` → relance ; `Ambiguous` → `needs_attention` ;
autres → `failed` avec message affiché.
