# Contrat — adaptateurs de fournisseurs (`tc-providers`)

Faits d'API vérifiés le 2026-11-25 : voir [research.md](../research.md) §R2–R4 (sources).
Tout adaptateur est testé **uniquement** contre wiremock avec les fixtures de
`crates/tc-providers/tests/fixtures/<provider>/` (constitution IV).

## 1. Interface Rust

```rust
// Requêtes génériques — indépendantes du fournisseur (constitution I)
pub enum GenRequest {
    Text(TextRequest),       // script (sortie JSON stricte)
    Image(ImageRequest),     // image clé avec références
    Video(VideoRequest),     // image → clip muet
    Voice(VoiceRequest),     // TTS horodaté
    LipSync(LipSyncRequest), // clip + voix → clip synchronisé
    Music(MusicRequest),
    Sfx(SfxRequest),
}
pub struct LocalFile { pub path: PathBuf, pub blake3: String, pub mime: String }
pub struct TextRequest  { pub system: String, pub user: String, pub schema_name: String,
                          pub json_schema: serde_json::Value, pub max_output_tokens: u32 }
pub struct ImageRequest { pub prompt: String, pub references: Vec<LocalFile>,
                          pub aspect_ratio: String /* "9:16" */, pub seed: Option<u64> }
pub struct VideoRequest { pub start_image: LocalFile, pub prompt: String,
                          pub duration_s: f32, pub resolution: Option<String> }
pub struct VoiceRequest { pub voice_id: String, pub text: String,
                          pub settings: VoiceSettings, pub language: LanguageTag }
pub struct LipSyncRequest { pub video: LocalFile, pub audio: LocalFile }
pub struct MusicRequest { pub prompt: String, pub duration_s: f32, pub instrumental: bool }
pub struct SfxRequest   { pub prompt: String, pub duration_s: f32 }

pub enum MediaPayload { Url(String), Bytes { bytes: Vec<u8>, mime: String } }
pub struct GenOutput {
    pub json: Option<serde_json::Value>,          // Text
    pub media: Vec<MediaPayload>,                 // tout le reste
    pub word_timings: Option<Vec<WordTiming>>,    // Voice
    pub reported_cost: Option<UsdMicros>,         // coût réel si le fournisseur le donne
    pub raw_usage: Option<serde_json::Value>,
}
pub enum Submission { Completed(GenOutput), Queued(RemoteHandle) }
pub struct RemoteHandle { pub request_id: String, pub status_url: String,
                          pub response_url: String, pub cancel_url: Option<String> }
pub enum PollOutcome { Pending { queue_position: Option<u32> }, Completed(GenOutput),
                       Failed(ProviderError) }

pub struct CallCtx<'a> { pub key: &'a SecretString, pub http: &'a HttpClient,
                         pub uploads: &'a dyn UploadCache }

#[async_trait]
pub trait ProviderAdapter: Send + Sync {
    fn id(&self) -> ProviderId;
    fn capabilities(&self) -> &'static [Capability];
    async fn verify_key(&self, key: &SecretString, http: &HttpClient)
        -> Result<AccountStatus, ProviderError>;
    async fn submit(&self, ctx: &CallCtx<'_>, model: &ModelSpec, req: &GenRequest)
        -> Result<Submission, ProviderError>;
    async fn poll(&self, ctx: &CallCtx<'_>, model: &ModelSpec, h: &RemoteHandle)
        -> Result<PollOutcome, ProviderError>;   // fournisseurs synchrones : unreachable
    async fn cancel(&self, ctx: &CallCtx<'_>, h: &RemoteHandle) -> Result<(), ProviderError>;
}
#[async_trait]
pub trait VoiceLibrary: Send + Sync {
    async fn list_voices(&self, key: &SecretString, http: &HttpClient, q: VoiceQuery)
        -> Result<VoicePage, ProviderError>;
}
pub struct AccountStatus { pub label: Option<String>, pub credit_usd: Option<UsdMicros>,
                           pub detail: Option<String> }
```

- `UploadCache` : `get(blake3) -> Option<String /*url*/>` / `put(blake3, url, expires_at)` —
  persistée dans la table SQLite `uploads` (validité 6 jours) pour ne pas re-téléverser.
- Les paramètres spécifiques au modèle viennent de `ModelSpec.defaults` fusionnés avec la requête
  via `ModelSpec.paramMap` (cf. `catalog.schema.json`). **Aucun nom de modèle en dur dans le code.**
