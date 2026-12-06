# Guitab

Convertit un fichier **audio ou vidéo**, ou une vidéo YouTube, en **tablature de guitare** jouable.

## Lancer

Double-cliquer sur **`Guitab.bat`** : Guitab s'ouvre tout seul dans Google Chrome (ou, s'il
n'est pas installé, dans le navigateur par défaut). Laisser la fenêtre noire
ouverte pendant l'utilisation ; la fermer arrête Guitab.

1. Déposer un fichier audio/vidéo **ou** coller un lien YouTube.
2. Choisir son niveau. Guitab demande aussi, avant ou pendant l'analyse, si le morceau est joué par
   une guitare seule, un piano seul ou plusieurs instruments (facultatif : il le reconnaît seul).
3. Cliquer sur « Créer la tablature ».

L'analyse tourne sur l'ordinateur ; seul le téléchargement YouTube passe par Internet.
Les 30 dernières tablatures restent dans « Mes tablatures », même après un redémarrage.

Autres fichiers : `Installer.bat` (première installation), `Mettre a jour.bat` (à lancer si les
liens YouTube ne fonctionnent plus).

## Réglages

Tout est automatique par défaut. Une fois la tablature affichée, changer un réglage la met à
jour **immédiatement**, sans refaire l'analyse (sauf sensibilité et extrait).

| Réglage | Choix |
|---|---|
| Type | automatique (notes exactes pour une guitare seule, arrangement pour tout le reste), arrangement fingerstyle, ou notes exactes |
| Joué par | automatique, une guitare seule, un piano seul, plusieurs instruments |
| Instruments à transcrire | cases à cocher parmi les familles reconnues (chant, guitare, basse, piano, cordes, cuivres, bois, flûtes, synthés, orgue…) |
| Niveau | débutant (mélodie + basse, croches, bas du manche), intermédiaire, avancé |
| Accordage | standard, Drop D, demi-ton ou ton plus bas, DADGAD, Open G, Open D, ou automatique (estimation : ne quitte le standard que si le morceau descend sous le mi grave) |
| Capodastre | sans, automatique (ramène la tonalité à des accords ouverts), ou case 1 à 9 |
| Mesure | automatique, 2/4, 3/4, 4/4, 6/8, 9/8, 12/8 |
| Tempo | automatique, deux fois plus lent, deux fois plus rapide |
| Précision du rythme | automatique, croches, doubles-croches |
| Hauteur de la mélodie | automatique, une octave plus bas / plus haut, d'origine |
| Extrait | début et fin en minutes:secondes (obligatoire au-delà de 12 minutes) |
| Sensibilité | de strict (moins de fausses notes) à large (moins de notes manquées) |

En ligne de commande : `.venv\Scripts\python -m guitab -h` liste les mêmes réglages.

## Corriger une note à la main

« Modifier les notes », au-dessus de la partition, puis cliquer sur un temps : une fenêtre montre
les six cordes de ce temps. On y change une case, on déplace une note sur une autre corde, on en
ajoute ou on en retire ; « Annuler » et « Rétablir » sont à côté. Les retouches sont enregistrées
avec la tablature (`notes.json`). Changer ensuite un réglage reconstruit la tablature à partir de
l'analyse et efface les retouches : Guitab prévient avant.

## Ce qui est prévu quand quelque chose se passe mal

- Fichier illisible, vide, silencieux, trop court ou trop long : message qui dit quoi faire.
- Module de séparation, de détection des mesures ou modèle spécialisé absent ou en échec : la transcription
  continue avec une méthode plus simple, et un avertissement l'indique.
- Carte graphique saturée : la séparation recommence sur le processeur.
- Rythme que le détecteur de mesures suit mal (temps irréguliers) : repli sur un suivi de tempo
  régulier ; les rythmes ternaires (shuffle, 6/8, 12/8) sont reconnus et écrits en mesure composée.
- Vidéo YouTube indisponible, trop longue, en direct, ou Internet coupé : message explicite.
- Page rechargée ou navigateur fermé pendant l'analyse : la transcription reprend à l'affichage.
- Plusieurs morceaux lancés à la suite : file d'attente ; un bouton « Annuler » arrête l'analyse.
- Guitab lancé deux fois : la seconde fois ouvre simplement la page ; port 8000 occupé : un autre
  port est choisi.
- Erreurs inattendues : consignées dans `jobs/guitab.log`.

## Comment ça marche

1. **ffmpeg** extrait la piste son (tout format audio/vidéo) ; **yt-dlp** pour un lien YouTube.
2. **beat_this** détecte le tempo, les temps, le premier temps de chaque mesure et la
   métrique (3/4, 4/4…) ; à défaut, **librosa** (tempo seul, 4/4 supposé).
3. **demucs** sépare chant, basse, batterie et accompagnement (`guitab/audio.py`).
4. **basic-pitch** (Spotify) détecte les notes de chaque voix ; des filtres retirent
   harmoniques, cordes qui résonnent et parasites.
5. **YourMT3** reconnaît les instruments qui jouent, range les notes par famille d'instruments
   et transcrit le chant. Si le morceau est une guitare seule ou un piano seul, ses notes sont
   relevées par un **modèle spécialisé** (guitare ou piano), bien plus juste que le détecteur
   généraliste sur un jeu dense. La reconnaissance peut se tromper de famille : le réglage
   « Joué par » la corrige sans refaire l'analyse.
