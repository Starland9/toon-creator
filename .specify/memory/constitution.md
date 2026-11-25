# Constitution de Toon Creator

Toon Creator est un studio de bureau qui produit des dessins animés verticaux pour TikTok en
orchestrant des services d'IA payants choisis par l'utilisateur, avec ses propres clés (BYOK).
D'abord l'outil de production d'une chaîne, ensuite un produit vendu à d'autres créateurs.

## Core Principles

### I. Fournisseurs interchangeables

- Chaque capacité d'IA (texte, image, vidéo, voix, lip-sync, musique, bruitage) DOIT être
  définie dans le cœur par une interface de capacité, indépendante de tout fournisseur.
- Le cœur NE DOIT JAMAIS appeler directement l'API d'un fournisseur : il passe toujours par un
  adaptateur qui implémente l'interface de la capacité.
- Ajouter un fournisseur ou un modèle DOIT se faire en ajoutant un adaptateur et sa description
  (modèles, paramètres, tarifs), sans modifier le pipeline ni l'interface graphique.
- Le catalogue des modèles et leurs tarifs DOIVENT être des données (fichier versionné), pas du
  code en dur, pour suivre un marché où les modèles et les prix changent chaque mois.

Raison : les modèles d'IA vidéo changent tous les trimestres ; le logiciel doit leur survivre.

### II. Clés de l'utilisateur (BYOK) et secrets

- Les clés API DOIVENT être stockées uniquement dans le trousseau sécurisé du système
  d'exploitation. Elles NE DOIVENT JAMAIS apparaître dans un fichier de projet, un journal, un
  export, un message d'erreur, un rapport de plantage ni dans le dépôt git.
