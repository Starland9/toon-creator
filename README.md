# Toon Creator

**Site de présentation, démo et captures : https://starland9.github.io/toon-creator/**

Studio de bureau qui fabrique des **dessins animés verticaux (1080×1920, H.264 + AAC) pour TikTok**.
Vous décrivez une série (personnages dessinés par vous, voix, décor, habillage) puis, pour chaque
épisode, une idée courte : Toon Creator orchestre des services d'IA payants avec **vos propres clés
(BYOK)** et monte la vidéo.

```text
idée ─▶ script (OpenRouter) ─▶ voix (ElevenLabs) ─▶ images clés (fal.ai) ─▶ validation du coût
     ─▶ vidéo + lip-sync (fal.ai) ─▶ montage ffmpeg (sous-titres, musique, habillage) ─▶ export MP4
```

Le cœur est en Rust (testable sans interface, pilotable en ligne de commande), l'interface est une
application Tauri 2 + React. Rien n'est envoyé à un serveur de l'éditeur : pas de télémétrie.

## Prérequis

Testé sur Linux Mint 22 / Ubuntu 24.04. Le code reste multiplateforme (Windows, macOS prévus).

- **Paquets système** (WebKitGTK pour la fenêtre, ffmpeg pour le rendu) :

  ```bash
  sudo apt install libwebkit2gtk-4.1-dev libxdo-dev libssl-dev libayatana-appindicator3-dev \
    librsvg2-dev build-essential ffmpeg
  ```

- **Rust** (≥ 1.93) via [rustup](https://rustup.rs) ; `rust-toolchain.toml` sélectionne la version
  stable avec `rustfmt` et `clippy`.
- **Node 22** (≥ 22.20) et **pnpm** : `corepack enable` suffit, la version de pnpm est fixée dans
  `app/package.json`.
- **ffmpeg et ffprobe ≥ 6** avec le filtre `ass` (le paquet `ffmpeg` d'Ubuntu convient). Vérification :
  `toon doctor` (voir plus bas).
- **Un trousseau compatible Secret Service** pour les clés API : gnome-keyring, installé par défaut
  sur Linux Mint.
- **Facultatif : le service de voix local `voix`** (Voxtral et Ming, sur la carte graphique) pour
  des voix **gratuites** : lancez-le avec `voix api on` (vérification :
  `curl http://127.0.0.1:8767/etat`). Aucune clé ; l'adresse se règle dans les Réglages.

## Installation et lancement

```bash
pnpm -C app install
pnpm -C app tauri dev
```

Le premier lancement compile tout le workspace Rust, ce qui prend quelques minutes. Le dossier de
travail (séries, épisodes, base SQLite, journaux) est `~/ToonCreator` ; en ligne de commande,
`toon --workspace <DIR>` en désigne un autre.

## Premiers pas

1. **Réglages** : collez vos clés **fal.ai**, **OpenRouter** et **ElevenLabs**, puis **Vérifier**
   (chaque service indique « connecté » avec le crédit restant quand il le donne). Seuls les modèles
   des services connectés sont proposés. La carte **Voix locale** n'a pas de clé : vérifiez-la une
   fois `voix api on` lancé ; ses voix (Voxtral, Ming) sont gratuites.
2. **Séries → Nouvelle série** : nom, langue des vidéos, puis les onglets de la série :
   - **Style & bible** : concept, personnalités, registre de langue, running gags (sert à écrire les scripts) ;
   - **Personnages** : importez vos dessins et choisissez
     une voix par personnage, au choix : voix de la bibliothèque, voix créée à partir d'une description,
     ou voix clonée à partir d'enregistrements (avec la confirmation explicite de l'accord de la
     personne enregistrée) ; chaque voix s'écoute avant d'être retenue ;
   - **Décors** : images de référence du ou des décors récurrents ;
   - **Habillage** : logo en filigrane, **générique d'ouverture** (une image ou une courte vidéo,
     par exemple l'affiche animée de la chaîne, et un extrait court d'un fichier audio, par exemple
     la chanson de la chaîne) et carton de fin (image ou vidéo) ; le son propre d'une vidéo
     d'habillage est toujours retiré. La musique de fond de la série (1 à 5 pistes) se règle aussi
     ici.
3. **Épisodes → Nouvel épisode** : une idée de quelques phrases, le ton, la durée cible, les
   personnages présents et le plafond de dépense. Générez le script, relisez-le et validez ; écoutez
   les voix et regardez les images clés (vous pouvez en régénérer une), puis validez en confirmant
   le coût de la vidéo ; attendez la vidéo et le lip-sync ; ajustez le montage, regardez l'aperçu et
   exportez le MP4. La légende et les hashtags de publication sont générés avec le script et
   modifiables ; pensez à cocher « contenu généré par IA » quand vous publiez sur TikTok.

