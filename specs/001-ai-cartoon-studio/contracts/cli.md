# Contrat CLI — `toon` (crate `tc-cli`)

Le cœur est pilotable sans interface (constitution V, FR-039). Sortie lisible par défaut,
`--json` pour une sortie machine. Codes de sortie : `0` succès, `1` erreur d'usage, `2` erreur
métier (validation, budget, étape verrouillée), `3` erreur fournisseur, `4` ffmpeg absent/échec.

```text
toon [--workspace <DIR>] [--json] <COMMANDE>

toon doctor
    Vérifie ffmpeg/ffprobe (version ≥ 6, filtre `ass` présent), le trousseau, le workspace.
    Les services du catalogue sont listés « connected » / « not connected » selon leur clé ; le
    service local `voix` (aucune clé) est listé « local service (no key) » et n'est jamais lu dans
    le trousseau ni appelé (JSON : `{ provider, needsKey, connected }`, `connected: null`).

toon catalog check [<FICHIER>]
    Valide un fichier de catalogue (défaut : catalogue embarqué + surcharge du workspace) ;
    liste les entrées ignorées et pourquoi.

toon catalog list [--capability <CAP>]
    Liste les modèles et leurs tarifs.

toon estimate <SERIES_ID> <EPISODE_ID>
    Affiche l'estimation de coût de l'épisode par étape.

toon render <SERIES_ID> <EPISODE_ID> [--preview] [--out <FICHIER>]
    Monte et encode l'épisode à partir des prises actives existantes. N'appelle AUCUN service.
    Échoue (code 2) si un plan n'a pas de vidéo finale active.

toon ledger <EPISODE_ID>
    Affiche les dépenses de l'épisode.

toon run <SERIES_ID> <EPISODE_ID> --until <script|storyboard|video> [--yes]
    Fait avancer le pipeline jusqu'à l'étape donnée en respectant budget et pauses. Sans `--yes`,
    s'arrête aux validations (comportement identique à l'interface). Utilisé par les tests de
    bout en bout contre de faux serveurs (variables `TOON_<PROVIDER>_BASE_URL`).
```

Variables d'environnement (tests et développement uniquement) :

| Variable | Effet |
|----------|-------|
| `TOON_FAL_BASE_URL`, `TOON_OPENROUTER_BASE_URL`, `TOON_ELEVENLABS_BASE_URL` | redirige un adaptateur vers un faux serveur |
| `TOON_SECRET_STORE=memory` | trousseau en mémoire (CI sans Secret Service) ; clés lues depuis `TOON_TEST_KEY_<PROVIDER>` |
| `TOON_LIVE_TESTS=1` | active les tests réels (payants) marqués `#[ignore]` — jamais en CI |
| `TOON_JOB_POLL_MS` | intervalle de suivi des travaux (tests : 20 ms) — ajouté en implémentation |
| `TOON_FONTS_DIR` | dossier des polices cartoon pour les sous-titres et la couverture — ajouté en implémentation |