- Chaque adaptateur lit son URL de base depuis la config (`TOON_<PROVIDER>_BASE_URL` en test).

## 2. Erreurs

```rust
pub enum ProviderErrorKind {
    InvalidKey, NoCredit, RateLimited { retry_after_s: Option<u64> }, Transient, Ambiguous,
    ContentRejected, InvalidRequest, ModelUnavailable, Download, Unknown,
}
pub struct ProviderError { pub kind: ProviderErrorKind, pub http_status: Option<u16>,
                           pub message: String /* secrets masqués */, pub provider_code: Option<String> }
```

Règle transverse : erreur réseau **avant** l'envoi complet du corps → `Transient` ; délai dépassé
**après** envoi d'une requête de génération → `Ambiguous` (jamais relancée automatiquement).
`verify_key` n'est jamais `Ambiguous` (gratuit).

## 3. OpenRouter (capacité `Text`)

| Élément | Valeur |
|---------|--------|
| Base | `https://openrouter.ai/api/v1` |
| Auth | `Authorization: Bearer <key>` ; en-têtes `HTTP-Referer: https://toon-creator.app`, `X-OpenRouter-Title: Toon Creator` |
| Vérification | `GET /key` → 200 `{data:{label, limit, limit_remaining, usage, is_free_tier,…}}` ; `credit_usd = limit_remaining` si non nul |
| Génération | `POST /chat/completions` `{model, messages:[{role:"system"},{role:"user"}], response_format:{type:"json_schema", json_schema:{name, strict:true, schema}}, provider:{require_parameters:true}, max_tokens, reasoning:{effort:"none"}?}` — `reasoning` seulement si le catalogue le précise |
| Sortie | `choices[0].message.content` (chaîne JSON → parse) ; `usage.cost` (USD, nombre) → `reported_cost` ; `id` conservé |
| Synchrone | `submit` → `Submission::Completed` |
| Pièges | erreur possible en HTTP 200 : vérifier `error`, `choices[0].error`, `finish_reason == "error"` → `Transient` ; contenu vide + `finish_reason == "length"` → `InvalidRequest` (« augmenter max_tokens ») ; JSON invalide → `InvalidRequest` |

Erreurs (`{error:{code, message, metadata?}}`, statut = `code`) : 401 → `InvalidKey` ; 402 →
`NoCredit`, sauf `metadata.limit_source == "openrouter_in_flight_budget"` → `RateLimited`
(`Retry-After`) ; 403 avec `metadata.reasons` (modération) → `ContentRejected` ; 400 →
`InvalidRequest` ; 408/502/503 → `Transient` ; 429 → `RateLimited`.

Fixtures : `key_ok.json`, `key_401.json`, `chat_script_ok.json`, `chat_200_error.json`,
`chat_length_empty.json`, `chat_402.json`, `chat_403_moderation.json`, `chat_429.json`.

## 4. ElevenLabs (capacités `Voice`, `Music`, `Sfx` + `VoiceLibrary`)

| Élément | Valeur |
|---------|--------|
| Base | `https://api.elevenlabs.io` |
| Auth | `xi-api-key: <key>` |
| Vérification | `GET /v1/user/subscription` → `{tier, character_count, character_limit, status,…}` ; `detail = "tier: X, n/N caractères"` |
| Voix (liste) | `GET /v2/voices?page_size=100&search=&next_page_token=` → `{voices:[{voice_id, name, labels{}, preview_url, verified_languages[]}], has_more, next_page_token}` (tous les champs sauf `voice_id` optionnels) |
| TTS horodaté | `POST /v1/text-to-speech/{voice_id}/with-timestamps?output_format=mp3_44100_128` corps `{text, model_id, voice_settings:{stability, similarity_boost, style, speed, use_speaker_boost:true}, language_code?}` (`language_code` omis pour `eleven_multilingual_v2`) |
| Sortie TTS | `{audio_base64, alignment:{characters[], character_start_times_seconds[], character_end_times_seconds[]} \| null, normalized_alignment}` → `MediaPayload::Bytes` (mp3) + `word_timings` (regrouper les caractères non-espaces en mots ; retirer les balises `[…]`) ; en-tête `character-cost` → coût si présent, sinon catalogue |
| Bruitage | `POST /v1/sound-generation?output_format=mp3_44100_128` `{text, duration_seconds (0.5–30), prompt_influence:0.3, model_id:"eleven_text_to_sound_v3"}` → **binaire** audio |
| Musique | `POST /v1/music` `{prompt, music_length_ms (3000–600000), force_instrumental:true, model_id:"music_v2_5"}` → **binaire** audio |
| Synchrone | toutes les générations → `Submission::Completed` |
| Création de voix | trait `VoiceDesigner` : `design_previews(description, sample_text) -> Vec<{generated_voice_id, audio}>` puis `save_designed(generated_voice_id, name, description) -> voice_id` — `POST /v1/text-to-voice/design` puis `POST /v1/text-to-voice` (vérifié le 2026-11-26, research.md §R7) |
| Clonage | trait `VoiceCloner` : `clone_voice(name, samples: Vec<LocalFile>, description) -> voice_id` — `POST /v1/voices/add` multipart (vérifié le 2026-11-26, research.md §R7) ; erreur de plan → `provider_code = "plan_insufficient"` |

