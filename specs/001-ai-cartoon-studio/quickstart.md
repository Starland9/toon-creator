# Quickstart — valider le studio de bout en bout

Guide de validation : comment prouver que chaque récit utilisateur fonctionne. Les détails des
formats sont dans [data-model.md](./data-model.md) et [contracts/](./contracts/).

## 0. Prérequis (Linux Mint 22 / Ubuntu 24.04)

```bash
sudo apt install libwebkit2gtk-4.1-dev libxdo-dev libssl-dev libayatana-appindicator3-dev \
  librsvg2-dev build-essential ffmpeg
. "$HOME/.cargo/env"            # rustc ≥ 1.93
corepack enable || true          # pnpm
cd app && pnpm install && cd ..
```

## 1. Vérifications automatiques (aucun appel payant)

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace                       # unitaires + wiremock + rendu ffmpeg réel
cargo deny check licenses                    # si cargo-deny est installé
cd app && pnpm typecheck && pnpm lint && pnpm test && cd ..
```

Attendu : tout passe ; aucun test ne contacte Internet (les adaptateurs pointent vers wiremock).

## 2. Environnement de test sans trousseau

```bash
export TOON_SECRET_STORE=memory
export TOON_TEST_KEY_FAL=test-fal-key TOON_TEST_KEY_OPENROUTER=test-or-key TOON_TEST_KEY_ELEVENLABS=test-el-key
```

## 3. Scénarios par récit

| Récit | Comment valider | Résultat attendu |
|-------|-----------------|------------------|
| US1 Services & clés | Test d'intégration `tc-engine/tests/providers_settings.rs` + écran Réglages : coller une clé, « Vérifier » (faux serveur), redémarrer | état « connecté » conservé ; `grep -r test-fal-key ~/ToonCreator` → rien |
| Voix locale (FR-040/041) | `tc-engine/tests/provider_voix.rs` + réel : `voix api on`, Réglages → Voix locale → « Vérifier » ; donner une voix Ming (décrite) et une voix Voxtral à deux persos ; générer les voix ; exporter | « connecté » sans clé ; voix générées à 0 $ (rien au registre des dépenses) ; badge « non commercial » sur Voxtral ; l'export demande une confirmation tant qu'une voix Voxtral est active |
| US2 Séries & persos | Créer la série « Mr Lonely Comedy », importer 2 personnages depuis `assets/characters/`, un décor (rideau jaune), un logo, un générique d'ouverture vidéo (`assets/generique/generique-intro-muet.mp4`) | fichiers copiés dans `series/<slug>/…`, `series.json` valide, réouverture OK |
| US3 Script | `toon run <S> <E> --until script` contre faux OpenRouter (fixture `script_ok.json`) | `episode.json` : `stage = ScriptDraft`, plans avec répliques attribuées au cast, estimation affichée |
| US4 Voix + storyboard | `toon run … --until storyboard --yes` contre faux ElevenLabs + faux fal | une prise voix + une image clé par plan ; durées des plans = voix + marges ; ledger rempli |
| US5 Vidéo + lip-sync | `toon run … --until video --yes` ; tuer le processus pendant le polling ; relancer | aucune requête `submit` rejouée pour les jobs déjà soumis (vérifié par compteurs wiremock) ; plans complétés |
| US5 Budget | plafond à 0,50 $ puis `--until video` | `BudgetExceeded`, aucun job vidéo créé |
| US6 Export | `toon render <S> <E> --out /tmp/ep.mp4` sur l'épisode de test (médias factices) | `ffprobe` : 1080×1920, H.264 + AAC, durée = somme des plans ± 0,1 s ; `publication.txt` présent |
| US7 Dépenses | `toon ledger <E> --json` | total = somme des lignes ; écart estimé/réel par étape |
| US8 Catalogue | ajouter un modèle fictif dans `<workspace>/catalog.override.json`, `toon catalog list` | le modèle apparaît ; une entrée invalide produit un avertissement, pas un crash |
| US9 i18n | basculer l'interface en EN | test Vitest `i18n-coverage` : toutes les clés FR existent en EN |

## 4. Audit de secrets (SC-006)

Après la suite de bout en bout : `cargo test -p tc-testkit secrets_audit` parcourt workspace,
journaux et exports et échoue si une valeur `TOON_TEST_KEY_*` y apparaît.

## 5. Essai réel (manuel, payant — avec le porteur du projet uniquement)

```bash
cargo run -p toon-creator-app        # ou : cd app && pnpm tauri dev
```

1. Réglages → coller les vraies clés fal / OpenRouter / ElevenLabs → Vérifier.
2. Créer la série, importer persos + décor + habillage, attribuer les voix (écoute d'essai).
3. Nouvel épisode (idée courte, 60 s) → générer le script → valider (pause 1).
4. Storyboard → écouter/regarder → régénérer 1 image → valider en confirmant le coût (pause 2).
5. Vidéo → attendre → montage → aperçu → export → poster sur TikTok (étiquette IA activée).

Attendu : coût réel ≤ plafond, à ±20 % de l'estimation (SC-004).
