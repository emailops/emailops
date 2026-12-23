---
title: 'Premiers pas'
description: "L'assistant de premier lancement : connecter votre première boîte, choisir la disposition, puis activer l'IA — son modèle se télécharge pendant que vous lisez vos e-mails."
weight: 20
nav:
  ai-on-or-off: settings/ai
  ai-backend-and-model: settings/ai
  inbox-layout: settings/appearance
---

<!-- claim:start-intro-1 -->
Au premier lancement d'EmailOps, un assistant de quatre étapes se déclenche : d'abord votre
boîte, puis la disposition, puis l'IA. Choisir un client de messagerie simple le termine à la
troisième étape. Le modèle d'IA locale se télécharge en arrière-plan après l'assistant,
pendant que vous lisez vos e-mails.

<!-- claim:start-intro-2 -->
L'IA reste désactivée tant que vous ne l'activez pas dans l'assistant. Si vous fermez
l'application avant la fin, l'assistant se rouvre au lancement suivant — à l'étape de la
disposition si un compte est déjà connecté.

## Connecter un compte {#connect-an-account}

<!-- claim:start-connect-1 -->
La première étape ajoute votre première boîte ; **Passer pour le moment** continue sans.
EmailOps prend en charge :

- **Gmail** — connectez-vous dans votre navigateur et accordez l'accès. Les jetons vont
  directement dans le trousseau du système. <!-- claim:start-connect-2 -->
- **Outlook / Microsoft 365** — même parcours par navigateur, via l'API Microsoft Graph. <!-- claim:start-connect-3 -->
- **IMAP / SMTP** — iCloud, Yahoo, Fastmail, ProtonMail Bridge ou tout serveur personnalisé.
  Saisissez directement les paramètres du serveur et les identifiants. <!-- claim:start-connect-4 -->

<!-- claim:start-connect-5 -->
Ajoutez d'autres comptes quand vous voulez avec le bouton **+** à côté de **Comptes** dans la
barre latérale. Avec plusieurs comptes connectés, vous obtenez une boîte unifiée « Tous les
comptes » en plus des vues par compte. L'application s'ouvre dessus.

## Disposition de la boîte {#inbox-layout}

<!-- claim:start-inbox-layout-1 -->
Choisissez la disposition — **divisée** (liste à gauche, message à droite) ou **pleine
largeur** (un panneau à la fois). La même étape propose le thème : clair, sombre ou celui du
système. Les deux sont modifiables à tout moment dans **Paramètres → Apparence**, avec la
langue de l'interface (français, anglais, espagnol, allemand, chinois simplifié).

## IA activée ou non {#ai-on-or-off}

<!-- claim:start-ai-choice-1 -->
EmailOps inspecte votre matériel et recommande d'activer ou non l'IA locale. Choisissez :

- **Utiliser l'IA** — chat, brouillons, classification et recherche sémantique s'exécutent tous
  sur cette machine. <!-- claim:start-ai-choice-2 -->
- **Client de messagerie simple** — aucun modèle n'est téléchargé et aucun appel d'IA n'est jamais
  effectué. Vous pourrez activer l'IA plus tard dans **Paramètres → IA : backend et modèles**,
  et la désactiver tout aussi facilement. <!-- claim:start-ai-choice-3 -->

## Moteur et modèle d'IA {#ai-backend-and-model}

<!-- claim:start-ai-engine-1 -->
Si vous avez activé l'IA, choisissez où se déroule l'inférence :

| Backend | Ce que cela signifie |
|---|---|
| **Dans l'app** | Par défaut. Un runtime llama.cpp intégré à EmailOps. Pas de démon, pas de configuration, pas de réseau. |
| **Mon propre serveur** | Un serveur compatible OpenAI que vous faites déjà tourner, comme Ollama ou LM Studio. |
| **OpenRouter** | Envoie les prompts à une API cloud payante. Optionnel, par fonction, désactivé par défaut. |

<!-- claim:start-ai-engine-2 -->
Avec le backend intégré, choisissez un modèle de chat dans le catalogue. EmailOps présélectionne
le plus grand modèle que votre machine peut faire tourner confortablement : la recommandation
dépend donc de la mémoire détectée — sur une machine de 16 Go c'est **Qwen 3.5 4B**, environ
3 Go à télécharger et moins de 4 Go de mémoire pendant qu'il répond ; une machine plus généreuse se
voit proposer un modèle plus grand du même catalogue. Tous les modèles recommandés prennent en
charge les appels d'outils dont dépend le chat.