## Coûts et sécurité

- **BYOK** : vous payez vos fournisseurs directement. Une clé n'est envoyée qu'au service auquel
  elle appartient.
- **Les clés ne vivent que dans le trousseau du système** (gnome-keyring sous Linux). Elles
  n'apparaissent jamais dans un fichier de projet, un journal, un export, un message d'erreur ni
  dans le dépôt. Les journaux (`<dossier de travail>/logs/`, un fichier par jour, 14 jours
  conservés) masquent les en-têtes d'autorisation, les clés enregistrées et les paramètres
  `key=` / `token=`.
- **Le coût estimé est affiché avant chaque étape payante.** Le **plafond par épisode** (25 $ par
  défaut, modifiable dans les Réglages et par épisode) est appliqué par le cœur, pas seulement par
  l'interface : rien ne le dépasse sans votre confirmation.
- **Rien n'est payé deux fois** : une requête identique (même service, modèle, paramètres, entrées)
  est servie par le cache de contenu. Un appel payant dont l'issue est incertaine (délai dépassé) n'est
  jamais relancé automatiquement : on récupère d'abord le travail existant.
- Les générations passent par une file de travaux enregistrée sur disque : fermer ou planter
  l'application ne fait perdre aucun résultat déjà payé.
- L'écran **Dépenses** liste chaque dépense (date, service, modèle, étape, estimé et réel).

## Ligne de commande `toon`

Le même cœur se pilote sans interface (tests de bout en bout, automatisation) :

```bash
cargo run -p tc-cli --bin toon -- doctor
```

| Commande | Rôle |
|----------|------|
| `toon doctor` | vérifie ffmpeg/ffprobe (version ≥ 6, filtre `ass`), le trousseau et le dossier de travail |
| `toon catalog check [FICHIER]` / `toon catalog list [--capability CAP]` | valide le catalogue des modèles ; liste les modèles et leurs tarifs |
| `toon estimate <SERIES_ID> <EPISODE_ID>` | estimation du coût de l'épisode, par étape |
| `toon run <SERIES_ID> <EPISODE_ID> --until <script\|storyboard\|video> [--yes]` | fait avancer le pipeline en respectant budget et pauses (`--yes` confirme les validations) |
| `toon render <SERIES_ID> <EPISODE_ID> [--preview] [--out FICHIER]` | monte et encode à partir des prises existantes ; n'appelle aucun service |
| `toon ledger <EPISODE_ID>` | dépenses de l'épisode |

Options globales : `--workspace <DIR>` et `--json`. Codes de sortie : `0` succès, `1` usage, `2` erreur
métier (validation, budget, étape verrouillée), `3` fournisseur, `4` ffmpeg. Détails :
[`contracts/cli.md`](specs/001-ai-cartoon-studio/contracts/cli.md).

## Tests

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace                          # unitaires, faux serveurs HTTP, vrais rendus ffmpeg
pnpm -C app typecheck && pnpm -C app lint && pnpm -C app test
cargo deny check licenses bans sources          # licences des dépendances (cargo install cargo-deny --locked)
```

**Aucun test n'appelle un vrai service payant** : les adaptateurs pointent vers des faux serveurs
(wiremock) et le trousseau est remplacé par une version en mémoire. Les tests réels, payants, sont
marqués `#[ignore]` et ne tournent qu'avec `TOON_LIVE_TESTS=1` (jamais en CI). L'audit de secrets
(`tc-testkit`) vérifie qu'aucune clé de test ne se retrouve dans le dossier de travail, les journaux
ou les exports. Le scénario de validation complet est dans
[`quickstart.md`](specs/001-ai-cartoon-studio/quickstart.md).

## Publier une version

Chaque **push sur la branche `stable`** publie une version (workflow
[`.github/workflows/release.yml`](.github/workflows/release.yml)) :