6. `guitab/melody.py` repère la mélodie principale : le chant s'il y en a ; sinon la ligne à la
   fois aiguë, forte et continue parmi les instruments (pas simplement la note la plus haute).
   Elle n'est jamais sacrifiée quand la partie est allégée pour un niveau.
7. `guitab/arrange.py` construit l'arrangement fingerstyle (mélodie / basse / accords).
8. `guitab/fingering.py` choisit corde et case : la main occupe une *position* couvrant
   4 cases (plus les cordes à vide) et l'algorithme (Viterbi) cherche la suite de positions
   qui joue tout avec le moins de déplacements, sans réutiliser une corde qui sonne encore.
   Les notes sont calées sur les temps détectés : à la croche, ou à la double-croche dans les
   mesures où les instruments en jouent vraiment ; les durées sont ramenées à des valeurs simples.
   Les préférences de position sont réglées sur GuitarSet (360 enregistrements où la corde jouée
   est connue, CC BY 4.0) : Guitab y place 74 % des notes sur la même corde que le guitariste
   (64 % avant réglage ; 81 % en accompagnement, 56 % en solo). La main se tient par défaut vers
   la case 5 ; le bas du manche est choisi quand il est nettement plus facile pour le morceau.
   **Vérification de jouabilité** : un déplacement de la main de plus de quatre cases doit laisser
   1 s (débutant), 0,5 s (moyen) ou 0,3 s (avancé). Là où ce temps manque, l'accord est allégé puis,
   s'il le faut, la basse cède la place à la mélodie ; les déplacements qui restent (sauts de la
   mélodie elle-même) sont comptés et affichés.
   Quand un accord obligerait la main à un aller-retour le long du manche, il est allégé d'une
   ou deux notes d'accompagnement (jamais la mélodie ni la basse).
9. `guitab/render.py` écrit la tablature à deux voix (ASCII, alphaTex, MIDI).

## Limites connues

- Techniques de jeu : les accords égrenés (roulés) sont repérés sur guitare seule, et une note très
  aiguë est écrite en harmonique naturelle (cases 7 ou 5) quand cela évite un déplacement de la main
  et qu'elle est jouable : aucune note frettée en même temps, un quart de seconde libre avant et
  après, jamais au niveau débutant — c'est une déduction d'après la hauteur, pas une écoute du timbre. Sur guitare seule, les
  frappes sur la caisse et les cordes étouffées entendues sont notées « X » (sans distinguer
  la corde réellement frappée). Les notes liées (hammer-on, pull-off, glissé) sont repérées quand
  une note sans attaque suit une note tenue sur la même corde ; le son ne permet pas de dire
  s'il s'agit d'un glissé ou d'une liaison (convention : glissé à partir de deux cases d'écart), et
  une bonne partie échappe à la détection. Pas de bends ni de vibrato : les essais donnaient
  surtout de fausses détections.
- Deux guitares qui jouent ensemble ne sont pas séparées l'une de l'autre.
- Une seule mesure et un seul accordage par morceau ; les triolets isolés dans un morceau
  binaire sont arrondis.
- L'arrangement fingerstyle est une réduction : il garde mélodie, basse et couleur des accords,
  pas chaque note du morceau.
- La détection des notes reste imparfaite sur les guitares très saturées et les solos rapides.
- Vidéos YouTube limitées à 20 minutes ; pas de directs ni de playlists.

## Installation depuis zéro

Le plus simple : double-cliquer sur `Installer.bat`. À la main :

Prérequis : Python 3.13 et ffmpeg dans le PATH.

```
python -m venv .venv
.venv\Scripts\pip install --no-deps basic-pitch
.venv\Scripts\pip install -r requirements.txt
```

Séparation des instruments (fortement recommandée, ~3 Go ; carte NVIDIA conseillée) :

```
.venv\Scripts\pip install torch torchaudio --index-url https://download.pytorch.org/whl/cu128
.venv\Scripts\pip install demucs soundfile
```

Détection des temps et des mesures (fortement recommandée, utilise PyTorch ci-dessus ;
télécharge un modèle de 77 Mo au premier lancement) :

```
.venv\Scripts\pip install https://github.com/CPJKU/beat_this/archive/main.zip
```

Modèles spécialisés (fortement recommandés ; demandent Git et Git LFS ; ~650 Mo téléchargés au
premier usage, dans `modeles/` et le cache Hugging Face) :

```
.venv\Scripts\pip install "hf-midi-transcription @ git+https://github.com/xavriley/hf_midi_transcription.git" "mt3-infer @ git+https://github.com/openmirlab/mt3-infer.git" audioread "transformers==5.13.1"
```

Composants tiers embarqués : [alphaTab](https://alphatab.net) (MPL-2.0), police Bravura (OFL) — voir
`guitab/static/vendor/alphatab/` ; banque de sons [GeneralUser GS](http://www.schristiancollins.com)
de S. Christian Collins (32 Mo, licence dans `guitab/static/vendor/generaluser/LICENSE.txt`).