Erreurs : forme `{detail:{type, code, message, status?}}` **ou** (422) `{detail:[{loc, msg, type}]}`
(désérialiser `detail` en enum non tagué). 401 + `invalid_api_key`/`missing_api_key` →
`InvalidKey` ; 401 avec `status == "quota_exceeded"` ou 402 `insufficient_credits` → `NoCredit` ;
403 → `InvalidKey` (permission manquante, message explicite) ; 404 `voice_not_found` →
`InvalidRequest` ; 400/422 → `InvalidRequest` ; 429 (`rate_limit_exceeded`,
`concurrent_limit_exceeded`, `system_busy`) → `RateLimited` ; 500/503 → `Transient`.

Fixtures : `subscription_ok.json`, `subscription_401.json`, `voices_page1.json`,
`voices_page2.json`, `tts_with_timestamps_ok.json` (audio_base64 = mp3 de 1 s généré par
testkit), `tts_402.json`, `tts_401_quota.json`, `tts_422.json`, `tts_429.json`, `sfx_ok.mp3`,
`music_ok.mp3`.

## 5. fal.ai (capacités `Image`, `Video`, `LipSync`, `Music`, `Sfx`)

| Élément | Valeur |
|---------|--------|
| Bases | file d'attente `https://queue.fal.run` ; plateforme `https://api.fal.ai/v1` ; stockage `https://rest.fal.ai` |
| Auth | `Authorization: Key <key>` (la clé a la forme `id:secret`) |
| Vérification | `GET {platform}/models/pricing?endpoint_id=<un endpoint du catalogue>` → 200 `{prices:[{endpoint_id, unit_price, unit, currency}],…}` ; 401 → `InvalidKey` (gratuit) |
| Téléversement | 1) `POST {storage}/storage/upload/initiate?storage_type=fal-cdn-v3` `{content_type, file_name}` → `{file_url, upload_url}` ; 2) `PUT upload_url` (octets bruts, `Content-Type`, **sans** Authorization) ; 3) utiliser `file_url`. Mis en cache par BLAKE3 (6 jours) |
| Soumission | `POST {queue}/{endpoint_id}` corps = paramètres du modèle → 200 `{request_id, status_url, response_url, cancel_url, queue_position?,…}` → `Submission::Queued` (URLs **réutilisées telles quelles**, jamais reconstruites) |
| Statut | `GET {status_url}?logs=0` → 202 `{status:"IN_QUEUE"\|"IN_PROGRESS", queue_position?}` → `Pending` ; 200 `{status:"COMPLETED", error?, error_type?}` → si `error` présent → `Failed`, sinon lire le résultat |
| Résultat | `GET {response_url}` → JSON du modèle ; médias `{url, content_type, file_name, file_size}` sous `images[]`, `video`, `audio` (selon `ModelSpec.outputPath`) → `MediaPayload::Url` ; **à récupérer immédiatement** (rétention courte) puis télécharger le média |
| Annulation | `PUT {cancel_url}` → 200/202 OK ; 400 `ALREADY_COMPLETED` → ignorer |
| Polling | toutes les 2 s les 30 premières secondes, puis toutes les 5 s ; délai max par job = `ModelSpec.limits.maxWaitS` (défaut 1200 s) → `needs_attention` |