<!-- claim:start-ai-engine-3 -->
La mémoire qui compte dépend de la machine : **mémoire unifiée** sur un Mac Apple Silicon, la
**VRAM de votre GPU** sur une machine Windows ou Linux avec carte dédiée, et la RAM système
s'il n'y a pas de GPU. Le [catalogue de modèles](../ai-features/#the-model-catalog) indique le
chiffre pour chaque modèle.

<!-- claim:start-ai-engine-4 -->
Le modèle d'embeddings qui alimente la recherche sémantique (**Nomic Embed Text v1.5**,
~80 Mo) est livré dans l'application sur macOS : il n'y a rien à télécharger pour la
recherche.

<!-- claim:start-model-download-1 -->
Le bouton en bas de l'étape indique combien il télécharge. Appuyer dessus termine
l'assistant, et le modèle se télécharge en arrière-plan pendant que votre boîte se remplit.
Si le modèle est déjà sur le disque, le bouton affiche **Commencer** ; **Utiliser un fichier
existant…** utilise à la place un fichier de modèle que vous avez déjà.

<!-- claim:start-ai-engine-5 -->
**Mon propre serveur** demande l'adresse du serveur — Ollama et LM Studio sont à un clic — et
une clé facultative, puis liste les modèles que propose le serveur. Il est enregistré comme
serveur compatible OpenAI dans **Paramètres → IA : backend et modèles**, et un serveur sur
une autre machine vous demande confirmation avant de lui envoyer le moindre e-mail. Si cet
ordinateur peut faire tourner le moteur intégré, les embeddings de la recherche restent
calculés dans l'application ; votre serveur répond au chat, aux brouillons et à la
classification.

### Pendant le téléchargement du modèle {#while-the-model-downloads}

<!-- claim:start-model-download-2 -->
Tant que le modèle de chat n'est pas sur le disque, le chat explique pourquoi il ne peut pas
encore répondre et garde sa zone de saisie désactivée, et la barre en bas de la fenêtre
affiche la progression du téléchargement. Si le téléchargement s'arrête — l'application a été
fermée ou la connexion a été coupée —, cette barre propose **Reprendre**, ou **Réessayer**
après une erreur, et le téléchargement reprend là où il s'était arrêté.

<!-- claim:start-model-download-3 -->
En attendant, la classification applique vos règles. Le reste de vos e-mails attend, sans
erreur, et est classé dès la fin du téléchargement.

## Après l'assistant

### La première synchronisation prend du temps

<!-- claim:start-after-wizard-first-sync-1 -->
EmailOps télécharge votre courrier dans une base de données locale, et la première passe doit
tout récupérer depuis zéro. La durée dépend de la taille de la boîte — quelques minutes pour
un petit compte, nettement plus pour un compte avec des années d'historique et de grosses
pièces jointes. Cela tourne en arrière-plan et les premiers messages apparaissent en quelques secondes — le
courrier est téléchargé par tranches au fur et à mesure du parcours de la boîte, et non une
fois tout l'historique parcouru — vous pouvez donc lire et rechercher ce qui est déjà arrivé
pendant que le reste se met à jour.

<!-- claim:start-after-wizard-first-sync-2 -->
C'est un coût unique. Chaque synchronisation ultérieure est **incrémentale** : elle ne demande
à votre fournisseur que ce qui a changé depuis la dernière fois, donc elle se termine en
quelques secondes et tourne discrètement selon sa planification. Si l'IA est activée, la
classification et les embeddings rattrapent également le retard au premier lancement, puis ne
touchent plus que le courrier nouveau. Les embeddings commencent par le courrier le plus récent
de tous vos comptes, si bien que le courrier récent est prêt pour la Recherche IA avant l'ancien.

<!-- claim:start-after-wizard-first-sync-3 -->
Une fois la première synchronisation terminée :

1. La **classification** commence à étiqueter le courrier nouveau par priorité, intention et
   sujet — voir [Fonctions d'IA](../ai-features/#classification). <!-- claim:start-after-wizard-first-sync-4 -->
2. Les **embeddings** sont générés en arrière-plan pour donner de la matière à la recherche
   sémantique. Vous pouvez suivre la progression et reconstruire l'index dans
   **Paramètres → Recherche IA**. <!-- claim:start-after-wizard-first-sync-5 -->
3. Envisagez de définir un **mot de passe principal** dans
   **Paramètres → Confidentialité et sécurité** si vous voulez que l'application se verrouille
   au démarrage — voir [Confidentialité et sécurité](../privacy-security/). <!-- claim:start-after-wizard-first-sync-6 -->

<!-- claim:start-after-wizard-first-sync-7 -->
La classification comme les embeddings respectent **Limiter le traitement IA**
(**Paramètres → IA : backend et modèles**) : une archive vieille de dix ans n'est pas traitée
sauf si vous le demandez.