- Une clé NE DOIT être envoyée qu'au point d'accès du fournisseur auquel elle appartient.
- Aucune télémétrie ni aucun envoi de données vers un serveur de l'éditeur sans accord explicite.
- Les journaux DOIVENT masquer les secrets (en-têtes d'autorisation, paramètres `key`, `token`).

Raison : les utilisateurs nous confient des clés qui donnent accès à leur argent.

### III. Argent sous contrôle

- Toute génération payante DOIT afficher un coût estimé avant d'être lancée.
- Le plafond de dépense par épisode DOIT être appliqué par le cœur (pas seulement par
  l'interface) : aucune génération ne le dépasse sans confirmation explicite de l'utilisateur.
- Une requête identique (même fournisseur, modèle, paramètres et entrées) NE DOIT JAMAIS être
  payée deux fois : les résultats sont mis en cache par empreinte de contenu.
- Chaque dépense réelle DOIT être enregistrée dans un registre consultable (date, fournisseur,
  modèle, étape, coût estimé, coût réel quand il est connu).
- Un appel payant ambigu (délai dépassé alors que le fournisseur a peut-être facturé) NE DOIT
  PAS être relancé automatiquement : on récupère d'abord le résultat du travail existant.

Raison : la rentabilité de la chaîne TikTok dépend directement du coût par épisode.

### IV. Tests d'abord, zéro appel payant (NON NÉGOCIABLE)

- La logique du cœur DOIT être écrite en TDD : test qui échoue → implémentation → refactor.
- Les adaptateurs de fournisseurs DOIVENT être testés contre des faux serveurs HTTP qui imitent
  les vraies réponses (succès, file d'attente, erreurs, limites de débit, délais).
- Aucune suite de tests automatique NE DOIT appeler un vrai service payant. Les tests réels sont
  marqués ignorés par défaut et ne s'exécutent qu'avec une variable d'environnement explicite.
- Les étapes de rendu (assemblage audio/vidéo) DOIVENT être vérifiées par des tests qui
  produisent de vrais fichiers et contrôlent durée, résolution, présence des pistes.

Raison : le logiciel manipule de l'argent réel et tourne sans surveillance.

### V. Cœur Rust, interface mince

- Toute la logique métier (projet, pipeline, coûts, cache, timeline, synchronisation, rendu)
  DOIT vivre dans des bibliothèques Rust testables sans interface graphique.
- La couche desktop NE DOIT contenir que des commandes fines qui délèguent au cœur.
- L'interface web NE DOIT qu'afficher et éditer l'état fourni par le cœur ; aucune règle de coût,
  de budget ou de pipeline n'y est dupliquée.
- Le cœur DOIT être pilotable en ligne de commande (rendu d'un projet sans interface), ce qui
  sert aux tests de bout en bout et à l'automatisation.

Raison : une logique testable sans GUI est une logique fiable et réutilisable.

### VI. Travaux longs robustes

- Les générations sont asynchrones et DOIVENT passer par une file de travaux persistée sur
  disque : fermer ou faire planter le logiciel NE DOIT faire perdre aucun résultat déjà payé.
- Les erreurs transitoires (réseau, 429, 5xx) DOIVENT être relancées avec un délai croissant et
  un nombre maximal d'essais ; les erreurs définitives sont montrées clairement à l'utilisateur.
- Chaque travail DOIT exposer un état observable (en attente, en cours, réussi, échoué, annulé)
  et pouvoir être annulé.

Raison : une vidéo IA prend plusieurs minutes et coûte de l'argent ; rien ne doit se perdre.

### VII. Simple aujourd'hui, vendable demain

- La v1 sert un créateur et un format (personnages récurrents qui dialoguent) ; on n'ajoute rien
  qui ne serve pas ce flux (YAGNI).
- Mais aucun raccourci NE DOIT bloquer la vente : code multiplateforme (Linux, Windows, macOS),
  aucun chemin absolu en dur, tous les textes de l'interface traduisibles (FR et EN dès la v1).
- Les dépendances DOIVENT avoir des licences compatibles avec une distribution commerciale à
  code fermé (MIT, Apache-2.0, BSD, ISC, Zlib, MPL-2.0). Interdit : GPL/AGPL liées au binaire,
  licences non commerciales.

Raison : le logiciel deviendra un produit ; il ne faut pas avoir à le réécrire pour le vendre.

## Contraintes techniques

- Langage du cœur : Rust stable (édition 2021 ou plus récente), espace de travail Cargo
  découpé en crates par responsabilité.
- Application desktop : Tauri 2 ; interface : React + TypeScript (strict) + Vite ; gestionnaire
  de paquets : pnpm.
- Encodage et assemblage vidéo : ffmpeg/ffprobe appelés comme processus externes, jamais liés
  au binaire ; l'emplacement de ffmpeg est configurable et détecté au démarrage.
- Sortie de référence : vidéo verticale 1080×1920, H.264 + AAC, MP4, prête pour TikTok.
- Format de projet : un dossier lisible (manifeste JSON avec numéro de version de schéma +
  fichiers médias), pour permettre migrations, sauvegardes et inspection à la main.
- Toutes les chaînes de l'interface passent par le système de traduction (FR, EN).

## Workflow de développement

- Le développement suit Spec Kit : constitution → spec → plan → tâches → implémentation.
- Avant chaque commit : `cargo fmt --check`, `cargo clippy -- -D warnings`, `cargo test`, et
  côté interface `pnpm typecheck`, `pnpm lint`, `pnpm test` DOIVENT passer pour le code touché.
- Un commit local par tâche terminée et vérifiée (messages au format Conventional Commits).
  Aucun `push` sans demande explicite.
- Exécution des tâches par agents : au maximum 3 sous-agents en parallèle, Sonnet par défaut,
  Opus uniquement quand une tâche l'exige vraiment (justification notée).
- Aucun secret, aucune clé, aucun fichier `.env` réel n'est jamais commité.

## Governance

- Cette constitution prime sur toute autre pratique du projet. Le « Constitution Check » du plan
  DOIT être passé avant la conception et revérifié après.
- Toute dérogation DOIT être justifiée dans la section « Complexity Tracking » du plan.
- Amendement : via `/speckit-constitution`, avec rapport d'impact et numéro de version :
  MAJEUR (principe retiré ou redéfini), MINEUR (principe ou section ajouté), CORRECTIF (formulation).
- Chaque revue de code vérifie la conformité aux principes I à VII.

**Version**: 1.0.0 | **Ratified**: 2026-11-25 | **Last Amended**: 2026-11-25
