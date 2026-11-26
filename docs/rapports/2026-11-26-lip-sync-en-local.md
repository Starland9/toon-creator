# Rapport : faire le lip-sync en local (MuseTalk, LatentSync, Wav2Lip et autres)

*26 novembre 2026. Recherche web, sans rien installer ni payer.*

## La réponse courte

**Je ne recommande pas le lip-sync en local sur ton PC aujourd'hui.** Trois obstacles
s'additionnent :

1. **Ta carte graphique.** MuseTalk, LatentSync, Wav2Lip et SadTalker sont écrits pour PyTorch et
   les cartes NVIDIA (CUDA). Je n'ai trouvé pour eux aucune version Vulkan, la méthode qui fait
   marcher tes voix. Sur ta RX 6600, il faudrait ROCm, qui n'est pas officiellement pris en charge
   et reste fragile. Sans carte, sur le processeur, ce serait très lent.
2. **Tes personnages sont des dessins.** Ces modèles ont appris sur de **vrais visages**. Leur
   première étape détecte un visage à chaque image : sur un visage cartoon aux grands yeux comme
   Mr Lonely, elle échoue souvent. LatentSync s'arrête même net avec « Face not detected ». Un
   article de recherche de 2026 note qu'un autre outil du même type, OmniSync, « échoue
   complètement » sur les cartoons stylisés.
3. **L'économie serait petite.** Le lip-sync actuel (Kling sur fal) coûte 0,014 $ par seconde,
   facturé 5 s minimum, soit environ 0,07 $ par plan et 0,85 $ pour un épisode. C'est environ 5 %
   du prix d'un épisode.

## Les outils de ton message

| Outil | Licence | Mémoire vidéo | Résolution de la bouche | Sur des visages cartoon |
|---|---|---|---|---|
| **MuseTalk 1.5** | MIT d'après plusieurs sources (à vérifier dans le dépôt) ; modèles utilisables commercialement | 4 à 8 Go (NVIDIA) | zone du visage en 256 px : flou en gros plan 1080×1920 | détection du visage à chaque image : un cas d'échec connu |
| **LatentSync 1.6** (ByteDance) | sources en désaccord : Apache 2.0 ou OpenRAIL++ | **18 Go** (version 1.6), 8 Go (version 1.5) | 512 px, plus net | détecteur MediaPipe : s'arrête si aucun visage n'est trouvé |
| **Wav2Lip** | **non commercial** (données d'entraînement de la BBC) ; la version commerciale est Sync Labs | faible | basse | ancien, qualité limitée |
| **SadTalker** | Apache 2.0 | moyenne | 256 ou 512 px, à partir d'un portrait | pensé pour des photos de visages |
| ComfyUI | outil d'assemblage, pas un modèle | dépend des modèles | | |

**À écarter de toute façon : Wav2Lip**, interdit en usage commercial, donc pour une chaîne
monétisée.

## L'approche faite pour les dessins animés : les bouches dessinées

Le dessin animé classique fait autrement : il **remplace la bouche** par une petite série de
dessins de bouche (A, E, O, M…) choisis d'après le son. **Rhubarb Lip Sync** (licence MIT, sur
processeur, sans carte graphique) analyse la voix et donne la bonne bouche à chaque instant. Il ne
regarde jamais l'image, donc le style cartoon ne le gêne pas. Pour le français, on peut lui donner
le texte de la réplique, ce que l'app connaît toujours. Son option de reconnaissance « phonétique »
pour les autres langues que l'anglais reste à vérifier.

**Ce que ça ouvrirait :** un mode « plan parlé » pour les répliques face caméra. On partirait de
l'image clé fixe, avec un léger zoom ou mouvement de caméra fait par ffmpeg, et des bouches
dessinées une seule fois par personnage, puis posées sur la voix. **Coût : 0 $ de vidéo et 0 $ de
lip-sync** pour ces plans, alors que la vidéo fait 80 % du prix d'un épisode. C'est le vrai levier
d'économie, mais c'est une nouvelle fonction à concevoir : il faudrait savoir où placer la bouche
sur l'image, et ça ne marche que sur des plans peu animés.

## Ce que je recommande

1. **Garder le lip-sync dans le nuage** pour l'instant, et **le tester sur un vrai plan de Mr
   Lonely** (quelques centimes), car on ne sait pas encore comment Kling s'en sort sur tes
   dessins. S'il est mauvais, le catalogue a deux autres options : LatentSync sur fal (0,20 $ pour
   40 s) et Sync Lipsync 2 Pro.
2. **Si tu veux un jour beaucoup de local** (images, lip-sync, voire vidéo), le vrai déclencheur
   serait **une carte NVIDIA avec au moins 12 à 16 Go de mémoire**. Avec ta RX 6600 de 8 Go,
   seuls les outils en Vulkan (comme ton service `voix`, ou stable-diffusion.cpp pour les images)
   sont réalistes.
3. **L'idée à creuser** : le mode « plan parlé à bouche dessinée » décrit plus haut. C'est
   gratuit, adapté au cartoon, et ça peut fortement réduire le coût vidéo des épisodes très
   dialogués.

## Sources

- MuseTalk : [dépôt officiel](https://github.com/TMElyralab/MuseTalk), [article](https://arxiv.org/html/2410.10122v3), [comparatif des licences 2026](https://www.creativeainews.com/articles/open-source-lip-sync-licenses-commercial-use-2026/), [mémoire et modèles 2026](https://news.creeta.com/en/open-source-lip-sync-models-2026/), [fiche des modèles](https://huggingface.co/AEmotionStudio/musetalk-models/blob/main/README.md)
- LatentSync : [dépôt officiel](https://github.com/bytedance/LatentSync), [README](https://raw.githubusercontent.com/bytedance/LatentSync/main/README.md), [fiche 1.6](https://huggingface.co/ByteDance/LatentSync-1.6), [détecteur de visage](https://huggingface.co/spaces/welher/LatentSync/blob/main/latentsync/utils/face_detector.py)
- Wav2Lip, licence non commerciale : [ticket #104](https://github.com/Rudrabha/Wav2Lip/issues/104), [miroir du README](https://huggingface.co/Nekochu/Wav2Lip/raw/main/README.md)
- SadTalker : [présentation](https://sync.so/blog/what-is-sadtalker)
- Visages cartoon : [échec d'OmniSync sur les cartoons (arXiv 2603.03882)](https://arxiv.org/html/2603.03882v1), [comparatif MuseTalk](https://aireiter.com/blog/musetalk-lipsync-review-cost-vs-paid-apis), [visage cartoon dans LivePortrait](https://huggingface.co/spaces/KwaiVGI/LivePortrait/discussions/20)
- Rhubarb Lip Sync : [dépôt (miroir)](https://github.com/wzpan/rhubarb-lip-sync), [projet](https://awesome.ecosyste.ms/projects/github.com%2FDanielSWolf%2Frhubarb-lip-sync)
- Animation pilotée par la voix : [EchoMimicV3](https://arxiv.org/html/2507.03905v1), [MagicInfinite](https://arxiv.org/html/2503.05978v1), [TalkVerse](https://arxiv.org/html/2512.14938)
- Ton premier message : [locallyuncensored](https://locallyuncensored.com/blog/ai-lipsync-and-video-extend-local.html), [Wav2Lip en ligne](https://www.wav2lip.org/)
