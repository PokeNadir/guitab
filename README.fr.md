# Guitab

Transformez une chanson en tablature de guitare jouable. Déposez un fichier audio ou vidéo, ou
collez un lien YouTube : Guitab l'écoute sur votre ordinateur et écrit une tablature que vous
pouvez lire, écouter, corriger et exporter.

[English](README.md)

## Ce qu'il fait

- **Guitare seule ou piano seul** : il relève les notes réellement jouées, avec un modèle
  spécialisé pour chaque instrument.
- **Chansons complètes** (groupe, orchestre, chant) : il reconnaît les instruments, trouve la
  mélodie principale (le chant quand il y en a ; sinon l'instrument qui ressort dans chaque
  passage) et réarrange mélodie, basse et accords pour une seule guitare.
- **Des doigtés de guitariste** : positions réglées sur des enregistrements où la corde jouée
  est connue, vérification que la main gauche a le temps de chaque déplacement, harmoniques
  naturelles, accords égrenés, notes liées et frappes quand elles s'entendent.
- **Trois niveaux** (débutant, moyen, avancé), 8 accordages (ou automatique), capodastre,
  corrections de mesure et de tempo, appliqués aussitôt sans refaire l'analyse.
- **Corriger à la main** : un clic sur un temps, on change les cases de ses six cordes ;
  annuler et rétablir.
- **Une bibliothèque sur votre disque** : recherche, filtres, renommage, import de fichiers
  Guitar Pro / MusicXML / alphaTex, et transfert d'une transcription vers un autre ordinateur
  sous forme de fichier `.guitab`.
- **Lecture** avec curseur, vitesse de 25 à 200 %, volume, métronome et boucle ; export Guitar
  Pro, PDF, MIDI, texte, ou impression.
- Interface en français, anglais, espagnol, portugais, allemand et japonais.

Tout se passe sur votre ordinateur. Rien n'est envoyé ; Internet ne sert qu'aux liens YouTube
et à la recherche d'une version plus récente de Guitab.

## Ce qu'il ne fait pas

La transcription automatique est une base à corriger à l'oreille, et Guitab le dit.

- Les accords grattés denses sont souvent écrits à une autre position, ou avec d'autres
  renversements, que ceux du guitariste.
- Une mesure à trois temps jouée librement (une valse avec du rubato) peut sortir en 4/4 ;
  corrigez la mesure à la main.
- Ni bends ni vibrato. Les notes liées ne sont repérées qu'en partie, et un glissé ne se
  distingue pas d'un hammer-on à l'oreille du programme.
- Deux guitares qui jouent ensemble ne sont pas séparées.
- Les triolets isolés dans un morceau binaire sont arrondis.

## Installer

Guitab est un petit programme (moins de 3 Mo) qui installe son moteur d'analyse au premier
lancement.

1. Téléchargez la dernière version pour votre système et décompressez-la où vous voulez.
2. Lancez `Guitab`. Un écran d'installation liste ce qui manque et l'installe : environ 6 Go
   de modèles et de bibliothèques, 10 à 30 minutes, une seule fois.

Les versions suivantes s'installent depuis l'application : un bouton apparaît en haut quand
une version est publiée, et l'Aide propose « Rechercher une mise à jour ». Vos tablatures, vos
réglages et le moteur d'analyse sont conservés.

Il faut **Python 3.11 à 3.13** et **FFmpeg** ; sous Windows, l'écran d'installation peut les
installer pour vous. **Git avec Git LFS** est nécessaire à la reconnaissance des instruments
(Guitab fonctionne sans, avec moins de précision).

| Système | État |
|---|---|
| Windows 10/11 | Pris en charge. S'ouvre dans sa propre fenêtre. |
| macOS | Expérimental, non testé. S'ouvre dans sa propre fenêtre ; l'accélération des puces Apple est écrite mais n'a jamais été lancée. |
| Linux | Expérimental, non testé. S'ouvre dans le navigateur. |

### Carte graphique

Une carte NVIDIA rend l'analyse environ cinq fois plus rapide (39 s contre 3 min 13 s pour un
morceau de 2 min 50 sur la machine de développement). Les puces Apple et Intel Arc sont
tentées. Avec une autre carte, ou sans carte, l'analyse tourne sur le processeur : plus lente,
même tablature à une ou deux notes près.

## Compiler

```
cargo build --release
```

produit `target/release/guitab`. Lancez-le depuis la racine du dépôt (il cherche `web/` et
`engine/` à côté de lui ou dans un dossier parent). Autres commandes :

```
guitab --browser      servir et ouvrir le navigateur au lieu d'une fenêtre
guitab install        installer le moteur d'analyse depuis un terminal
guitab build --analysis analysis.json --options '{"level":"avance"}' --out DOSSIER
```

## Organisation

- `src/` — Rust : serveur local, construction de la tablature (arrangement, doigtés par
  programmation dynamique, vérification de jouabilité, retouches), rendu ASCII / alphaTex /
  MIDI, installateur et fenêtre de l'application.
- `engine/` — Python, lancé comme sous-programme : tout ce qui demande les bibliothèques
  d'apprentissage. Il écoute l'enregistrement et écrit ce qu'il a entendu dans
  `analysis.json` ; il ne construit jamais de tablature.
- `web/` — l'interface : HTML, CSS et JavaScript sans outillage, avec
  [alphaTab](https://alphatab.net) pour la partition et sa lecture.

Changer un réglage ne relance jamais l'analyse : la partie Rust reconstruit la tablature à
partir de `analysis.json` en quelques dizaines de millisecondes.

## Licences

Le code de Guitab est sous licence MIT. Les modèles et bibliothèques qu'il télécharge ont leurs
propres conditions, listées dans [THIRD-PARTY.md](THIRD-PARTY.md). L'une d'elles compte en
pratique : les poids du modèle de séparation des instruments sont réservés à l'usage non
commercial ; ne vendez donc pas l'analyse de Guitab comme un service.

Les tablatures de chansons protégées sont pour votre usage personnel.
