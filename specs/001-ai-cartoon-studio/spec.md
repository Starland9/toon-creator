# Feature Specification: Studio de dessins animés IA pour TikTok

**Feature Branch**: `001-ai-cartoon-studio`

**Created**: 2026-11-25

**Status**: Draft

**Input**: User description: "Un logiciel pro avec interface graphique, utilisable facilement par
n'importe qui, qui fabrique des dessins animés générés par IA pour gagner de l'argent sur TikTok.
À chaque étape (script, vidéo, voix, musique…) il utilise des API d'IA payantes, au choix, en mode
fournisseurs interchangeables et extensibles, avec les clés de l'utilisateur (BYOK). D'abord pour
ma propre chaîne, ensuite vendu à d'autres créateurs."

## Décisions de cadrage (prises avec le porteur du projet, 2026-11-25)

- Format v1 : mini-séries avec personnages récurrents qui dialoguent (une voix fixe par personnage,
  lèvres synchronisées, sous-titres).
- Automatisme : le logiciel enchaîne les étapes, mais s'arrête pour validation **après le script**
  et **après le storyboard**, avant les étapes chères (vidéo). Retouche plan par plan ensuite.
- Personnages : **importés uniquement** (l'utilisateur fournit ses propres dessins de référence).
- Voix : synthèse vocale avec une voix fixe par personnage, puis synchronisation des lèvres.
- Musique et bruitages : générés par IA ou importés depuis les fichiers de l'utilisateur.
- Budget : coût estimé affiché avant chaque génération + plafond par épisode ; rien n'est payé
  deux fois.
- Services v1 : un agrégateur multi-modèles média (vidéo, image, lip-sync, musique), un agrégateur
  de modèles de texte, et un service de voix spécialisé (les noms précis sont des choix du plan).
- Sortie : vidéo verticale prête à poster + texte de publication (légende, hashtags). Pas de
  publication directe sur TikTok en v1.
- Langues : vidéos en français par défaut (réglable par projet) ; interface en français et anglais.

## Clarifications

### Session 2026-11-25

- Q: Sur quoi porte la deuxième pause de validation, puisque les personnages sont importés ? → A:
  Sur le storyboard : une image clé par plan avec les personnages dans la scène, et les voix déjà
  générées (durées des plans exactes).
- Q: Que fait-on du son que les modèles vidéo génèrent eux-mêmes ? → A: Rien : la vidéo est
  demandée sans son quand le modèle le permet, et tout son natif éventuel est retiré ; voix,
  musique et bruitages viennent uniquement de leurs étapes dédiées.
- Q: Qu'est-ce que les visuels de référence de la chaîne (assets/characters/, série « Mr Lonely
  Comedy ») imposent ? → A: Style 2D à contours noirs épais, couleurs plates, regards en coin
  expressifs ; personnages posés dans un **décor récurrent** (pièce au rideau jaune) ; habillage
  de chaîne (logo, appel à s'abonner). D'où trois ajouts : décors récurrents avec images de
  référence, « bible » de série (concept, personnalités, registre de langue, running gags) utilisée
  pour écrire les scripts, et habillage (logo en filigrane + carton de fin importés).
- Q: Comment utiliser le générique de la chaîne (assets/sounds/generic.mp3 : chanson Suno de 44 s,
  voix cartoon en français, intro / couplet / refrain) ? → A: Trop long et chanté pour un début de
  vidéo TikTok ou une musique sous dialogue : on en extrait des segments choisis par points
  d'entrée/sortie — un jingle d'ouverture court (≤ 4 s, sur l'affiche de la chaîne) placé après le
  plan d'accroche par défaut, et un extrait du refrain sous le carton de fin.
- Q: D'où viennent les voix des personnages ? → A: Trois sources au choix par personnage : voix
  de la bibliothèque du service de voix, voix **créée à partir d'une description** (accent, âge,
  timbre), ou voix **clonée** à partir d'enregistrements fournis par l'utilisateur (avec
  confirmation explicite de l'accord de la personne enregistrée).
- Q: Les épisodes se suivent-ils ? → A: Non : sketchs autonomes (chaque épisode se comprend seul),
  mais avec une mémoire légère : chaque génération de script reçoit le résumé (une phrase) des
  10 derniers épisodes de la série pour réutiliser les running gags sans répéter les mêmes blagues.
- Q: Quelle musique de fond par défaut ? → A: Une musique de série réutilisée : la série possède
  1 à 5 musiques instrumentales (importées ou générées une fois) ; chaque nouvel épisode en reçoit
  une automatiquement (rotation), modifiable au montage ; aucun coût par épisode.
- Q: Peut-on mettre ses propres visuels sur un plan au lieu de les générer ? → A: Oui : sur
  n'importe quel plan, importer une image clé (elle est ensuite animée comme les autres) et/ou un
  clip vidéo déjà animé (il remplace l'étape vidéo ; le lip-sync reste applicable). Import
  gratuit, conservé comme une prise.
- Q: L'export produit-il une image de couverture TikTok ? → A: Oui : une couverture 1080×1920
  proposée automatiquement (image clé du plan d'accroche + titre de l'épisode en gros, dans le
  style de la chaîne, dans la zone sûre), avec choix d'un autre plan et titre modifiable ; gratuit.

### Session 2026-11-26

- Q: Le générique d'ouverture peut-il être une vidéo (ex. l'affiche de la chaîne animée par
  l'IA) ? → A: Oui. Le générique d'ouverture **et** le carton de fin acceptent une image **ou**
  une courte vidéo (MP4, MOV, WebM). Le son propre de la vidéo est toujours retiré : le son de
  l'habillage vient uniquement de l'extrait audio choisi. Durée du segment : celle de l'extrait
  audio s'il y en a un, sinon celle de la vidéo (sinon 3 s / 2 s pour une image) ; une vidéo plus
  courte que le segment garde sa dernière image, une vidéo plus longue est coupée. Une vidéo d'un
  autre format que 9:16 est ajustée en 1080×1920 sur fond flou, comme une image.
- Q: Peut-on générer les voix gratuitement avec le service de voix local du créateur (« voix »,
  http://127.0.0.1:8767, moteurs Voxtral et Ming) ? → A: Oui : un service de voix local, sans clé
  et gratuit, s'ajoute aux services existants. Ses deux moteurs sont proposés ; Voxtral (20 voix
  fixes, CC BY-NC 4.0) est étiqueté « usage non commercial » et l'export d'un épisode qui contient
  une voix Voxtral demande une confirmation explicite ; Ming (MIT, voix décrite par un texte) est
  autorisé en usage commercial.

## User Scenarios & Testing *(mandatory)*

### User Story 1 - Connecter ses services d'IA avec ses propres clés (Priority: P1)

Le créateur ouvre les réglages, choisit un service d'IA dans la liste, colle sa clé, et le logiciel
vérifie qu'elle fonctionne. Pour chaque étape du pipeline (script, storyboard, vidéo, voix,
lip-sync, musique, bruitages), il choisit le modèle par défaut parmi ceux que ses clés débloquent,
en voyant leur prix indicatif.

**Why this priority**: sans services connectés, rien ne peut être généré ; c'est la porte d'entrée
du produit, et l'endroit où la confiance (sécurité des clés) se gagne ou se perd.

**Independent Test**: ajouter une clé pour chaque service, vérifier la connexion, choisir un modèle
par étape, fermer et rouvrir le logiciel : les choix sont conservés et aucune clé n'apparaît en
clair dans les fichiers du logiciel ou des projets.

**Acceptance Scenarios**:

1. **Given** aucun service configuré, **When** le créateur colle une clé valide et clique
   « Vérifier », **Then** le service passe à l'état « connecté » et ses modèles deviennent
   disponibles dans les étapes concernées.
2. **Given** une clé invalide ou sans crédit, **When** il la vérifie, **Then** un message clair
   explique le problème (clé refusée / crédit épuisé / service injoignable) et rien n'est
   enregistré comme connecté.
3. **Given** des services connectés, **When** il ouvre une étape du pipeline, **Then** il voit les
   modèles disponibles pour cette étape avec leur prix indicatif et peut en choisir un par défaut.
4. **Given** une clé enregistrée, **When** il la supprime, **Then** elle disparaît du coffre sécurisé
   et les étapes qui en dépendaient signalent qu'un service est à connecter.

---

### User Story 2 - Créer une série et ses personnages (Priority: P1)

Le créateur crée une série (nom, langue, style visuel décrit en texte + images de style
facultatives, et une « bible » : concept, personnalités, registre de langue, running gags). Il y
importe ses personnages : nom, description, une ou plusieurs images de référence (face, profil,
expressions), et lui donne une voix : choisie dans la bibliothèque du service de voix, créée à
partir d'une description (« homme, 30 ans, accent camerounais, voix grave et blasée »), ou clonée
à partir d'enregistrements ; il l'écoute avant de l'attribuer. Il y importe aussi ses décors
récurrents (nom, description, images de référence) et, s'il le souhaite, l'habillage de sa chaîne
(logo en filigrane, carton de fin). Personnages, décors et habillage sont réutilisés dans tous les
épisodes de la série.

**Why this priority**: la cohérence des personnages d'un plan et d'un épisode à l'autre est ce qui
transforme des clips IA en vraie série ; tout le reste s'appuie dessus.

**Independent Test**: créer une série avec deux personnages importés, leur attribuer une voix,
écouter un extrait de chaque voix, fermer et rouvrir : la série, les images et les voix sont là.

**Acceptance Scenarios**:

1. **Given** une série, **When** le créateur importe des images PNG/JPG/WebP pour un personnage,
   **Then** elles sont copiées dans la série et affichées comme références du personnage.
2. **Given** un personnage, **When** il parcourt les voix du service de voix et en écoute une sur
   une phrase d'essai, **Then** il peut l'attribuer au personnage (l'écoute affiche son coût s'il
   y en a un).
3. **Given** un fichier image invalide ou trop lourd, **When** il l'importe, **Then** l'import est
   refusé avec une explication et rien n'est corrompu.
4. **Given** une série, **When** il importe un décor (par ex. « le salon au rideau jaune ») avec
   ses images, **Then** ce décor devient choisissable pour les plans de tous les épisodes.
5. **Given** un personnage sans voix adaptée dans la bibliothèque, **When** il décrit la voix
   voulue, **Then** le logiciel lui propose plusieurs échantillons générés (coût affiché avant),
   il en écoute, en garde un, et la voix créée est enregistrée chez le service puis attribuée.
6. **Given** des enregistrements audio d'une personne, **When** il demande un clonage, **Then** le
   logiciel exige qu'il coche « j'ai l'accord de la personne enregistrée », vérifie la durée totale
   minimale des échantillons, puis crée et attribue la voix clonée.

---

### User Story 3 - De l'idée au script validé (Priority: P1)

Le créateur crée un épisode dans une série : il écrit une idée en quelques phrases, choisit les
personnages présents, le ton et la durée cible (par défaut 60 à 90 secondes). Le logiciel génère
un script découpé en plans : pour chaque plan, une description visuelle, le cadrage, les
personnages présents, le décor et au plus une réplique (personnage qui parle, texte, émotion),
en respectant la bible de la série (ton, registre de langue, personnalités). Il génère
aussi le texte de publication TikTok (légende + hashtags). Le créateur modifie ce qu'il veut, voit
le **coût estimé de tout l'épisode**, puis valide : c'est la première pause.

**Why this priority**: un mauvais script gâche toutes les étapes payantes qui suivent ; c'est
l'étape la moins chère et la plus décisive.

**Independent Test**: depuis une idée, obtenir un script structuré, modifier une réplique,
ajouter/supprimer/réordonner un plan, voir le coût estimé se mettre à jour, valider.

**Acceptance Scenarios**:

1. **Given** une série avec personnages, **When** le créateur génère le script d'une idée,
   **Then** il obtient une liste ordonnée de plans dont chaque réplique est attribuée à un
   personnage de la série, avec une durée totale estimée proche de la durée cible.
2. **Given** un script généré, **When** il modifie, ajoute, supprime ou réordonne des plans,
   **Then** les changements sont enregistrés et l'estimation de coût de l'épisode est recalculée.
3. **Given** un script, **When** il clique « Valider le script », **Then** l'épisode passe à l'étape
   suivante et le script validé est figé (toute modification ultérieure est explicite et signale
   les éléments à régénérer).
4. **Given** une réplique trop longue pour un seul plan, **When** le script est généré ou modifié,
   **Then** le logiciel la signale et propose de la découper en plusieurs plans.

---

### User Story 4 - Voix et storyboard, deuxième validation (Priority: P1)

Après validation du script, le logiciel génère la voix de chaque réplique avec la voix du
personnage (ce qui fixe la durée de chaque plan), puis une image clé par plan montrant les bons
personnages dans le style de la série, à partir de leurs images de référence. Le créateur écoute,
regarde, régénère ce qui ne va pas (avec un autre texte de consigne ou un autre modèle), puis
valide le storyboard : c'est la deuxième pause, juste avant l'étape chère.

**Why this priority**: voix et images coûtent peu ; les valider avant la vidéo évite de payer des
plans vidéo ratés.

**Independent Test**: sur un script validé de 10 plans, obtenir 10 images clés et toutes les voix,
régénérer une image et une voix, vérifier que seul l'élément régénéré est facturé, valider.

**Acceptance Scenarios**:

1. **Given** un script validé, **When** la génération démarre, **Then** chaque réplique reçoit un
   fichier audio dans la voix de son personnage, et la durée de chaque plan est ajustée à sa
   réplique (plus une marge).
2. **Given** les voix prêtes, **When** les images clés sont générées, **Then** chaque plan a une
   image où figurent les personnages prévus, cohérents avec leurs références.
3. **Given** une image ou une voix qui ne convient pas, **When** le créateur la régénère, **Then**
   une nouvelle prise est créée, l'ancienne reste disponible, et il choisit celle à garder.
4. **Given** un plan, **When** le créateur importe sa propre image clé (ou un clip déjà animé),
   **Then** elle devient la prise active sans aucun coût, et l'étape vidéo l'utilise (ou est
   sautée pour ce plan dans le cas d'un clip).
5. **Given** un storyboard complet, **When** il clique « Valider le storyboard », **Then** le coût
   estimé de l'étape vidéo est affiché et doit être confirmé avant tout lancement.

---

### User Story 5 - Plans animés et lèvres synchronisées (Priority: P1)

Après la deuxième validation, le logiciel anime chaque image clé en un plan vidéo de la durée de
sa réplique, puis synchronise les lèvres du personnage qui parle avec sa voix. Les générations
avancent en arrière-plan avec un état visible par plan ; le créateur peut fermer le logiciel et
tout retrouver en le rouvrant. Il peut régénérer un plan précis sans toucher aux autres.

**Why this priority**: c'est l'animation elle-même ; c'est aussi l'étape la plus chère et la plus
longue, donc celle où robustesse et contrôle du budget comptent le plus.

**Independent Test**: sur un storyboard validé de 10 plans, obtenir 10 plans animés dont ceux avec
dialogue ont les lèvres synchronisées ; fermer le logiciel en cours de route, le rouvrir, vérifier
qu'aucun plan déjà payé n'est perdu ni refacturé.

**Acceptance Scenarios**:

1. **Given** un storyboard validé et un budget suffisant, **When** l'étape vidéo est confirmée,
   **Then** chaque plan passe par les états en attente → en cours → réussi/échoué, visibles en
   direct, avec le coût engagé qui s'incrémente.
2. **Given** un plan avec réplique, **When** sa vidéo est prête, **Then** le logiciel produit une
   version où les lèvres du personnage qui parle suivent sa voix.
3. **Given** des générations en cours, **When** le logiciel est fermé puis rouvert, **Then** les
   travaux reprennent ou récupèrent leur résultat sans repayer.
4. **Given** une génération qui ferait dépasser le plafond de l'épisode, **When** elle va démarrer,
   **Then** elle est bloquée et le créateur doit relever le plafond ou annuler.
5. **Given** un plan raté, **When** le créateur le régénère, **Then** seul ce plan est refacturé et
   la nouvelle prise peut être comparée à l'ancienne.

---

### User Story 6 - Montage, sous-titres, musique et export (Priority: P1)

Le logiciel assemble automatiquement l'épisode : plans dans l'ordre, voix, musique de fond baissée
automatiquement pendant les répliques, bruitages, sous-titres animés mot à mot dans la zone sûre
de TikTok. Le créateur voit l'épisode sur une timeline, le regarde en aperçu, ajuste (couper le
début/la fin d'un plan, changer de prise, corriger un sous-titre, choisir ou générer une musique,
régler les volumes), puis exporte la vidéo finale verticale et le texte de publication.

**Why this priority**: c'est ce qui produit le fichier qu'on poste et qui rapporte ; sans export,
pas de chaîne.

**Independent Test**: à partir de plans, voix et musique existants (même factices), produire un
fichier vidéo vertical lisible, à la bonne durée, avec sous-titres et pistes audio, plus un
fichier texte de publication.

**Acceptance Scenarios**:

1. **Given** tous les plans prêts, **When** le créateur ouvre le montage, **Then** il voit la
   timeline (plans avec vignettes, voix, musique, bruitages, sous-titres) et peut lancer un aperçu.
2. **Given** une musique importée ou générée, **When** l'épisode est assemblé, **Then** la musique
   baisse automatiquement pendant les répliques et remonte entre elles.
3. **Given** un épisode monté, **When** il exporte, **Then** il obtient une vidéo verticale
   1080×1920 prête pour TikTok et un fichier texte avec la légende et les hashtags, plus un
   rappel d'activer l'étiquette « contenu généré par IA » sur TikTok.
4. **Given** un sous-titre corrigé ou un plan recoupé, **When** il ré-exporte, **Then** aucun
   service d'IA n'est rappelé (le montage et l'export ne coûtent rien).

---

### User Story 7 - Suivre ses dépenses (Priority: P2)

Le créateur consulte ce que chaque épisode a coûté, étape par étape et service par service, compare
l'estimation au réel, et règle son plafond par défaut.

**Why this priority**: indispensable pour piloter la rentabilité, mais le plafond et l'affichage
des coûts du P1 suffisent à produire en sécurité.

**Independent Test**: après plusieurs générations (factices), ouvrir le registre et retrouver
chaque dépense avec date, étape, service, modèle, coût estimé et coût réel.

**Acceptance Scenarios**:

1. **Given** des générations passées, **When** il ouvre les dépenses d'un épisode, **Then** il voit
   le total, le détail par étape et par service, et l'écart estimé/réel.
2. **Given** un plafond par défaut modifié, **When** il crée un nouvel épisode, **Then** ce plafond
   s'applique.

---

### User Story 8 - Ajouter un modèle ou un service sans toucher au reste (Priority: P2)

Quand un nouveau modèle sort chez un service déjà connecté, il peut être rendu disponible en
mettant à jour le catalogue des modèles (nom, étape, paramètres, tarif), sans modifier le pipeline
ni l'interface. Un nouveau service s'ajoute par un module dédié.

**Why this priority**: le marché des modèles change chaque mois ; c'est ce qui garde le produit à
jour et vendable, mais la v1 peut sortir avec le catalogue initial.

**Independent Test**: ajouter une entrée au catalogue pour un modèle fictif d'un service existant,
redémarrer : le modèle apparaît dans l'étape concernée avec son prix et est utilisable (contre un
faux serveur).

**Acceptance Scenarios**:

1. **Given** une entrée de catalogue valide ajoutée, **When** le logiciel démarre, **Then** le
   modèle apparaît dans l'étape correspondante avec son tarif.
2. **Given** une entrée de catalogue invalide, **When** le logiciel démarre, **Then** elle est
   ignorée avec un avertissement lisible et le reste du catalogue fonctionne.

---

### User Story 9 - Interface en français et en anglais (Priority: P3)

Le créateur choisit la langue de l'interface (français ou anglais) dans les réglages ; tout le
logiciel bascule sans redémarrage.

**Why this priority**: nécessaire pour la vente hors francophonie, pas pour la chaîne du porteur.

**Independent Test**: basculer en anglais et parcourir tous les écrans : aucun texte français ne
reste.

**Acceptance Scenarios**:

1. **Given** l'interface en français, **When** il choisit l'anglais, **Then** tous les textes de
   l'interface passent en anglais immédiatement.

---

### Edge Cases

- Un service répond « trop de requêtes », est en panne ou dépasse le délai : relances espacées,
  puis échec clair sur le plan concerné sans bloquer les autres plans.
- Un délai est dépassé alors que le service a peut-être déjà facturé : le logiciel interroge
  l'état du travail existant au lieu de relancer une génération payante.
- Le crédit du compte du fournisseur est épuisé en pleine génération : les plans restants passent
  en échec « crédit épuisé », les plans réussis sont conservés.
- Un service refuse une consigne (modération) : le plan est marqué « refusé par le service » avec
  le message du service, et le créateur peut reformuler la consigne.
- Les liens de téléchargement des résultats expirent chez certains services : chaque résultat est
  téléchargé et stocké localement dès qu'il est prêt.
- La vidéo générée est plus courte que la réplique : le plan est prolongé (dernière image figée ou
  ralenti) ou signalé pour régénération ; la réplique n'est jamais coupée.
- Une réplique dépasse la durée maximale d'un plan pour le modèle choisi : découpage proposé.
- Deux personnages doivent parler dans le même plan : interdit en v1 (une seule réplique par plan),
  le script est découpé en champ/contrechamp.
- Une réplique hors champ (narrateur, personnage absent de l'image) : voix sans synchronisation
  des lèvres.
- Un personnage n'a pas de voix attribuée : la génération des voix est bloquée avec un message
  indiquant le personnage à compléter.
- Le plan du compte de voix ne permet pas le clonage ou la création de voix : message clair
  (« plan insuffisant chez le service ») et les autres sources restent utilisables.
- Une voix créée ou clonée est supprimée chez le service : le personnage passe à « voix
  manquante » et les répliques déjà générées restent utilisables.
- Un modèle disparaît du catalogue d'un service : les projets qui l'utilisaient restent lisibles,
  et l'étape propose de choisir un autre modèle.
- L'outil d'encodage vidéo est absent ou trop ancien : message clair au démarrage, montage et
  export désactivés, le reste fonctionne.
- Le disque est plein pendant un téléchargement : le travail échoue proprement sans fichier
  corrompu laissé dans le projet.
- Le plafond est atteint au milieu de l'étape vidéo : les plans déjà lancés se terminent, aucun
  nouveau ne démarre sans accord.

## Requirements *(mandatory)*

### Functional Requirements

**Services et clés**

- **FR-001**: Le système DOIT permettre d'ajouter, vérifier, remplacer et supprimer une clé par
  service d'IA, stockée exclusivement dans le coffre sécurisé du système d'exploitation.
- **FR-002**: Le système NE DOIT JAMAIS écrire une clé dans un fichier de projet, un journal, un
  export ou un message d'erreur.
- **FR-003**: Le système DOIT proposer, pour chaque étape (script, image clé, vidéo, voix,
  lip-sync, musique, bruitage), les modèles disponibles avec les clés connectées, leur prix
  indicatif et un modèle par défaut réglable.
- **FR-004**: Le catalogue des modèles (étape, paramètres, tarif) DOIT être chargé depuis des
  données mises à jour sans modifier le pipeline ; une entrée invalide est ignorée avec
  avertissement.
- **FR-005**: La v1 DOIT prendre en charge trois services : un agrégateur de modèles de texte, un
  agrégateur de modèles média (image, vidéo, lip-sync, musique, bruitage) et un service de voix ;
  plus, en option, un service de voix local sans clé (FR-040).

**Séries et personnages**

- **FR-006**: Le système DOIT permettre de créer des séries (nom, langue des vidéos, style visuel
  en texte, images de style facultatives) et des épisodes dans ces séries.
- **FR-007**: Le système DOIT permettre d'importer des personnages avec nom, description et une ou
  plusieurs images de référence (PNG, JPG, WebP), copiées dans la série.
- **FR-008**: Le système DOIT permettre de parcourir les voix du service de voix, d'en écouter une
  sur une phrase d'essai et de l'attribuer à un personnage.
- **FR-008d**: Le système DOIT permettre de **créer une voix à partir d'une description** textuelle
  (plusieurs échantillons proposés, coût affiché avant, l'échantillon retenu devient une voix
  enregistrée chez le service) et de **cloner une voix** à partir de fichiers audio importés,
  uniquement après confirmation explicite de l'accord de la personne enregistrée (horodatée et
  conservée dans la série). L'origine de chaque voix (bibliothèque, créée, clonée) est conservée.
- **FR-008a**: Le système DOIT permettre de rédiger une bible de série (concept, personnalités,
  registre de langue, running gags), transmise à chaque génération de script.
- **FR-008b**: Le système DOIT permettre d'importer des décors récurrents (nom, description,
  images de référence) ; chaque plan peut désigner un décor, dont les images servent de référence
  à la génération de son image clé.
- **FR-008c**: Le système DOIT permettre d'importer un habillage de série facultatif, appliqué au
  montage de chaque épisode et désactivable par épisode :
  - un logo affiché en filigrane (position et opacité réglables) ;
  - un **générique d'ouverture** : une image ou une courte vidéo (ex. l'affiche de la chaîne,
    fixe ou animée) + un extrait d'un fichier audio choisi par points d'entrée/sortie (défaut
    ≤ 4 s), placé **après le premier plan** (l'accroche) par défaut, ou tout au début ;
  - un **carton de fin** : une image ou une courte vidéo + un extrait audio facultatif (points
    d'entrée/sortie), durée = durée de l'extrait, sinon celle de la vidéo, sinon 2 s.
  Le son de l'habillage n'est jamais mixé sous une réplique ; le son propre d'une vidéo
  d'habillage est toujours retiré. Une vidéo plus courte que son segment garde sa dernière image,
  une vidéo plus longue est coupée ; un format autre que 9:16 est ajusté sur fond flou.

**Script**

- **FR-009**: Le système DOIT générer, à partir d'une idée, des personnages choisis, d'un ton et
  d'une durée cible, un script découpé en plans (description visuelle, cadrage, personnages
  présents, au plus une réplique avec personnage, texte et émotion).
- **FR-010**: Le système DOIT générer avec le script une légende TikTok et des hashtags,
  modifiables.
- **FR-010a**: Le système DOIT générer avec le script un résumé d'une phrase de l'épisode
  (modifiable) et transmettre à chaque nouvelle génération de script les résumés des 10 derniers
  épisodes de la série, avec la consigne d'écrire un épisode autonome qui ne répète pas leurs
  chutes.
- **FR-011**: Le créateur DOIT pouvoir modifier, ajouter, supprimer et réordonner les plans et les
  répliques avant validation.
- **FR-012**: Le système DOIT signaler toute réplique trop longue pour un plan et proposer un
  découpage.
- **FR-013**: Le système DOIT afficher un coût estimé de l'épisode complet avant la validation du
  script, recalculé à chaque modification.

**Pipeline et pauses**

- **FR-014**: Le système DOIT enchaîner les étapes automatiquement et ne s'arrêter que pour deux
  validations explicites : après le script et après le storyboard. Créer un épisode lance la
  génération du script ; valider le script lance les voix puis les images clés ; valider le
  storyboard (avec confirmation du coût) lance les vidéos puis le lip-sync, et le montage
  automatique est prêt dès que tous les plans le sont. Aucune génération vidéo ne démarre avant la
  validation du storyboard.
- **FR-015**: Le système DOIT générer la voix de chaque réplique avec la voix du personnage et
  ajuster la durée de chaque plan à sa réplique.
- **FR-016**: Le système DOIT générer une image clé par plan à partir de la description du plan,
  du style de la série et des images de référence des personnages présents et du décor du plan.
- **FR-017**: Le système DOIT animer chaque image clé en un plan vidéo de la durée du plan. La
  vidéo est demandée sans son quand le modèle le permet ; tout son natif est retiré au montage.
- **FR-018**: Le système DOIT synchroniser les lèvres du personnage qui parle avec sa réplique sur
  les plans avec dialogue à l'écran ; les répliques hors champ n'en ont pas besoin.
- **FR-019**: Chaque régénération DOIT créer une nouvelle prise sans effacer les précédentes ; le
  créateur choisit la prise active.
- **FR-019a**: Le créateur DOIT pouvoir importer, pour n'importe quel plan, sa propre image clé
  (PNG/JPG/WebP) et/ou son propre clip vidéo (MP4/MOV/WebM) ; l'import crée une prise gratuite
  (origine « importée ») qui devient active. Une image clé importée est animée normalement ; un
  clip importé remplace l'étape vidéo du plan (le lip-sync reste applicable s'il y a une réplique
  à l'écran). Les clips importés sont normalisés au montage (9:16, son retiré).
- **FR-020**: Toute modification d'un élément validé DOIT marquer les éléments dépendants comme
  « à régénérer » sans les régénérer automatiquement.

**Coûts et budget**

- **FR-021**: Le système DOIT afficher le coût estimé de toute génération payante avant son
  lancement.
- **FR-022**: Le système DOIT appliquer un plafond de dépense par épisode (valeur par défaut
  réglable) et bloquer toute génération qui le dépasserait sans confirmation explicite.
- **FR-023**: Le système NE DOIT JAMAIS refacturer une génération identique déjà obtenue (même
  service, modèle, paramètres et entrées) : le résultat existant est réutilisé.
- **FR-024**: Le système DOIT enregistrer chaque dépense (date, épisode, étape, service, modèle,
  coût estimé, coût réel quand connu) et l'afficher par épisode.

**Travaux longs**

- **FR-025**: Les générations DOIVENT s'exécuter en arrière-plan avec un état visible par élément
  (en attente, en cours, réussi, échoué, annulé) et être annulables.
- **FR-026**: Les travaux et leurs résultats DOIVENT survivre à la fermeture ou au plantage du
  logiciel ; au redémarrage, les travaux en cours reprennent ou récupèrent leur résultat sans
  repayer.
- **FR-027**: Les erreurs transitoires DOIVENT être relancées automatiquement avec un délai
  croissant et un nombre d'essais limité ; un appel au résultat incertain NE DOIT PAS être relancé
  sans vérification de l'état du travail existant.
- **FR-028**: Chaque résultat DOIT être téléchargé et stocké dans le projet dès qu'il est prêt.

**Montage et export**

- **FR-029**: Le système DOIT assembler automatiquement l'épisode (plans, voix, musique,
  bruitages, sous-titres) et l'afficher sur une timeline.
