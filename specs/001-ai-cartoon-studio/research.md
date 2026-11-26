# Research — décisions et faits vérifiés (2026-11-25)

Format : Décision / Raison / Alternatives. Les faits d'API ont été vérifiés dans les docs et
spécifications OpenAPI officielles le 2026-11-25 (aucun appel payant). Les points
**NON VÉRIFIÉS** sont listés et traités de façon défensive.

## R1. Pile technique Rust / Tauri / frontend

Versions vérifiées sur crates.io / npm le 2026-11-25 (sondes compilées avec rustc 1.93,
WebKitGTK 2.52.6, ffmpeg 6.1.1). Toutes MIT et/ou Apache-2.0 sauf mention.

| Crate | Version | Notes |
|-------|---------|-------|
| tauri / tauri-build | 2.12.7 / 2.7.6 | feature `protocol-asset` ; MSRV 1.90 |
| tauri-plugin-dialog / tauri-plugin-opener | 2.8.4 / 2.7.3 | seuls plugins utilisés (pas de plugin-log : on utilise tracing ; pas de plugin-store : SQLite) |
| tauri-specta / specta / specta-typescript | `=2.0.0-rc.29` / `=2.0.0-rc.28` (feature derive) / `=0.0.15` | versions **épinglées** ; commandes avec `#[tauri::command]` + `#[specta::specta]` ; export en debug vers `../src/bindings.ts` ; **panique sur i64/u64/usize** → champs DTO en i32/u32/f64 ou `#[specta(type = specta_typescript::Number)]` (cas de `UsdMicros`) |
| tokio | 1.54.1 | rt-multi-thread, macros, process, fs, time, sync |
| reqwest | 0.13.5 | `default-features=false, features=["rustls","json","multipart","stream","http2"]` (la feature `rustls-tls` n'existe plus) |
| serde / serde_json | 1.0.229 / 1.0.154 | |
| thiserror / anyhow | 2.0.21 / 1.0.105 | anyhow seulement dans le CLI |
| tracing / tracing-subscriber | 0.1.44 / 0.3.23 | |
| uuid | 1.29.3 | v7, serde |
| blake3 | 1.8.7 | CC0/Apache-2.0 |
| rusqlite | 0.43.0 | `bundled` (SQLite 3.54.1), WAL, une connexion d'écriture via `spawn_blocking` ; **sqlx rejeté** (exige rustc 1.94) |
| keyring | **4.2** | features par défaut (API v1 : `Entry::new`, `set_password`, `get_password`, `delete_credential`) ; Secret Service en pur Rust (zbus), aucune dépendance dbus à la compilation ; **ne pas activer `cli`** ; sans session D-Bus → `Err(NoDefaultStore)` → `MemoryStore` en test/CI ; appels via `spawn_blocking` ; gnome-keyring requis à l'exécution sous Mint |
| secrecy | dernière 0.10.x | `SecretString` |
| schemars | 1.2.3 | JSON Schema 2020-12 ; post-traitement nécessaire pour le mode strict (toutes les propriétés dans `required`, `Option` → `type: [.., "null"]`, retirer `format`) |
| wiremock | 0.6.5 | vérifié avec reqwest 0.13 |
| assert_cmd / insta / tempfile / clap | 2.2.2 / 1.49.0 / 3.27.0 / 4.6.10 | |
| axum / tower-http | 0.8.9 / 0.7.1 | serveur média local (voir R8) |
| directories | dernière 6.x | dossiers OS |
| async-trait | dernière 0.1.x | traits d'adaptateurs en `dyn` |

Frontend (Node 22.20 installé) :

| Paquet | Version | Notes |
|--------|---------|-------|
| react / react-dom | 19.3.1 | |
| vite / @vitejs/plugin-react | 8.3.8 / 6.3.0 | |
| typescript | **~6.0.3** | TS 7 non retenu (incompatibilités outillage) |
| @tauri-apps/cli / @tauri-apps/api | 2.12.6 / 2.12.5 | même mineure que le crate tauri |
| @tauri-apps/plugin-dialog / plugin-opener | 2.8.4 / 2.7.3 | |
| react-router | **7.18.7** | la 8.x exige Node ≥ 22.22 |
| @tanstack/react-query / zustand | 5.108.4 / 5.1.0 | |
| tailwindcss / @tailwindcss/vite | 4.3.5 | shadcn CLI 4.23.1 (`pnpm dlx shadcn@latest init`), radix-ui 1.8.1, lucide-react 1.80.0 (ISC) |
| @dnd-kit/core, @dnd-kit/sortable | dernières | réordonnancement des plans |
| i18next / react-i18next | 27.2.9 / 18.0.3 | |
| vitest / jsdom / @testing-library/react / jest-dom / user-event | 5.1.2 / 31.0.1 / 16.3.3 / 8.0.0 / 14.6.13 | |
| @biomejs/biome | 2.6.9 | **lint + format** (au lieu d'ESLint) |

- **Dépendances système Linux** : `libwebkit2gtk-4.1-dev build-essential pkg-config` suffisent à
  compiler (libxdo non requis : muda sans features par défaut). La liste complète de la doc Tauri
  reste installée.
- **Webview Linux** : en cas de fenêtre blanche ou d'« Error 71 », essayer
  `__NV_DISABLE_EXPLICIT_SYNC=1` puis `WEBKIT_DISABLE_DMABUF_RENDERER=1` (uniquement si nécessaire).
- **Police des sous-titres et de la couverture** : embarquer une police libre style cartoon
  (« Luckiest Guy », Apache-2.0, google/fonts) + une police lisible de repli (« Montserrat »
  ExtraBold/Black, OFL) dans `app/src-tauri/resources/fonts/` avec leurs licences.
- **Alternatives rejetées** : sqlx (MSRV), ESLint + TS 7 (incompatibles), ts-rs (pas de
  wrappers de commandes), plugin-store/plugin-log (redondants).

## R2. OpenRouter (texte → script)

- **Décision** : `POST /api/v1/chat/completions` avec `response_format` `json_schema` strict +
  `provider.require_parameters: true` ; schéma = [contracts/script.schema.json](./contracts/script.schema.json)
  avec enums remplis à l'exécution (ids du cast et des décors).
- **Coût réel** : `usage.cost` (USD) présent dans chaque réponse (l'option `usage.include` est
  obsolète). Tarifs du catalogue = estimations seulement (les prix publics varient selon le filtre
  de requête).
- **Vérification de clé** : `GET /api/v1/key` (gratuit). `/credits` exige une clé de gestion :
  non utilisé.
- **Erreurs** : `{error:{code,message,metadata}}` ; erreurs possibles en HTTP 200
  (`choices[0].error`, `finish_reason:"error"`) ; modèle de raisonnement pouvant épuiser
  `max_tokens` → `reasoning.effort:"none"` quand le modèle l'accepte, `max_tokens` = 8000.
- **Modèle par défaut** : `anthropic/claude-sonnet-5` (2 $/10 $ par M tokens, raisonnement
  optionnel) ; alternatives : `mistralai/mistral-large-4-0`, `anthropic/claude-haiku-5.5`.
  Coût d'un script ≈ 0,05 $.
- **Constat du 2026-11-26** : avec `require_parameters: true`, tout paramètre non pris en charge
  par **toutes** les routes d'un modèle donne un 404 « No endpoints found that can handle the
  requested parameters ». Les modèles Claude 5 (`claude-sonnet-5`, `claude-haiku-5.5`) n'acceptent
  plus `temperature` sur OpenRouter : retirée de leurs `defaults`. Vérification gratuite :
  `GET https://openrouter.ai/api/v1/models/<id>/endpoints` → `supported_parameters` par route.
  Ajout de `deepseek/deepseek-v4.1-flash-1017` (0,30 $/1,20 $ par M tokens, toutes les options).
  Mistral Large 4 a répondu 403 « Provider returned error » (cause non élucidée : le message brut
  du fournisseur, `error.metadata.raw`, n'est pas encore remonté par l'adaptateur).
- **Alternatives rejetées** : appels directs Anthropic/OpenAI (une clé par labo, contraire à la
  simplicité BYOK v1).
- Sources : openrouter.ai/docs (structured-outputs, usage-accounting, errors-and-debugging,
  api_reference/limits), openapi.yaml.

## R3. ElevenLabs (voix, musique, bruitages)

- **Décision voix** : `POST /v1/text-to-speech/{voice_id}/with-timestamps` →
  `audio_base64` + `alignment` par caractère → mots pour les sous-titres. Modèle par défaut
  `eleven_multilingual_v2` (français, horodatage garanti, 0,08 $/1000 car.). `eleven_v3`/`eleven_v4`
  proposés mais **compatibilité horodatage NON VÉRIFIÉE** → si `alignment` est nul, sous-titres
  répartis uniformément sur la durée (dégradation contrôlée).
- **Liste des voix** : `GET /v2/voices` (paginé par `next_page_token`) ; `/v1/voices` obsolète.
- **Vérification de clé** : `GET /v1/user/subscription` (quota caractères).
- **Musique** : `POST /v1/music` `music_v2_5`, `force_instrumental:true` (0,15 $/min ; plan
  Starter+ requis pour usage commercial sans attribution — rappel affiché). Réponse binaire.
- **Bruitages** : `POST /v1/sound-generation` `eleven_text_to_sound_v3` (0,002 $/s). Réponse
  binaire. (`eleven_text_to_sound_v2` retiré le 2027-03-01, `music_v1` le 2027-01-31 : ne pas
  utiliser.)
- **Erreurs** : `detail` objet `{type,code,message,status?}` **ou** tableau (422) ; quota épuisé
  = 402 `insufficient_credits` **ou** ancien 401 `status:"quota_exceeded"` → les deux gérés.
- **Licence** : plan gratuit = pas d'usage commercial ; tous les plans payants l'autorisent.
- **NON VÉRIFIÉ** : en-tête `character-cost` sur la réponse JSON horodatée (sinon coût du
  catalogue) ; balises audio `[rire]` dans l'alignement (les retirer avant regroupement en mots).

## R4. fal.ai (image, vidéo, lip-sync, musique, bruitages)

- **File d'attente** : `POST https://queue.fal.run/{endpoint_id}` → `{request_id, status_url,
  response_url, cancel_url}` ; on **réutilise ces URLs telles quelles** (la forme des URLs pour
  les ids à 3 segments n'est pas garantie). Statut 202 en cours / 200 `COMPLETED` (un échec est
  aussi `COMPLETED` avec `error`). Résultat à récupérer **immédiatement** (rétention annoncée
  1 h, voire 6 min) ; médias CDN publics ≥ 7 jours → téléchargement immédiat (FR-028).
- **Téléversement des références** : `POST https://rest.fal.ai/storage/upload/initiate?storage_type=fal-cdn-v3`
  puis `PUT upload_url` (flux du SDK officiel, non documenté ailleurs — **NON VÉRIFIÉ** : absence
  d'auth sur le PUT). Cache des URLs par BLAKE3 (6 jours).
- **Vérification de clé** : `GET https://api.fal.ai/v1/models/pricing?endpoint_id=…` (gratuit).
  Coût réel par requête : nécessite une clé « billing » → **non utilisé** ; coût = catalogue
  (fal ne facture pas les erreurs ≥ 500).
- **Modèles retenus par défaut** (budget d'un épisode de 75 s ≈ 16–20 $ < plafond 25 $) :
  - Image clé : `fal-ai/nano-banana-pro/edit` (0,15 $/image, 14 références, `aspect_ratio:"9:16"`).
  - Vidéo : `kling/v4/image-to-video` en 720p (0,157 $/s, durée entière 3–30 s ; **aucune option
    audio** → piste retirée au montage ; pas d'`aspect_ratio` → suit l'image clé 9:16).
  - Lip-sync : `fal-ai/kling-video/lipsync/audio-to-video` (0,014 $/s, facturé ≥ 5 s, vidéo
    2–10 s) → **durée maximale d'un plan avec réplique = 10 s**.
  - Alternatives au catalogue : Wan 3.0 (0,10 $/s en 720p, `audio:false`, `aspect_ratio:"9:16"`),
    Seedance 2.5 (0,473 $/s en 720p, trop cher par défaut), Kling 4.0 Flash, Kling 3.0 Pro,
    Seedream 5.5 Edit (0,03 $ + 0,012 $/réf.), Sync Lipsync 2 Pro (5 $/min), LatentSync.
- **Sortie 1080×1920** : vidéos 720p mises à l'échelle (lanczos) au rendu ; la 1080p reste un
  réglage par épisode (+50 % sur la vidéo).
- **Concurrence** : par compte, 2 au départ (les requêtes en trop attendent dans la file, jamais
  rejetées) → `maxConcurrentJobsPerProvider = 3` côté client suffit.
- **Erreurs** : 401 `{detail}` ; 403 = compte verrouillé/plafond/permission (aucun 402
  documenté) ; 422 `content_policy_violation` (non relançable) ; ≥ 500 et `X-Fal-Needs-Retry: 1`
  relançables.
- Sources : fal.ai/docs (queue, request-errors, media-expiration, platform-apis/v1),
  fal.ai/models/<id>/llms.txt, fal-js `storage.ts`.

## R5. Montage ffmpeg, sous-titres, zone sûre TikTok

Recettes vérifiées sur ffmpeg 6.1.1 local.

- **Normaliser un segment** :
  `-an -vf "scale=1080:1920:force_original_aspect_ratio=increase,crop=1080:1920,setsar=1,fps=30,format=yuv420p" -c:v libx264 -crf 18 -r 30`
  (aperçu : 540×960, `-preset ultrafast -crf 28`).
- **Prolonger un clip trop court** : `tpad=stop_mode=clone:stop_duration=N,trim=duration=T,setpts=PTS-STARTPTS`.
- **Découpe + concaténation** : `[0:v]trim=start=a:end=b,setpts=PTS-STARTPTS[v0];…;[v0][v1]…concat=n=K:v=1:a=0[v]`
  sur segments déjà normalisés.
- **Mixage** (voix en clé de ducking, musique, bruitages) :
  ```
  [voix]aresample=48000,aformat=channel_layouts=stereo,apad=whole_dur=D,asplit[vm][vs];
  [musique]aresample=48000,aformat=channel_layouts=stereo,volume=V,atrim=0:D,asetpts=PTS-STARTPTS[m];
  [m][vs]sidechaincompress=threshold=.05:ratio=8:attack=20:release=400[md];
  [sfx_i]…,adelay=MS:all=1[xi];
  [vm][md][x1]…amix=inputs=N:normalize=0:duration=longest:dropout_transition=0,alimiter=limit=.95[mix]
  ```
  La piste voix est construite en plaçant chaque réplique (`adelay` en ms) ; un `asplit` par
  instance de bruitage ; les segments d'habillage coupent la musique (`volume=0:enable='between(t,a,b)'`).
- **Loudness** : deux passes `loudnorm=I=-14:TP=-1.5:LRA=11:print_format=json` (JSON sur stderr,
  dernier bloc `{…}`) puis `measured_*` + `linear=true` + `aresample=48000` ; contrôle `ebur128`.
- **Sous-titres karaoké ASS** : `PlayResX: 1080`, `PlayResY: 1920`, `ScaledBorderAndShadow: yes`,
  `{\kNN}` en centisecondes (PrimaryColour = mot prononcé, SecondaryColour = à venir) ; incrustation
  `-vf "ass=subs.ass:fontsdir=fonts"` en lançant ffmpeg **avec le dossier de rendu comme cwd et des
  chemins relatifs** (évite l'échappement des chemins dans le filtergraph).
- **Mux final** : `-map 0:v -map 1:a -c:v copy -c:a aac -b:a 192k -ar 48000 -ac 2 -shortest -movflags +faststart`.
- **ffprobe** : `-v error -print_format json -show_format -show_streams` (valeurs en chaînes).
- **Zone sûre TikTok** (mesures tierces, pas de chiffres officiels) : boîte de texte dans
  x 120–900, y 240–1260 → ASS `Alignment=2, MarginL=120, MarginR=180, MarginV=660`. Logo : coin
  haut-gauche à (120, 240) maximum. Couverture : titre dans la même boîte.
- **Licence ffmpeg** : le ffmpeg d'Ubuntu est une build GPL ; l'appeler en processus séparé
  (arguments + lecture de stdout/JSON) est l'usage « programmes séparés ». Le redistribuer plus tard
  imposera ses obligations GPL (sidecar séparé) ou une build LGPL (sans libx264 → encodeur
  matériel ou libopenh264). Pour garder l'option LGPL : **n'utiliser aucun filtre GPL-only**
  (`eq`, `boxblur`, `hqdn3d`, `cropdetect`, `delogo`, `colormatrix`, `mpdecimate` ; utiliser
  `gblur` pour le flou de fond du carton). Décision de distribution reportée à la phase de vente.

## R7. Création et clonage de voix (ElevenLabs) — vérifié le 2026-11-26

Décision (clarification 2026-11-25) : trois sources de voix. Sources : OpenAPI officiel
`https://elevenlabs.io/docs/openapi/api-reference-2.json`, pages `api-reference/text-to-voice/{design,create}`,
`api-reference/voices/ivc/create` et guide `eleven-creative/voices/voice-cloning/instant-voice-cloning`.
- **Aperçus (design)** : `POST /v1/text-to-voice/design?output_format=mp3_44100_128` (l'ancien
  `create-previews` est déprécié), JSON `{voice_description (20–1000 car., requis), text (100–1000 car.)
  | auto_generate_text: true, model_id?, loudness?, seed?, guidance_scale?, quality?, should_enhance?}`
  → `{previews:[{audio_base_64, generated_voice_id, media_type, duration_secs, language}], text}`
  (3 aperçus). `model_id` : `eleven_multilingual_ttv_v2` (défaut API) ou `eleven_ttv_v3` — non envoyé
  (aucun nom de modèle en dur). Facturé en crédits = caractères du texte d'aperçu (celui généré si
  `auto_generate_text`), une fois pour les 3. mp3 192 kbps exige le plan Creator : `output_format`
  est donc explicite.
- **Enregistrement** : `POST /v1/text-to-voice` `{voice_name, voice_description (20–1000 car.),
  generated_voice_id, labels?}` → voix (`voice_id`, …) ; occupe un emplacement (Free 3, Starter 10,
  Creator 30, Pro 160).
- **Clonage instantané** : `POST /v1/voices/add`, multipart `name`, `files` (champ répété, un par
  fichier), `remove_background_noise` (`true`/`false`), `description`, `labels` →
  `{voice_id, requires_verification, library_voice_match?}`. **Aucune limite de taille, de nombre ni de
  format n'est documentée** ; le guide conseille 1–2 min d'audio propre (> 3 min inutile), ≥ 5 s par
  fichier et ≥ 10 s au total, MP3 ≥ 128 kbps. L'adaptateur plafonne localement à 50 Mo (mémoire),
  n'accepte que `audio/*` ; `requires_verification: true` → erreur `voice_requires_verification`.
- **Erreurs** : seuls 409 (« a generation for this preview is already in progress, retry » →
  `Transient`) et 422 sont documentés. **Le plan requis et l'erreur « fonction absente du plan » ne
  sont pas documentés** ; forme rapportée par des tiers (réponses réelles) : 402
  `{detail:{type:"payment_required", code:"paid_plan_required", message, status}}` (le tableau générique
  en ferait un `NoCredit`). Reconnus : ce code, `can_not_use_instant_voice_cloning`, `only_for_*`, et un
  repli sur le texte (« upgrade », « your plan »…) → `InvalidRequest` + `provider_code =
  "plan_insufficient"` (traduit par l'interface). Les codes de crédit (`quota_exceeded`,
  `insufficient_credits`) restent `NoCredit`. Le clonage instantané n'est pas dans le plan Free (non
  officiel) ; `GET /v1/user/subscription` expose `can_use_instant_voice_cloning` (documenté) pour
  griser l'action avant tout appel.
Le consentement au clonage est enregistré localement (data-model.md `VoiceAssignment.consent`).

## R9. Service de voix local « voix » (Voxtral, Ming) — lu le 2026-11-26

- **Source** : `GET http://127.0.0.1:8767/llms.txt` et `GET /voix` (service du créateur, local,
  carte graphique ; commande `voix`, API lancée par `voix api on`, arrêtée par `voix api off`).
- **Points d'accès** : `GET /etat` (moteurs chargés, mémoire GPU), `GET /voix` (catalogue à jour),
  `POST /synthese` (un texte → un fichier), `POST /clips` (un clip par segment + manifest).
- **Moteurs** : Voxtral 4B (20 voix fixes `fr_female`, `fr_male`, `casual_male`…, voix stable d'une
  requête à l'autre, taux natif 24 kHz) ; Ming 3.0 0.5B (style enregistré `claude`, `conteuse`… ou
  `description` libre, langues fr/en/de/es/zh/ja/ko, 44,1 kHz ; la voix peut varier légèrement :
  garder la même description par personnage ; balises d'expression `[Laughter]`, `[Sigh]`…).
- **Contraintes** : une synthèse à la fois, un seul moteur chargé (changer de moteur coûte quelques
  secondes : regrouper par moteur) ; premier appel lent (chargement) ; requêtes avec en-tête
  `Origin` refusées (le cœur Rust n'en envoie pas) ; `vitesse` 0,5–2 ; sortie WAV 48 kHz mono par
  défaut ; texte nettoyé (nombres en lettres, tirets retirés) sauf `brut: true`.
- **Licences** : Voxtral **CC BY-NC 4.0 (non commercial)** ; Ming **MIT**. Décision (FR-041) : les
  deux sont proposés, Voxtral étiqueté et confirmé à l'export.
- **Erreurs** : `{"erreur"}` 400 (paramètre), 403 (navigateur/autre hôte), 415 (Content-Type),
  500 (moteur ou ffmpeg : réessayer une fois).

## R8. Lecture vidéo dans l'interface

- **Constat vérifié** : sur WebKitGTK 2.52.6, `<video src="asset://…">` échoue
  (MEDIA_ERR_SRC_NOT_SUPPORTED) alors que `fetch` sur le protocole d'assets fonctionne et que la
  même vidéo se lit via `http://127.0.0.1:PORT` avec prise en charge des requêtes `Range`.
- **Décision** : petit serveur HTTP local dans le shell Tauri (axum + tower-http `ServeDir`),
  lié à `127.0.0.1:0`, chemin préfixé par un jeton aléatoire par session, en lecture seule et
  limité au workspace ; CSP `media-src http://127.0.0.1:*` ; l'interface obtient l'URL par une
  commande `media_url(path)`. Les images passent par le même serveur (comportement homogène).
- **Alternative rejetée** : URLs `blob:` (copie complète du fichier en mémoire pour chaque lecture).

## R6. Décisions produit dérivées

| Décision | Raison | Alternatives rejetées |
|----------|--------|-----------------------|
| Voix **avant** images clés | la durée de chaque plan dépend de sa réplique | durée estimée (imprécise, plans à refaire) |
| Une réplique par plan, plan ≤ 10 s | limite du lip-sync par défaut + rythme TikTok | plans longs multi-locuteurs (lip-sync ambigu) |
| Vidéo demandée muette / son retiré | son 100 % maîtrisé (clarification 2026-11-25) | son natif (voix parasites) |
| Jingle d'ouverture **après** le plan d'accroche | rétention TikTok (2–3 premières secondes) | générique en tête |
| Plafond par défaut 25 $ | estimation 16–20 $ par épisode de 75 s avec les modèles par défaut | 10 $ (bloque dès la 1re régénération vidéo) |
| Polling (pas de webhooks fal) | application de bureau sans URL publique | tunnel/serveur relais |
| SQLite pour jobs/ledger/cache | atomicité, reprise après plantage, requêtes simples | fichiers JSON (pas transactionnels) |
| Argent en micro-dollars entiers | aucun arrondi flottant sur des sommes | f64 |