1. **Numéro** : la base `MAJEUR.MINEUR` vient des fichiers (`0.1` aujourd'hui), le dernier chiffre
   est le suivant libre parmi les tags : `v0.1.0`, puis `v0.1.1`, `v0.1.2`… Le tag est posé sur le
   commit poussé et le numéro est écrit dans l'application au moment de compiler.
2. **Compilation** : Linux (`.deb` qui installe aussi ffmpeg, `.rpm`, `.AppImage`), Windows (`.msi`,
   `-setup.exe`), macOS Apple Silicon et Intel (`.dmg`).
3. **Release GitHub** : brouillon pendant la compilation, publiée seulement si toutes les
   plateformes ont réussi (sinon elle reste en brouillon pour voir ce qui a échoué).

```bash
git push origin main:stable                 # publier l'état de main
python3 scripts/set_version.py 0.2.0        # changer de base (0.2.x), puis commit + push
```

**Essai à blanc** : onglet *Actions* → *Release* → *Run workflow* compile toutes les plateformes sans
tag ni release ; les installateurs sont joints à l'exécution. Les installateurs ne sont pas encore
signés (avertissement Windows SmartScreen, clic droit → Ouvrir sur macOS).

## Dépannage (Linux)

- **Fenêtre vide ou noire** (pilote graphique et WebKitGTK) : relancez avec
  `WEBKIT_DISABLE_DMABUF_RENDERER=1 pnpm -C app tauri dev`.
- **« ffmpeg introuvable »** : installez `ffmpeg` (version ≥ 6) ou indiquez son emplacement dans les
  Réglages ; `toon doctor` dit ce qui manque.
- **Clés impossibles à enregistrer** : le trousseau (gnome-keyring) doit tourner et être déverrouillé
  (`sudo apt install gnome-keyring` s'il manque). Pour les tests ou un environnement sans trousseau,
  `TOON_SECRET_STORE=memory` garde les clés en mémoire seulement (elles disparaissent à la fermeture).
- **Dossier de travail verrouillé** : une autre instance de l'application ou de `toon` l'utilise ;
  un verrou laissé par un plantage est repris automatiquement.
- Plus de détails dans les journaux : `RUST_LOG=debug pnpm -C app tauri dev`, fichiers dans
  `~/ToonCreator/logs/`.

## Structure du dépôt

```text
crates/
  tc-domain/     types métier : identifiants, argent (UsdMicros), séries, épisodes, machine d'états
  tc-catalog/    catalogue des modèles et tarifs (données : catalog/models.json), estimation des coûts
  tc-secrets/    stockage des clés (trousseau du système, ou mémoire pour les tests)
  tc-providers/  interfaces de capacités et adaptateurs OpenRouter, fal.ai, ElevenLabs ; masquage des secrets
  tc-store/      dossiers de projet JSON, SQLite (travaux, dépenses, cache), dossier de travail
  tc-render/     ffprobe, timeline, sous-titres ASS, mixage audio, export ffmpeg
  tc-engine/     pipeline, garde de budget, file de travaux, cache, journalisation
  tc-cli/        binaire `toon`
  tc-testkit/    faux serveurs, médias synthétiques, audit de secrets (tests uniquement)
app/             interface React + TypeScript + Vite ; shell Tauri 2 dans app/src-tauri
catalog/         catalogue des modèles, versionné
assets/          vos médias personnels (personnages, générique) : local uniquement, ignoré par git
specs/           Spec Kit : spec, plan, recherche, modèle de données, contrats, tâches
```

La documentation de conception est dans [`specs/001-ai-cartoon-studio/`](specs/001-ai-cartoon-studio/) :
[spec](specs/001-ai-cartoon-studio/spec.md), [plan](specs/001-ai-cartoon-studio/plan.md),
[recherche et versions](specs/001-ai-cartoon-studio/research.md),
[modèle de données](specs/001-ai-cartoon-studio/data-model.md),
[contrats](specs/001-ai-cartoon-studio/contracts/),
[quickstart](specs/001-ai-cartoon-studio/quickstart.md) et la
[constitution](.specify/memory/constitution.md) du projet.

## Licences

**Voix locales** : les voix **Voxtral** sont sous licence **CC BY-NC 4.0 (usage non commercial
uniquement)** ; une chaîne monétisée est un usage commercial. L'application les signale par un badge
« non commercial » et demande une confirmation avant d'exporter un épisode qui en contient. Les voix
**Ming** sont sous licence **MIT** (usage commercial autorisé) : préférez-les pour les épisodes
publiés.

Le code de Toon Creator est propriétaire (`publish = false`). Les dépendances Rust sont contrôlées par
`cargo deny` (MIT, Apache-2.0, BSD, ISC, Zlib, MPL-2.0, Unicode-3.0, CC0-1.0 ; GPL, AGPL, LGPL et
licences non commerciales sont refusées, voir `deny.toml`).

**ffmpeg est un programme externe** : Toon Creator le lance comme un processus séparé (arguments et
lecture de la sortie) et ne le lie ni ne l'embarque. Le ffmpeg d'Ubuntu est une build GPL : l'utiliser
ainsi est sans conséquence pour le code de Toon Creator, mais le redistribuer avec l'application
imposerait ses obligations (ffmpeg en programme annexe, ou build LGPL). Les filtres utilisés sont
choisis pour garder l'option d'une build LGPL (voir `research.md` §R5).