- **FR-030**: Le créateur DOIT pouvoir lancer un aperçu de l'épisode monté.
- **FR-031**: Le créateur DOIT pouvoir recouper le début et la fin d'un plan, changer de prise,
  corriger le texte d'un sous-titre, régler le volume de chaque piste, et choisir, importer ou
  générer une musique et des bruitages.
- **FR-032**: La musique DOIT baisser automatiquement pendant les répliques.
- **FR-032a**: Le système DOIT permettre de définir 1 à 5 musiques de fond de série (importées avec
  confirmation des droits, ou générées une fois en instrumental) ; à la création d'un épisode, une
  musique de série lui est attribuée automatiquement par rotation (celle utilisée le moins
  récemment), sans aucune génération payante ; le créateur peut la changer ou la retirer au
  montage.
- **FR-033**: Les sous-titres DOIVENT apparaître mot à mot, synchronisés avec la voix, dans la zone
  sûre de TikTok (hors des zones couvertes par l'interface de TikTok).
- **FR-034**: L'export DOIT produire une vidéo verticale 1080×1920 lisible par TikTok et un fichier
  texte de publication (légende, hashtags, rappel de l'étiquette « contenu généré par IA »).
- **FR-034a**: L'export DOIT aussi produire une image de couverture 1080×1920 (PNG) : par défaut
  l'image clé active du premier plan avec le titre de l'épisode incrusté en gros caractères dans
  la zone sûre ; le créateur peut choisir un autre plan et modifier le texte. Aucun service payant
  n'est appelé.
- **FR-035**: Le montage, l'aperçu et l'export NE DOIVENT appeler aucun service payant.

**Projet et interface**

- **FR-036**: Chaque série et épisode DOIT être enregistré automatiquement sur le disque dans un
  dossier lisible, réouvrable après redémarrage.
- **FR-037**: L'interface DOIT être disponible en français et en anglais, avec bascule sans
  redémarrage.
- **FR-038**: Le système DOIT vérifier au démarrage la présence de l'outil d'encodage vidéo et
  expliquer comment l'installer s'il manque.
- **FR-039**: Le même pipeline DOIT pouvoir être piloté sans interface graphique (ligne de
  commande) pour rendre un épisode existant.
- **FR-040**: Le système DOIT pouvoir utiliser un service de voix local (« voix », adresse
  réglable, défaut http://127.0.0.1:8767) : sans clé, coût 0 $, vérifié par un simple appel d'état ;
  ses voix (Voxtral : voix fixes ; Ming : styles enregistrés ou voix décrite par un texte, écoute
  gratuite) s'attribuent aux personnages comme les autres, et chaque voix reste liée à son moteur.
  Service arrêté → message clair indiquant la commande `voix api on`.
- **FR-041**: Un modèle du catalogue PEUT déclarer une licence de sortie ; un modèle à usage non
  commercial (Voxtral) DOIT être signalé dans les choix de modèle et de voix, et l'export d'un
  épisode dont une prise de voix active vient d'un tel modèle DOIT demander une confirmation
  explicite (FR/EN).

### Key Entities

- **Série** : univers partagé par plusieurs épisodes : nom, langue, style visuel (texte + images),
  bible, personnages, décors, habillage, musiques de fond de série (1 à 5), plafond de dépense par
  défaut.
- **Décor** : lieu récurrent : nom, description, images de référence.
- **Habillage** : logo en filigrane (position, opacité), générique d'ouverture (image ou vidéo +
  extrait audio, position) et carton de fin (image ou vidéo + extrait audio facultatif, durée).
- **Personnage** : nom, description, images de référence, voix attribuée (service + identifiant de
  voix + réglages + origine : bibliothèque, créée sur description, clonée avec accord enregistré).
- **Épisode** : idée, ton, durée cible, étape courante (script, storyboard, vidéo, montage,
  exporté), plafond, script, résumé d'une phrase, plans, montage, texte de publication.
- **Plan** : position, description visuelle, cadrage, décor, personnages présents, réplique éventuelle
  (personnage, texte, émotion, hors champ ou non), durée, prises par type (voix, image clé, vidéo,
  vidéo synchronisée), prise active par type, état « à régénérer ».
- **Prise** : un résultat généré ou importé : fichier local, service, modèle, paramètres, empreinte
  de la requête, coût, date.
- **Service (fournisseur)** : service d'IA, état de connexion, référence vers la clé dans le coffre.
- **Modèle** : entrée de catalogue : service, étape (capacité), paramètres, tarif, limites (durée
  maximale, formats).
- **Travail de génération** : demande envoyée à un service : élément ciblé, état, essais,
  identifiant chez le service, coût estimé, résultat.
- **Dépense** : ligne du registre : date, épisode, étape, service, modèle, coût estimé, coût réel.
- **Montage** : pistes (vidéo, voix, musique, bruitages, sous-titres), découpes, volumes.
- **Export** : fichier vidéo final + image de couverture + fichier texte de publication, date,
  réglages.

## Success Criteria *(mandatory)*

### Measurable Outcomes

- **SC-001**: Un créateur qui a ses clés et ses personnages produit un épisode de 60 à 90 secondes,
  de l'idée au fichier exporté, avec moins de 20 minutes de temps actif (hors attente des
  générations).
- **SC-002**: Un nouvel utilisateur, sans aide, connecte ses services, importe deux personnages et
  exporte son premier épisode en moins d'une heure.
- **SC-003**: Aucune génération ne fait dépasser le plafond d'un épisode sans confirmation
  explicite (100 % des cas).
- **SC-004**: Le coût réel total d'un épisode reste à ±20 % du coût estimé affiché à la validation
  du script.
- **SC-005**: Après une fermeture ou un plantage en pleine génération, 100 % des éléments déjà
  payés sont retrouvés et aucun n'est refacturé.
- **SC-006**: Un audit des dossiers du logiciel, des projets, des journaux et des exports ne trouve
  aucune clé API (0 occurrence).
- **SC-007**: Régénérer un plan ne facture que ce plan ; re-monter et ré-exporter un épisode ne
  coûte rien.
- **SC-008**: 100 % des vidéos exportées sont acceptées par TikTok sans recadrage, à ±10 % de la
  durée cible, avec des sous-titres entièrement dans la zone sûre.
- **SC-009**: Un nouveau modèle d'un service déjà pris en charge devient utilisable en mettant à
  jour uniquement le catalogue.
- **SC-010**: L'export d'un épisode de 90 secondes déjà généré prend moins de 3 minutes sur une
  machine de bureau récente.

## Assumptions

- Utilisateur principal en v1 : le porteur du projet, seul, sur un ordinateur de bureau Linux ;
  le code reste multiplateforme (Windows, macOS) pour la vente, mais les installeurs, les mises à
  jour automatiques et la gestion de licences/abonnements sont hors périmètre v1.
- Connexion internet stable pendant les générations ; le montage et l'export fonctionnent hors
  ligne.
- L'utilisateur possède ses propres comptes et crédits chez les services d'IA ; le logiciel ne
  vend ni ne revend aucun crédit.
- Plafond par défaut : 25 $ par épisode (un épisode de 75 s est estimé entre 12 et 22 $ au premier
  passage selon les modèles) ; réglable.
- Une seule réplique par plan ; dialogues construits en champ/contrechamp.
- Durée cible par défaut 60 à 90 secondes (le programme de rémunération de TikTok exige des
  vidéos de plus d'une minute).
- Les tarifs du catalogue sont indicatifs et maintenus à la main ; le coût réel est repris des
  réponses des services quand ils le fournissent.
- Hors périmètre v1 : génération de personnages par IA, publication directe sur TikTok, autres
  formats que le vertical 9:16, travail à plusieurs, synchronisation dans le cloud, animation
  manuelle image par image.
- Musiques et bruitages importés : l'utilisateur garantit en avoir les droits ; le logiciel le
  rappelle à l'import.
- Les tests automatiques n'utilisent jamais de vrais services payants (faux serveurs uniquement).