Erreurs : 401 `{detail}` → `InvalidKey` ; 403 → `NoCredit` si le message évoque
« locked », « balance », « credit », « limit », sinon `InvalidKey` ; 422 avec
`type == "content_policy_violation"` → `ContentRejected`, `no_media_generated` →
`ContentRejected`, autre 422 → `InvalidRequest` ; 404 sur statut/résultat → `ModelUnavailable`
(résultat expiré) ; 413 → `InvalidRequest` ; 429 → `RateLimited` ; ≥ 500 ou en-tête
`X-Fal-Needs-Retry: 1` → `Transient` (non facturé chez fal).

Correspondance des paramètres : voir `paramMap` de chaque entrée du catalogue
(ex. Kling 4.0 : `start_image → start_image_url`, `durationS → duration` entier ; Seedance 2.5 :
`start_image → image_url`, `durationS → duration` chaîne ; Wan 3.0 : `audio:false`,
`aspect_ratio:"9:16"`).

Fixtures : `pricing_ok.json`, `pricing_401.json`, `upload_initiate_ok.json`, `submit_ok.json`,
`status_in_queue.json`, `status_in_progress.json`, `status_completed.json`,
`status_completed_error.json`, `result_image_ok.json`, `result_video_ok.json`,
`result_lipsync_ok.json`, `result_audio_ok.json`, `error_422_content_policy.json`,
`error_403_locked.json`, `error_401.json`, `cancel_ok.json`.

## 5bis. Service de voix local « voix » (capacité `Voice` + `VoiceLibrary`) — 2026-11-26

Service HTTP local du créateur (research.md §R9), **sans clé** (aucune entrée de trousseau ;
l'adaptateur n'envoie aucun en-tête d'autorisation), adresse `ProviderSettings.baseUrl` (défaut
`http://127.0.0.1:8767`). Coût 0 $ (catalogue `PerThousandChars` à 0). Une seule synthèse à la fois :
concurrence du service forcée à 1. Modèles du catalogue : `voxtral` (licence CC BY-NC 4.0,
`commercialUse: false`) et `ming` (MIT, `commercialUse: true`).

| Opération | Appel |
|-----------|-------|
| État (vérification) | `GET /etat` → 200 = connecté ; connexion refusée → `Unreachable` (message : lancer `voix api on`) |
| Voix (liste) | `GET /voix` → `moteurs.voxtral.parametres.voix[]` → voix `voxtral:<voix>` ; `moteurs.ming.parametres.style[]` → `ming:style:<style>` |
| TTS | `POST /synthese` JSON (`Content-Type: application/json`, **sans** `sortie` → la réponse est l'audio, durée dans l'en-tête `X-Duree`) : `{texte, moteur, format:"wav", vitesse: settings.speed}` + `voix` (Voxtral) ou `style` / `description` + `langue` (Ming, langue de la série) → `MediaPayload::Bytes` (wav), `word_timings: None` (sous-titres : mots répartis régulièrement, déjà géré), coût 0 |
| Voix décrite (Ming) | écoute = `POST /synthese` avec `description` (gratuite) ; enregistrement = `VoiceAssignment { voiceId: "ming:description", model: Some("ming"), origin: Designed{description} }` sans appel ; **à l'appel**, le moteur passe `voiceId = request_voice_id("ming:description", Some(description))` = `ming:description:<texte>` (choix de T078 : `VoiceRequest` inchangé) |

Erreurs (`{"erreur": "…"}`) : 400/403/404/405/409/413/415/422 → `InvalidRequest` (message du
service) ; 500/502/503/504 → `Transient` (une relance par la file) ; 429 → `RateLimited` ; 401/402 →
`Unknown` (jamais `InvalidKey`/`NoCredit` : pas de clé) ; connexion refusée / délai → `Transient` avec
l'indication `voix api on` (il n'existe pas de `ProviderErrorKind::Unreachable` ; l'état de connexion
devient `Unreachable`). Appels « gratuits » (`CallKind::Free`) : jamais d'état `Ambiguous`. Délai de
requête 180 s (chargement du moteur, changement de moteur). Un `voiceId` dont le moteur ne
correspond pas au modèle → `InvalidRequest` avant tout appel. Tests : faux serveur wiremock.

## 6. Téléchargement des médias (moteur)

`tc-engine` télécharge chaque `MediaPayload::Url` (sans en-tête d'authentification) vers
`<épisode>/takes/<shotId>/<kind>-<takeId>.<ext>.part`, vérifie la taille (> 0, ≤ 2 Go) et le
type réel, puis renomme. Échec → `Download` (relance ×3) ; le JSON de résultat est déjà persistant
dans `jobs.remote_json`, donc une relance de téléchargement ne repaie jamais.
